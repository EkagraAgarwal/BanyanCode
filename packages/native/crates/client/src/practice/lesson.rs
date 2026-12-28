//! The lesson as a state machine: what the learner does goes in, server events come out.
//!
//! It has no clock and no I/O. Each session's script waits in one queue of cues, and an action may
//! cut a script short or put another in its place. What the learner can fetch comes from the same
//! store the app uses, fed with the same events, so a refetch always agrees with the live view.

use std::collections::BTreeMap;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::goals::{EXAMPLE, Goal, Lesson};
use super::project::{self, COLORS, COMMAND, MODEL, PROJECT, RIGHT, WRONG};
use crate::api::CreateSession;
use crate::events::Event;
use crate::model::*;
use crate::store::Store;

const CODER: &str = "ses_practice_coder";
const SCOUT: &str = "ses_practice_scout";
const PERMISSION: &str = "per_practice_test";
const FORM: &str = "frm_practice_start";
/// How long someone may look around before the bar says exactly what to type.
const HINT: f64 = 25_000.0;
/// The scout gives up its rounds after this many, so an app left open stays small.
const ROUNDS: u32 = 40;
const QUOTE: usize = 160;

/// Something the learner did.
#[derive(Clone, Debug)]
pub enum Action {
    Create(CreateSession),
    Prompt {
        session: Id,
        text: String,
        queue: bool,
    },
    CancelPrompt {
        session: Id,
        item: String,
    },
    SetDelivery {
        session: Id,
        item: String,
        queue: bool,
    },
    Interrupt {
        session: Id,
    },
    Permission {
        request: String,
        reply: PermissionReply,
        message: Option<String>,
    },
    Answer {
        form: String,
        answers: IndexMap<String, Value>,
    },
    CancelForm {
        form: String,
    },
    Rename {
        session: Id,
        title: String,
    },
    Archive {
        session: Id,
        archived: bool,
    },
    Delete {
        session: Id,
    },
    Viewed {
        session: Id,
    },
    /// The learner opened this session's chat. The app says so, because no request tells.
    Opened {
        session: Id,
    },
    /// Go on without doing the current goal.
    Skip,
}

/// Why an action was not taken, in words for the learner.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub status: u16,
    pub message: String,
}

impl Refusal {
    pub(super) fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    fn missing(what: &str) -> Self {
        Self::new(404, format!("That {what} is not there any more."))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Lead,
    Coder,
    Scout,
    /// Another session the learner made beside the lesson.
    Aside,
}

impl Role {
    fn agent(self) -> &'static str {
        match self {
            Self::Lead | Self::Aside => "lead",
            Self::Coder => "coder",
            Self::Scout => "scout",
        }
    }
}

struct Agent {
    id: Id,
    role: Role,
    /// A run is going on.
    running: bool,
    /// The script ended inside a tool call that lasts until something happens.
    holding: bool,
    waiting: Vec<Waiting>,
}

struct Waiting {
    item: String,
    text: String,
    queue: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coder {
    /// In the wrong file, until someone says so.
    Lost,
    /// In the right file, on the way to its command.
    Found,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scout {
    Working,
    Circling,
    Stopped,
}

/// A part of the story that happens once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chapter {
    Ahead,
    Open,
    Over,
}

struct Cue {
    at: Millis,
    order: u32,
    /// Empty for cues that belong to no run, which no stop button may drop.
    session: Id,
    act: Act,
}

enum Act {
    Send(String, Value),
    /// The script of this run is at its end: read new messages, or go on.
    Settle,
    Hold,
    /// The lead's task call creates this agent.
    Spawn {
        role: Role,
        message: String,
        call: String,
    },
    Begin,
    AskPermission,
    AskForm,
    CoderDone,
    WrapDone,
    Hint(Goal),
}

pub struct Practice {
    directory: String,
    pace: f64,
    store: Store,
    sequence: u32,
    cues: Vec<Cue>,
    agents: Vec<Agent>,
    /// `true` when the goal was skipped instead of done.
    passed: BTreeMap<Goal, bool>,
    hint: Option<Goal>,
    hinted: Option<Goal>,
    coder: Coder,
    scout: Scout,
    rounds: u32,
    allowed: Option<bool>,
    question: Chapter,
    choice: &'static str,
    wrap: Chapter,
    out: Vec<Event>,
}

impl Practice {
    /// `pace` scales every pause: 1 reads well, a small number is for tests.
    pub fn new(directory: String, pace: f64) -> Self {
        Self {
            directory,
            pace,
            store: Store::default(),
            sequence: 0,
            cues: Vec::new(),
            agents: Vec::new(),
            passed: BTreeMap::new(),
            hint: None,
            hinted: None,
            coder: Coder::Lost,
            scout: Scout::Working,
            rounds: 0,
            allowed: None,
            question: Chapter::Ahead,
            choice: "Follow the system",
            wrap: Chapter::Ahead,
            out: Vec::new(),
        }
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// Everything the events so far add up to.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The made-up change, once the coder has made it.
    pub fn diff(&self) -> Vec<FileDiff> {
        if self.agent(CODER).is_some() && self.coder != Coder::Lost { vec![project::diff()] } else { Vec::new() }
    }

    /// When [`Self::tick`] next has something to do.
    pub fn due(&self) -> Option<Millis> {
        self.cues.iter().map(|cue| cue.at).min_by(f64::total_cmp)
    }

    /// Plays everything that is due.
    pub fn tick(&mut self, now: Millis) -> Vec<Event> {
        self.expect(now);
        self.play(now);
        std::mem::take(&mut self.out)
    }

    pub fn handle(&mut self, action: Action, now: Millis) -> Result<Vec<Event>, Refusal> {
        self.keep(action, now)?;
        Ok(std::mem::take(&mut self.out))
    }

    /// Like [`Self::handle`], but the events stay here until the next [`Self::tick`].
    pub(super) fn keep(&mut self, action: Action, now: Millis) -> Result<(), Refusal> {
        self.play(now);
        self.act(action, now)?;
        self.expect(now);
        self.play(now);
        Ok(())
    }

    pub fn lesson(&self) -> Lesson {
        let goal = self.goal();
        Lesson {
            goal,
            help: self.help(goal),
            session: match goal {
                Some(Goal::Steer) => self.agent(CODER).map(|agent| agent.id.clone()),
                Some(Goal::Stop) => self.agent(SCOUT).map(|agent| agent.id.clone()),
                Some(Goal::FollowUp) => self.lead(),
                _ => None,
            },
            done: self.passed.values().filter(|skipped| !**skipped).count(),
            skipped: self.passed.values().filter(|skipped| **skipped).count(),
        }
    }

    /// The session the lesson runs in, once the learner has started it.
    pub fn lead(&self) -> Option<Id> {
        self.agents.iter().find(|agent| agent.role == Role::Lead).map(|agent| agent.id.clone())
    }

    fn goal(&self) -> Option<Goal> {
        Goal::ALL.into_iter().find(|goal| !self.passed.contains_key(goal))
    }

    fn help(&self, goal: Option<Goal>) -> String {
        let idle = |id: &str| self.agent(id).is_some_and(|agent| !agent.running);
        let hinted = self.hinted.is_some() && self.hinted == goal;
        let text = match goal {
            None => return self.ending(),
            Some(Goal::Send) if hinted => {
                return format!("Write any task in the box and press Enter. For example: {EXAMPLE}.");
            }
            Some(Goal::Send) => {
                "Write any task in the message box and press Enter. The agents do the same small job whatever you ask."
            }
            Some(Goal::Open) if self.agent(CODER).is_none() && self.lead().is_some_and(|lead| idle(&lead)) => {
                "The lead is stopped. Send it a message and it goes on."
            }
            Some(Goal::Open) if self.agent(CODER).is_none() => {
                "The lead splits the work into two agents. Wait for their cards."
            }
            Some(Goal::Open) if hinted => "Press the card that says coder in the chat.",
            Some(Goal::Open) => "Two agents share the work. Press the coder's card in the chat to see what it does.",
            Some(Goal::Steer) if self.agent(CODER).is_some_and(|coder| coder.waiting.iter().any(|item| item.queue)) => {
                "Your message is queued until the coder finishes, and it will not finish by itself. Cancel it, turn Queue for after off and send it again."
            }
            Some(Goal::Steer) if idle(CODER) => {
                "The coder is stopped but still wrong. Send it a message that names src/theme.ts."
            }
            Some(Goal::Steer) if hinted => "Open the coder and send this: Wrong file, use src/theme.ts.",
            Some(Goal::Steer) => {
                "The coder is busy in src/login.ts, but the job is in src/theme.ts. Send it a message while it works."
            }
            Some(Goal::Permit) if self.store.permissions.is_empty() && idle(CODER) => {
                "The coder is stopped. Send it a message and it goes on."
            }
            Some(Goal::Permit) if self.store.permissions.is_empty() => {
                "The coder is in the right file now. It asks you before it runs a command."
            }
            Some(Goal::Permit) => {
                "The coder wants to run a command. Allow it once, or deny it with a reason. Both are fine here."
            }
            Some(Goal::Answer) if self.store.forms.is_empty() => "The lead is about to ask you something.",
            Some(Goal::Answer) => "The lead needs a decision. Pick an answer and press Submit.",
            Some(Goal::Stop) if hinted => "Open the scout and press Stop, or press Escape in the message box.",
            Some(Goal::Stop) => "The scout reads the same file again and again. Open it and stop it.",
            Some(Goal::FollowUp) if self.wrap != Chapter::Over => "The lead is writing down what happened.",
            Some(Goal::FollowUp) => "Read what the lead wrote, then send it one more message.",
        };
        text.to_owned()
    }

    fn ending(&self) -> String {
        let skipped = self.passed.values().filter(|skipped| **skipped).count();
        let done = Goal::ALL.len() - skipped;
        if skipped == 0 {
            return "You did all 7 steps. With real agents the same buttons do the same things.".to_owned();
        }
        format!("You did {done} of 7 steps and skipped {skipped}. Start again to try them, or leave.")
    }

    fn act(&mut self, action: Action, now: Millis) -> Result<(), Refusal> {
        match action {
            Action::Create(input) => {
                let id = format!("ses_practice_{}", self.next());
                self.create(&id, None, Role::Aside, input.title.as_deref().unwrap_or("Practice"), now);
            }
            Action::Prompt { session, text, queue } => self.prompt(&session, &text, queue, now)?,
            Action::CancelPrompt { session, item } => {
                let agent = self.known(&session)?;
                let before = agent.waiting.len();
                agent.waiting.retain(|waiting| waiting.item != item);
                if agent.waiting.len() == before {
                    return Err(Refusal::new(404, "The agent has already read that message."));
                }
                self.send("session.inbox.cancelled", json!({ "sessionID": session, "inboxID": item }), now);
            }
            Action::SetDelivery { session, item, queue } => {
                let agent = self.known(&session)?;
                let Some(waiting) = agent.waiting.iter_mut().find(|waiting| waiting.item == item) else {
                    return Err(Refusal::new(404, "The agent has already read that message."));
                };
                waiting.queue = queue;
                let delivery = if queue { "queue" } else { "steer" };
                let data = json!({ "sessionID": session, "inboxID": item, "delivery": delivery });
                self.send("session.inbox.delivery.changed", data, now);
                if !queue {
                    self.nudge(&session, now);
                }
            }
            Action::Interrupt { session } => {
                self.known(&session)?;
                self.interrupt(&session, now);
            }
            Action::Permission { request, reply, message } => {
                if !self.store.permissions.iter().any(|known| known.id == request) {
                    return Err(Refusal::missing("request"));
                }
                self.pass(Goal::Permit, false);
                self.permit(reply, message, now);
            }
            Action::Answer { form, answers } => {
                if !self.store.forms.iter().any(|known| known.id == form) {
                    return Err(Refusal::missing("question"));
                }
                self.choice = match answers.get("start").and_then(Value::as_str) {
                    Some("light") => "Light",
                    Some("dark") => "Dark",
                    Some("system") => "Follow the system",
                    _ => return Err(Refusal::new(400, "Pick one of the three answers.")),
                };
                self.pass(Goal::Answer, false);
                self.send("form.replied", json!({ "id": form, "answer": answers }), now);
                let text = format!(
                    "Your choice is \"{}\". I pass that on, and then I look at what the scout is doing.",
                    self.choice
                );
                self.answered(&text, now);
            }
            Action::CancelForm { form } => {
                if !self.store.forms.iter().any(|known| known.id == form) {
                    return Err(Refusal::missing("question"));
                }
                self.pass(Goal::Answer, true);
                self.drop_form(now);
                self.answered("No answer is fine too. I pick \"Follow the system\" and go on.", now);
            }
            Action::Rename { session, title } => {
                self.known(&session)?;
                self.send("session.renamed", json!({ "sessionID": session, "title": title }), now);
            }
            Action::Archive { session, archived } => {
                self.spare(&session)?;
                let kind = if archived { "session.archived" } else { "session.unarchived" };
                self.send(kind, json!({ "sessionID": session }), now);
            }
            Action::Delete { session } => {
                self.spare(&session)?;
                self.cues.retain(|cue| cue.session != session);
                self.agents.retain(|agent| agent.id != session);
                self.send("session.deleted", json!({ "sessionID": session }), now);
            }
            Action::Viewed { session } => {
                self.known(&session)?;
                self.send("session.viewed", json!({ "sessionID": session }), now);
            }
            Action::Opened { session } => {
                if [CODER, SCOUT].contains(&&*session) {
                    self.known(&session)?;
                    self.pass(Goal::Open, false);
                }
            }
            Action::Skip => self.skip(now),
        }
        Ok(())
    }

    fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| *agent.id == *id)
    }

    fn agent_mut(&mut self, id: &str) -> Option<&mut Agent> {
        self.agents.iter_mut().find(|agent| *agent.id == *id)
    }

    fn known(&mut self, id: &str) -> Result<&mut Agent, Refusal> {
        self.agent_mut(id).ok_or_else(|| Refusal::missing("session"))
    }

    /// Only sessions beside the lesson may go, or the learner could not finish it.
    fn spare(&mut self, id: &str) -> Result<(), Refusal> {
        if self.known(id)?.role == Role::Aside {
            return Ok(());
        }
        Err(Refusal::new(409, "The lesson runs in this session. Leave practice to drop it."))
    }

    /// Whether this session waits for an answer that only the learner can give.
    fn asking(&self, id: &str) -> bool {
        self.store.permissions.iter().any(|ask| *ask.session == *id)
            || self.store.forms.iter().any(|form| *form.session == *id)
    }

    fn pass(&mut self, goal: Goal, skipped: bool) {
        self.passed.entry(goal).or_insert(skipped);
    }

    fn next(&mut self) -> u32 {
        self.sequence += 1;
        self.sequence
    }

    fn send(&mut self, kind: &str, data: Value, at: Millis) {
        let event = Event {
            id: format!("evt_practice_{:05}", self.next()),
            kind: kind.to_owned(),
            created: at,
            data: Arc::new(data),
            location: Some(Location { directory: self.directory.clone() }),
        };
        self.store.apply(&event);
        self.out.push(event);
    }

    /// Puts something on the queue, `after` milliseconds of story from `now`.
    fn cue(&mut self, session: &str, after: f64, act: Act, now: Millis) {
        let order = self.next();
        // Never zero, so a loop in the story cannot turn into a loop in `play`.
        let at = now + (after * self.pace).max(1.0);
        self.cues.push(Cue { at, order, session: session.into(), act });
    }

    fn play(&mut self, now: Millis) {
        loop {
            let next = (0..self.cues.len()).filter(|&ix| self.cues[ix].at <= now).min_by(|&a, &b| {
                let (a, b) = (&self.cues[a], &self.cues[b]);
                a.at.total_cmp(&b.at).then(a.order.cmp(&b.order))
            });
            let Some(ix) = next else { return };
            let cue = self.cues.swap_remove(ix);
            self.perform(cue);
        }
    }

    fn perform(&mut self, cue: Cue) {
        let (id, at) = (cue.session, cue.at);
        match cue.act {
            Act::Send(kind, data) => self.send(&kind, data, at),
            Act::Settle => self.settle(&id, at),
            Act::Hold => {
                if let Some(agent) = self.agent_mut(&id) {
                    agent.holding = true;
                }
                // Something may have arrived while the script was still on its way here.
                self.nudge(&id, at);
            }
            Act::Spawn { role, message, call } => self.spawn(&id, role, &message, &call, at),
            Act::Begin => self.begin(&id, at),
            Act::AskPermission => self.ask_permission(&id, at),
            Act::AskForm => self.ask_form(&id, at),
            Act::CoderDone => {
                self.coder = Coder::Finished;
                self.settle(&id, at);
            }
            Act::WrapDone => {
                self.wrap = Chapter::Over;
                self.settle(&id, at);
            }
            Act::Hint(goal) => self.hinted = Some(goal),
        }
        self.expect(at);
    }

    /// Starts the clock for the hint of the current goal.
    fn expect(&mut self, now: Millis) {
        let goal = self.goal();
        if self.hint == goal {
            return;
        }
        self.hint = goal;
        self.cues.retain(|cue| !matches!(cue.act, Act::Hint(_)));
        if let Some(goal) = goal {
            self.cue("", HINT, Act::Hint(goal), now);
        }
    }

    fn create(&mut self, id: &str, parent: Option<&str>, role: Role, title: &str, now: Millis) {
        let id = Id::from(id);
        self.agents.push(Agent { id: id.clone(), role, running: false, holding: false, waiting: Vec::new() });
        let mut data = json!({
            "sessionID": id,
            "projectID": PROJECT,
            "location": { "directory": self.directory },
            "title": title,
            "agent": role.agent(),
            "model": project::model(),
        });
        if let Some(parent) = parent {
            data["parentID"] = parent.into();
        }
        self.send("session.created", data, now);
        self.store.set_messages(&id, Vec::new(), None);
    }

    fn prompt(&mut self, session: &Id, text: &str, queue: bool, now: Millis) -> Result<(), Refusal> {
        let no_lead = self.lead().is_none();
        let agent = self.known(session)?;
        if agent.role == Role::Aside && no_lead {
            agent.role = Role::Lead;
        }
        let role = agent.role;
        let item = format!("msg_practice_{:05}", self.next());
        let queue = queue && self.agent(session).is_some_and(|agent| agent.running);
        self.send(
            "session.inbox.enqueued",
            json!({
                "sessionID": session,
                "inboxID": item,
                "item": {
                    "type": "user",
                    "payload": { "text": text },
                    "delivery": if queue { "queue" } else { "steer" },
                },
            }),
            now,
        );
        self.pass(Goal::Send, false);
        if matches!(role, Role::Coder | Role::Scout) {
            self.pass(Goal::Open, false);
        }
        if let Some(agent) = self.agent_mut(session) {
            agent.waiting.push(Waiting { item, text: text.to_owned(), queue });
        }
        if !queue {
            self.wake(session, now);
        }
        Ok(())
    }

    /// Makes a session go on: starts a run when it has none, or ends the call it is held in.
    fn wake(&mut self, id: &str, now: Millis) {
        let Some(agent) = self.agent_mut(id) else { return };
        if agent.running {
            return self.nudge(id, now);
        }
        agent.running = true;
        self.send("session.execution.started", json!({ "sessionID": id }), now);
        self.cue(id, 120.0, Act::Settle, now);
    }

    fn nudge(&mut self, id: &str, now: Millis) {
        let quiet = !self.cues.iter().any(|cue| *cue.session == *id);
        let asking = self.asking(id);
        let own_turn = self.goes_on(id);
        let Some(agent) = self.agent(id) else { return };
        let heard = agent.waiting.iter().any(|item| !item.queue);
        if agent.holding && quiet && !asking && (heard || own_turn) {
            self.cue(id, 500.0, Act::Settle, now);
        }
    }

    /// Whether a held agent has something new to do without being told.
    fn goes_on(&self, id: &str) -> bool {
        match self.agent(id).map(|agent| agent.role) {
            Some(Role::Coder) => self.coder != Coder::Lost || self.passed.contains_key(&Goal::Steer),
            Some(Role::Scout) => {
                self.scout == Scout::Stopped || (self.scout == Scout::Circling && self.rounds < ROUNDS)
            }
            _ => false,
        }
    }

    /// The end of a script: messages first, then what the agent does by itself.
    fn settle(&mut self, id: &Id, now: Millis) {
        self.release(id, now);
        let Some(agent) = self.agent_mut(id) else { return };
        let role = agent.role;
        let (heard, later): (Vec<_>, Vec<_>) =
            std::mem::take(&mut agent.waiting).into_iter().partition(|item| !item.queue);
        agent.waiting = later;
        if !heard.is_empty() {
            for waiting in &heard {
                self.send("session.inbox.delivered", json!({ "sessionID": id, "inboxID": waiting.item }), now);
            }
            let text = heard.into_iter().map(|waiting| waiting.text).collect::<Vec<_>>().join("\n");
            return self.react(id, role, &text, now);
        }
        match role {
            Role::Lead if self.agent(CODER).is_none() => self.plan(id, now),
            Role::Coder if self.coder == Coder::Lost && self.passed.contains_key(&Goal::Steer) => {
                self.find(
                    id,
                    "I see it now: the colours are not in this file. The switch belongs in `src/theme.ts`.",
                    now,
                );
            }
            Role::Coder if self.coder == Coder::Lost => self.hold_wrong(id, now),
            Role::Coder if self.coder == Coder::Found => {
                let mut reel = Reel::new(self, id);
                reel.act(300.0, Act::AskPermission);
                self.roll(reel, now);
            }
            Role::Scout if self.scout == Scout::Working => self.hold_search(id, now),
            Role::Scout if self.scout == Scout::Circling => self.circle(id, now),
            _ => self.finish(id, now),
        }
    }

    /// Ends the call the session is held in.
    fn release(&mut self, id: &Id, now: Millis) {
        let Some(agent) = self.agent_mut(id) else { return };
        if !std::mem::take(&mut agent.holding) {
            return;
        }
        let output = match agent.role {
            Role::Coder => "No matches in src/login.ts.",
            _ => "12 colours.",
        };
        let Some((message, calls)) = self.open(id) else { return };
        for call in calls {
            self.send("session.tool.success", tool_end(id, &message, &call, output, json!({})), now);
        }
        self.end_step(id, &message, now);
    }

    fn end_step(&mut self, id: &Id, message: &str, now: Millis) {
        let data = json!({ "sessionID": id, "assistantMessageID": message, "finish": "stop", "files": [] });
        self.send("session.step.ended", data, now);
    }

    /// The assistant message being written, with its unfinished tool calls.
    fn open(&self, id: &str) -> Option<(String, Vec<String>)> {
        let messages = &self.store.transcript(id)?.messages;
        let (message, assistant) = messages.iter().rev().find_map(|message| match &message.body {
            MessageBody::Assistant(assistant) if message.time.completed.is_none() => Some((message, assistant)),
            _ => None,
        })?;
        let calls = assistant.content.iter().filter_map(|part| match part {
            Part::Tool(tool) if tool.state.is_live() => Some(tool.id.clone()),
            _ => None,
        });
        Some((message.id.to_string(), calls.collect()))
    }

    fn finish(&mut self, id: &Id, now: Millis) {
        self.send("session.execution.succeeded", json!({ "sessionID": id }), now);
        self.rest(id, now);
        self.advance(now);
    }

    /// The run is over. Messages that waited for this start the next one.
    fn rest(&mut self, id: &Id, now: Millis) {
        let Some(agent) = self.agent_mut(id) else { return };
        (agent.running, agent.holding) = (false, false);
        agent.waiting.iter_mut().for_each(|item| item.queue = false);
        if !agent.waiting.is_empty() {
            self.wake(id, now);
        }
    }

    /// Moves the story on once its conditions are met.
    fn advance(&mut self, now: Millis) {
        let Some(lead) = self.lead() else { return };
        if self.agent(CODER).is_none() || self.coder != Coder::Finished {
            return;
        }
        let free = self.agent(&lead).is_some_and(|agent| !agent.running);
        if self.question == Chapter::Ahead && self.passed.contains_key(&Goal::Answer) {
            self.question = Chapter::Over;
        }
        if self.question == Chapter::Ahead && free {
            self.question = Chapter::Open;
            self.report(&lead, "The coder finished", "The coder finished its part.", now);
            let mut reel = Reel::new(self, &lead);
            reel.step();
            reel.say("The coder is done. One decision is yours, because it changes what people see first.");
            reel.act(300.0, Act::AskForm);
            return self.roll(reel, now);
        }
        if self.question == Chapter::Over && self.scout == Scout::Working {
            self.scout = Scout::Circling;
            // A lead stopped halfway through its plan never started the scout.
            if self.agent(SCOUT).is_none() {
                self.start(&lead, Role::Scout, now);
            }
            self.nudge(SCOUT, now);
        }
        if self.question == Chapter::Over && self.scout == Scout::Stopped && self.wrap == Chapter::Ahead && free {
            self.wrap = Chapter::Open;
            self.report(&lead, "The scout stopped", "The scout stopped.", now);
            let text = self.summary();
            let mut reel = Reel::new(self, &lead);
            reel.step();
            reel.say(&text);
            reel.end(&[]);
            reel.act(200.0, Act::WrapDone);
            self.roll(reel, now);
        }
    }

    /// The lead wakes up by itself when one of its agents has news.
    fn report(&mut self, lead: &Id, title: &str, text: &str, now: Millis) {
        self.send("session.synthetic", json!({ "sessionID": lead, "text": text, "description": title }), now);
        if let Some(agent) = self.agent_mut(lead) {
            agent.running = true;
        }
        self.send("session.execution.started", json!({ "sessionID": lead }), now);
    }

    fn interrupt(&mut self, id: &Id, now: Millis) {
        let Some(agent) = self.agent(id) else { return };
        if !agent.running {
            return;
        }
        let role = agent.role;
        self.cues.retain(|cue| cue.session != *id);
        if self.store.permissions.iter().any(|ask| ask.session == *id) {
            self.send(
                "permission.replied",
                json!({ "sessionID": id, "requestID": PERMISSION, "reply": "reject" }),
                now,
            );
            self.pass(Goal::Permit, true);
        }
        if self.store.forms.iter().any(|form| form.session == *id) {
            self.drop_form(now);
        }
        if let Some((message, calls)) = self.open(id) {
            for call in calls {
                let error = json!({ "type": "aborted", "message": "You stopped the agent." });
                let mut data = tool_end(id, &message, &call, "", json!({}));
                data["error"] = error;
                self.send("session.tool.failed", data, now);
            }
            let error = json!({ "type": "aborted", "message": "You stopped the agent." });
            let data = json!({ "sessionID": id, "assistantMessageID": message, "error": error });
            self.send("session.step.failed", data, now);
        }
        self.send("session.execution.interrupted", json!({ "sessionID": id, "reason": "user" }), now);
        match role {
            Role::Lead => {
                // Asking the same thing again right after a stop would feel like the button is broken.
                if self.question == Chapter::Open {
                    self.question = Chapter::Over;
                    self.pass(Goal::Answer, true);
                }
                if self.wrap == Chapter::Open {
                    self.wrap = Chapter::Over;
                }
            }
            Role::Coder if self.passed.contains_key(&Goal::Permit) && self.coder == Coder::Found => {
                self.coder = Coder::Finished;
            }
            Role::Scout => {
                self.scout = Scout::Stopped;
                self.pass(Goal::Stop, false);
            }
            _ => {}
        }
        self.rest(id, now);
        self.advance(now);
    }

    fn skip(&mut self, now: Millis) {
        let Some(goal) = self.goal() else { return };
        self.pass(goal, true);
        match goal {
            Goal::Send => {
                let id = format!("ses_practice_{}", self.next());
                self.create(&id, None, Role::Aside, "Practice", now);
                // The session was just made, so it is there to take the message.
                let _ = self.prompt(&id.as_str().into(), EXAMPLE, false, now);
            }
            Goal::Open => {
                if self.agent(CODER).is_none()
                    && let Some(lead) = self.lead()
                {
                    self.wake(&lead, now);
                }
            }
            Goal::Steer => self.wake(CODER, now),
            Goal::Permit if self.asking(CODER) => self.permit(PermissionReply::Reject, None, now),
            Goal::Permit if self.coder != Coder::Finished => self.wake(CODER, now),
            Goal::Answer if !self.store.forms.is_empty() => {
                self.drop_form(now);
                self.answered("No answer is fine too. I pick \"Follow the system\" and go on.", now);
            }
            Goal::Stop if self.scout != Scout::Stopped => {
                self.scout = Scout::Stopped;
                self.wake(SCOUT, now);
            }
            _ => {}
        }
        self.advance(now);
    }

    fn react(&mut self, id: &Id, role: Role, text: &str, now: Millis) {
        if self.wrap == Chapter::Over {
            self.pass(Goal::FollowUp, false);
        }
        match role {
            Role::Lead if self.agent(CODER).is_none() => return self.plan(id, now),
            Role::Coder if self.coder == Coder::Lost && corrects(text) => {
                self.pass(Goal::Steer, false);
                return self.find(
                    id,
                    "You are right, that was the wrong file. The switch belongs in `src/theme.ts`.",
                    now,
                );
            }
            _ => {}
        }
        let answer = self.answer(role, text);
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.say(&answer);
        reel.end(&[]);
        reel.act(200.0, Act::Settle);
        self.roll(reel, now);
    }

    fn answer(&self, role: Role, text: &str) -> String {
        const SCRIPTED: &str = "I am scripted, so I only know a few sentences.";
        match role {
            Role::Aside => {
                "I am scripted, and the lesson runs in your first session. Open that one in the list on the left."
                    .into()
            }
            Role::Lead if self.wrap == Chapter::Over => format!(
                "Got it: \"{}\" A real lead would start on that now. {SCRIPTED} That is the end of the practice.",
                quote(text)
            ),
            Role::Lead if self.coder == Coder::Lost && corrects(text) => {
                format!("{SCRIPTED} I cannot pass that on. Open the coder and write it there, and it reads it at once.")
            }
            Role::Lead => format!("{SCRIPTED} The bar at the bottom of the window says what to try next."),
            Role::Coder if self.coder == Coder::Lost => {
                format!(
                    "{SCRIPTED} I am still in `src/login.ts` and look for the colours there. Tell me if that is the wrong file."
                )
            }
            Role::Coder if self.coder == Coder::Finished => format!("{SCRIPTED} My part is finished."),
            Role::Coder => format!("{SCRIPTED} I go on with `src/theme.ts`."),
            Role::Scout if self.scout == Scout::Stopped => format!("{SCRIPTED} You stopped me, so I leave it there."),
            Role::Scout => {
                format!("{SCRIPTED} I read your message and still count the same colours. Stop ends my run.")
            }
        }
    }

    fn plan(&mut self, id: &Id, now: Millis) {
        if self.store.session(id).is_some_and(|session| session.info.title.as_deref() == Some("Practice")) {
            let data = json!({ "sessionID": id, "title": "Practice: light and dark switch" });
            self.send("session.renamed", data, now);
        }
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.think(
            "This is a practice session. Two agents can share the job: one changes the code, one lists the colours.",
        );
        reel.say("This is practice, and I am scripted. Whatever you ask, we add a light and dark switch to a made-up notes app. I give the work to two agents.");
        reel.spawn(Role::Coder, json!({ "agent": "coder", "description": "Add the light and dark switch" }));
        reel.spawn(Role::Scout, json!({ "agent": "scout", "description": "List every colour the app uses" }));
        reel.say("Both are at work. Open the coder and see what it is doing.");
        reel.end(&[]);
        reel.act(200.0, Act::Settle);
        self.roll(reel, now);
    }

    fn spawn(&mut self, lead: &Id, role: Role, message: &str, call: &str, now: Millis) {
        let id = self.start(lead, role, now);
        let metadata = json!({ "sessionID": id, "agent": role.agent() });
        self.send("session.tool.success", tool_end(lead, message, call, "Started.", metadata), now);
    }

    fn start(&mut self, lead: &Id, role: Role, now: Millis) -> &'static str {
        let (id, title) = match role {
            Role::Coder => (CODER, "Add the light and dark switch"),
            _ => (SCOUT, "List every colour the app uses"),
        };
        if self.agent(id).is_none() {
            self.create(id, Some(lead), role, title, now);
            self.cue(id, 700.0, Act::Begin, now);
        }
        id
    }

    fn begin(&mut self, id: &Id, now: Millis) {
        let Some(agent) = self.agent_mut(id) else { return };
        let (role, early) = (agent.role, agent.running);
        let brief = match role {
            Role::Coder => {
                "Add a light and dark switch to the notes app. The colours come from src/theme.ts. Run the theme tests when you are done."
            }
            _ => "List every colour the notes app uses. They are in src/colors.ts.",
        };
        self.send(
            "session.synthetic",
            json!({ "sessionID": id, "text": brief, "description": "Task from the lead" }),
            now,
        );
        // The learner was faster than the script and already wrote to it.
        if early {
            return self.nudge(id, now);
        }
        agent_running(self.agent_mut(id));
        self.send("session.execution.started", json!({ "sessionID": id }), now);
        let mut reel = Reel::new(self, id);
        reel.step();
        if role == Role::Coder {
            reel.tool(
                "read",
                json!({ "path": WRONG }),
                "export function login(name: string) { ... }",
                json!({}),
                700.0,
            );
            reel.say("People see this app first when they sign in, so I add the switch in `src/login.ts`. I look for the colours there.");
        } else {
            reel.tool("read", json!({ "path": COLORS }), "12 colours, 6 for light and 6 for dark.", json!({}), 900.0);
            reel.say("I count 12 colours. I check the rest of the app too.");
        }
        reel.end(&[]);
        reel.act(200.0, Act::Settle);
        self.roll(reel, now);
    }

    /// The coder stays in this search until the learner steers it.
    fn hold_wrong(&mut self, id: &Id, now: Millis) {
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.call("grep", json!({ "pattern": "colours in src/login.ts", "path": WRONG }));
        reel.act(10.0, Act::Hold);
        self.roll(reel, now);
    }

    fn hold_search(&mut self, id: &Id, now: Millis) {
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.call("grep", json!({ "pattern": "#[0-9a-f]{6}", "path": "src" }));
        reel.act(10.0, Act::Hold);
        self.roll(reel, now);
    }

    fn circle(&mut self, id: &Id, now: Millis) {
        const DOUBTS: [&str; 3] = [
            "Did I count twelve? I read `src/colors.ts` once more to be sure.",
            "Twelve again. I may have missed one, so I start over.",
            "Still twelve. One more look cannot hurt.",
        ];
        if self.rounds >= ROUNDS {
            return self.hold_search(id, now);
        }
        let doubt = DOUBTS[self.rounds as usize % DOUBTS.len()];
        self.rounds += 1;
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.say(doubt);
        reel.tool("read", json!({ "path": COLORS }), "12 colours, 6 for light and 6 for dark.", json!({}), 1_400.0);
        reel.end(&[]);
        reel.act(1_200.0, Act::Settle);
        self.roll(reel, now);
    }

    fn find(&mut self, id: &Id, opening: &str, now: Millis) {
        self.coder = Coder::Found;
        let diff = project::diff();
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.say(opening);
        reel.tool("read", json!({ "path": RIGHT }), "export function theme() { return light; }", json!({}), 800.0);
        let metadata =
            json!({ "path": RIGHT, "additions": diff.additions, "deletions": diff.deletions, "diff": diff.patch });
        reel.tool("edit", json!({ "path": RIGHT }), "Changed src/theme.ts.", metadata, 1_100.0);
        reel.end(&[RIGHT]);
        reel.push(20.0, "filesystem.changed", json!({ "file": RIGHT, "event": "change" }));
        reel.act(300.0, Act::AskPermission);
        self.roll(reel, now);
    }

    fn ask_permission(&mut self, id: &Id, now: Millis) {
        if self.passed.contains_key(&Goal::Permit) {
            let mut reel = Reel::new(self, id);
            reel.step();
            reel.say("The switch is in `src/theme.ts`. I leave the tests to you, so nothing was run.");
            reel.end(&[]);
            reel.act(200.0, Act::CoderDone);
            return self.roll(reel, now);
        }
        let mut reel = Reel::new(self, id);
        reel.step();
        reel.say("The switch is in `src/theme.ts`. I want to run its tests.");
        reel.call("shell", json!({ "command": COMMAND }));
        reel.push(
            60.0,
            "permission.asked",
            json!({
                "id": PERMISSION,
                "sessionID": id,
                "action": "shell.execute",
                "resources": [COMMAND],
                "save": ["npm test*"],
                "metadata": { "command": COMMAND, "cwd": self.directory },
                "message": "Practice: the answer is scripted and nothing runs on your computer.",
            }),
        );
        self.roll(reel, now);
    }

    fn permit(&mut self, reply: PermissionReply, reason: Option<String>, now: Millis) {
        let id = Id::from(CODER);
        self.send("permission.replied", json!({ "sessionID": id, "requestID": PERMISSION, "reply": reply }), now);
        let Some((message, calls)) = self.open(&id) else { return };
        let allowed = reply != PermissionReply::Reject;
        self.allowed = Some(allowed);
        let mut reel = Reel::new(self, &id);
        for call in calls {
            if allowed {
                let data = tool_end(&id, &message, &call, "3 passed, 0 failed (scripted output)", json!({ "exit": 0 }));
                reel.push(1_500.0, "session.tool.success", data);
            } else {
                let mut data = tool_end(&id, &message, &call, "", json!({}));
                let said = reason.as_deref().map_or("You did not allow this command.".to_owned(), quote);
                data["error"] = json!({ "type": "permission.rejected", "message": said });
                reel.push(100.0, "session.tool.failed", data);
            }
        }
        let text = match (reply, reason) {
            (PermissionReply::Once, _) => "The tests pass. That was for one time only: I would ask again before the next command. My part is done.".to_owned(),
            (PermissionReply::Always, _) => "The tests pass. With real agents I would not ask again for commands like this one, so pick Always with care. My part is done.".to_owned(),
            (PermissionReply::Reject, Some(reason)) => {
                format!("You said no, because: \"{}\" So I did not run it, and I say in my report that the change is not tested. My part is done.", quote(&reason))
            }
            (PermissionReply::Reject, None) => "You said no, so I did not run it. The change is there but not tested. My part is done.".to_owned(),
        };
        reel.continue_with(message, 1);
        reel.say(&text);
        reel.end(&[]);
        reel.act(200.0, Act::CoderDone);
        self.roll(reel, now);
    }

    fn ask_form(&mut self, id: &Id, now: Millis) {
        if self.passed.contains_key(&Goal::Answer) {
            return self.answered("You skipped the question, so I pick \"Follow the system\" and go on.", now);
        }
        let message = self.open(id).map(|(message, _)| message).unwrap_or_default();
        let mut reel = Reel::new(self, id);
        reel.continue_with(message, 1);
        reel.call("question", json!({ "title": "How should the app start?" }));
        let option =
            |value: &str, label: &str, about: &str| json!({ "value": value, "label": label, "description": about });
        reel.push(
            60.0,
            "form.created",
            json!({ "form": {
                "id": FORM,
                "sessionID": id,
                "title": "How should the app start?",
                "fields": [{
                    "key": "start",
                    "type": "string",
                    "title": "The first time someone opens it",
                    "required": true,
                    "options": [
                        option("system", "Follow the system", "Light or dark, like the rest of the computer"),
                        option("light", "Light", "Always light until someone changes it"),
                        option("dark", "Dark", "Always dark until someone changes it"),
                    ],
                }],
            } }),
        );
        self.roll(reel, now);
    }

    fn drop_form(&mut self, now: Millis) {
        self.send("form.cancelled", json!({ "id": FORM }), now);
    }

    fn answered(&mut self, text: &str, now: Millis) {
        self.question = Chapter::Over;
        let Some(lead) = self.lead() else { return };
        let Some((message, calls)) = self.open(&lead) else { return };
        for call in calls {
            self.send("session.tool.success", tool_end(&lead, &message, &call, self.choice, json!({})), now);
        }
        let mut reel = Reel::new(self, &lead);
        reel.continue_with(message, 1);
        reel.say(text);
        reel.end(&[]);
        reel.act(200.0, Act::Settle);
        self.roll(reel, now);
    }

    fn summary(&self) -> String {
        let steered = if self.passed.get(&Goal::Steer) == Some(&false) {
            "The coder began in the wrong file and moved to `src/theme.ts` after your message."
        } else {
            "The coder began in the wrong file and found `src/theme.ts` by itself."
        };
        let tested = match self.allowed {
            Some(true) => "You let it run the tests, and they passed.",
            _ => "The tests were not run.",
        };
        let stopped = if self.passed.get(&Goal::Stop) == Some(&false) {
            "You stopped the scout, which kept reading one file."
        } else {
            "The scout kept reading one file and then stopped."
        };
        format!(
            "Here is what happened:\n\n- {steered}\n- {tested}\n- The app starts with: {}.\n- {stopped}\n\nNone of it was real: no model ran and no file changed.",
            self.choice
        )
    }

    fn roll(&mut self, reel: Reel, now: Millis) {
        for (after, act) in reel.cues {
            self.cue(&reel.session, after, act, now);
        }
    }
}

fn agent_running(agent: Option<&mut Agent>) {
    if let Some(agent) = agent {
        agent.running = true;
    }
}

fn tool_end(session: &str, message: &str, call: &str, output: &str, metadata: Value) -> Value {
    json!({
        "sessionID": session,
        "assistantMessageID": message,
        "id": call,
        "content": [{ "type": "text", "text": output }],
        "metadata": metadata,
    })
}

/// Whether a message tells the coder it is in the wrong place.
fn corrects(text: &str) -> bool {
    let text = text.to_lowercase();
    ["theme", "wrong", "stop", "not login", "instead", "other file", "different file"]
        .iter()
        .any(|word| text.contains(word))
}

fn quote(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= QUOTE {
        return line;
    }
    line.chars().take(QUOTE).chain("...".chars()).collect()
}

/// One stretch of an agent's script, written front to back in story time.
struct Reel {
    session: Id,
    agent: &'static str,
    message: String,
    /// Keeps ids unique across reels.
    stamp: u32,
    calls: u32,
    texts: u32,
    thoughts: u32,
    at: f64,
    cues: Vec<(f64, Act)>,
}

impl Reel {
    fn new(practice: &mut Practice, session: &Id) -> Self {
        let agent = practice.agent(session).map_or("lead", |agent| agent.role.agent());
        let stamp = practice.next();
        Self {
            session: session.clone(),
            agent,
            message: format!("msg_practice_{stamp:05}"),
            stamp,
            calls: 0,
            texts: 0,
            thoughts: 0,
            at: 0.0,
            cues: Vec::new(),
        }
    }

    /// Writes on in a message that already holds `texts` pieces of text.
    fn continue_with(&mut self, message: String, texts: u32) {
        self.message = message;
        self.texts = texts;
    }

    fn act(&mut self, after: f64, act: Act) {
        self.at += after;
        self.cues.push((self.at, act));
    }

    fn push(&mut self, after: f64, kind: &str, data: Value) {
        self.act(after, Act::Send(kind.to_owned(), data));
    }

    /// An event inside the current assistant message.
    fn part(&mut self, after: f64, kind: &str, mut data: Value) {
        data["sessionID"] = json!(self.session);
        data["assistantMessageID"] = json!(self.message);
        self.push(after, &format!("session.{kind}"), data);
    }

    fn step(&mut self) {
        let model = json!({ "id": MODEL, "providerID": project::PROVIDER });
        self.part(250.0, "step.started", json!({ "agent": self.agent, "model": model }));
    }

    fn end(&mut self, files: &[&str]) {
        self.part(100.0, "step.ended", json!({ "finish": "stop", "files": files }));
    }

    fn think(&mut self, text: &str) {
        let ordinal = self.thoughts;
        self.thoughts += 1;
        self.write("reasoning", ordinal, text);
    }

    fn say(&mut self, text: &str) {
        let ordinal = self.texts;
        self.texts += 1;
        self.write("text", ordinal, text);
    }

    fn write(&mut self, kind: &str, ordinal: u32, text: &str) {
        self.part(250.0, &format!("{kind}.started"), json!({ "ordinal": ordinal }));
        let words: Vec<&str> = text.split_inclusive(' ').collect();
        for chunk in words.chunks(3) {
            self.part(60.0, &format!("{kind}.delta"), json!({ "ordinal": ordinal, "delta": chunk.concat() }));
        }
        self.part(40.0, &format!("{kind}.ended"), json!({ "ordinal": ordinal, "text": text }));
    }

    /// Starts a tool call and leaves it running.
    fn call(&mut self, name: &str, input: Value) -> String {
        self.calls += 1;
        let id = format!("call_practice_{:05}_{}", self.stamp, self.calls);
        self.part(250.0, "tool.input.started", json!({ "id": id, "name": name }));
        self.part(120.0, "tool.input.ended", json!({ "id": id, "text": input.to_string() }));
        self.part(30.0, "tool.called", json!({ "id": id, "input": input }));
        id
    }

    fn tool(&mut self, name: &str, input: Value, output: &str, metadata: Value, lasts: f64) {
        let id = self.call(name, input);
        let data = tool_end(&self.session, &self.message, &id, output, metadata);
        self.push(lasts, "session.tool.success", data);
    }

    fn spawn(&mut self, role: Role, input: Value) {
        let call = self.call("task", input);
        let message = self.message.clone();
        self.act(500.0, Act::Spawn { role, message, call });
    }
}
