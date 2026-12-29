//! A real TCP server that answers HTTP/1.1 exactly as badly as a test asks it to.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::{Api, Endpoint};

pub const HELLO: &str = "data: {\"id\":\"evt_0\",\"type\":\"server.connected\",\"data\":{}}\n\n";

pub struct FakeServer {
    pub api: Api,
    pub connections: Arc<AtomicUsize>,
}

impl FakeServer {
    /// `answer` gets every connection after its request was read, with its number from 0.
    pub async fn start<F>(answer: impl Fn(usize, Peer) -> F + Send + 'static) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicUsize::new(0));
        let count = connections.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let number = count.fetch_add(1, Ordering::SeqCst);
                let Some(peer) = Peer::accept(socket).await else { continue };
                tokio::spawn(answer(number, peer));
            }
        });
        let endpoint = Endpoint { url, username: "opencode".into(), password: None, version: None };
        Self { api: Api::new(endpoint).unwrap(), connections }
    }

    pub fn seen(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

pub struct Peer {
    socket: TcpStream,
    head: String,
    body: String,
}

impl Peer {
    async fn accept(mut socket: TcpStream) -> Option<Self> {
        const LIMIT: usize = 1 << 20;
        let mut request = Vec::new();
        while !request.windows(4).any(|end| end == b"\r\n\r\n") {
            if request.len() > LIMIT || socket.read_buf(&mut request).await.ok()? == 0 {
                return None;
            }
        }
        let end = request.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
        let head = String::from_utf8_lossy(&request[..end]).into_owned();
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim().eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok()).flatten()
            })
            .unwrap_or(0)
            .min(LIMIT);
        while request.len() < end + length {
            if socket.read_buf(&mut request).await.ok()? == 0 {
                break;
            }
        }
        let body = String::from_utf8_lossy(&request[end..request.len().min(end + length)]).into_owned();
        Some(Self { socket, head, body })
    }

    /// The request line and headers, as they arrived.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// The request body, as text.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Writes bytes as they are. False once the client is gone.
    pub async fn raw(&mut self, bytes: impl AsRef<[u8]>) -> bool {
        self.socket.write_all(bytes.as_ref()).await.is_ok() && self.socket.flush().await.is_ok()
    }

    /// A whole answer, after which the connection closes.
    pub async fn reply(mut self, status: &str, kind: &str, body: &str) {
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        self.raw(head + body).await;
    }

    /// The head of an event stream.
    pub async fn open(&mut self) {
        self.raw("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n").await;
    }

    pub async fn chunk(&mut self, bytes: impl AsRef<[u8]>) -> bool {
        let bytes = bytes.as_ref();
        let mut frame = format!("{:x}\r\n", bytes.len()).into_bytes();
        frame.extend_from_slice(bytes);
        frame.extend_from_slice(b"\r\n");
        self.raw(frame).await
    }

    /// Keeps the connection open without sending anything, until the client leaves.
    pub async fn hang(mut self) {
        let mut rest = Vec::new();
        while !matches!(self.socket.read_buf(&mut rest).await, Ok(0) | Err(_)) {}
    }

    /// Lets what was sent arrive on its own.
    pub async fn pause() {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}
