//! The real stream task against a server that misbehaves.

use std::future::Future;
use std::time::{Duration, Instant};

use async_channel::Receiver;

use super::{Limits, StreamItem, subscribe_within};
use crate::fake_server::{FakeServer, HELLO, Peer};

const QUICK: Limits = Limits {
    silence: Duration::from_millis(400),
    first_retry: Duration::from_millis(5),
    last_retry: Duration::from_millis(40),
    event: 1024 * 1024,
};

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(test);
}

async fn next(stream: &Receiver<StreamItem>) -> StreamItem {
    tokio::time::timeout(Duration::from_secs(20), stream.recv()).await.expect("an item in time").expect("a live stream")
}

/// The next item in one word: `connected`, an event's id, or why the connection ended.
async fn word(stream: &Receiver<StreamItem>) -> String {
    match next(stream).await {
        StreamItem::Connected => "connected".into(),
        StreamItem::Event(event) => event.id,
        StreamItem::Disconnected { reason } => reason,
    }
}

fn frame(id: &str) -> String {
    format!("data: {{\"id\":\"{id}\",\"type\":\"session.renamed\",\"data\":{{\"title\":\"\u{1F333}\"}}}}\n\n")
}

/// What a client says when every connection is answered the same way.
async fn reason<F>(limits: Limits, answer: impl Fn(Peer) -> F + Send + 'static) -> String
where
    F: Future<Output = ()> + Send + 'static,
{
    let server = FakeServer::start(move |_, peer| answer(peer)).await;
    word(&subscribe_within(server.api, limits)).await
}

#[test]
fn a_drop_inside_an_event_reconnects_and_forgets_the_half() {
    run(async {
        let server = FakeServer::start(|number, mut peer| async move {
            peer.open().await;
            if number == 0 {
                peer.chunk(HELLO.to_owned() + &frame("a") + "data: {\"id\":\"half").await;
                return;
            }
            peer.chunk(HELLO.to_owned() + &frame("b")).await;
            peer.hang().await;
        })
        .await;
        let stream = subscribe_within(server.api.clone(), QUICK);
        assert_eq!(word(&stream).await, "connected");
        assert_eq!(word(&stream).await, "a");
        assert!(matches!(next(&stream).await, StreamItem::Disconnected { .. }));
        assert_eq!(word(&stream).await, "connected");
        assert_eq!(word(&stream).await, "b");
    });
}

#[test]
fn an_event_split_inside_a_character_arrives_whole() {
    run(async {
        let server = FakeServer::start(|_, mut peer| async move {
            peer.open().await;
            peer.chunk(HELLO).await;
            for byte in frame("a").as_bytes().chunks(11) {
                peer.chunk(byte).await;
                Peer::pause().await;
            }
            let event = frame("b");
            let tree = event.find('\u{1F333}').unwrap() + 2;
            peer.chunk(&event.as_bytes()[..tree]).await;
            Peer::pause().await;
            peer.chunk(&event.as_bytes()[tree..]).await;
            peer.hang().await;
        })
        .await;
        let stream = subscribe_within(server.api, QUICK);
        assert_eq!(word(&stream).await, "connected");
        for id in ["a", "b"] {
            let StreamItem::Event(event) = next(&stream).await else { panic!("expected an event") };
            assert_eq!((event.id.as_str(), event.str("title")), (id, Some("\u{1F333}")));
        }
    });
}

#[test]
fn unreadable_events_between_readable_ones_are_skipped() {
    run(async {
        let server = FakeServer::start(|_, mut peer| async move {
            peer.open().await;
            peer.chunk(HELLO).await;
            peer.chunk("data: {\"id\":\"cut\",\n\ndata: [1,2]\n\ndata: \u{0}\n\nnonsense\n\n").await;
            peer.chunk([b"data: \xff\xfe\n\n", frame("b").as_bytes(), frame("a").as_bytes()].concat()).await;
            peer.chunk(frame("a")).await;
            peer.hang().await;
        })
        .await;
        let stream = subscribe_within(server.api, QUICK);
        // Order and repeats are the server's: the stream passes on what it was sent.
        for expected in ["connected", "b", "a", "a"] {
            assert_eq!(word(&stream).await, expected);
        }
    });
}

#[test]
fn a_first_connection_that_fails_says_why() {
    run(async {
        let page = "<html><body>Router login</body></html>";
        let html = reason(QUICK, move |peer| peer.reply("200 OK", "text/html", page)).await;
        assert_eq!(html, "Something other than the BanyanCode service answered. Check the server address.");
        let json = reason(QUICK, |peer| peer.reply("200 OK", "application/json", "{\"data\":")).await;
        assert_eq!(json, html);
        let garbage = reason(QUICK, |peer| peer.reply("200 OK", "text/event-stream", "data: {]\n\n")).await;
        assert!(garbage.starts_with("This app could not read"), "{garbage}");
        let failed = reason(QUICK, |peer| peer.reply("500 Internal Server Error", "text/plain", "boom")).await;
        assert_eq!(failed, "The BanyanCode service returned status 500.");
        let locked = reason(QUICK, |peer| peer.reply("401 Unauthorized", "text/plain", "")).await;
        assert_eq!(locked, "The BanyanCode service did not accept the password.");
        let closed = reason(QUICK, |peer| async move { drop(peer) }).await;
        assert_eq!(closed, "Could not reach the BanyanCode service.");
    });
}

#[test]
fn a_server_that_goes_quiet_is_given_up_on() {
    const SILENT: &str = "The BanyanCode service stopped responding.";
    run(async {
        assert_eq!(reason(QUICK, Peer::hang).await, SILENT);
        let only_keepalives = reason(QUICK, |mut peer| async move {
            peer.open().await;
            while peer.chunk(": heartbeat\n\n").await {
                Peer::pause().await;
            }
        });
        assert_eq!(only_keepalives.await, SILENT);
    });
}

#[test]
fn keepalives_hold_a_quiet_connection_open() {
    run(async {
        let server = FakeServer::start(|_, mut peer| async move {
            peer.open().await;
            peer.chunk(HELLO).await;
            for _ in 0..12 {
                tokio::time::sleep(QUICK.silence / 6).await;
                peer.chunk(": heartbeat\n\n").await;
            }
            peer.chunk(frame("late")).await;
            peer.hang().await;
        })
        .await;
        let stream = subscribe_within(server.api, QUICK);
        assert_eq!(word(&stream).await, "connected");
        assert_eq!(word(&stream).await, "late");
    });
}

#[test]
fn a_large_event_arrives_and_an_endless_one_is_dropped() {
    run(async {
        let server = FakeServer::start(|_, mut peer| async move {
            peer.open().await;
            peer.chunk(HELLO).await;
            let text = "x".repeat(10 * 1024 * 1024);
            peer.chunk(format!("data: {{\"id\":\"big\",\"type\":\"t\",\"data\":{{\"text\":\"{text}\"}}}}\n\n")).await;
            peer.hang().await;
        })
        .await;
        let stream = subscribe_within(server.api, Limits { silence: Duration::from_secs(20), ..Limits::default() });
        assert_eq!(word(&stream).await, "connected");
        let StreamItem::Event(event) = next(&stream).await else { panic!("expected an event") };
        assert_eq!(event.str("text").map(str::len), Some(10 * 1024 * 1024));

        for piece in ["y", "data: y\n"] {
            let body = piece.repeat(64 * 1024 / piece.len());
            let endless = reason(QUICK, move |mut peer| {
                let body = body.clone();
                async move {
                    peer.open().await;
                    while peer.chunk(&body).await {}
                }
            });
            assert_eq!(endless.await, "The BanyanCode service sent an event that is too large to show.");
        }
    });
}

#[test]
fn repeated_failures_are_reported_once_and_retried_with_growing_pauses() {
    run(async {
        let server = FakeServer::start(|number, mut peer| async move {
            if number < 6 {
                return;
            }
            peer.open().await;
            peer.chunk(HELLO).await;
            peer.hang().await;
        })
        .await;
        let started = Instant::now();
        let stream = subscribe_within(server.api.clone(), QUICK);
        assert_eq!(word(&stream).await, "Could not reach the BanyanCode service.");
        assert_eq!(word(&stream).await, "connected");
        assert_eq!(server.seen(), 7);
        // 5, 10, 20, 40, 40 and 40 ms at least.
        assert!(started.elapsed() >= Duration::from_millis(155), "{:?}", started.elapsed());
    });
}

#[test]
fn connections_that_drop_at_once_are_retried_with_growing_pauses() {
    let limits = Limits { last_retry: Duration::from_millis(300), ..QUICK };
    run(async move {
        let server = FakeServer::start(move |number, mut peer| async move {
            peer.open().await;
            peer.chunk(HELLO).await;
            if number == 5 {
                tokio::time::sleep(limits.last_retry * 11 / 10).await;
            }
        })
        .await;
        let stream = subscribe_within(server.api.clone(), limits);
        let mut connects = Vec::new();
        while connects.len() < 7 {
            assert_eq!(word(&stream).await, "connected");
            connects.push(Instant::now());
            assert!(matches!(next(&stream).await, StreamItem::Disconnected { .. }));
        }
        // 5, 10, 20, 40 and 80 ms at least.
        assert!(connects[5] - connects[0] >= Duration::from_millis(155), "{connects:?}");
        // The sixth held for 330 ms, so the seventh follows after 5 ms and not 160.
        assert!(connects[6] - connects[5] < Duration::from_millis(480), "{connects:?}");
    });
}

#[test]
fn the_task_ends_when_the_receiver_is_dropped() {
    run(async {
        let (left, gone) = async_channel::bounded::<()>(1);
        let server = FakeServer::start(move |_, mut peer| {
            let left = left.clone();
            async move {
                peer.open().await;
                peer.chunk(HELLO).await;
                while peer.chunk(frame("a").repeat(100)).await {}
                let _ = left.send(()).await;
            }
        })
        .await;
        let stream = subscribe_within(server.api.clone(), QUICK);
        assert_eq!(word(&stream).await, "connected");
        // A full channel means the task is waiting for a slow reader.
        while !stream.is_full() {
            Peer::pause().await;
        }
        drop(stream);
        tokio::time::timeout(Duration::from_secs(5), gone.recv()).await.expect("the client hangs up").unwrap();
        tokio::time::sleep(QUICK.last_retry * 3).await;
        assert_eq!(server.seen(), 1, "nothing reconnects once nobody listens");
    });
}
