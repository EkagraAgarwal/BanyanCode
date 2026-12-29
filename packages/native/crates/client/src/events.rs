//! The server event stream.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use futures::StreamExt;
use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use serde_json::Value;

use crate::api::{Api, ApiError};
use crate::model::Millis;
use crate::runtime;

/// Far above any real event, yet small enough that a stream without line ends cannot exhaust memory.
const MAX_EVENT: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Limits {
    /// The server sends a keepalive every 15 seconds.
    silence: Duration,
    first_retry: Duration,
    last_retry: Duration,
    /// Bytes one unfinished event may hold.
    event: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            silence: Duration::from_secs(45),
            first_retry: Duration::from_millis(250),
            last_retry: Duration::from_secs(5),
            event: MAX_EVENT,
        }
    }
}

/// One event as the server frames it. The payload stays raw: the store reads only the fields it needs.
#[derive(Clone, Debug, Deserialize)]
pub struct Event {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub created: Millis,
    #[serde(default)]
    pub data: Arc<Value>,
    #[serde(default)]
    pub location: Option<crate::model::Location>,
}

impl Event {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.data.get(key)?.as_str()
    }

    pub fn f64(&self, key: &str) -> Option<f64> {
        self.data.get(key)?.as_f64()
    }

    /// The value under `key`, or null.
    pub fn payload(&self, key: &str) -> Value {
        self.data.get(key).cloned().unwrap_or(Value::Null)
    }
}

/// What the stream task sends to the app.
#[derive(Clone, Debug)]
pub enum StreamItem {
    /// (Re)connected: state may have moved on, so refetch what is on screen.
    Connected,
    Event(Event),
    /// The connection dropped; the task keeps retrying.
    Disconnected {
        reason: String,
    },
}

/// Follows the server's events until the receiver is dropped, reconnecting as needed.
pub fn subscribe(api: Api) -> async_channel::Receiver<StreamItem> {
    subscribe_within(api, Limits::default())
}

fn subscribe_within(api: Api, limits: Limits) -> async_channel::Receiver<StreamItem> {
    let (sender, receiver) = async_channel::bounded(4096);
    drop(runtime::spawn(async move {
        tokio::select! {
            () = follow(api, sender.clone(), limits) => {}
            () = sender.closed() => {}
        }
    }));
    receiver
}

async fn follow(api: Api, sender: Sender<StreamItem>, limits: Limits) {
    let mut delay = limits.first_retry;
    let mut reported = false;
    loop {
        let mut connected = false;
        let opened = Instant::now();
        let reason = read(&api, &sender, &mut connected, limits).await;
        if connected {
            reported = false;
            // Every connection makes the app fetch everything again, so one that drops at once must not retry at once.
            if opened.elapsed() >= limits.last_retry {
                delay = limits.first_retry;
            }
        }
        if !reported {
            reported = true;
            if sender.send(StreamItem::Disconnected { reason }).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(jittered(delay)).await;
        delay = (delay * 2).min(limits.last_retry);
    }
}

/// Reads one connection to its end and says why it ended.
async fn read(api: &Api, sender: &Sender<StreamItem>, connected: &mut bool, limits: Limits) -> String {
    const SILENT: &str = "The BanyanCode service stopped responding.";
    const FOREIGN: &str = "Something other than the BanyanCode service answered. Check the server address.";
    const UNREADABLE: &str =
        "This app could not read what the BanyanCode service sent. Update both to the same version.";
    const TOO_LARGE: &str = "The BanyanCode service sent an event that is too large to show.";
    let opened = Instant::now();
    let request = api.request(Method::GET, &["api", "event"]).send();
    let response = match tokio::time::timeout(limits.silence, request).await {
        Err(_) => return SILENT.into(),
        Ok(Err(error)) => return ApiError::network(&error).message,
        Ok(Ok(response)) => response,
    };
    if !response.status().is_success() {
        return ApiError::response(response.status().as_u16(), &[]).message;
    }
    let kind = response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !kind.trim_start().to_ascii_lowercase().starts_with("text/event-stream") {
        return FOREIGN.into();
    }
    let mut stream = response.bytes_stream();
    let mut parser = Parser::default();
    loop {
        // Keepalives alone do not make a connection: the first event has to arrive in time too.
        let patience = if *connected { limits.silence } else { limits.silence.saturating_sub(opened.elapsed()) };
        let chunk = match tokio::time::timeout(patience, stream.next()).await {
            Err(_) => return SILENT.into(),
            Ok(None) => return "The BanyanCode service closed the connection.".into(),
            Ok(Some(Err(error))) => return ApiError::network(&error).message,
            Ok(Some(Ok(chunk))) => chunk,
        };
        let frames = parser.push(&chunk);
        let events: Vec<_> = frames.iter().filter_map(|data| event(data)).collect();
        if !*connected && events.is_empty() && !frames.is_empty() {
            return UNREADABLE.into();
        }
        for event in coalesce(events) {
            if !*connected {
                *connected = true;
                if sender.send(StreamItem::Connected).await.is_err() {
                    return String::new();
                }
            }
            if event.kind == "server.connected" {
                continue;
            }
            if sender.send(StreamItem::Event(event)).await.is_err() {
                return String::new();
            }
        }
        if parser.held() > limits.event {
            return TOO_LARGE.into();
        }
    }
}

fn event(data: &str) -> Option<Event> {
    serde_json::from_str(data).inspect_err(|error| tracing::warn!(%error, "skipped an unreadable event")).ok()
}

fn jittered(delay: Duration) -> Duration {
    // The clock is random enough to keep several windows from reconnecting in step.
    let noise = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
    delay + delay.mul_f64(f64::from(noise % 1000) / 4000.0)
}

/// Incremental server-sent events parser. Lines are split on bytes, so a chunk may end anywhere.
#[derive(Default)]
struct Parser {
    line: Vec<u8>,
    data: Option<String>,
    carriage: bool,
}

impl Parser {
    /// Bytes kept for the event that is still arriving.
    fn held(&self) -> usize {
        self.line.len() + self.data.as_ref().map_or(0, String::len)
    }

    /// The data of every event the chunk completes.
    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        let mut rest = chunk;
        if !rest.is_empty() && std::mem::take(&mut self.carriage) {
            rest = rest.strip_prefix(b"\n").unwrap_or(rest);
        }
        while let Some(end) = line_end(rest) {
            self.line.extend_from_slice(&rest[..end]);
            self.end_line(&mut events);
            let carriage = rest[end] == b'\r';
            rest = &rest[end + 1..];
            if carriage {
                // The line feed of this line end may only come with the next chunk.
                self.carriage = rest.is_empty();
                rest = rest.strip_prefix(b"\n").unwrap_or(rest);
            }
        }
        self.line.extend_from_slice(rest);
        events
    }

    fn end_line(&mut self, events: &mut Vec<String>) {
        if self.line.is_empty() {
            events.extend(self.data.take());
            return;
        }
        // The lossy conversion goes through every character, valid or not.
        let line = match std::str::from_utf8(&self.line) {
            Ok(line) => Cow::Borrowed(line),
            Err(_) => String::from_utf8_lossy(&self.line),
        };
        // A line starting with a colon is a comment: its field name is empty.
        let (field, value) = line.split_once(':').unwrap_or((&line, ""));
        if field == "data" {
            let value = value.strip_prefix(' ').unwrap_or(value);
            match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            }
        }
        self.line.clear();
    }
}

/// Where the first line feed or carriage return is.
fn line_end(bytes: &[u8]) -> Option<usize> {
    const BLOCK: usize = 64;
    let ends = |byte: &u8| matches!(byte, b'\n' | b'\r');
    // Whole blocks without a branch per byte let the compiler test many bytes at once.
    let clear = |block: &&[u8; BLOCK]| !block.iter().fold(false, |found, byte| found | ends(byte));
    let start = bytes.as_chunks().0.iter().take_while(clear).count() * BLOCK;
    bytes[start..].iter().position(ends).map(|ix| start + ix)
}

/// Joins neighbouring deltas of the same part so a fast model does not flood the UI.
fn coalesce(events: Vec<Event>) -> Vec<Event> {
    let mut merged: Vec<Event> = Vec::with_capacity(events.len());
    for event in events {
        if let Some(last) = merged.last_mut()
            && continues(last, &event)
            && let Some(more) = event.str("delta")
            && let Some(Value::String(delta)) = Arc::make_mut(&mut last.data).get_mut("delta")
        {
            delta.push_str(more);
            continue;
        }
        merged.push(event);
    }
    merged
}

fn continues(last: &Event, next: &Event) -> bool {
    matches!(next.kind.as_str(), "session.text.delta" | "session.reasoning.delta" | "session.tool.input.delta")
        && last.kind == next.kind
        && ["sessionID", "assistantMessageID", "ordinal", "id"]
            .iter()
            .all(|key| last.data.get(key) == next.data.get(key))
}

#[cfg(test)]
mod parser_tests;
#[cfg(test)]
mod stream_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_events_split_anywhere() {
        let stream =
            ": heartbeat\r\n\r\ndata: one\r\ndata:two \u{e9}\u{1F333}\r\n\r\nevent: x\ndata: three\n\ndata: cut";
        let expected = vec!["one\ntwo \u{e9}\u{1F333}".to_owned(), "three".to_owned()];
        for size in 1..=stream.len() {
            let mut parser = Parser::default();
            let events: Vec<_> = stream.as_bytes().chunks(size).flat_map(|chunk| parser.push(chunk)).collect();
            assert_eq!(events, expected, "chunk size {size}");
        }
    }

    #[test]
    fn merges_neighbouring_deltas_of_one_part() {
        let delta = |kind: &str, ordinal: u32, text: &str| Event {
            id: String::new(),
            kind: kind.into(),
            created: 0.0,
            data: Arc::new(json!({ "sessionID": "s", "assistantMessageID": "m", "ordinal": ordinal, "delta": text })),
            location: None,
        };
        let merged = coalesce(vec![
            delta("session.text.delta", 0, "a"),
            delta("session.text.delta", 0, "b"),
            delta("session.text.delta", 1, "c"),
            delta("session.reasoning.delta", 1, "d"),
            delta("session.reasoning.delta", 1, "e"),
            delta("session.text.delta", 1, "f"),
        ]);
        let texts: Vec<_> = merged.iter().filter_map(|event| event.str("delta")).collect();
        assert_eq!(texts, ["ab", "c", "de", "f"]);
    }
}
