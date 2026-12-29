//! Session tools that the command palette offers: transfer, pairing, waiting and
//! the text helpers behind copy, undo and redo.

use std::future::Future;

use serde_json::{Value, json};

use crate::api::{Api, ApiError, data, decoded, unit};
use crate::model::{Id, Message, MessageBody, PairingCode, Part, SessionInfo};

impl Api {
    pub fn export_session(&self, id: &str) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        let request = self.get(&["api", "experimental", "session", id, "export"]);
        async move { data::<Value>(request).await }
    }

    pub fn import_session(
        &self,
        transfer: &Value,
        directory: &str,
    ) -> impl Future<Output = Result<SessionInfo, ApiError>> + Send + 'static + use<> {
        let body = import_body(transfer, directory);
        let request = self.post(&["api", "experimental", "session", "import"]);
        async move {
            let body = body.map_err(|message| ApiError::new("Import", message))?;
            data::<SessionInfo>(request.json(&body)).await
        }
    }

    pub fn reload_configuration(&self) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.post(&["api", "location", "reload"]);
        async move { unit(request).await }
    }

    pub fn pair(&self) -> impl Future<Output = Result<PairingCode, ApiError>> + Send + 'static + use<> {
        let request = self.post(&["api", "pair"]);
        async move { decoded::<PairingCode>(request).await }
    }

    pub fn wait_session(&self, id: &str) -> impl Future<Output = Result<(), ApiError>> + Send + 'static + use<> {
        let request = self.post(&["api", "experimental", "session", id, "wait"]);
        async move { unit(request).await }
    }

    pub fn swarm_mode_set(
        &self,
        dir: &str,
        enabled: bool,
    ) -> impl Future<Output = Result<Value, ApiError>> + Send + 'static + use<> {
        self.rpc::<Value>(Some(dir.to_owned()), "banyancode.mesh", "limits.set", json!({ "swarmMode": enabled }))
    }
}

/// The transfer sent to `POST /api/experimental/session/import`.
pub fn import_body(transfer: &Value, directory: &str) -> Result<Value, String> {
    let Some(object) = transfer.as_object() else {
        return Err("That file is not a session export. It must be a JSON object.".into());
    };
    let Some(info) = object.get("info").filter(|info| info.is_object()) else {
        return Err("That file is not a session export. It has no session info.".into());
    };
    let Some(messages) = object.get("messages").filter(|messages| messages.is_array()) else {
        return Err("That file is not a session export. It has no messages list.".into());
    };
    let mut body = json!({ "info": info, "messages": messages });
    if !directory.is_empty() {
        body["location"] = json!({ "directory": directory });
    }
    Ok(body)
}

/// The paths a device can open to connect with this code.
pub fn pairing_links(info: &crate::model::ServerInfo, code: &str) -> Vec<String> {
    info.urls
        .iter()
        .filter(|url| !url.trim().is_empty())
        .map(|url| format!("{}/auth/connect/{code}", url.trim_end_matches('/')))
        .collect()
}

/// Where undo goes back to: the last user message with text that is not already reverted.
pub fn undo_target(messages: &[Message], revert: Option<&str>) -> Option<(Id, String)> {
    let end = revert
        .and_then(|revert| messages.iter().position(|message| message.id.as_ref() == revert))
        .unwrap_or(messages.len());
    messages[..end].iter().rev().find_map(|message| match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some((message.id.clone(), text.clone())),
        _ => None,
    })
}

/// What redo does with the current revert mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Redo {
    /// Move the mark forward to the next user message.
    Stage { message: Id },
    /// Show everything after the revert mark again.
    Clear,
}

/// Redo steps forward to the next user message, then clears the mark.
pub fn redo_target(messages: &[Message], revert: Option<&str>) -> Option<Redo> {
    let revert = revert?;
    let start = messages.iter().position(|message| message.id.as_ref() == revert);
    let Some(start) = start else { return Some(Redo::Clear) };
    let next = messages[start + 1..].iter().find_map(|message| match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some(message.id.clone()),
        _ => None,
    });
    Some(match next {
        Some(message) => Redo::Stage { message },
        None => Redo::Clear,
    })
}

/// The text of the newest assistant reply, if it has any.
pub fn last_reply(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => {
            let text = assistant
                .content
                .iter()
                .filter_map(|part| match part {
                    Part::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (!text.trim().is_empty()).then_some(text)
        }
        _ => None,
    })
}

/// The whole conversation as Markdown, in the same shape as the terminal copy.
pub fn transcript_markdown(info: &SessionInfo, messages: &[Message]) -> String {
    let title = info.title.as_deref().map(str::trim).filter(|title| !title.is_empty()).unwrap_or("Untitled session");
    let body = messages.iter().filter_map(message_markdown).collect::<Vec<_>>().join("\n\n---\n\n");
    if body.is_empty() {
        return format!("# {title}\n\n**Session ID:** {}\n", info.id);
    }
    format!("# {title}\n\n**Session ID:** {}\n\n---\n\n{body}\n", info.id)
}

fn message_markdown(message: &Message) -> Option<String> {
    match &message.body {
        MessageBody::User { text, .. } => Some(format!("## User\n\n{text}")),
        MessageBody::Shell { command, output, .. } => {
            let output = output.as_ref().map(|output| output.output.as_str()).unwrap_or_default();
            Some(format!("## Shell\n\n```\n$ {command}\n{output}\n```"))
        }
        MessageBody::Assistant(assistant) => {
            let content = assistant
                .content
                .iter()
                .filter_map(|part| match part {
                    Part::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            if content.is_empty() {
                return None;
            }
            Some(format!("## Assistant\n\n{content}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ServerInfo;
    use serde_json::json;

    fn messages() -> Vec<Message> {
        [
            json!({ "id": "msg_1", "type": "user", "text": "first" }),
            json!({ "id": "msg_2", "type": "assistant", "content": [{ "type": "text", "text": "one" }] }),
            json!({ "id": "msg_3", "type": "user", "text": "second" }),
            json!({ "id": "msg_4", "type": "assistant", "content": [{ "type": "text", "text": "two" }] }),
        ]
        .into_iter()
        .map(|value| serde_json::from_value(value).unwrap())
        .collect()
    }

    fn session() -> SessionInfo {
        serde_json::from_value(json!({
            "id": "ses_1",
            "title": "Fix the login page",
            "time": { "created": 0, "updated": 0 },
        }))
        .unwrap()
    }

    #[test]
    fn undo_targets_the_last_user_message_before_the_revert_mark() {
        let messages = messages();
        assert_eq!(undo_target(&messages, None).unwrap().0.as_ref(), "msg_3");
        assert_eq!(undo_target(&messages, None).unwrap().1, "second");
        assert_eq!(undo_target(&messages, Some("msg_3")).unwrap().0.as_ref(), "msg_1");
        assert!(undo_target(&messages, Some("msg_1")).is_none());
        assert!(undo_target(&messages, Some("msg_missing")).is_some());
    }

    #[test]
    fn undo_skips_user_messages_without_text() {
        let mut messages = messages();
        messages.push(serde_json::from_value(json!({ "id": "msg_5", "type": "user", "text": "  " })).unwrap());
        assert_eq!(undo_target(&messages, None).unwrap().0.as_ref(), "msg_3");
    }

    #[test]
    fn redo_steps_forward_then_clears() {
        let messages = messages();
        assert_eq!(redo_target(&messages, None), None);
        assert_eq!(redo_target(&messages, Some("msg_1")), Some(Redo::Stage { message: "msg_3".into() }));
        assert_eq!(redo_target(&messages, Some("msg_3")), Some(Redo::Clear));
        assert_eq!(redo_target(&messages, Some("msg_missing")), Some(Redo::Clear));
    }

    #[test]
    fn last_reply_is_the_newest_assistant_text() {
        let messages = messages();
        assert_eq!(last_reply(&messages).as_deref(), Some("two"));
        assert_eq!(last_reply(&messages[..2]).as_deref(), Some("one"));
        assert_eq!(last_reply(&messages[..1]), None);
    }

    #[test]
    fn markdown_has_a_header_and_each_message() {
        let markdown = transcript_markdown(&session(), &messages());
        assert_eq!(
            markdown,
            "# Fix the login page\n\n**Session ID:** ses_1\n\n---\n\n## User\n\nfirst\n\n---\n\n\
             ## Assistant\n\none\n\n---\n\n## User\n\nsecond\n\n---\n\n## Assistant\n\ntwo\n"
        );
        let blank = transcript_markdown(&session(), &[]);
        assert_eq!(blank, "# Fix the login page\n\n**Session ID:** ses_1\n");
    }

    #[test]
    fn markdown_skips_messages_without_text_and_handles_untitled_sessions() {
        let messages: Vec<Message> = [
            json!({ "id": "msg_1", "type": "assistant", "content": [] }),
            json!({ "id": "msg_2", "type": "user", "text": "hello" }),
        ]
        .into_iter()
        .map(|value| serde_json::from_value(value).unwrap())
        .collect();
        let mut info = session();
        info.title = None;
        assert_eq!(
            transcript_markdown(&info, &messages),
            "# Untitled session\n\n**Session ID:** ses_1\n\n---\n\n## User\n\nhello\n"
        );
    }

    #[test]
    fn import_body_keeps_only_the_transfer_and_a_location() {
        let transfer = json!({
            "info": { "id": "ses_1" },
            "messages": [{ "id": "msg_1", "type": "user", "text": "hi" }],
            "extra": true,
        });
        assert_eq!(
            import_body(&transfer, "/work").unwrap(),
            json!({
                "info": { "id": "ses_1" },
                "messages": [{ "id": "msg_1", "type": "user", "text": "hi" }],
                "location": { "directory": "/work" },
            })
        );
        assert!(import_body(&json!({ "info": {} }), "/work").is_err());
        assert!(import_body(&json!({ "messages": [] }), "/work").is_err());
        assert!(import_body(&json!([]), "/work").is_err());
        assert!(import_body(&Value::Null, "/work").is_err());
    }

    type Answer = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

    fn exchange(
        status: &'static str,
        kind: &'static str,
        body: &'static str,
        request: impl FnOnce(Api) -> Answer,
    ) -> (String, String) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new((String::new(), String::new())));
        let sink = seen.clone();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = crate::fake_server::FakeServer::start(move |_, peer| {
                let sink = sink.clone();
                Box::pin(async move {
                    {
                        let mut seen = sink.lock().unwrap();
                        seen.0 = peer.head().to_owned();
                        seen.1 = peer.body().to_owned();
                    }
                    peer.reply(status, kind, body).await;
                }) as Answer
            })
            .await;
            request(server.api.clone()).await;
            let seen = seen.lock().unwrap().clone();
            (seen.0, seen.1)
        })
    }

    #[test]
    fn export_asks_the_session_export_route() {
        let (head, _) =
            exchange("200 OK", "application/json", r#"{"data":{"info":{"id":"ses_1"},"messages":[]}}"#, |api| {
                Box::pin(async move {
                    let value = api.export_session("ses 1").await.unwrap();
                    assert_eq!(value["messages"], json!([]));
                })
            });
        assert!(head.starts_with("GET /api/experimental/session/ses%201/export "), "{head}");
    }

    #[test]
    fn import_posts_the_validated_transfer_with_a_location() {
        let transfer = json!({
            "info": { "id": "old" },
            "messages": [{ "id": "msg_1", "type": "user", "text": "hi" }],
            "extra": true,
        });
        let (head, body) =
            exchange("200 OK", "application/json", r#"{"data":{"id":"ses_new","title":"Imported"}}"#, |api| {
                Box::pin(async move {
                    let info = api.import_session(&transfer, "/work").await.unwrap();
                    assert_eq!(info.id.as_ref(), "ses_new");
                })
            });
        assert!(head.starts_with("POST /api/experimental/session/import "), "{head}");
        let sent: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            sent,
            json!({
                "info": { "id": "old" },
                "messages": [{ "id": "msg_1", "type": "user", "text": "hi" }],
                "location": { "directory": "/work" },
            })
        );
    }

    #[test]
    fn import_rejects_a_file_that_is_not_a_session_export() {
        let (_, _) = exchange("200 OK", "application/json", r#"{"data":{"id":"ses_1"}}"#, |api| {
            Box::pin(async move {
                let error = api.import_session(&json!({ "messages": [] }), "/work").await.unwrap_err();
                assert!(error.to_string().contains("not a session export"), "{error}");
            })
        });
    }

    #[test]
    fn failed_requests_surface_the_server_error() {
        let (_, _) = exchange(
            "500 Internal Server Error",
            "application/json",
            r#"{"_tag":"UnknownError","name":"UnknownError","data":{"message":"disk on fire"}}"#,
            |api| {
                Box::pin(async move {
                    let error = api.export_session("ses_1").await.unwrap_err();
                    assert!(error.to_string().contains("disk on fire"), "{error}");
                })
            },
        );

        let (_, _) = exchange("200 OK", "application/json", "not json", |api| {
            Box::pin(async move {
                assert!(api.pair().await.is_err());
            })
        });
    }

    #[test]
    fn service_requests_use_the_right_routes_and_bodies() {
        let (head, _) = exchange("204 No Content", "application/json", "", |api| {
            Box::pin(async move {
                api.reload_configuration().await.unwrap();
            })
        });
        assert!(head.starts_with("POST /api/location/reload "), "{head}");

        let (head, _) = exchange("200 OK", "application/json", r#"{"code":"ABCD","expires_in":120}"#, |api| {
            Box::pin(async move {
                let code = api.pair().await.unwrap();
                assert_eq!(code.code, "ABCD");
                assert_eq!(code.expires_in, 120);
            })
        });
        assert!(head.starts_with("POST /api/pair "), "{head}");

        let (head, _) = exchange("200 OK", "application/json", "{}", |api| {
            Box::pin(async move {
                api.wait_session("ses_1").await.unwrap();
            })
        });
        assert!(head.starts_with("POST /api/experimental/session/ses_1/wait "), "{head}");

        let (head, body) = exchange("200 OK", "application/json", r#"{"output":{}}"#, |api| {
            Box::pin(async move {
                api.swarm_mode_set("/work", true).await.unwrap();
            })
        });
        assert!(head.starts_with("POST /api/rpc/banyancode.mesh/limits.set?"), "{head}");
        let sent: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(sent["input"], json!({ "swarmMode": true }));
    }

    #[test]
    fn pairing_links_join_each_reported_address() {
        let info = ServerInfo {
            urls: vec!["http://127.0.0.1:4096/".into(), "http://192.168.1.4:4096".into(), "  ".into()],
            ..Default::default()
        };
        assert_eq!(
            pairing_links(&info, "ABCD-1234"),
            ["http://127.0.0.1:4096/auth/connect/ABCD-1234", "http://192.168.1.4:4096/auth/connect/ABCD-1234"]
        );
    }
}
