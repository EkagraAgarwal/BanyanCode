//! Read-only check against the running service: `cargo run -p banyan-client --example probe`.
//! It creates nothing but a short-lived terminal in a temporary directory.

use std::time::{Duration, Instant};

use banyan_client::api::SessionQuery;
use banyan_client::pty::{Pty, PtyEvent};
use banyan_client::{Api, MessageBody, Part, StreamItem, discovery, events};
use futures::executor::block_on;

fn main() -> anyhow::Result<()> {
    let Some(endpoint) = block_on(discovery::discover())? else {
        anyhow::bail!("No running BanyanCode service was found.");
    };
    println!("discovered {} version {:?}", endpoint.url, endpoint.version);
    let api = Api::new(endpoint)?;
    let info = block_on(api.info())?;
    println!("info: version {} pid {}", info.version, info.pid);

    let mut query = SessionQuery { limit: 100, ..Default::default() };
    let mut count = 0;
    let mut newest = None;
    loop {
        let page = block_on(api.sessions(query.clone()))?;
        count += page.items.len();
        newest = newest.or_else(|| page.items.into_iter().next());
        query.cursor = page.older;
        if query.cursor.is_none() {
            break;
        }
    }
    println!("sessions (unarchived): {count}");
    println!("projects: {}", block_on(api.projects())?.len());

    let dir = newest.as_ref().map(|session| session.location.directory.clone()).unwrap_or_else(|| ".".into());
    println!("models: {}", block_on(api.models(&dir))?.len());
    println!("agents: {}", block_on(api.agents(&dir))?.len());
    println!("providers: {}", block_on(api.providers(&dir))?.len());
    println!("commands: {}", block_on(api.commands(&dir))?.len());
    println!("active sessions: {}", block_on(api.active_sessions())?.len());
    println!("permissions: {}", block_on(api.permissions(&dir))?.len());
    println!("forms: {}", block_on(api.forms(&dir))?.len());
    let branch = block_on(api.vcs_branch(&dir));
    println!("vcs branch read: {}", report(branch.map(|_| "ok")));
    println!("vcs status: {}", report(block_on(api.vcs_status(&dir)).map(|files| files.len())));
    println!("fs list: {}", report(block_on(api.fs_list(&dir, "")).map(|files| files.len())));
    println!("usage limits: {}", report(block_on(api.limits(&dir)).map(|limits| limits.is_some())));
    println!("stats: {}", report(block_on(api.session_stats()).map(|_| "ok")));
    println!("mesh roots: {}", report(block_on(api.mesh_status(&dir, None)).map(|roots| roots.len())));
    println!("graph status: {}", report(block_on(api.graph_status(&dir)).map(|_| "ok")));
    println!("graph nodes (first 10): {}", report(block_on(api.graph_nodes(&dir, 10)).map(|nodes| nodes.len())));

    if let Some(session) = newest {
        let page = block_on(api.messages(&session.id, 200, None))?;
        let messages = page.items.len();
        let bodies = page.items.iter().filter(|message| message.body == MessageBody::Unknown).count();
        let parts = page
            .items
            .iter()
            .filter_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => Some(&assistant.content),
                _ => None,
            })
            .flatten()
            .filter(|part| **part == Part::Unknown)
            .count();
        println!(
            "newest session: {messages} messages, {bodies} unknown bodies, {parts} unknown parts, more: {}",
            page.older.is_some()
        );
    }

    let stream = events::subscribe(api.clone());
    std::thread::sleep(Duration::from_secs(3));
    let mut connected = false;
    let (mut received, mut drops) = (0, 0);
    while let Ok(item) = stream.try_recv() {
        match item {
            StreamItem::Connected => connected = true,
            StreamItem::Event(_) => received += 1,
            StreamItem::Disconnected { .. } => drops += 1,
        }
    }
    drop(stream);
    println!("events (3 s): connected {connected}, {received} events, {drops} drops");

    let temp = tempfile::tempdir()?;
    let dir = temp.path().to_string_lossy().into_owned();
    let pty = block_on(Pty::open(&api, dir, 80, 24))?;
    pty.write(b"echo hello\r".to_vec());
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut output = Vec::new();
    while Instant::now() < deadline {
        match pty.output.try_recv() {
            Ok(PtyEvent::Data(bytes)) => {
                // Windows terminals ask for the cursor position before drawing anything.
                if bytes.windows(4).any(|window| window == b"\x1b[6n") {
                    pty.write(b"\x1b[1;1R".to_vec());
                }
                output.extend(bytes);
            }
            Ok(event) => {
                println!("pty event: {event:?}");
                break;
            }
            // The echoed command and its output are two occurrences.
            Err(_) if String::from_utf8_lossy(&output).matches("hello").count() >= 2 => break,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    println!("pty output:\n{}", plain(&String::from_utf8_lossy(&output)));

    pty.write(b"exit 3\r".to_vec());
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        match pty.output.try_recv() {
            Ok(PtyEvent::Data(_)) => {}
            Ok(event) => {
                println!("pty after exit 3: {event:?}");
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    block_on(pty.close());
    println!("pty closed");
    Ok(())
}

fn report<T: std::fmt::Display>(result: Result<T, banyan_client::ApiError>) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(error) => format!("error {:?} {}: {error}", error.status, error.kind),
    }
}

/// Drops escape sequences so the output reads in a log.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']') => while chars.next().is_some_and(|c| c != '\u{7}') {},
                _ => {}
            },
            '\r' => {}
            other => out.push(other),
        }
    }
    out.trim().to_owned()
}
