//! Writes a demo session as one story: everything before the cut becomes the seed, the rest plays live.
//! Costs, tokens, diffs and line counts are worked out from what the story says.

use std::collections::HashMap;

use super::super::*;
use crate::store::Store;

pub(super) const HOME: &str = HARBOR_DIR;
/// What every agent carries before it reads anything: its instructions and tool list.
const BASE_CONTEXT: f64 = 11_500.0;
const TOKENS_PER_LINE: f64 = 11.0;

pub(super) struct Told {
    pub sessions: Vec<SessionInfo>,
    pub messages: Vec<(Id, Vec<Message>)>,
    pub beats: Vec<Beat>,
}

pub(super) struct Story {
    b: Builder,
    now: Millis,
    pub cut: u64,
    prefix: &'static str,
    cast: Vec<(String, &'static str, ModelRef, String)>,
}

impl Story {
    pub fn new(now: Millis, prefix: &'static str) -> Self {
        Self { b: Builder::new(now, format!("evt_{prefix}")), now, cut: 0, prefix, cast: Vec::new() }
    }

    /// The demo opens at this point of the story.
    pub fn opens(&mut self, at: u64) {
        self.cut = at;
    }

    pub fn actor(&mut self, short: &str, agent: &'static str, model: ModelRef, directory: &str) -> Actor {
        let session = format!("ses_{}_{short}", self.prefix);
        self.cast.push((session.clone(), agent, model.clone(), directory.to_owned()));
        let price = models()
            .into_iter()
            .find(|known| known.id == model.id)
            .and_then(|known| known.cost.into_iter().next())
            .unwrap_or_default();
        Actor {
            session,
            short: format!("{}_{short}", self.prefix),
            agent,
            model,
            price,
            directory: directory.to_owned(),
            at: 0,
            steps: 0,
            calls: 0,
            texts: 0,
            thoughts: 0,
            message: None,
            files: Vec::new(),
            answer: String::new(),
            cached: 0.0,
            fresh: BASE_CONTEXT,
            results: 0.0,
            written: 0.0,
            reasoned: 0.0,
            cost: 0.0,
            total: Tokens::default(),
        }
    }

    pub fn cast(self) -> Vec<(String, &'static str, ModelRef)> {
        self.cast.into_iter().map(|(session, agent, model, _)| (session, agent, model)).collect()
    }

    /// The seed is what the store holds after the events before the cut, so the two parts always fit.
    pub fn split(self) -> Told {
        let folders: HashMap<_, _> =
            self.cast.iter().map(|(session, _, _, folder)| (session.clone(), folder.clone())).collect();
        let mut store = Store::default();
        for (session, ..) in &self.cast {
            store.set_messages(&id(session), Vec::new(), None);
        }
        let mut at = 0;
        let mut live = Vec::new();
        let shift = self.cut as f64;
        for mut beat in self.b.finish() {
            at += beat.after;
            // Times were counted from the start of the story, but `now` is where it opens.
            beat.event.created -= shift;
            for key in ["started", "at"] {
                if let Some(time) = beat.event.f64(key) {
                    Arc::make_mut(&mut beat.event.data)[key] = json!(time - shift);
                }
            }
            if let Some(folder) = beat.event.str("sessionID").and_then(|session| folders.get(session)) {
                beat.event.location = Some(Location { directory: folder.clone() });
            }
            if at < self.cut {
                store.apply(&beat.event);
                continue;
            }
            live.push((at - self.cut, beat.event));
        }
        // The app learns what is running when it connects. In the demo these events tell it.
        let running = store.sessions.values().filter(|session| session.run.is_live()).enumerate();
        let mut opening: Vec<_> = running
            .map(|(ix, session)| {
                let event = Event {
                    id: format!("evt_{}_open_{ix}", self.prefix),
                    kind: "session.execution.started".to_owned(),
                    created: self.now,
                    data: Arc::new(json!({"sessionID": &*session.info.id})),
                    location: Some(session.info.location.clone()),
                };
                (0, event)
            })
            .collect();
        opening.append(&mut live);
        let mut previous = 0;
        let beats = opening
            .into_iter()
            .map(|(at, event)| {
                let after = at - previous;
                previous = at;
                Beat { after, event }
            })
            .collect();
        let sessions = store
            .sessions
            .values()
            .map(|session| {
                let mut info = session.info.clone();
                info.time.updated = session.last_activity;
                info
            })
            .collect();
        let messages = self
            .cast
            .iter()
            .map(|(session, ..)| {
                let session = id(session);
                let messages = store.transcript(&session).map(|known| known.messages.clone()).unwrap_or_default();
                (session, messages)
            })
            .collect();
        Told { sessions, messages, beats }
    }

    pub fn permission(&mut self, asked: u64, answered: u64, who: &Actor, command: &str, message: &str) {
        let request = format!("per_{}", who.short);
        self.b.push(
            asked,
            "permission.asked",
            json!({
                "id": request,
                "sessionID": who.session,
                "action": "shell.execute",
                "resources": [command],
                "save": [command],
                "metadata": {"command": command, "cwd": who.directory},
                "message": message,
            }),
        );
        self.b.push(
            answered,
            "permission.replied",
            json!({"sessionID": who.session, "requestID": request, "reply": "once"}),
        );
    }

    /// Asks one question with fixed choices and answers it with `picked` after `wait` milliseconds.
    pub fn question(&mut self, who: &mut Actor, question: &Question<'_>, wait: u64) {
        let form = format!("frm_{}", who.short);
        let options: Vec<_> = question
            .options
            .iter()
            .map(|(value, label, about)| json!({"value": value, "label": label, "description": about}))
            .collect();
        self.b.push(
            who.at,
            "form.created",
            json!({"form": {
                "id": form,
                "sessionID": who.session,
                "title": question.title,
                "fields": [{
                    "key": "choice",
                    "type": "string",
                    "title": question.text,
                    "description": question.about,
                    "required": true,
                    "hidden": false,
                    "options": options,
                    "custom": false,
                    "default": question.picked,
                }],
            }}),
        );
        who.at += wait;
        self.b.push(
            who.at,
            "form.replied",
            json!({"id": form, "sessionID": who.session, "answer": {"choice": question.picked}}),
        );
        who.at += 500;
    }
}

pub(super) struct Question<'a> {
    pub title: &'a str,
    pub text: &'a str,
    pub about: &'a str,
    pub options: &'a [(&'a str, &'a str, &'a str)],
    pub picked: &'a str,
}

/// A subagent call that is still running.
pub(super) struct Handoff {
    message: String,
    call: String,
}

/// One agent's part. It keeps its own clock, so agents that work side by side are written one after another.
pub(super) struct Actor {
    pub session: String,
    pub at: u64,
    short: String,
    agent: &'static str,
    model: ModelRef,
    price: ModelCost,
    directory: String,
    steps: u32,
    calls: u32,
    texts: usize,
    thoughts: usize,
    message: Option<String>,
    files: Vec<String>,
    answer: String,
    cached: f64,
    fresh: f64,
    /// Tool results, which the next request carries.
    results: f64,
    written: f64,
    reasoned: f64,
    cost: f64,
    total: Tokens,
}

fn size(text: &str) -> f64 {
    (text.chars().count() as f64 / 4.0).ceil()
}

/// How long a reader needs before the next thing happens.
fn pause(text: &str) -> u64 {
    (text.split_whitespace().count() as u64 * 80).clamp(400, 3_600)
}

/// Streams a part at a pace that can be read along.
fn stream(b: &mut Builder, start: u64, target: (&str, &str, &str, usize), text: &str) -> u64 {
    let (kind, session, message, ordinal) = target;
    let mut push = |at: u64, stage: &str, extra: (&str, &str)| {
        let mut data = json!({"sessionID": session, "assistantMessageID": message, "ordinal": ordinal});
        if !extra.0.is_empty() {
            data[extra.0] = json!(extra.1);
        }
        b.push(at, &format!("session.{kind}.{stage}"), data)
    };
    push(start, "started", ("", ""));
    let mut at = start;
    for chunk in word_chunks(text, 2) {
        at += 50;
        push(at, "delta", ("delta", &chunk));
    }
    push(at + 50, "ended", ("text", text))
}

impl Actor {
    pub fn open(&mut self, story: &mut Story, at: u64, title: &str, parent: Option<&str>) {
        self.at = at;
        story.b.push(
            at,
            "session.created",
            json!({
                "sessionID": self.session,
                "projectID": HARBOR,
                "location": {"directory": self.directory},
                "parentID": parent,
                "slug": self.short.replace('_', "-"),
                "title": title,
                "agent": self.agent,
                "model": self.model,
                "version": "demo",
            }),
        );
    }

    pub fn asked(&mut self, story: &mut Story, text: &str) {
        let inbox = format!("msg_{}_user", self.short);
        self.fresh += size(text);
        story.b.push(
            self.at + 100,
            "session.inbox.enqueued",
            json!({"sessionID": self.session, "inboxID": inbox, "item": {"type": "user", "payload": {"text": text}, "delivery": "steer"}}),
        );
        execution(&mut story.b, self.at + 150, &self.session, "session.execution.started");
        story.b.push(self.at + 200, "session.inbox.delivered", json!({"sessionID": self.session, "inboxID": inbox}));
        self.at += 300;
    }

    fn message(&self) -> &str {
        self.message.as_deref().unwrap_or_default()
    }

    /// Starts the next model request, closing the one before it.
    pub fn step(&mut self, story: &mut Story) {
        self.close(story, "tool-calls");
        self.steps += 1;
        self.at += 350;
        let message = format!("msg_{}_step_{}", self.short, self.steps);
        step_started(&mut story.b, self.at, &self.session, &message, self.agent, &self.model);
        self.message = Some(message);
        (self.texts, self.thoughts) = (0, 0);
    }

    fn close(&mut self, story: &mut Story, finish: &str) {
        let Some(message) = self.message.take() else { return };
        let used = tokens(self.fresh, self.written, self.reasoned, self.cached, 0.0);
        let cost = (used.input * self.price.input
            + (used.output + used.reasoning) * self.price.output
            + used.cache.read * self.price.cache.read)
            / 1_000_000.0;
        let files: Vec<&str> = self.files.iter().map(String::as_str).collect();
        step_streamed(&mut story.b, self.at + 60, &self.session, &message);
        step_ended(
            &mut story.b,
            self.at + 120,
            &self.session,
            &message,
            &StepEnd { finish, cost, tokens: used, files: &files },
        );
        self.cost += cost;
        self.total.input += used.input;
        self.total.output += used.output;
        self.total.reasoning += used.reasoning;
        self.total.cache.read += used.cache.read;
        usage(&mut story.b, self.at + 180, &self.session, self.cost, self.total);
        self.cached += self.fresh + self.written;
        (self.fresh, self.written, self.reasoned) = (std::mem::take(&mut self.results), 0.0, 0.0);
        self.files.clear();
        self.at += 200;
    }

    pub fn think(&mut self, story: &mut Story, text: &str) {
        self.at += 250;
        let target = ("reasoning", self.session.as_str(), self.message(), self.thoughts);
        self.at = stream(&mut story.b, self.at, target, text);
        self.thoughts += 1;
        self.reasoned += size(text) * 4.0;
        self.at += 200;
    }

    pub fn say(&mut self, story: &mut Story, text: &str) {
        self.at += 100;
        let target = ("text", self.session.as_str(), self.message(), self.texts);
        self.at = stream(&mut story.b, self.at, target, text);
        self.texts += 1;
        self.written += size(text);
        self.answer = text.to_owned();
        self.at += pause(text);
    }

    pub fn wait(&mut self, ms: u64) {
        self.at += ms;
    }

    fn call_id(&mut self) -> String {
        self.calls += 1;
        format!("call_{}_{}", self.short, self.calls)
    }

    fn tool(&mut self, story: &mut Story, name: &str, input: Value, output: &str, metadata: Value, ms: u64) -> String {
        let call = self.call_id();
        let typed = serde_json::to_string(&input).unwrap_or_default();
        self.written += size(&typed);
        self.results += size(output);
        // The input has to arrive before the call can end.
        let typing = typed.chars().count() as u64 / 14 * 30 + 150;
        let start = self.at + 150;
        let spec = ok_tool(name, input, output, metadata, typing + ms);
        self.at = tool_run(&mut story.b, start, &self.session, self.message(), &call, &spec) + 100;
        call
    }

    pub fn read(&mut self, story: &mut Story, path: &str, lines: u32, seen: &str, ms: u64) {
        self.results += f64::from(lines) * TOKENS_PER_LINE;
        self.tool(story, "read", json!({"path": path}), seen, json!({"truncated": false, "lines": lines}), ms);
    }

    pub fn grep(&mut self, story: &mut Story, pattern: &str, path: &str, found: &str, ms: u64) {
        let matches = found.lines().count();
        self.tool(
            story,
            "grep",
            json!({"pattern": pattern, "path": path}),
            found,
            json!({"matches": matches, "truncated": false}),
            ms,
        );
    }

    /// The server reports a command that exits with an error as a finished call with its exit code.
    pub fn shell(&mut self, story: &mut Story, command: &str, output: &str, exit: i64, ms: u64) -> String {
        let input = json!({"command": command, "workdir": self.directory});
        self.tool(story, "shell", input, output, json!({"status": "completed", "exit": exit, "truncated": false}), ms)
    }

    /// Stops a subagent the way BanyanCode's lead does.
    pub fn stop(&mut self, story: &mut Story, child: &mut Actor, reason: &str) {
        let input = json!({"action": "kill", "targetSessionID": child.session, "reason": reason});
        let output = format!("killed {}", child.session);
        self.tool(story, "mesh_control", input, &output, json!({}), 600);
        child.stopped(story, self.at - 200);
    }

    pub fn edit(&mut self, story: &mut Story, edit: &Edit, ms: u64) {
        if !self.files.contains(&edit.file) {
            self.files.push(edit.file.clone());
        }
        // The edit tool replaces one piece of text, so every hunk is a call of its own.
        for hunk in &edit.hunks {
            let edit = Edit { hunks: vec![hunk.clone()], ..edit.clone() };
            let (old, new) = replaced(&hunk.1);
            let (name, input, output) = if edit.added {
                ("write", json!({"path": edit.file, "content": new}), format!("Wrote {}.", edit.file))
            } else {
                let input = json!({"path": edit.file, "oldString": old, "newString": new});
                ("edit", input, format!("Edited {}.", edit.file))
            };
            self.tool(story, name, input, &output, json!({"files": [edit.diff()]}), ms);
        }
    }

    /// Starts a subagent and waits for it. The call stays open until [`Self::collect`] or [`Self::lose`].
    pub fn delegate(&mut self, story: &mut Story, child: &mut Actor, title: &str, prompt: &str) -> Handoff {
        self.launch(story, child, title, prompt, false)
    }

    /// Starts a subagent in the background, so the lead goes on. [`Self::hear`] brings the answer.
    pub fn send(&mut self, story: &mut Story, child: &mut Actor, title: &str, prompt: &str) {
        let handoff = self.launch(story, child, title, prompt, true);
        let text = format!(
            "The subagent is working in the background (sessionID: {}). You will be notified automatically when it finishes.",
            child.session
        );
        story.b.push(
            self.at + 150,
            "session.tool.success",
            json!({
                "sessionID": self.session,
                "assistantMessageID": handoff.message,
                "id": handoff.call,
                "content": [{"type": "text", "text": text}],
                "metadata": {"sessionID": child.session, "status": "running"},
                "executed": true,
            }),
        );
        self.at += 250;
    }

    /// The answer of a background subagent arrives between two steps.
    pub fn hear(&mut self, story: &mut Story, child: &Actor, title: &str) {
        self.close(story, "tool-calls");
        self.at = self.at.max(child.at) + 250;
        self.fresh += size(&child.answer);
        story.b.push(
            self.at,
            "session.synthetic",
            json!({"sessionID": self.session, "text": child.answer, "description": title}),
        );
    }

    fn launch(&mut self, story: &mut Story, child: &mut Actor, title: &str, prompt: &str, background: bool) -> Handoff {
        let call = self.call_id();
        let message = self.message().to_owned();
        let mut input =
            json!({"agent": child.agent, "description": title, "prompt": prompt, "model": child.model.label()});
        if background {
            input["background"] = json!(true);
        }
        let typed = serde_json::to_string(&input).unwrap_or_default();
        self.written += size(&typed);
        let target = json!({"sessionID": self.session, "assistantMessageID": message, "id": call});
        let with = |extra: Value| {
            let mut data = target.clone();
            if let (Value::Object(data), Value::Object(extra)) = (&mut data, extra) {
                data.extend(extra);
            }
            data
        };
        let mut at = self.at + 150;
        story.b.push(at, "session.tool.input.started", with(json!({"name": "subagent"})));
        let letters: Vec<char> = typed.chars().collect();
        for chunk in letters.chunks(20) {
            at += 30;
            story.b.push(at, "session.tool.input.delta", with(json!({"delta": chunk.iter().collect::<String>()})));
        }
        story.b.push(at + 30, "session.tool.input.ended", with(json!({"text": typed})));
        story.b.push(at + 60, "session.tool.called", with(json!({"input": input, "executed": true})));
        child.open(story, at + 120, title, Some(&self.session));
        story.b.push(
            at + 160,
            "session.tool.progress",
            with(json!({"metadata": {"sessionID": child.session, "status": "running"}})),
        );
        story.b.push(
            at + 200,
            "session.synthetic",
            json!({"sessionID": child.session, "text": prompt, "description": "Task from the lead"}),
        );
        execution(&mut story.b, at + 240, &child.session, "session.execution.started");
        child.at = at + 300;
        child.fresh += size(prompt);
        self.at = at + 250;
        Handoff { message, call }
    }

    fn settle(&mut self, story: &mut Story, handoff: &Handoff, child: &Actor, kind: &str, data: Value) {
        let at = child.at + 250;
        let mut payload = json!({
            "sessionID": self.session,
            "assistantMessageID": handoff.message,
            "id": handoff.call,
            "executed": true,
        });
        if let (Value::Object(payload), Value::Object(data)) = (&mut payload, data) {
            payload.extend(data);
        }
        story.b.push(at, kind, payload);
        self.at = self.at.max(at + 150);
    }

    pub fn collect(&mut self, story: &mut Story, handoff: Handoff, child: &Actor) {
        self.results += size(&child.answer);
        let answer =
            format!("<subagent sessionID=\"{}\" state=\"completed\">\n{}\n</subagent>", child.session, child.answer);
        let data = json!({
            "content": [{"type": "text", "text": answer}],
            "metadata": {"sessionID": child.session, "status": "completed"},
        });
        self.settle(story, &handoff, child, "session.tool.success", data);
    }

    pub fn lose(&mut self, story: &mut Story, handoff: Handoff, child: &Actor, reason: &str) {
        let message = format!("Subagent failed (sessionID: {}): {reason}", child.session);
        self.results += size(&message);
        let data = json!({
            "error": {"type": "tool.execution", "message": message},
            "content": [],
            "metadata": {"sessionID": child.session, "status": "error"},
        });
        self.settle(story, &handoff, child, "session.tool.failed", data);
    }

    /// The provider turns the open request away and the server tries it again after `wait` milliseconds.
    pub fn retry(&mut self, story: &mut Story, attempt: u32, wait: u64, kind: &str, status: i64, message: &str) {
        self.at += 700;
        story.b.push(
            self.at,
            "session.retry.scheduled",
            json!({
                "sessionID": self.session,
                "assistantMessageID": self.message(),
                "attempt": attempt,
                "at": story.b.now + (self.at + wait) as f64,
                "error": {"type": kind, "message": message, "status": status},
            }),
        );
        self.at += wait;
        step_started(&mut story.b, self.at, &self.session, self.message(), self.agent, &self.model);
    }

    /// The model request fails for good and takes the agent with it.
    pub fn fail(&mut self, story: &mut Story, kind: &str, status: i64, message: &str) {
        let error = json!({"type": kind, "message": message, "status": status});
        self.at += 900;
        story.b.push(
            self.at,
            "session.step.failed",
            json!({"sessionID": self.session, "assistantMessageID": self.message(), "error": error}),
        );
        self.message = None;
        self.at += 100;
        story.b.push(self.at, "session.execution.failed", json!({"sessionID": self.session, "error": error}));
    }

    /// The user writes while the agent works. The message waits until the running step ends.
    pub fn told(&mut self, story: &mut Story, written: u64, text: &str) {
        self.close(story, "tool-calls");
        let inbox = format!("msg_{}_user_{written}", self.short);
        story.b.push(
            written,
            "session.inbox.enqueued",
            json!({"sessionID": self.session, "inboxID": inbox, "item": {"type": "user", "payload": {"text": text}, "delivery": "steer"}}),
        );
        self.at = self.at.max(written) + 150;
        self.fresh += size(text);
        story.b.push(self.at, "session.inbox.delivered", json!({"sessionID": self.session, "inboxID": inbox}));
    }

    /// Another agent stops this one while it waits for its model.
    pub fn stopped(&mut self, story: &mut Story, at: u64) {
        let error = json!({"type": "aborted", "message": "Step interrupted"});
        story.b.push(
            at,
            "session.step.failed",
            json!({"sessionID": self.session, "assistantMessageID": self.message(), "error": error}),
        );
        story.b.push(at + 50, "session.execution.interrupted", json!({"sessionID": self.session, "reason": "user"}));
        self.message = None;
        self.at = at + 50;
    }

    pub fn finish(&mut self, story: &mut Story) {
        self.close(story, "stop");
        self.at += 100;
        execution(&mut story.b, self.at, &self.session, "session.execution.succeeded");
    }
}

/// One change to one file. Lines carry their diff mark: a space, a plus or a minus.
#[derive(Clone)]
pub(super) struct Edit {
    pub file: String,
    pub added: bool,
    pub hunks: Vec<(u32, Vec<String>)>,
}

pub(super) fn change(file: &str, line: u32, lines: &[&str]) -> Edit {
    let lines = lines.iter().map(|line| (*line).to_owned()).collect();
    Edit { file: file.to_owned(), added: false, hunks: vec![(line, lines)] }
}

pub(super) fn create(file: &str, lines: &[&str]) -> Edit {
    let lines = lines.iter().map(|line| format!("+{line}")).collect();
    Edit { file: file.to_owned(), added: true, hunks: vec![(1, lines)] }
}

/// What an edit tool is told: the smallest stretch of old text that covers the change, and the new text.
fn replaced(lines: &[String]) -> (String, String) {
    let context = |line: &String| line.starts_with(' ');
    let first = lines.iter().position(|line| !context(line)).unwrap_or(0);
    let last = lines.iter().rposition(|line| !context(line)).map_or(lines.len(), |ix| ix + 1);
    // Text that is only added still has to say where: after the lines above it.
    let adds = !lines[first..last].iter().any(|line| !line.starts_with('+'));
    let from = if adds { first.saturating_sub(2) } else { first };
    let side = |mark: char| -> String {
        let kept = lines[from..last].iter().filter_map(|line| line.strip_prefix([' ', mark]));
        kept.collect::<Vec<_>>().join("\n")
    };
    (side('-'), side('+'))
}

impl Edit {
    pub fn diff(&self) -> FileDiff {
        let old = if self.added { "/dev/null".to_owned() } else { format!("a/{}", self.file) };
        let mut patch = vec![format!("--- {old}"), format!("+++ b/{}", self.file)];
        let mut shift = 0_i64;
        for (line, lines) in &self.hunks {
            let count = |mark: char| lines.iter().filter(|text| text.starts_with([' ', mark])).count() as i64;
            let (before, after) = (count('-'), count('+'));
            let from = if self.added { 0 } else { i64::from(*line) };
            let to = if self.added { 1 } else { from + shift };
            patch.push(format!("@@ -{from},{before} +{to},{after} @@"));
            patch.extend(lines.iter().cloned());
            shift += after - before;
        }
        let lines: Vec<&str> = patch.iter().map(String::as_str).collect();
        file_diff(&self.file, if self.added { "added" } else { "modified" }, &lines)
    }
}

pub(super) fn muse(variant: &str) -> ModelRef {
    model_ref("muse-ember-1.1", "opencode-go", Some(variant))
}

pub(super) fn deepseek() -> ModelRef {
    coder_model()
}

pub(super) fn kimi() -> ModelRef {
    model_ref("kimi-k2.5", "opencode-go", None)
}

/// Everything around the story: the demo project, its models and a few finished sessions.
pub(super) fn seed(now: Millis, told: Told, older: &[&str], diffs: Vec<FileDiff>) -> Seed {
    let Told { mut sessions, mut messages, .. } = told;
    let active = sessions.first().map(|session| session.id.clone()).unwrap_or_else(|| id(""));
    let (known, transcripts) = other_seed(now);
    sessions.extend(known.into_iter().filter(|session| older.contains(&&*session.id)));
    messages.extend(transcripts.into_iter().filter(|(session, _)| older.contains(&&**session)));
    let (files, nodes, edges) = graph();
    Seed {
        sessions,
        messages,
        projects: projects(now),
        agents: agents(),
        models: models(),
        providers: providers(),
        commands: commands(),
        limits: limits(now),
        active,
        files,
        nodes,
        edges,
        diffs,
    }
}

/// What the demo says when someone writes to it.
pub(super) fn reply(story: Story, session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    let mut hasher = DefaultHasher::new();
    (session, text, now.to_bits()).hash(&mut hasher);
    let stamp = format!("{}_reply_{:08x}", story.prefix, hasher.finish() & 0xffff_ffff);
    let (agent, model) = story
        .cast()
        .into_iter()
        .find(|(known, ..)| **known == **session)
        .map(|(_, agent, model)| (agent.to_owned(), model))
        .or_else(|| {
            let known = other_seed(now).0.into_iter().find(|known| known.id == *session)?;
            Some((known.agent?, known.model?))
        })
        .unwrap_or_else(|| ("coder".to_owned(), coder_model()));
    let user = format!("msg_{stamp}_user");
    let message = format!("msg_{stamp}_answer");
    let mut b = Builder::new(now, format!("evt_{stamp}"));
    b.push(
        0,
        "session.inbox.enqueued",
        json!({"sessionID": session, "inboxID": user, "item": {"type": "user", "payload": {"text": text}, "delivery": "steer"}}),
    );
    execution(&mut b, 50, session, "session.execution.started");
    b.push(90, "session.inbox.delivered", json!({"sessionID": session, "inboxID": user}));
    step_started(&mut b, 400, session, &message, &agent, &model);
    let end = text_stream(
        &mut b,
        900,
        session,
        &message,
        0,
        "This is a demo session, so no model read your message and nothing left this app. Everything here follows a script, and Harbor is a made-up project. Open one of your own projects to ask an agent for real work.",
    );
    step_streamed(&mut b, end + 100, session, &message);
    step_ended(&mut b, end + 200, session, &message, &end_spec("stop", 0.0, Tokens::default(), &[]));
    execution(&mut b, end + 400, session, "session.execution.succeeded");
    b.finish()
}
