use std::sync::{Arc, Mutex};
use std::time::Duration;

use banyan_client::pty::Pty;
use banyan_client::{Api, Endpoint, runtime};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

enum Reply {
    Json(u16, Value),
    Hang,
}

struct Request {
    method: String,
    path: String,
    body: Value,
}

struct Service {
    api: Api,
    typed: Arc<Mutex<String>>,
}

impl Service {
    fn start(answer: impl Fn(Request) -> Reply + Send + Sync + 'static) -> Self {
        let typed = Arc::new(Mutex::new(String::new()));
        let (answer, typed_in) = (Arc::new(answer), typed.clone());
        let port = wait(runtime::spawn(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(runtime::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    drop(runtime::spawn(serve(stream, answer.clone(), typed_in.clone())));
                }
            }));
            port
        }));
        let endpoint = Endpoint {
            url: format!("http://127.0.0.1:{port}"),
            username: "opencode".into(),
            password: Some("sesame".into()),
            version: None,
        };
        Self { api: Api::new(endpoint).unwrap(), typed }
    }
}

async fn serve(mut stream: TcpStream, answer: Arc<impl Fn(Request) -> Reply>, typed: Arc<Mutex<String>>) {
    let mut peeked = [0; 2048];
    let size = stream.peek(&mut peeked).await.unwrap();
    if String::from_utf8_lossy(&peeked[..size]).contains("/connect?") {
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        while let Some(Ok(frame)) = socket.next().await {
            if let Ok(text) = frame.to_text() {
                typed.lock().unwrap().push_str(text);
            }
        }
        return;
    }
    let mut bytes = Vec::new();
    let head = loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        let mut chunk = [0; 2048];
        let size = stream.read(&mut chunk).await.unwrap();
        assert_ne!(size, 0, "the request was cut");
        bytes.extend(&chunk[..size]);
    };
    let text = String::from_utf8(bytes[..head].to_vec()).unwrap();
    let length = text
        .lines()
        .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    let mut body = bytes.split_off(head);
    let read = body.len();
    body.resize(length, 0);
    stream.read_exact(&mut body[read..]).await.unwrap();
    let mut line = text.split(' ');
    let request = Request {
        method: line.next().unwrap().into(),
        path: line.next().unwrap().split('?').next().unwrap().into(),
        body: serde_json::from_slice(&body).unwrap_or_default(),
    };
    match answer(request) {
        Reply::Hang => std::future::pending().await,
        Reply::Json(status, value) => {
            let body = value.to_string();
            let head = format!("HTTP/1.1 {status} -\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            let _ = stream.write_all((head + &body).as_bytes()).await;
        }
    }
}

fn wait<T>(future: impl Future<Output = T>) -> T {
    futures::executor::block_on(future)
}

fn soon(what: &str, done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} did not happen within two seconds");
}

#[test]
fn typing_goes_on_while_a_resize_hangs() {
    let sizes = Arc::new(Mutex::new(Vec::new()));
    let seen = sizes.clone();
    let service = Service::start(move |request| match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/api/pty") => Reply::Json(200, json!({ "data": { "id": "pty_1" } })),
        ("POST", "/api/pty/pty_1/connect-token") => Reply::Json(200, json!({ "data": { "ticket": "t" } })),
        ("PUT", _) => {
            let mut sizes = seen.lock().unwrap();
            sizes.push(request.body["size"]["cols"].as_u64().unwrap());
            if sizes.len() == 1 { Reply::Json(200, json!({ "data": {} })) } else { Reply::Hang }
        }
        _ => Reply::Json(204, Value::Null),
    });
    let pty = wait(Pty::open(&service.api, "/repo".into(), 80, 24)).unwrap();
    pty.write(b"ls".to_vec());
    pty.resize(100, 30);
    soon("the resize", || *sizes.lock().unwrap() == [80, 100]);
    pty.write(b" -la\r".to_vec());
    soon("the typing", || *service.typed.lock().unwrap() == "ls -la\r");
}

#[test]
fn a_dragged_edge_ends_at_the_last_size() {
    let sizes = Arc::new(Mutex::new(Vec::new()));
    let seen = sizes.clone();
    let service = Service::start(move |request| match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/api/pty") => Reply::Json(200, json!({ "data": { "id": "pty_1" } })),
        ("POST", "/api/pty/pty_1/connect-token") => Reply::Json(200, json!({ "data": { "ticket": "t" } })),
        ("PUT", _) => {
            std::thread::sleep(Duration::from_millis(20));
            seen.lock().unwrap().push(request.body["size"]["cols"].as_u64().unwrap());
            Reply::Json(200, json!({ "data": {} }))
        }
        _ => Reply::Json(204, Value::Null),
    });
    let pty = wait(Pty::open(&service.api, "/repo".into(), 80, 24)).unwrap();
    for cols in 81..=140 {
        pty.resize(cols, 24);
    }
    soon("the last size", || sizes.lock().unwrap().last() == Some(&140));
    let sizes = sizes.lock().unwrap();
    assert!(sizes.is_sorted(), "{sizes:?}");
}

fn graph(end: Value) -> (Service, Arc<Mutex<usize>>) {
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let service = Service::start(move |request| {
        let running = json!({ "status": "running", "done": 0, "total": 0 });
        if request.path.ends_with("/build") {
            return Reply::Json(200, json!({ "output": running }));
        }
        let mut count = count.lock().unwrap();
        *count += 1;
        Reply::Json(200, json!({ "output": { "build": if *count < 3 { running } else { end.clone() } } }))
    });
    (service, asked)
}

#[test]
fn a_map_build_is_done_when_the_service_has_finished_it() {
    let (service, asked) = graph(json!({ "status": "completed", "done": 9, "total": 9 }));
    wait(service.api.graph_build("/repo")).unwrap();
    assert_eq!(*asked.lock().unwrap(), 3);
}

#[test]
fn a_failed_map_build_says_why() {
    let (service, _) = graph(json!({ "status": "failed", "done": 1, "total": 9, "error": "disk is full" }));
    let error = wait(service.api.graph_build("/repo")).unwrap_err();
    assert_eq!(error.to_string(), "disk is full");
}
