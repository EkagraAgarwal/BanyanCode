//! What the optional features do to agents. The demo answers itself, since it has no service.

use std::sync::Arc;

use banyan_client::api::{CreateSession, Prompt};
use banyan_client::{Event, Id, ModelRef, PermissionReply, demo};
use gpui_kit::Context;
use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::state::{AppState, now};

fn local(kind: &str, data: Value) -> Event {
    Event {
        id: format!("evt_lab_{kind}_{}", now()),
        kind: kind.into(),
        created: now(),
        data: Arc::new(data),
        location: None,
    }
}

impl AppState {
    pub fn lab_permission(
        &mut self,
        session: &Id,
        request: &str,
        reply: PermissionReply,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.demo.is_some() {
            return self.apply(&local("permission.replied", json!({ "sessionID": session, "requestID": request })), cx);
        }
        self.call("answer the request", cx, |api| api.reply_permission(session, request, reply, reason));
    }

    pub fn lab_answer(&mut self, session: &Id, form: &str, answers: IndexMap<String, Value>, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            return self.apply(&local("form.replied", json!({ "sessionID": session, "id": form })), cx);
        }
        self.call("send your answer", cx, |api| api.reply_form(session, form, answers));
    }

    pub fn lab_skip(&mut self, session: &Id, form: &str, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            return self.apply(&local("form.cancelled", json!({ "sessionID": session, "id": form })), cx);
        }
        self.call("skip the question", cx, |api| api.cancel_form(session, form));
    }

    pub fn lab_stop(&mut self, session: &Id, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            return self.apply(&local("session.execution.interrupted", json!({ "sessionID": session })), cx);
        }
        self.interrupt(session, cx);
    }

    /// Sends a prompt to a session that is not on screen, without opening it.
    pub fn lab_prompt(&mut self, session: &Id, text: String, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            return self.play(demo::reply(session, &text, now()), cx);
        }
        self.call("send the message", cx, |api| api.prompt(session, Prompt { text, ..Default::default() }));
    }

    /// Starts a session in a folder and hands its id back, without opening it.
    pub fn lab_start(
        &mut self,
        directory: String,
        model: Option<ModelRef>,
        text: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Id, &mut Context<Self>) + 'static,
    ) {
        let create = CreateSession { directory: Some(directory), model, ..Default::default() };
        self.call_then(
            "start a session",
            cx,
            |api| api.create_session(create),
            |state, info, cx| {
                let id = info.id.clone();
                state.store.put_session(info);
                state.watch(id.clone(), cx);
                state.lab_prompt(&id, text, cx);
                then(state, id, cx);
            },
        );
    }
}
