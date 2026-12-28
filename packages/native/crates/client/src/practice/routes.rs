//! The endpoints the app calls, answered from the lesson.

use indexmap::IndexMap;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

use super::lesson::{Action, Practice, Refusal};
use super::project;
use crate::api::CreateSession;
use crate::model::*;

/// The largest page anyone gets.
const PAGE: usize = 200;

pub struct Request<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub body: &'a [u8],
}

/// Answers one request. `None` is an answer without a body.
pub fn answer(practice: &mut Practice, request: &Request<'_>, now: Millis) -> Result<Option<Value>, Refusal> {
    let url = Url::parse(&format!("http://practice{}", request.target)).map_err(|_| unknown())?;
    let decode = |text: &str| percent_encoding::percent_decode_str(text).decode_utf8_lossy().into_owned();
    let segments: Vec<String> = url.path_segments().into_iter().flatten().map(decode).collect();
    let query = |key: &str| url.query_pairs().find(|(known, _)| known == key).map(|(_, value)| value.into_owned());
    let limit = || query("limit").and_then(|limit| limit.parse().ok()).unwrap_or(50).clamp(1, PAGE);
    let data = |value: Value| Ok(Some(json!({ "data": value })));
    let path: Vec<&str> = segments.iter().map(String::as_str).collect();

    match (request.method, path.as_slice()) {
        ("GET", ["api", "info"]) => Ok(Some(json!({ "version": "practice", "pid": std::process::id() }))),
        ("GET", ["api", "project"]) => Ok(Some(project::projects(practice.directory(), now))),
        ("GET", ["api", "agent"]) => data(project::agents()),
        ("GET", ["api", "model"]) => data(project::models()),
        ("GET", ["api", "provider"]) => data(project::providers()),
        ("GET", ["api", "command"]) => data(json!([])),
        ("GET", ["api", "experimental", "usage", "limits"]) => data(Value::Null),
        ("GET", ["api", "vcs"]) => data(json!({ "branch": {} })),
        ("GET", ["api", "vcs", "status"]) => {
            let files = practice.diff().into_iter().map(|diff| {
                json!({ "file": diff.file, "additions": diff.additions, "deletions": diff.deletions, "status": diff.status })
            });
            data(files.collect())
        }
        ("GET", ["api", "vcs", "diff"]) if query("mode").as_deref() == Some("committed") => data(json!([])),
        ("GET", ["api", "vcs", "diff"]) => data(json!(practice.diff())),
        ("GET", ["api", "fs", "find"]) => data(project::find(&query("query").unwrap_or_default(), limit())),
        ("GET", ["api", "permission", "request"]) => data(json!(practice.store().permissions)),
        ("GET", ["api", "form"]) => data(json!(practice.store().forms)),
        ("GET", ["api", "session"]) => {
            let filter = Filter {
                parent: query("parentID"),
                search: query("search").unwrap_or_default().to_lowercase(),
                archived: query("archived").as_deref() == Some("true"),
            };
            Ok(Some(json!({ "data": sessions(practice, &filter, limit()), "cursor": {} })))
        }
        ("GET", ["api", "session", "active"]) => {
            let running = practice.store().sessions.values().filter(|session| session.run.is_live());
            data(Value::Object(running.map(|session| (session.info.id.to_string(), json!({}))).collect()))
        }
        ("POST", ["api", "session"]) => {
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Input {
                title: Option<String>,
            }
            let input: Input = body(request)?;
            let before = practice.store().sessions.len();
            act(practice, Action::Create(CreateSession { title: input.title, ..Default::default() }), now)?;
            let session = practice.store().sessions.get_index(before).map(|(_, session)| json!(session.info));
            data(session.unwrap_or_default())
        }
        ("GET", ["api", "session", id]) => {
            let session = practice.store().session(id).ok_or_else(gone)?;
            data(json!(session.info))
        }
        ("PATCH", ["api", "session", id]) => {
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Input {
                title: Option<String>,
                archived: Option<bool>,
            }
            let input: Input = body(request)?;
            if let Some(title) = input.title {
                act(practice, Action::Rename { session: (*id).into(), title }, now)?;
            }
            if let Some(archived) = input.archived {
                act(practice, Action::Archive { session: (*id).into(), archived }, now)?;
            }
            Ok(None)
        }
        ("DELETE", ["api", "session", id]) => act(practice, Action::Delete { session: (*id).into() }, now),
        ("GET", ["api", "session", id, "message"]) => messages(practice, id, limit(), query("cursor").as_deref()),
        ("GET", ["api", "session", id, "inbox"]) => {
            practice.store().session(id).ok_or_else(gone)?;
            data(json!(practice.store().inbox.get(*id).map(Vec::as_slice).unwrap_or_default()))
        }
        ("GET", ["api", "session", id, "diff"]) => {
            let root = practice.store().root_of(id).ok_or_else(gone)?;
            let lesson = practice.lead().is_some_and(|lead| lead == root.info.id);
            data(if lesson { json!(practice.diff()) } else { json!([]) })
        }
        ("POST", ["api", "session", id, "prompt"]) => {
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Input {
                text: String,
                delivery: String,
            }
            let input: Input = body(request)?;
            let session = Id::from(*id);
            act(
                practice,
                Action::Prompt { session: session.clone(), text: input.text, queue: input.delivery == "queue" },
                now,
            )?;
            data(json!(practice.store().inbox.get(&session).and_then(|items| items.last())))
        }
        ("DELETE", ["api", "session", id, "inbox", item]) => {
            act(practice, Action::CancelPrompt { session: (*id).into(), item: (*item).into() }, now)
        }
        ("PATCH", ["api", "session", id, "inbox", item]) => {
            #[derive(Deserialize)]
            struct Input {
                delivery: String,
            }
            let queue = body::<Input>(request)?.delivery == "queue";
            act(practice, Action::SetDelivery { session: (*id).into(), item: (*item).into(), queue }, now)
        }
        ("POST", ["api", "session", id, "interrupt"]) => {
            act(practice, Action::Interrupt { session: (*id).into() }, now)
        }
        ("POST", ["api", "session", id, "view"]) => act(practice, Action::Viewed { session: (*id).into() }, now),
        ("POST", ["api", "session", _, "permission", ask, "reply"]) => {
            #[derive(Deserialize)]
            struct Input {
                decision: PermissionReply,
                #[serde(default)]
                message: Option<String>,
            }
            let input: Input = body(request)?;
            let action = Action::Permission { request: (*ask).into(), reply: input.decision, message: input.message };
            act(practice, action, now)
        }
        ("POST", ["api", "session", _, "form", form, "reply"]) => {
            #[derive(Deserialize)]
            struct Input {
                answer: IndexMap<String, Value>,
            }
            let answers = body::<Input>(request)?.answer;
            act(practice, Action::Answer { form: (*form).into(), answers }, now)
        }
        ("DELETE", ["api", "session", _, "form", form]) => {
            act(practice, Action::CancelForm { form: (*form).into() }, now)
        }
        ("POST", ["api", "rpc", rpc, method]) => {
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Input {
                input: Value,
            }
            let input = body::<Input>(request)?.input;
            Ok(Some(json!({ "type": "success", "output": call(practice, rpc, method, &input, now)? })))
        }
        _ => Err(unknown()),
    }
}

fn unknown() -> Refusal {
    Refusal::new(501, "Not part of practice.")
}

fn gone() -> Refusal {
    Refusal::new(404, "That session is not there any more.")
}

fn body<T: for<'de> Deserialize<'de>>(request: &Request<'_>) -> Result<T, Refusal> {
    serde_json::from_slice(request.body).map_err(|_| Refusal::new(400, "Practice could not read that request."))
}

/// Events stay inside the lesson until its next tick, which the server runs before it lets go of it.
fn act(practice: &mut Practice, action: Action, now: Millis) -> Result<Option<Value>, Refusal> {
    practice.keep(action, now).map(|()| None)
}

struct Filter {
    /// `null` for sessions without one.
    parent: Option<String>,
    search: String,
    archived: bool,
}

fn sessions(practice: &Practice, filter: &Filter, limit: usize) -> Vec<Value> {
    let mut found: Vec<&SessionInfo> = practice
        .store()
        .sessions
        .values()
        .map(|session| &session.info)
        .filter(|info| match filter.parent.as_deref() {
            None => true,
            Some("null") => info.parent.is_none(),
            Some(parent) => info.parent.as_deref() == Some(parent),
        })
        .filter(|info| info.time.archived.is_some() == filter.archived)
        .filter(|info| info.title.as_deref().unwrap_or_default().to_lowercase().contains(&filter.search))
        .collect();
    found.sort_by(|a, b| b.time.updated.total_cmp(&a.time.updated));
    found.into_iter().take(limit).map(|info| json!(info)).collect()
}

/// Newest first. The cursor is the oldest message of the page before.
fn messages(practice: &Practice, id: &str, limit: usize, cursor: Option<&str>) -> Result<Option<Value>, Refusal> {
    let transcript = practice.store().transcript(id).ok_or_else(gone)?;
    let end = match cursor {
        Some(cursor) => transcript.position(cursor).ok_or_else(|| Refusal::new(400, "That page is gone."))?,
        None => transcript.messages.len(),
    };
    let start = end.saturating_sub(limit);
    let page: Vec<&Message> = transcript.messages[start..end].iter().rev().collect();
    let next = page.last().filter(|_| start > 0).map(|message| message.id.clone());
    Ok(Some(json!({ "data": page, "cursor": { "next": next } })))
}

fn call(practice: &mut Practice, rpc: &str, method: &str, input: &Value, now: Millis) -> Result<Value, Refusal> {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    match (rpc, method) {
        ("banyancode.codegraph", "status") => Ok(json!({ "state": "ready" })),
        ("banyancode.codegraph", "build") => Ok(json!({})),
        ("banyancode.codegraph", "files") => Ok(json!({ "files": project::graph_files() })),
        ("banyancode.codegraph", "nodes") => Ok(json!({ "nodes": project::graph_nodes() })),
        ("banyancode.codegraph", "edges") => Ok(json!({ "edges": project::graph_edges() })),
        ("banyancode.mesh", "steer") => {
            let session = text("targetSessionID").into();
            act(practice, Action::Prompt { session, text: text("instruction").into(), queue: false }, now)?;
            Ok(json!({}))
        }
        ("banyancode.mesh", "kill") => {
            act(practice, Action::Interrupt { session: text("targetSessionID").into() }, now)?;
            Ok(json!({}))
        }
        ("banyancode.mesh", "status") => {
            let roots = practice.store().roots();
            Ok(json!({ "roots": roots.iter().map(|root| node(practice, root)).collect::<Vec<_>>() }))
        }
        _ => Err(unknown()),
    }
}

fn node(practice: &Practice, session: &crate::store::Session) -> Value {
    let info = &session.info;
    let state = match info.outcome {
        _ if session.run.is_live() => "running",
        Some(Outcome::Failed) => "failed",
        Some(Outcome::Interrupted) => "interrupted",
        _ => "idle",
    };
    let children: Vec<Value> =
        practice.store().children(&info.id).into_iter().map(|child| node(practice, child)).collect();
    json!({
        "sessionID": info.id,
        "parentID": info.parent,
        "title": info.title,
        "agent": info.agent,
        "model": info.model,
        "state": state,
        "createdAt": info.time.created,
        "updatedAt": info.time.updated,
        "lastActivityAt": session.last_activity,
        "children": children,
    })
}
