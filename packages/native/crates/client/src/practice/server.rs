//! Serves the lesson on this computer only, for as long as the [`Server`] is held.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use base64::Engine;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore, broadcast, watch};

use super::goals::Lesson;
use super::http::{self, Bad, Head, Reader};
use super::lesson::{Action, Practice, Refusal};
use super::routes::{self, Request};
use crate::discovery::Endpoint;
use crate::events::Event;
use crate::model::{Id, Millis};
use crate::runtime;

const USER: &str = "opencode";
const CONNECTIONS: usize = 32;
/// Events a slow reader may fall behind before it has to connect again.
const BACKLOG: usize = 4096;
const KEEPALIVE: Duration = Duration::from_secs(15);
const GOODBYE: Duration = Duration::from_secs(3);

/// A running practice server. Dropping it ends every connection and frees the port.
pub struct Server {
    shared: Arc<Shared>,
    endpoint: Endpoint,
    stop: watch::Sender<bool>,
}

struct Shared {
    practice: Mutex<Practice>,
    events: broadcast::Sender<Arc<str>>,
    lesson: watch::Sender<Lesson>,
    /// Something new is on the lesson's queue.
    changed: Notify,
    host: String,
    /// The whole `Authorization` header the app sends.
    credentials: String,
}

impl Server {
    /// `pace` scales every pause in the script: 1 is for people, a small number for tests.
    pub async fn start(pace: f64) -> anyhow::Result<Self> {
        runtime::spawn(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .context("Practice could not open a port on this computer.")?;
            let host = listener.local_addr()?.to_string();
            // The only source of strong randomness among the crates here.
            let secret = tokio_tungstenite::tungstenite::handshake::client::generate_key;
            let password = format!("{}{}", secret(), secret());
            let login = base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{password}"));
            // A folder that is never made, so nothing in the app can reach a real file through it.
            let tag: String = secret().chars().filter(char::is_ascii_alphanumeric).take(10).collect();
            let directory = std::env::temp_dir().join(format!("banyancode-practice-{tag}")).join("practice");
            let practice = Practice::new(directory.display().to_string(), pace);
            let (stop, stopped) = watch::channel(false);
            let shared = Arc::new(Shared {
                lesson: watch::Sender::new(practice.lesson()),
                practice: Mutex::new(practice),
                events: broadcast::Sender::new(BACKLOG),
                changed: Notify::new(),
                host: host.clone(),
                credentials: format!("Basic {login}"),
            });
            tokio::spawn(until(stopped.clone(), accept(listener, shared.clone(), stopped.clone())));
            tokio::spawn(until(stopped, play(shared.clone())));
            let endpoint = Endpoint {
                url: format!("http://{host}"),
                username: USER.into(),
                password: Some(password),
                version: Some("practice".into()),
            };
            Ok(Self { shared, endpoint, stop })
        })
        .await
    }

    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    /// The made-up project folder. It does not exist.
    pub fn directory(&self) -> String {
        self.shared.lock().directory().to_owned()
    }

    pub fn lesson(&self) -> Lesson {
        self.shared.lesson.borrow().clone()
    }

    /// Yields the lesson each time it changes, and ends with the server.
    pub fn lessons(&self) -> watch::Receiver<Lesson> {
        self.shared.lesson.subscribe()
    }

    /// The session the lesson runs in, once there is one.
    pub fn lead(&self) -> Option<Id> {
        self.shared.lock().lead()
    }

    /// The learner opened this session's chat, which no request tells the server.
    pub fn opened(&self, session: Id) {
        self.act(Action::Opened { session });
    }

    pub fn skip(&self) {
        self.act(Action::Skip);
    }

    fn act(&self, action: Action) {
        // Neither of these can be refused in a way the learner should hear about.
        let _ = self.shared.with(|practice, now| practice.keep(action, now));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Practice> {
        self.practice.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the lesson and makes [`play`] look at its queue again.
    fn with<T>(&self, change: impl FnOnce(&mut Practice, Millis) -> T) -> T {
        let result = self.run(change);
        self.changed.notify_one();
        result
    }

    /// Changes the lesson and tells everyone what came of it, in order.
    fn run<T>(&self, change: impl FnOnce(&mut Practice, Millis) -> T) -> T {
        let mut practice = self.lock();
        let now = now();
        let result = change(&mut practice, now);
        for event in practice.tick(now) {
            // No one listening is fine: whoever connects later fetches the state first.
            let _ = self.events.send(frame(&event));
        }
        let lesson = practice.lesson();
        self.lesson.send_if_modified(|known| {
            let changed = *known != lesson;
            *known = lesson;
            changed
        });
        result
    }

    fn check(&self, head: &Head) -> Result<(), Bad> {
        // Only a web page sends these, and no page has business here. The host check stops a
        // page that points its own domain at this computer.
        if head.header("origin").is_some() || head.header("host") != Some(&self.host) {
            return Err(Bad::Status(403, "Practice only answers this app."));
        }
        if !same(head.header("authorization").unwrap_or_default(), &self.credentials) {
            return Err(Bad::Status(401, "Practice did not accept the password."));
        }
        Ok(())
    }
}

/// Compares in the same time wherever the first difference is.
fn same(given: &str, wanted: &str) -> bool {
    given.len() == wanted.len() && given.bytes().zip(wanted.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn now() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0
}

fn frame(event: &Event) -> Arc<str> {
    let event = json!({
        "id": event.id,
        "type": event.kind,
        "created": event.created,
        "data": event.data,
        "location": event.location,
    });
    format!("data: {event}\n\n").into()
}

async fn until(mut stopped: watch::Receiver<bool>, work: impl Future<Output = ()>) {
    tokio::select! {
        () = work => {}
        _ = stopped.wait_for(|stopped| *stopped) => {}
    }
}

/// Wakes whenever the script has something to say.
async fn play(shared: Arc<Shared>) {
    loop {
        shared.run(|_, _| ());
        let due = shared.lock().due();
        let wait = due.map(|at| Duration::from_secs_f64(((at - now()) / 1000.0).clamp(0.0, 3600.0)));
        tokio::select! {
            () = shared.changed.notified() => {}
            () = tokio::time::sleep(wait.unwrap_or(Duration::from_secs(3600))) => {}
        }
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>, stopped: watch::Receiver<bool>) {
    let room = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let Ok(permit) = room.clone().acquire_owned().await else { return };
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                tracing::warn!(%error, "practice could not take a connection");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let shared = shared.clone();
        tokio::spawn(until(stopped.clone(), async move {
            let _permit = permit;
            serve(stream, &shared).await;
        }));
    }
}

async fn serve(stream: TcpStream, shared: &Shared) {
    let _ = stream.set_nodelay(true);
    let (read, mut write) = stream.into_split();
    let mut reader = Reader::new(read);
    loop {
        let request = async {
            let head = reader.head().await?;
            shared.check(&head)?;
            let body = reader.body(head.length).await?;
            Ok((head, body))
        };
        let (head, body) = match request.await {
            Ok(request) => request,
            Err(Bad::Closed) => return,
            Err(Bad::Status(status, message)) => {
                let _ = http::answer(&mut write, status, &failure(status, message), true).await;
                let _ = write.shutdown().await;
                // Closing on a request that is still arriving would take the answer away with it.
                let _ = tokio::time::timeout(GOODBYE, reader.closed()).await;
                return;
            }
        };
        if head.method == "GET" && head.target.split('?').next() == Some("/api/event") {
            tokio::select! {
                _ = stream_events(&mut write, shared) => {}
                () = reader.closed() => {}
            }
            return;
        }
        let request = Request { method: &head.method, target: &head.target, body: &body };
        let (status, body) = match shared.with(|practice, now| routes::answer(practice, &request, now)) {
            Ok(Some(value)) => (200, value.to_string().into_bytes()),
            Ok(None) => (204, Vec::new()),
            Err(Refusal { status, message }) => (status, failure(status, &message)),
        };
        if http::answer(&mut write, status, &body, head.close).await.is_err() || head.close {
            return;
        }
    }
}

fn failure(status: u16, message: &str) -> Vec<u8> {
    let tag = match status {
        401 => "UnauthorizedError",
        404 => "NotFoundError",
        501 => "NotInPracticeError",
        _ => "PracticeError",
    };
    json!({ "_tag": tag, "message": message }).to_string().into_bytes()
}

async fn stream_events(write: &mut (impl tokio::io::AsyncWrite + Unpin), shared: &Shared) -> std::io::Result<()> {
    let mut events = shared.events.subscribe();
    http::start_events(write).await?;
    http::write(write, b"data: {\"type\":\"server.connected\",\"data\":{}}\n\n").await?;
    loop {
        match tokio::time::timeout(KEEPALIVE, events.recv()).await {
            Ok(Ok(event)) => http::write(write, event.as_bytes()).await?,
            // Too far behind to catch up. Closing makes the app connect again and fetch everything.
            Ok(Err(_)) => return Ok(()),
            Err(_) => http::write(write, b": keepalive\n\n").await?,
        }
    }
}
