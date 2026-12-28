//! Just enough HTTP/1.1 for one local client: a head, a body with a known length, and an answer.

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_HEAD: usize = 16 * 1024;
/// Room for a pasted picture, which the lesson then ignores.
const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_HEADERS: usize = 64;
/// Longer than the client keeps an unused connection, so it never sends into a closing one.
const IDLE: Duration = Duration::from_secs(150);
const STALLED: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq)]
pub struct Head {
    pub method: String,
    pub target: String,
    headers: Vec<(String, String)>,
    pub length: usize,
    pub close: bool,
}

/// Why a connection cannot go on, with the status to say so when there is one.
#[derive(Debug, PartialEq)]
pub enum Bad {
    Closed,
    Status(u16, &'static str),
}

impl From<io::Error> for Bad {
    fn from(_: io::Error) -> Self {
        Self::Closed
    }
}

impl Head {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }
}

pub fn parse(head: &[u8]) -> Result<Head, Bad> {
    const BAD: Bad = Bad::Status(400, "Practice could not read that request.");
    let text = std::str::from_utf8(head).map_err(|_| BAD)?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) = (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(BAD);
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") || !target.starts_with('/') {
        return Err(BAD);
    }
    let mut headers = Vec::new();
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        if name.is_empty() || name.contains(char::is_whitespace) || headers.len() == MAX_HEADERS {
            return Err(BAD);
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let mut head =
        Head { method: method.to_owned(), target: target.to_owned(), headers, length: 0, close: version == "HTTP/1.0" };
    if head.header("transfer-encoding").is_some() {
        return Err(Bad::Status(411, "Practice only reads requests that say how long they are."));
    }
    if head.headers.iter().filter(|(name, _)| name == "content-length").count() > 1 {
        return Err(BAD);
    }
    head.length = match head.header("content-length") {
        Some(length) if length.bytes().all(|byte| byte.is_ascii_digit()) => length.parse().map_err(|_| BAD)?,
        Some(_) => return Err(BAD),
        None => 0,
    };
    if head.length > MAX_BODY {
        return Err(Bad::Status(413, "That is too large for practice. Send the message without its attachments."));
    }
    head.close |= head.header("connection").is_some_and(|value| value.eq_ignore_ascii_case("close"));
    Ok(head)
}

/// Reads requests off one connection and keeps what arrived early for the next one.
pub struct Reader<R> {
    stream: R,
    buffer: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub fn new(stream: R) -> Self {
        Self { stream, buffer: Vec::new() }
    }

    pub async fn head(&mut self) -> Result<Head, Bad> {
        loop {
            if let Some(end) = self.buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = parse(&self.buffer[..end]);
                self.buffer.drain(..end + 4);
                return head;
            }
            if self.buffer.len() > MAX_HEAD {
                return Err(Bad::Status(431, "That request is too long for practice."));
            }
            let patience = if self.buffer.is_empty() { IDLE } else { STALLED };
            self.fill(patience).await?;
        }
    }

    pub async fn body(&mut self, length: usize) -> Result<Vec<u8>, Bad> {
        while self.buffer.len() < length {
            self.fill(STALLED).await?;
        }
        let rest = self.buffer.split_off(length);
        Ok(std::mem::replace(&mut self.buffer, rest))
    }

    /// Resolves once the other side has gone away.
    pub async fn closed(&mut self) {
        let mut scrap = [0_u8; 256];
        while matches!(self.stream.read(&mut scrap).await, Ok(count) if count > 0) {}
    }

    async fn fill(&mut self, patience: Duration) -> Result<(), Bad> {
        let mut chunk = [0_u8; 8 * 1024];
        match tokio::time::timeout(patience, self.stream.read(&mut chunk)).await {
            Err(_) | Ok(Ok(0)) => Err(Bad::Closed),
            Ok(read) => {
                self.buffer.extend_from_slice(&chunk[..read?]);
                Ok(())
            }
        }
    }
}

pub async fn answer(stream: &mut (impl AsyncWrite + Unpin), status: u16, body: &[u8], close: bool) -> io::Result<()> {
    let connection = if close { "close" } else { "keep-alive" };
    let mut out = format!("HTTP/1.1 {status} {}\r\nconnection: {connection}\r\n", reason(status));
    if status != 204 {
        out.push_str(&format!("content-type: application/json\r\ncontent-length: {}\r\n", body.len()));
    }
    out.push_str("cache-control: no-store\r\n\r\n");
    let mut out = out.into_bytes();
    if status != 204 {
        out.extend_from_slice(body);
    }
    write(stream, &out).await
}

pub async fn start_events(stream: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
    write(
        stream,
        b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\ncache-control: no-store\r\n\r\n",
    )
    .await
}

pub async fn write(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    let written = tokio::time::timeout(STALLED, async {
        stream.write_all(bytes).await?;
        stream.flush().await
    });
    written.await.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
    }

    #[test]
    fn reads_requests_that_arrive_together_or_in_pieces() {
        let bytes: &[u8] =
            b"POST /a?b=c HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhelloGET /next HTTP/1.1\r\nConnection: close\r\n\r\n";
        block(async {
            for size in [1, 7, 4096] {
                let (mut near, far) = tokio::io::duplex(size);
                let sending = tokio::spawn(async move { near.write_all(bytes).await });
                let mut reader = Reader::new(far);
                let first = reader.head().await.unwrap();
                assert_eq!((first.method.as_str(), first.target.as_str(), first.length), ("POST", "/a?b=c", 5));
                assert_eq!(first.header("host"), Some("x"));
                assert!(!first.close);
                assert_eq!(reader.body(first.length).await.unwrap(), b"hello");
                let second = reader.head().await.unwrap();
                assert_eq!(second.target, "/next");
                assert!(second.close);
                sending.await.unwrap().unwrap();
                assert_eq!(reader.head().await, Err(Bad::Closed));
            }
        });
    }

    #[test]
    fn refuses_what_it_cannot_bound() {
        let status = |head: &str| match parse(head.as_bytes()) {
            Err(Bad::Status(status, _)) => status,
            other => panic!("{other:?}"),
        };
        assert_eq!(status("GET / HTTP/1.1\r\nTransfer-Encoding: chunked"), 411);
        assert_eq!(status("POST / HTTP/1.1\r\nContent-Length: 99999999"), 413);
        assert_eq!(status("POST / HTTP/1.1\r\nContent-Length: +5"), 400);
        assert_eq!(status("POST / HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 6"), 400);
        assert_eq!(status("GET http://elsewhere/ HTTP/1.1"), 400);
        assert_eq!(status("GET / HTTP/1.1\r\nno colon"), 400);
        assert_eq!(status("hello"), 400);
    }

    #[test]
    fn a_head_without_an_end_is_cut_off() {
        block(async {
            let (mut near, far) = tokio::io::duplex(64 * 1024);
            near.write_all(&vec![b'a'; MAX_HEAD + 1]).await.unwrap();
            assert!(matches!(Reader::new(far).head().await, Err(Bad::Status(431, _))));
        });
    }
}
