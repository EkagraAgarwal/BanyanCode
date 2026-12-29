//! Terminal sessions over WebSocket.
//!
//! The server sends raw terminal text, plus one binary control frame (a zero byte and JSON holding
//! the replay cursor). Input goes back as text frames. Size is set over HTTP.

use std::future::Future;
use std::time::Duration;

use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::api::{Api, ApiError, at, data, unit};
use crate::runtime::{self, Task};

const PATIENCE: Duration = Duration::from_secs(30);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyEvent {
    Data(Vec<u8>),
    Exited(Option<i32>),
    /// The connection broke while the process may still be running.
    Lost(String),
}

enum Input {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

/// An attached terminal. Dropping it removes the process on the server, like [`Pty::close`].
pub struct Pty {
    pub output: async_channel::Receiver<PtyEvent>,
    input: mpsc::UnboundedSender<Input>,
    closed: Task<()>,
}

#[derive(Clone)]
struct Remote {
    api: Api,
    dir: String,
    id: String,
}

impl Remote {
    fn request(&self, method: Method, rest: &[&str]) -> reqwest::RequestBuilder {
        let mut segments = vec!["api", "pty", &self.id];
        segments.extend(rest);
        at(self.api.request(method, &segments), &self.dir).timeout(PATIENCE)
    }

    async fn resize(&self, cols: u16, rows: u16) -> Result<(), ApiError> {
        let size = json!({ "size": { "cols": cols.max(1), "rows": rows.max(1) } });
        unit(self.request(Method::PUT, &[]).json(&size)).await
    }

    async fn remove(&self) {
        if let Err(error) = unit(self.request(Method::DELETE, &[])).await {
            tracing::debug!(%error, "could not remove a terminal");
        }
    }

    async fn exit_code(&self) -> Option<i32> {
        let info: Value = data(self.request(Method::GET, &[])).await.ok()?;
        // Windows reports crashes as unsigned codes above `i32::MAX`; the bit pattern is the code.
        info.get("exitCode")?.as_i64().map(|code| code as i32)
    }

    async fn connect(&self) -> Result<Socket, ApiError> {
        let request = self.request(Method::POST, &["connect-token"]).header("x-opencode-ticket", "1");
        let token: Value = data(request).await?;
        let ticket = token.get("ticket").and_then(Value::as_str).unwrap_or_default();
        let mut url = self.api.url(&["api", "pty", &self.id, "connect"]);
        url.query_pairs_mut()
            .append_pair("location[directory]", &self.dir)
            .append_pair("ticket", ticket)
            .append_pair("cursor", "0");
        let url = url.as_str().replacen("http", "ws", 1);
        dial(&url, PATIENCE).await
    }
}

async fn dial(url: &str, patience: Duration) -> Result<Socket, ApiError> {
    match tokio::time::timeout(patience, connect_async(url)).await {
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(_)) => Err(ApiError::new("Network", "Could not connect to the terminal.")),
        Err(_) => Err(ApiError::new("Timeout", "The terminal took too long to connect.")),
    }
}

impl Pty {
    /// Starts the user's shell in `dir`.
    pub fn open(
        api: &Api,
        dir: String,
        cols: u16,
        rows: u16,
    ) -> impl Future<Output = Result<Pty, ApiError>> + Send + 'static + use<> {
        start(api.clone(), dir, json!({}), cols, rows)
    }

    /// Runs one command in a terminal. One that exits before the connection is made reports only its exit.
    pub fn open_command(
        api: &Api,
        dir: String,
        command: String,
        args: Vec<String>,
        cols: u16,
        rows: u16,
    ) -> impl Future<Output = Result<Pty, ApiError>> + Send + 'static + use<> {
        start(api.clone(), dir, json!({ "command": command, "args": args }), cols, rows)
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.input.send(Input::Write(bytes));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.input.send(Input::Resize { cols, rows });
    }

    /// Removes the terminal. Happens even if the returned task is not awaited.
    pub fn close(self) -> Task<()> {
        drop(self.input);
        self.closed
    }
}

async fn start(api: Api, dir: String, body: Value, cols: u16, rows: u16) -> Result<Pty, ApiError> {
    runtime::spawn(async move {
        let request = at(api.request(Method::POST, &["api", "pty"]), &dir).timeout(PATIENCE);
        let mut body = body;
        body["cwd"] = Value::from(dir.clone());
        let info: Value = data(request.json(&body)).await?;
        let Some(id) = info.get("id").and_then(Value::as_str) else {
            return Err(ApiError::new("Decode", "The terminal was created without an id."));
        };
        let remote = Remote { id: id.to_owned(), api, dir };
        let socket = async {
            // A command may already have exited, which leaves nothing to resize.
            if let Err(error) = remote.resize(cols, rows).await {
                tracing::debug!(%error, "could not size a terminal");
            }
            remote.connect().await
        };
        let socket = match socket.await {
            Ok(socket) => socket,
            Err(error) => {
                remote.remove().await;
                return Err(error);
            }
        };
        let (sink, stream) = socket.split();
        let (events, output) = async_channel::bounded(1024);
        let (input, commands) = mpsc::unbounded_channel();
        drop(runtime::spawn(receive(stream, events, remote.clone())));
        let closed = runtime::spawn(transmit(sink, commands, remote));
        Ok(Pty { output, input, closed })
    })
    .await
}

async fn receive(mut stream: SplitStream<Socket>, events: async_channel::Sender<PtyEvent>, remote: Remote) {
    const LOST: &str = "The connection to the terminal was lost.";
    let end = loop {
        let bytes = match stream.next().await {
            Some(Ok(Message::Text(text))) => text.as_bytes().to_vec(),
            Some(Ok(Message::Binary(bytes))) if bytes.first() != Some(&0) => bytes.to_vec(),
            Some(Ok(Message::Close(Some(frame))))
                // 4404 is how the server says the process had already ended.
                if frame.code == CloseCode::Normal || u16::from(frame.code) == 4404 =>
            {
                break PtyEvent::Exited(remote.exit_code().await);
            }
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break PtyEvent::Lost(LOST.into()),
            Some(Ok(_)) => continue,
        };
        if events.send(PtyEvent::Data(bytes)).await.is_err() {
            return;
        }
    };
    let _ = events.send(end).await;
}

async fn transmit(mut sink: SplitSink<Socket, Message>, mut commands: mpsc::UnboundedReceiver<Input>, remote: Remote) {
    let (size, mut sizes) = watch::channel((0, 0));
    let resizing = async {
        while sizes.changed().await.is_ok() {
            let (cols, rows) = *sizes.borrow_and_update();
            if let Err(error) = remote.resize(cols, rows).await {
                tracing::debug!(%error, "could not resize a terminal");
            }
        }
    };
    let typing = async {
        let mut pending = Vec::new();
        while let Some(command) = commands.recv().await {
            match command {
                Input::Write(bytes) => {
                    pending.extend(bytes);
                    let text = take_text(&mut pending);
                    if !text.is_empty() && sink.send(Message::text(text)).await.is_err() {
                        tracing::debug!("terminal input was not delivered");
                    }
                }
                Input::Resize { cols, rows } => {
                    let _ = size.send((cols, rows));
                }
            }
        }
    };
    tokio::select! {
        () = typing => {}
        () = resizing => {}
    }
    remote.remove().await;
    let _ = sink.close().await;
}

/// The server drops frames that are not UTF-8, so a character split between writes waits for its tail.
fn take_text(pending: &mut Vec<u8>) -> String {
    let complete = match std::str::from_utf8(pending) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => pending.len(),
    };
    let rest = pending.split_off(complete);
    let text = String::from_utf8_lossy(pending).into_owned();
    *pending = rest;
    text
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{dial, take_text};
    use crate::fake_server::{FakeServer, Peer};

    #[test]
    fn a_terminal_that_never_connects_gives_up() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = FakeServer::start(|_, peer| peer.hang()).await;
            let url = server.api.endpoint().url.replacen("http", "ws", 1);
            let error = dial(&url, Duration::from_millis(200)).await.unwrap_err();
            assert_eq!(error.message, "The terminal took too long to connect.");
            let server = FakeServer::start(|_, peer| Peer::reply(peer, "403 Forbidden", "text/plain", "")).await;
            let url = server.api.endpoint().url.replacen("http", "ws", 1);
            let error = dial(&url, Duration::from_secs(5)).await.unwrap_err();
            assert_eq!(error.message, "Could not connect to the terminal.");
        });
    }

    #[test]
    fn split_characters_wait_for_their_tail() {
        let bytes = "a\u{1F333}".as_bytes();
        let mut pending = bytes[..3].to_vec();
        assert_eq!(take_text(&mut pending), "a");
        pending.extend_from_slice(&bytes[3..]);
        assert_eq!(take_text(&mut pending), "\u{1F333}");
        assert!(pending.is_empty());
    }
}
