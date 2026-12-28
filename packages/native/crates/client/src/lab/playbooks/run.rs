//! One run of a playbook: a state machine that is told what happened and answers with what to do.
//!
//! [`Run::observe`] turns the store into inputs, [`Run::on`] is the machine. Neither knows the time
//! or sends anything: the caller passes the clock and carries out the effects.

use rustc_hash::{FxHashMap, FxHashSet};

use super::trace::{self, Outcome, Round, Verdict};
use super::{Check, OnFail, Playbook, Record, StepRecord};
use crate::{Id, MessageBody, Millis, RunState, Store};

/// How long a sent prompt may stay without an answer before the user is told.
const SILENT_AFTER: Millis = 20_000.0;
/// Clocks of the app and the service may differ a little.
const SKEW: Millis = 2_000.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// The session is idle, so a prompt that is due can go.
    Free,
    /// The agent started on the prompt.
    Started,
    /// The agent finished it.
    Idle(Round),
    Failed(String),
    Interrupted,
    /// The agent waits for a permission or an answer, or no longer does.
    Question(bool),
    /// A message that is not from the playbook arrived in the session.
    Typed,
    /// Answers `Effect::Verify` with the same ticket.
    Checked {
        ticket: u32,
        gate: usize,
        verdict: Verdict,
    },
    /// Dollars since the run began.
    Spent(f64),
    Tick,
    Pause,
    Resume,
    Skip,
    Stop,
    Answer {
        yes: bool,
        note: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Send(String),
    Verify {
        ticket: u32,
        gate: usize,
        check: Check,
    },
    Interrupt,
    Hold(Hold),
    /// The run waits for the user's answer to this question.
    Ask(String),
    Finish(End),
}

/// Why the run waits for the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Hold {
    Paused,
    Question,
    Typed,
    Interrupted,
    Failed(String),
    Silent,
    Unchecked(String),
}

impl Hold {
    pub fn says(&self) -> String {
        match self {
            Self::Paused => "Paused. The agent may finish its answer, but no new prompt goes out.".into(),
            Self::Question => "The agent is waiting for your answer in the chat. The run goes on after it.".into(),
            Self::Typed => "Someone else wrote in this session, so the run paused.".into(),
            Self::Interrupted => "The agent was stopped in the middle of this step.".into(),
            Self::Failed(why) => format!("The agent failed: {why}"),
            Self::Silent => "The agent has not started on the prompt.".into(),
            Self::Unchecked(why) => format!("A check could not run: {why}"),
        }
    }

    /// What going on does, as a button.
    pub fn resume(&self) -> &'static str {
        match self {
            Self::Interrupted | Self::Failed(_) | Self::Silent => "Send step again",
            Self::Unchecked(_) => "Check again",
            Self::Paused | Self::Question | Self::Typed => "Resume",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Finished,
    Failed(String),
    Limit(String),
    Stopped,
}

impl End {
    pub fn says(&self) -> String {
        match self {
            Self::Finished => "Every step is done.".into(),
            Self::Failed(why) | Self::Limit(why) => why.clone(),
            Self::Stopped => "You stopped it.".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// The next prompt goes out when the session is idle. The note says why a step comes again.
    Due {
        note: Option<String>,
    },
    Sent {
        at: Millis,
    },
    Working,
    Checking,
    Asking,
    Over(End),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Waiting,
    Active,
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub status: Status,
    /// Prompts sent for this step, over all its returns.
    pub tries: u32,
    /// Retries since the step was last entered.
    retries: u32,
    /// One slot a check, filled as the answers arrive.
    pub gates: Vec<Option<Verdict>>,
    pub spent: f64,
    pub elapsed: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Running time when it happened.
    pub at: Millis,
    pub step: usize,
    pub text: String,
    pub bad: bool,
}

pub struct Run {
    /// With its variables filled in.
    pub book: Playbook,
    pub session: Id,
    pub folder: String,
    pub started: Millis,
    pub phase: Phase,
    pub held: Option<Hold>,
    pub step: usize,
    pub nodes: Vec<Node>,
    pub rounds: u32,
    /// Time spent running, without the time it waited for the user.
    pub elapsed: Millis,
    pub spent: f64,
    pub log: Vec<Line>,
    clock: Millis,
    free: bool,
    arrived: Option<Round>,
    edited: bool,
    /// How the last round failed, to notice a loop that gets nowhere.
    failure: Option<String>,
    sent: String,
    prompt: Option<Id>,
    step_prompt: Option<Id>,
    seen: FxHashSet<Id>,
    costs: FxHashMap<Id, f64>,
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The failure without its numbers, since timings and counts differ from run to run.
fn signature(text: &str) -> String {
    squeeze(&text.chars().filter(|c| !c.is_ascii_digit()).collect::<String>())
}

impl Run {
    /// `book` has its variables filled in and no [`Playbook::problem`].
    pub fn new(book: Playbook, session: Id, store: &Store, folder: String, now: Millis) -> Self {
        let nodes = book.steps.iter().map(|step| Node { gates: vec![None; step.checks.len()], ..Default::default() });
        let mut run = Self {
            nodes: nodes.collect(),
            book,
            folder,
            started: now,
            phase: Phase::Due { note: None },
            held: None,
            step: 0,
            rounds: 0,
            elapsed: 0.0,
            spent: 0.0,
            log: Vec::new(),
            clock: now,
            free: false,
            arrived: None,
            edited: false,
            failure: None,
            sent: String::new(),
            prompt: None,
            step_prompt: None,
            seen: FxHashSet::default(),
            costs: trace::family(store, &session)
                .into_iter()
                .filter_map(|id| Some((id.clone(), store.session(&id)?.info.cost)))
                .collect(),
            session,
        };
        run.seen = run.messages(store).map(|(id, ..)| id.clone()).collect();
        run
    }

    pub fn over(&self) -> Option<&End> {
        match &self.phase {
            Phase::Over(end) => Some(end),
            _ => None,
        }
    }

    /// Whether time and money count right now.
    pub fn is_running(&self) -> bool {
        self.held.is_none() && !matches!(self.phase, Phase::Over(_) | Phase::Asking)
    }

    pub fn needs_user(&self) -> bool {
        self.held.is_some() || self.phase == Phase::Asking
    }

    /// Every user message and waiting message in the session.
    fn messages<'a>(&self, store: &'a Store) -> impl Iterator<Item = (&'a Id, &'a str, Millis)> + use<'a> {
        let sent = store.transcript(&self.session).into_iter().flat_map(|known| &known.messages);
        let sent = sent.filter_map(|message| match &message.body {
            MessageBody::User { text, .. } => Some((&message.id, text.as_str(), message.time.created)),
            _ => None,
        });
        let waiting = store.inbox.get(&self.session).into_iter().flatten().filter(|item| item.kind == "user");
        sent.chain(waiting.map(|item| (&item.id, item.text(), f64::MAX)))
    }

    /// Reads the store after a change and plays what it means.
    pub fn observe(&mut self, store: &Store, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.over().is_some() {
            return effects;
        }
        let Some(session) = store.session(&self.session) else {
            return self.finish(End::Failed("The session was deleted.".into()));
        };
        let (live, state) = (session.run.is_live(), session.run);

        let fresh: Vec<_> = self.messages(store).filter(|(id, ..)| !self.seen.contains(*id)).collect();
        let mut typed = false;
        for (id, text, at) in fresh {
            if self.prompt.is_none() && !self.sent.is_empty() && squeeze(text) == squeeze(&self.sent) {
                self.prompt = Some(id.clone());
                self.step_prompt.get_or_insert_with(|| id.clone());
            } else {
                typed |= at >= self.started - SKEW;
            }
            self.seen.insert(id.clone());
        }
        if typed {
            effects.extend(self.on(Input::Typed, now));
        }

        let family = trace::family(store, &self.session);
        let asks = store.permissions.iter().any(|ask| family.contains(&ask.session))
            || store.forms.iter().any(|form| family.contains(&form.session));
        if asks != (self.held == Some(Hold::Question)) && (asks || self.held.is_some()) {
            effects.extend(self.on(Input::Question(asks), now));
        }

        let spent = family.iter().map(|id| self.cost_of(store, id)).sum();
        if spent > self.spent {
            effects.extend(self.on(Input::Spent(spent), now));
        }

        match self.phase {
            Phase::Due { .. } if !live => effects.extend(self.on(Input::Free, now)),
            Phase::Due { .. } => self.free = false,
            Phase::Sent { .. } if live => effects.extend(self.on(Input::Started, now)),
            Phase::Sent { .. } if self.answered(store) => effects.extend(self.ended(store, state, now)),
            Phase::Working if !live && self.arrived.is_none() => effects.extend(self.ended(store, state, now)),
            _ => {}
        }
        // The answer that just arrived may have made the next prompt due.
        if matches!(self.phase, Phase::Due { .. }) && self.held.is_none() && !live && !self.free {
            effects.extend(self.on(Input::Free, now));
        }
        effects
    }

    /// The agent can finish between two looks, which only the transcript shows then.
    fn answered(&self, store: &Store) -> bool {
        let place = self.prompt.as_ref().and_then(|id| store.transcript(&self.session)?.position(id));
        place.is_some_and(|at| {
            let after = store.transcript(&self.session).map_or(&[][..], |known| &known.messages[at + 1..]);
            after.iter().any(|message| matches!(message.body, MessageBody::Idle { .. }))
        })
    }

    fn ended(&mut self, store: &Store, state: RunState, now: Millis) -> Vec<Effect> {
        match state {
            RunState::Failed => {
                let messages = store.transcript(&self.session).map_or(&[][..], |known| &known.messages);
                let why = messages.iter().rev().find_map(|message| match &message.body {
                    MessageBody::Idle { error: Some(error), .. } => Some(error.message.clone()),
                    MessageBody::Assistant(assistant) => assistant.error.as_ref().map(|error| error.message.clone()),
                    _ => None,
                });
                self.on(Input::Failed(why.unwrap_or_else(|| "the service gave no reason.".into())), now)
            }
            RunState::Interrupted => self.on(Input::Interrupted, now),
            _ => {
                let prompt = self.prompt.clone().unwrap_or_default();
                let step = self.step_prompt.clone().unwrap_or_else(|| prompt.clone());
                let round = trace::round(store, &self.session, &prompt, &step, &self.folder);
                self.on(Input::Idle(round), now)
            }
        }
    }

    /// The service updates a session's total and the cost of each answer at different moments.
    fn cost_of(&self, store: &Store, id: &Id) -> f64 {
        let total = store.session(id).map_or(0.0, |session| session.info.cost);
        let answers = store.transcript(id).into_iter().flat_map(|known| &known.messages);
        let answers: f64 = answers
            .filter(|message| message.time.created >= self.started)
            .filter_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => assistant.cost,
                _ => None,
            })
            .sum();
        (total - self.costs.get(id).copied().unwrap_or_default()).max(answers)
    }

    pub fn on(&mut self, input: Input, now: Millis) -> Vec<Effect> {
        if self.over().is_some() {
            return Vec::new();
        }
        let passed = (now - self.clock).max(0.0);
        self.clock = now;
        if self.is_running() {
            self.elapsed += passed;
            self.nodes[self.step].elapsed += passed;
        }
        let mut effects = match input {
            Input::Tick => match self.phase {
                Phase::Sent { at } if self.held.is_none() && now - at > SILENT_AFTER => self.hold(Hold::Silent),
                _ => Vec::new(),
            },
            Input::Free => {
                self.free = true;
                Vec::new()
            }
            Input::Started => {
                if matches!(self.phase, Phase::Sent { .. }) {
                    self.phase = Phase::Working;
                    if self.held == Some(Hold::Silent) {
                        self.held = None;
                    }
                }
                Vec::new()
            }
            Input::Idle(round) => {
                if matches!(self.phase, Phase::Sent { .. } | Phase::Working) {
                    self.arrived = Some(round);
                }
                Vec::new()
            }
            Input::Failed(why) if matches!(self.phase, Phase::Sent { .. } | Phase::Working) => {
                self.phase = Phase::Due { note: None };
                self.hold(Hold::Failed(why))
            }
            Input::Interrupted if matches!(self.phase, Phase::Sent { .. } | Phase::Working) => {
                self.phase = Phase::Due { note: None };
                self.hold(Hold::Interrupted)
            }
            Input::Failed(_) | Input::Interrupted => Vec::new(),
            Input::Question(true) if self.held.is_none() => self.hold(Hold::Question),
            Input::Question(false) if self.held == Some(Hold::Question) => {
                self.held = None;
                Vec::new()
            }
            Input::Question(_) => Vec::new(),
            Input::Typed => self.hold(Hold::Typed),
            Input::Checked { ticket, gate, verdict } => {
                if ticket == self.rounds
                    && self.phase == Phase::Checking
                    && let Some(slot) = self.nodes[self.step].gates.get_mut(gate)
                {
                    *slot = Some(verdict);
                }
                Vec::new()
            }
            Input::Spent(dollars) => {
                self.nodes[self.step].spent += (dollars - self.spent).max(0.0);
                self.spent = dollars.max(self.spent);
                Vec::new()
            }
            Input::Pause if self.held.is_none() => self.hold(Hold::Paused),
            Input::Pause => Vec::new(),
            Input::Resume => self.resume(now),
            Input::Skip => self.skip(),
            Input::Stop => self.finish(End::Stopped),
            Input::Answer { yes, note } if self.phase == Phase::Asking => self.answer(yes, &note),
            Input::Answer { .. } => Vec::new(),
        };
        effects.extend(self.limit());
        effects.extend(self.advance(now));
        effects
    }

    fn limit(&mut self) -> Vec<Effect> {
        if self.over().is_some() {
            return Vec::new();
        }
        let limits = self.book.limits;
        if let Some(dollars) = limits.dollars.filter(|&dollars| self.spent >= dollars) {
            return self.finish(End::Limit(format!("It reached the limit of ${dollars:.2}.")));
        }
        if let Some(minutes) = limits.minutes.filter(|&minutes| self.elapsed >= minutes * 60_000.0) {
            return self.finish(End::Limit(format!("It reached the limit of {minutes} minutes.")));
        }
        Vec::new()
    }

    /// Goes as far as what is known allows.
    fn advance(&mut self, now: Millis) -> Vec<Effect> {
        if self.held.is_some() {
            return Vec::new();
        }
        match &self.phase {
            Phase::Due { note } if self.free => {
                let note = note.clone();
                self.send(note, now)
            }
            Phase::Sent { .. } | Phase::Working => self.arrived.take().map_or_else(Vec::new, |round| self.check(round)),
            Phase::Checking => self.settle(),
            _ => Vec::new(),
        }
    }

    fn send(&mut self, note: Option<String>, now: Millis) -> Vec<Effect> {
        let most = self.book.most_rounds();
        if self.rounds >= most {
            return self.finish(End::Limit(format!("It reached the limit of {most} rounds.")));
        }
        let prompt = &self.book.steps[self.step].prompt;
        let text = note.map_or_else(|| prompt.clone(), |note| format!("{note}\n\n{prompt}"));
        self.rounds += 1;
        let node = &mut self.nodes[self.step];
        node.status = Status::Active;
        node.tries += 1;
        node.gates.fill(None);
        let line =
            if node.tries > 1 { format!("Sent the prompt, try {}", node.tries) } else { "Sent the prompt".into() };
        self.note(line, false);
        self.free = false;
        self.arrived = None;
        self.prompt = None;
        self.sent = text.clone();
        self.phase = Phase::Sent { at: now };
        vec![Effect::Send(text)]
    }

    fn check(&mut self, round: Round) -> Vec<Effect> {
        self.phase = Phase::Checking;
        self.edited = round.edited;
        let ticket = self.rounds;
        let mut effects = Vec::new();
        for (gate, check) in self.book.steps[self.step].checks.iter().enumerate() {
            match trace::judge(check, &round, &self.folder) {
                Some(verdict) => self.nodes[self.step].gates[gate] = Some(verdict),
                None if check.runs_on_service() => {
                    effects.push(Effect::Verify { ticket, gate, check: check.clone() });
                }
                None => {}
            }
        }
        effects.extend(self.settle());
        effects
    }

    /// Decides once every check but the user's own answer is in.
    fn settle(&mut self) -> Vec<Effect> {
        let checks = &self.book.steps[self.step].checks;
        let gates = &self.nodes[self.step].gates;
        let open = checks.iter().zip(gates).filter(|(_, verdict)| verdict.is_none());
        let mut question = None;
        for (check, _) in open {
            match check {
                Check::AskMe { question: text } => question = question.or(Some(text.clone())),
                _ => return Vec::new(),
            }
        }
        let known = || gates.iter().flatten();
        if known().any(|verdict| verdict.outcome == Outcome::Fail) {
            let failed: Vec<Verdict> = known().filter(|verdict| verdict.outcome == Outcome::Fail).cloned().collect();
            return self.failed(&failed);
        }
        if let Some(verdict) = known().find(|verdict| verdict.outcome == Outcome::Unknown) {
            let why = verdict.text.clone();
            return self.hold(Hold::Unchecked(why));
        }
        if let Some(question) = question {
            self.phase = Phase::Asking;
            self.note("Waits for your answer".into(), false);
            return vec![Effect::Ask(question)];
        }
        self.nodes[self.step].status = Status::Passed;
        self.note("Passed".into(), false);
        self.next()
    }

    fn next(&mut self) -> Vec<Effect> {
        self.failure = None;
        self.step_prompt = None;
        self.arrived = None;
        if self.step + 1 == self.book.steps.len() {
            return self.finish(End::Finished);
        }
        self.step += 1;
        self.enter(None);
        Vec::new()
    }

    fn enter(&mut self, note: Option<String>) {
        self.nodes[self.step].status = Status::Active;
        self.nodes[self.step].retries = 0;
        self.phase = Phase::Due { note };
    }

    fn failed(&mut self, verdicts: &[Verdict]) -> Vec<Effect> {
        let reasons: Vec<&str> = verdicts.iter().map(|verdict| verdict.text.as_str()).collect();
        let short = reasons.join(" ");
        self.note(short.clone(), true);
        let known = verdicts.iter().map(|verdict| format!("{} {}", verdict.text, verdict.detail)).collect::<String>();
        let known = signature(&known);
        let stuck = self.book.limits.stall && !self.edited && self.failure.as_ref() == Some(&known);
        self.failure = Some(known);
        if stuck {
            self.nodes[self.step].status = Status::Failed;
            return self.finish(End::Limit(format!(
                "Nothing changed in the last round: no file was edited and it failed the same way. {short}"
            )));
        }
        let mut note = String::from("That did not pass the check.");
        for verdict in verdicts {
            note.push_str(&format!("\n- {}", verdict.text));
            if !verdict.detail.is_empty() {
                note.push_str(&format!("\n\n````\n{}\n````", verdict.detail));
            }
        }
        self.again(note, short)
    }

    fn again(&mut self, note: String, why: String) -> Vec<Effect> {
        let at = self.step + 1;
        let node = &mut self.nodes[self.step];
        match self.book.steps[self.step].on_fail {
            OnFail::Retry { times } if node.retries < times => {
                node.retries += 1;
                self.phase = Phase::Due { note: Some(format!("{note}\n\nTry again. The step was:")) };
                Vec::new()
            }
            OnFail::Goto { step } if step < self.nodes.len() => {
                node.status = Status::Failed;
                for node in &mut self.nodes[step..self.step] {
                    node.status = Status::Waiting;
                    node.gates.fill(None);
                }
                self.step_prompt = None;
                self.step = step;
                self.note(format!("Back from step {at}"), false);
                self.enter(Some(format!("{note}\n\nGo back to an earlier step and do it again:")));
                Vec::new()
            }
            OnFail::Retry { .. } => {
                let tries = node.retries + 1;
                node.status = Status::Failed;
                self.finish(End::Failed(format!("Step {at} did not pass in {tries} tries. {why}")))
            }
            _ => {
                node.status = Status::Failed;
                self.finish(End::Failed(format!("Step {at} did not pass. {why}")))
            }
        }
    }

    fn answer(&mut self, yes: bool, note: &str) -> Vec<Effect> {
        let note = note.trim();
        let checks = &self.book.steps[self.step].checks;
        let (outcome, text) = if yes { (Outcome::Pass, "You said yes.") } else { (Outcome::Fail, "You said no.") };
        for (check, slot) in checks.iter().zip(&mut self.nodes[self.step].gates) {
            if matches!(check, Check::AskMe { .. }) {
                *slot = Some(Verdict::new(outcome, text).detail(note));
            }
        }
        self.phase = Phase::Checking;
        if yes {
            self.note(text.into(), false);
            return Vec::new();
        }
        self.note(text.into(), true);
        let said = if note.is_empty() { "I looked at this and it is not right yet.".into() } else { note.to_owned() };
        self.again(said, "You said no.".into())
    }

    fn resume(&mut self, now: Millis) -> Vec<Effect> {
        // The agent may have answered other messages meanwhile, so the round is read again.
        self.arrived = None;
        if let Phase::Sent { at } = &mut self.phase {
            *at = now;
        }
        match self.held.take() {
            Some(Hold::Silent) => {
                self.phase = Phase::Due { note: None };
                Vec::new()
            }
            Some(Hold::Unchecked(_)) => {
                let checks = &self.book.steps[self.step].checks;
                let mut effects = Vec::new();
                for (gate, slot) in self.nodes[self.step].gates.iter_mut().enumerate() {
                    if slot.as_ref().is_some_and(|verdict| verdict.outcome == Outcome::Unknown) {
                        *slot = None;
                        effects.push(Effect::Verify { ticket: self.rounds, gate, check: checks[gate].clone() });
                    }
                }
                effects
            }
            _ => Vec::new(),
        }
    }

    fn skip(&mut self) -> Vec<Effect> {
        let busy = matches!(self.phase, Phase::Sent { .. } | Phase::Working) && self.arrived.is_none();
        self.held = None;
        self.nodes[self.step].status = Status::Skipped;
        self.note("You skipped it".into(), false);
        let mut effects = if busy { vec![Effect::Interrupt] } else { Vec::new() };
        effects.extend(self.next());
        effects
    }

    fn hold(&mut self, why: Hold) -> Vec<Effect> {
        self.note(why.says(), !matches!(why, Hold::Paused | Hold::Question));
        self.held = Some(why.clone());
        vec![Effect::Hold(why)]
    }

    fn finish(&mut self, end: End) -> Vec<Effect> {
        let busy = matches!(self.phase, Phase::Sent { .. } | Phase::Working) && self.arrived.is_none();
        self.held = None;
        self.note(end.says(), matches!(end, End::Failed(_) | End::Limit(_)));
        let node = &mut self.nodes[self.step];
        if end != End::Finished && node.status == Status::Active {
            node.status = Status::Failed;
        }
        self.phase = Phase::Over(end.clone());
        let stop = busy.then_some(Effect::Interrupt);
        stop.into_iter().chain([Effect::Finish(end)]).collect()
    }

    fn note(&mut self, text: String, bad: bool) {
        self.log.push(Line { at: self.elapsed, step: self.step, text, bad });
    }

    /// Where the run is, in a few words.
    pub fn now_doing(&self) -> String {
        if let Some(hold) = &self.held {
            return hold.says();
        }
        match &self.phase {
            Phase::Due { .. } => "Waiting for the agent to finish what it is doing.".into(),
            Phase::Sent { .. } => "The prompt is on its way.".into(),
            Phase::Working => "The agent is working.".into(),
            Phase::Checking => "Checking the result.".into(),
            Phase::Asking => "Waiting for your answer.".into(),
            Phase::Over(end) => end.says(),
        }
    }

    pub fn record(&self, session: String) -> Record {
        let steps = self.book.steps.iter().zip(&self.nodes).map(|(step, node)| StepRecord {
            title: step.title.clone(),
            tries: node.tries,
            outcome: match node.status {
                Status::Waiting | Status::Active => "not reached",
                Status::Passed => "passed",
                Status::Failed => "failed",
                Status::Skipped => "skipped",
            }
            .into(),
        });
        Record {
            playbook: self.book.name.clone(),
            session,
            started: self.started,
            elapsed: self.elapsed,
            spent: self.spent,
            rounds: self.rounds,
            passed: self.over() == Some(&End::Finished),
            end: self.over().map(End::says).unwrap_or_default(),
            steps: steps.collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::trace::Ran;
    use super::super::{Limits, Step, stock};
    use super::*;
    use crate::{busy, demo};

    const NOW: Millis = 1_767_225_600_000.0;

    fn opened() -> Store {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        store
    }

    fn step(prompt: &str, checks: Vec<Check>, on_fail: OnFail) -> Step {
        Step { title: prompt.into(), prompt: prompt.into(), checks, on_fail }
    }

    fn passes(command: &str) -> Check {
        Check::CommandPasses { command: command.into() }
    }

    fn run(steps: Vec<Step>, limits: Limits) -> Run {
        let book = Playbook { name: "Test".into(), steps, limits, ..Default::default() };
        Run::new(book, busy::DONE_TABLE.into(), &opened(), String::new(), NOW)
    }

    fn tested(passed: bool, edited: bool) -> Round {
        let output = if passed { "3 pass" } else { "1 fail in 12ms" };
        Round {
            commands: vec![Ran {
                command: "bun test".into(),
                passed: Some(passed),
                output: output.into(),
                stale: vec![],
            }],
            edited,
            ..Default::default()
        }
    }

    fn sent(effects: &[Effect]) -> Option<&str> {
        effects.iter().find_map(|effect| match effect {
            Effect::Send(text) => Some(text.as_str()),
            _ => None,
        })
    }

    fn ended(effects: &[Effect]) -> Option<&End> {
        effects.iter().find_map(|effect| match effect {
            Effect::Finish(end) => Some(end),
            _ => None,
        })
    }

    /// One round: the agent starts, answers, and the session is idle again.
    fn play(run: &mut Run, round: Round, at: f64) -> Vec<Effect> {
        let mut effects = run.on(Input::Started, NOW + at);
        effects.extend(run.on(Input::Idle(round), NOW + at + 1_000.0));
        effects.extend(run.on(Input::Free, NOW + at + 1_000.0));
        effects
    }

    #[test]
    fn a_failed_check_sends_the_reason_and_a_pass_goes_on() {
        let steps =
            vec![step("fix", vec![passes("bun test")], OnFail::Retry { times: 2 }), step("tell", vec![], OnFail::Stop)];
        let mut run = run(steps, Limits::default());
        assert_eq!(sent(&run.on(Input::Free, NOW)), Some("fix"));
        let effects = play(&mut run, tested(false, true), 1_000.0);
        let again = sent(&effects).unwrap();
        assert!(again.contains("`bun test` failed.") && again.contains("1 fail in 12ms") && again.ends_with("\n\nfix"));
        let effects = play(&mut run, tested(true, true), 3_000.0);
        assert_eq!((sent(&effects), run.step, run.nodes[0].tries), (Some("tell"), 1, 2));
        let effects = play(&mut run, Round::default(), 5_000.0);
        assert_eq!(ended(&effects), Some(&End::Finished));
        assert_eq!((run.rounds, run.elapsed), (3, 6_000.0));
        assert!(run.on(Input::Free, NOW).is_empty());
    }

    #[test]
    fn retries_end_and_a_round_that_changes_nothing_ends_sooner() {
        let fix = || vec![step("fix", vec![passes("bun test")], OnFail::Retry { times: 2 })];
        let mut tried = run(fix(), Limits::default());
        tried.on(Input::Free, NOW);
        play(&mut tried, tested(false, true), 0.0);
        play(&mut tried, tested(false, true), 0.0);
        let effects = play(&mut tried, tested(false, true), 0.0);
        assert!(matches!(ended(&effects), Some(End::Failed(why)) if why.contains("3 tries")));
        assert_eq!(tried.nodes[0].status, Status::Failed);

        let mut stuck = run(fix(), Limits::default());
        stuck.on(Input::Free, NOW);
        play(&mut stuck, tested(false, true), 0.0);
        let effects = play(&mut stuck, tested(false, false), 0.0);
        assert!(matches!(ended(&effects), Some(End::Limit(why)) if why.starts_with("Nothing changed")));

        let mut patient = run(fix(), Limits { stall: false, ..Default::default() });
        patient.on(Input::Free, NOW);
        play(&mut patient, tested(false, true), 0.0);
        assert!(ended(&play(&mut patient, tested(false, false), 0.0)).is_none());
    }

    #[test]
    fn going_back_resets_the_steps_between_and_rounds_end_the_loop() {
        let has = Check::ReplyHas { text: "ok".into() };
        let steps = vec![step("a", vec![], OnFail::Stop), step("b", vec![has], OnFail::Goto { step: 0 })];
        let mut run = run(steps, Limits { rounds: Some(4), stall: false, ..Default::default() });
        run.on(Input::Free, NOW);
        play(&mut run, Round::default(), 0.0);
        let effects = play(&mut run, Round::default(), 0.0);
        assert!(sent(&effects).is_some_and(|text| text.contains("Go back to an earlier step") && text.ends_with('a')));
        assert_eq!((run.step, run.nodes[1].status), (0, Status::Failed));
        play(&mut run, Round::default(), 0.0);
        let effects = play(&mut run, Round::default(), 0.0);
        assert_eq!(ended(&effects), Some(&End::Limit("It reached the limit of 4 rounds.".into())));
    }

    #[test]
    fn money_and_time_stop_a_working_agent_and_waiting_for_the_user_is_free() {
        let steps = || vec![step("a", vec![], OnFail::Stop)];
        let limits = Limits { dollars: Some(1.0), minutes: Some(1.0), ..Default::default() };
        let mut costly = run(steps(), limits);
        costly.on(Input::Free, NOW);
        costly.on(Input::Started, NOW);
        assert!(costly.on(Input::Spent(0.9), NOW).is_empty());
        assert_eq!(costly.on(Input::Spent(1.1), NOW)[0], Effect::Interrupt);

        let mut slow = run(steps(), limits);
        slow.on(Input::Free, NOW);
        slow.on(Input::Started, NOW);
        slow.on(Input::Pause, NOW + 30_000.0);
        assert!(slow.on(Input::Tick, NOW + 500_000.0).is_empty());
        slow.on(Input::Resume, NOW + 600_000.0);
        assert!(slow.on(Input::Tick, NOW + 629_000.0).is_empty());
        assert!(matches!(ended(&slow.on(Input::Tick, NOW + 631_000.0)), Some(End::Limit(_))));
    }

    #[test]
    fn service_checks_wait_for_their_own_answer() {
        let steps = vec![step("a", vec![Check::Typecheck, Check::Lint], OnFail::Retry { times: 1 })];
        let mut run = run(steps, Limits::default());
        run.on(Input::Free, NOW);
        let effects = play(&mut run, Round { edited: true, ..Default::default() }, 0.0);
        assert_eq!(effects.iter().filter(|effect| matches!(effect, Effect::Verify { .. })).count(), 2);
        let checked = |ticket, gate, outcome| Input::Checked { ticket, gate, verdict: Verdict::new(outcome, "x") };
        run.on(checked(0, 0, Outcome::Fail), NOW);
        assert_eq!(run.nodes[0].gates, [None, None], "an answer for another round counts for nothing");
        run.on(checked(1, 0, Outcome::Pass), NOW);
        assert_eq!(run.phase, Phase::Checking);
        let effects = run.on(checked(1, 1, Outcome::Unknown), NOW);
        assert_eq!(effects, [Effect::Hold(Hold::Unchecked("x".into()))]);
        let effects = run.on(Input::Resume, NOW);
        assert_eq!(effects, [Effect::Verify { ticket: 1, gate: 1, check: Check::Lint }]);
        assert_eq!(ended(&run.on(checked(1, 1, Outcome::Skipped), NOW)), Some(&End::Finished));
    }

    #[test]
    fn the_users_no_reaches_the_agent_with_the_reason() {
        let ask = Check::AskMe { question: "Good?".into() };
        let mut run = run(vec![step("plan", vec![ask], OnFail::Retry { times: 3 })], Limits::default());
        run.on(Input::Free, NOW);
        assert!(play(&mut run, Round::default(), 0.0).contains(&Effect::Ask("Good?".into())));
        assert!(run.needs_user());
        run.on(Input::Free, NOW);
        let effects = run.on(Input::Answer { yes: false, note: "Too big".into() }, NOW);
        assert!(sent(&effects).is_some_and(|text| text.starts_with("Too big") && text.ends_with("plan")));
        play(&mut run, Round::default(), 0.0);
        assert_eq!(ended(&run.on(Input::Answer { yes: true, note: String::new() }, NOW)), Some(&End::Finished));
    }

    #[test]
    fn skipping_stops_the_agent_and_waits_until_it_is_idle() {
        let mut run = run(vec![step("a", vec![], OnFail::Stop), step("b", vec![], OnFail::Stop)], Limits::default());
        run.on(Input::Free, NOW);
        run.on(Input::Started, NOW);
        assert_eq!(run.on(Input::Skip, NOW), [Effect::Interrupt]);
        assert!(run.on(Input::Interrupted, NOW).is_empty());
        assert_eq!(sent(&run.on(Input::Free, NOW)), Some("b"));
        assert_eq!(run.nodes[0].status, Status::Skipped);
    }

    #[test]
    fn a_prompt_nobody_picks_up_is_reported() {
        let mut run = run(vec![step("a", vec![], OnFail::Stop)], Limits::default());
        run.on(Input::Free, NOW);
        assert!(run.on(Input::Tick, NOW + 10_000.0).is_empty());
        assert_eq!(run.on(Input::Tick, NOW + 21_000.0), [Effect::Hold(Hold::Silent)]);
        assert_eq!(sent(&run.on(Input::Resume, NOW + 30_000.0)), None);
        assert_eq!(sent(&run.on(Input::Free, NOW + 30_000.0)), Some("a"));
    }

    /// Plays events into the store and lets the run read it after each one.
    fn feed(run: &mut Run, store: &mut Store, beats: Vec<demo::Beat>) -> Vec<Effect> {
        let mut effects = Vec::new();
        for beat in beats {
            store.apply(&beat.event);
            effects.extend(run.observe(store, beat.event.created));
        }
        effects
    }

    #[test]
    fn a_run_over_real_events_reads_the_reply_and_the_cost() {
        let mut store = opened();
        let session: Id = busy::DONE_TABLE.into();
        let says = Check::ReplyHas { text: "scripted".into() };
        let steps =
            vec![step("Say hello", vec![says], OnFail::Stop), step("And bye", vec![passes("bun test")], OnFail::Stop)];
        let book = Playbook { steps, ..Default::default() };
        let mut run = Run::new(book, session.clone(), &store, String::new(), NOW);
        let first = run.observe(&store, NOW);
        let effects = feed(&mut run, &mut store, demo::reply(&session, sent(&first).unwrap(), NOW));
        assert_eq!(sent(&effects), Some("And bye"));
        assert!(run.held.is_none() && run.spent > 0.0, "{:?} {}", run.held, run.spent);
        let effects = feed(&mut run, &mut store, demo::reply(&session, "And bye", NOW + 60_000.0));
        assert!(matches!(ended(&effects), Some(End::Failed(why)) if why.contains("did not run `bun test`")));
        assert_eq!(run.record("x".into()).steps[1].outcome, "failed");
    }

    #[test]
    fn a_message_from_the_user_pauses_the_run() {
        let mut store = opened();
        let session: Id = busy::DONE_TABLE.into();
        let book = Playbook { steps: vec![step("Say hello", vec![], OnFail::Stop)], ..Default::default() };
        let mut run = Run::new(book, session.clone(), &store, String::new(), NOW);
        run.observe(&store, NOW);
        let effects = feed(&mut run, &mut store, demo::reply(&session, "Wait, stop", NOW + 10.0));
        assert_eq!(effects, [Effect::Hold(Hold::Typed)]);
        assert_eq!(run.held, Some(Hold::Typed));
    }

    #[test]
    fn a_permission_pauses_the_run_until_it_is_answered() {
        let mut store = opened();
        let ask = busy::script(NOW).into_iter().find(|beat| beat.event.kind == "permission.asked").unwrap();
        let session: Id = ask.event.str("sessionID").unwrap().into();
        let book = Playbook { steps: vec![step("Go", vec![], OnFail::Stop)], ..Default::default() };
        let mut run = Run::new(book, session.clone(), &store, String::new(), NOW);
        run.observe(&store, NOW);
        store.apply(&ask.event);
        assert_eq!(run.observe(&store, NOW + 1.0), [Effect::Hold(Hold::Question)]);
        store.permissions.clear();
        assert!(run.observe(&store, NOW + 2.0).is_empty());
        assert_eq!(run.held, None);
    }

    #[test]
    fn red_then_green_wants_a_real_failure_and_an_untouched_test() {
        let values = [("bug", "x"), ("test_file", "t/a.test.ts"), ("command", "bun test")];
        let values = values.map(|(name, value)| (name.to_owned(), value.to_owned())).into();
        let book = stock::all().remove(1).filled(&values);
        let mut run = Run::new(book, busy::DONE_TABLE.into(), &opened(), String::new(), NOW);
        run.on(Input::Free, NOW);
        let wrote = |passed| Round { changed: vec!["t/a.test.ts".into()], ..tested(passed, true) };
        assert!(sent(&play(&mut run, wrote(true), 0.0)).is_some_and(|text| text.contains("it should fail here")));
        play(&mut run, wrote(false), 0.0);
        assert_eq!(run.step, 1);
        play(&mut run, Round { reply: "RIGHT REASON".into(), ..Default::default() }, 0.0);
        assert_eq!(run.step, 2);
        assert!(sent(&play(&mut run, wrote(true), 0.0)).is_some_and(|text| text.contains("t/a.test.ts was changed")));
        let effects = play(&mut run, Round { changed: vec!["src/a.ts".into()], ..tested(true, true) }, 0.0);
        assert_eq!(ended(&effects), Some(&End::Finished));
    }
}
