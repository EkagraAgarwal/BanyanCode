//! The lesson without a network: a learner with a clock that only moves when told.

use indexmap::IndexMap;
use serde_json::json;

use super::goals::{EXAMPLE, Goal};
use super::lesson::{Action, Practice, Refusal};
use crate::api::CreateSession;
use crate::events::Event;
use crate::model::*;
use crate::store::{RunState, Store};

const CODER: &str = "ses_practice_coder";
const SCOUT: &str = "ses_practice_scout";

struct Learner {
    practice: Practice,
    now: Millis,
    /// What the app would show: it has every transcript open and sees only the events.
    seen: Store,
}

impl Learner {
    fn new() -> Self {
        let mut learner =
            Self { practice: Practice::new("/made/up".into(), 1.0), now: 1_000.0, seen: Store::default() };
        learner.pass(0.0);
        learner
    }

    /// A learner whose first message went out and whose agents are at work.
    fn started() -> Self {
        let mut learner = Self::new();
        learner.act(Action::Create(CreateSession::default()));
        let lead = learner.root();
        learner.say(&lead, "Do something useful");
        learner.pass(20_000.0);
        learner
    }

    fn follow(&mut self, events: &[Event]) {
        for event in events {
            self.seen.apply(event);
            if event.kind == "session.created"
                && let Some(id) = event.str("sessionID")
            {
                self.seen.set_messages(&id.into(), Vec::new(), None);
            }
        }
    }

    fn act(&mut self, action: Action) {
        let events = self.practice.handle(action, self.now).unwrap();
        self.follow(&events);
    }

    fn refused(&mut self, action: Action) -> Refusal {
        self.practice.handle(action, self.now).unwrap_err()
    }

    /// Lets story time go by, one event at a time like the server does.
    fn pass(&mut self, ms: f64) {
        let until = self.now + ms;
        while let Some(due) = self.practice.due().filter(|due| *due <= until) {
            self.now = self.now.max(due);
            let events = self.practice.tick(self.now);
            self.follow(&events);
        }
        self.now = until;
        let events = self.practice.tick(until);
        self.follow(&events);
    }

    fn root(&self) -> Id {
        self.practice.store().roots()[0].info.id.clone()
    }

    fn say(&mut self, session: &str, text: &str) {
        self.act(Action::Prompt { session: session.into(), text: text.into(), queue: false });
    }

    fn stop(&mut self, session: &str) {
        self.act(Action::Interrupt { session: session.into() });
    }

    fn answer(&mut self, value: &str) {
        let answers = IndexMap::from([("start".to_owned(), json!(value))]);
        self.act(Action::Answer { form: self.seen.forms[0].id.clone(), answers });
    }

    fn permit(&mut self, reply: PermissionReply, message: Option<&str>) {
        let request = self.seen.permissions[0].id.clone();
        self.act(Action::Permission { request, reply, message: message.map(str::to_owned) });
    }

    fn goal(&self) -> Option<Goal> {
        self.practice.lesson().goal
    }

    fn run(&self, session: &str) -> RunState {
        self.seen.session(session).unwrap().run
    }

    /// Everything a session's agent has written.
    fn text(&self, session: &str) -> String {
        let messages = &self.seen.transcript(session).unwrap().messages;
        let texts = messages.iter().flat_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.content.as_slice(),
            _ => &[],
        });
        texts.filter_map(|part| if let Part::Text { text } = part { Some(text.as_str()) } else { None }).collect()
    }

    /// A refetch must show what the events already did.
    fn check(&self) {
        let server = self.practice.store();
        for (id, session) in &server.sessions {
            assert_eq!(self.seen.session(id).unwrap().info, session.info);
            assert_eq!(self.seen.transcript(id).unwrap().messages, server.transcript(id).unwrap().messages);
        }
        assert_eq!(self.seen.permissions, server.permissions);
        assert_eq!(self.seen.forms, server.forms);
    }
}

#[test]
fn the_whole_lesson_in_order() {
    let mut learner = Learner::new();
    assert_eq!(learner.goal(), Some(Goal::Send));
    learner.act(Action::Create(CreateSession::default()));
    let lead = learner.root();
    learner.say(&lead, "Hello");
    assert_eq!(learner.goal(), Some(Goal::Open));
    learner.pass(20_000.0);
    assert_eq!(learner.seen.children(&lead).len(), 2);
    assert!(learner.text(&lead).contains("I am scripted"));

    learner.act(Action::Opened { session: CODER.into() });
    assert_eq!(learner.goal(), Some(Goal::Steer));
    learner.pass(60_000.0);
    assert!(learner.run(CODER).is_live(), "the coder stays wrong until someone speaks up");
    learner.say(CODER, "Wrong file, use src/theme.ts");
    learner.pass(10_000.0);
    assert_eq!(learner.goal(), Some(Goal::Permit));
    assert!(learner.text(CODER).contains("You are right"));
    assert_eq!(learner.practice.diff()[0].file, "src/theme.ts");

    learner.permit(PermissionReply::Once, None);
    learner.pass(20_000.0);
    assert!(learner.text(CODER).contains("one time only"));
    assert_eq!(learner.run(CODER), RunState::Idle);
    assert_eq!(learner.goal(), Some(Goal::Answer));
    learner.answer("dark");
    learner.pass(20_000.0);
    assert_eq!(learner.goal(), Some(Goal::Stop));
    let reads = learner.text(SCOUT).matches("welve").count();
    assert!(reads >= 2, "{reads}");
    learner.stop(SCOUT);
    assert_eq!(learner.run(SCOUT), RunState::Interrupted);
    assert_eq!(learner.goal(), Some(Goal::FollowUp));
    learner.pass(20_000.0);
    let wrap = learner.text(&lead);
    for part in ["after your message", "they passed", "starts with: Dark", "You stopped the scout"] {
        assert!(wrap.contains(part), "{part} is missing in {wrap}");
    }
    learner.say(&lead, "Now add a clock");
    learner.pass(10_000.0);
    let lesson = learner.practice.lesson();
    assert_eq!((lesson.goal, lesson.done, lesson.skipped), (None, 7, 0));
    assert!(learner.text(&lead).contains("Got it: \"Now add a clock\""));
    assert_eq!(learner.practice.due(), None, "a finished lesson wakes nothing");
    learner.check();
}

#[test]
fn a_learner_can_skip_every_goal() {
    let mut learner = Learner::new();
    for goal in Goal::ALL {
        assert_eq!(learner.goal(), Some(goal));
        learner.act(Action::Skip);
        learner.pass(30_000.0);
    }
    let lesson = learner.practice.lesson();
    assert_eq!((lesson.goal, lesson.done, lesson.skipped), (None, 0, 7));
    let lead = learner.root();
    assert!(learner.text(&lead).contains("Here is what happened"));
    for id in [&*lead, CODER, SCOUT] {
        assert_eq!(learner.run(id), RunState::Idle, "{id}");
    }
    learner.check();
}

#[test]
fn skipping_everything_at_once_still_ends() {
    let mut learner = Learner::new();
    for _ in Goal::ALL {
        learner.act(Action::Skip);
    }
    learner.pass(120_000.0);
    assert_eq!(learner.goal(), None);
    let lead = learner.root();
    assert!(learner.text(&lead).contains("Here is what happened"));
    assert!(learner.seen.permissions.is_empty() && learner.seen.forms.is_empty());
    assert_eq!(learner.practice.due(), None);
    learner.check();
}

#[test]
fn small_talk_does_not_steer_the_coder() {
    let mut learner = Learner::started();
    learner.say(CODER, "How are you?");
    learner.pass(10_000.0);
    assert_eq!(learner.goal(), Some(Goal::Steer), "writing to an agent also counts as opening it");
    assert!(learner.text(CODER).contains("I am scripted"));
    assert!(learner.run(CODER).is_live());
    learner.pass(30_000.0);
    assert!(learner.practice.lesson().help.contains("send this"), "a hint shows after a while");
    learner.say(CODER, "please STOP, this is not it");
    learner.pass(10_000.0);
    assert_eq!(learner.goal(), Some(Goal::Permit));
}

#[test]
fn a_queued_message_waits_and_the_bar_says_why() {
    let mut learner = Learner::started();
    learner.act(Action::Prompt { session: CODER.into(), text: "use src/theme.ts".into(), queue: true });
    learner.pass(60_000.0);
    assert_eq!(learner.goal(), Some(Goal::Steer));
    assert!(learner.practice.lesson().help.contains("queued"));
    let item = learner.seen.inbox[CODER][0].id.to_string();
    learner.act(Action::SetDelivery { session: CODER.into(), item: item.clone(), queue: false });
    learner.pass(10_000.0);
    assert_eq!(learner.goal(), Some(Goal::Permit));
    let late = learner.refused(Action::CancelPrompt { session: CODER.into(), item });
    assert_eq!(late.status, 404);
}

#[test]
fn a_cancelled_message_is_never_read() {
    let mut learner = Learner::started();
    learner.act(Action::Prompt { session: CODER.into(), text: "use src/theme.ts".into(), queue: true });
    let item = learner.seen.inbox[CODER][0].id.to_string();
    learner.act(Action::CancelPrompt { session: CODER.into(), item });
    assert!(learner.seen.inbox[CODER].is_empty());
    learner.stop(CODER);
    learner.pass(10_000.0);
    assert_eq!(learner.goal(), Some(Goal::Open));
    assert_eq!(learner.run(CODER), RunState::Interrupted);
}

#[test]
fn a_stopped_coder_goes_on_when_spoken_to() {
    let mut learner = Learner::started();
    learner.act(Action::Opened { session: CODER.into() });
    learner.stop(CODER);
    learner.pass(30_000.0);
    assert_eq!(learner.run(CODER), RunState::Interrupted);
    assert!(learner.practice.lesson().help.contains("stopped"));
    learner.say(CODER, "go to src/theme.ts instead");
    learner.pass(1_500.0);
    learner.stop(CODER);
    learner.pass(10_000.0);
    assert!(learner.seen.permissions.is_empty());
    assert!(learner.practice.lesson().help.contains("goes on"));
    learner.say(CODER, "go on");
    learner.pass(10_000.0);
    assert_eq!(learner.seen.permissions.len(), 1);
    learner.check();
}

#[test]
fn a_denied_command_is_answered_with_the_reason() {
    let mut learner = Learner::started();
    learner.say(CODER, "wrong file");
    learner.pass(10_000.0);
    learner.permit(PermissionReply::Reject, Some("I run tests myself"));
    learner.pass(20_000.0);
    assert!(learner.text(CODER).contains("because: \"I run tests myself\""));
    assert_eq!(learner.goal(), Some(Goal::Answer));
    learner.act(Action::CancelForm { form: learner.seen.forms[0].id.clone() });
    learner.pass(10_000.0);
    learner.stop(SCOUT);
    learner.pass(20_000.0);
    let lead = learner.root();
    assert!(learner.text(&lead).contains("The tests were not run"));
    assert_eq!(learner.practice.lesson().skipped, 1);
}

#[test]
fn stopping_an_agent_that_asks_answers_for_it() {
    let mut learner = Learner::started();
    learner.say(CODER, "wrong file");
    learner.pass(10_000.0);
    let request = learner.seen.permissions[0].id.clone();
    learner.stop(CODER);
    assert!(learner.seen.permissions.is_empty());
    let late = learner.refused(Action::Permission { request, reply: PermissionReply::Once, message: None });
    assert_eq!(late.status, 404);
    learner.pass(20_000.0);
    assert_eq!(learner.goal(), Some(Goal::Answer), "the lesson goes on without the command");
    let lead = learner.root();
    learner.stop(&lead);
    assert!(learner.seen.forms.is_empty());
    learner.pass(20_000.0);
    assert_eq!(learner.goal(), Some(Goal::Stop));
    learner.check();
}

#[test]
fn the_scout_can_be_stopped_first() {
    let mut learner = Learner::started();
    learner.stop(SCOUT);
    learner.say(CODER, "use src/theme.ts");
    learner.pass(10_000.0);
    learner.permit(PermissionReply::Always, None);
    learner.pass(20_000.0);
    learner.answer("system");
    learner.pass(30_000.0);
    assert_eq!(learner.goal(), Some(Goal::FollowUp));
    let lead = learner.root();
    assert!(learner.text(&lead).contains("Here is what happened"));
    learner.say(SCOUT, "are you there?");
    learner.pass(10_000.0);
    assert!(learner.text(SCOUT).contains("You stopped me"));
    assert_eq!(learner.goal(), None);
}

#[test]
fn a_lead_stopped_while_planning_starts_over() {
    let mut learner = Learner::new();
    learner.act(Action::Create(CreateSession::default()));
    let lead = learner.root();
    learner.say(&lead, "Go");
    learner.pass(600.0);
    learner.stop(&lead);
    learner.pass(30_000.0);
    assert!(learner.seen.children(&lead).is_empty());
    assert!(learner.practice.lesson().help.contains("The lead is stopped"));
    learner.say(&lead, "Go on");
    learner.pass(20_000.0);
    assert_eq!(learner.seen.children(&lead).len(), 2);
}

#[test]
fn a_lead_stopped_between_its_agents_still_gets_a_scout() {
    let mut learner = Learner::new();
    learner.act(Action::Create(CreateSession::default()));
    let lead = learner.root();
    learner.say(&lead, "Go");
    while learner.seen.session(CODER).is_none() {
        learner.pass(50.0);
    }
    learner.stop(&lead);
    learner.say(CODER, "wrong file");
    learner.pass(15_000.0);
    learner.permit(PermissionReply::Once, None);
    learner.pass(20_000.0);
    learner.answer("light");
    learner.pass(20_000.0);
    assert!(learner.run(SCOUT).is_live());
    learner.stop(SCOUT);
    learner.pass(20_000.0);
    assert!(learner.text(&lead).contains("starts with: Light"));
    learner.check();
}

#[test]
fn messages_during_a_script_are_read_at_its_end() {
    let mut learner = Learner::new();
    learner.act(Action::Create(CreateSession::default()));
    let lead = learner.root();
    learner.say(&lead, "Go");
    learner.pass(1_000.0);
    learner.say(&lead, "And who are you?");
    assert_eq!(learner.seen.inbox[&lead].len(), 1);
    learner.pass(30_000.0);
    assert!(learner.seen.inbox[&lead].is_empty());
    assert!(learner.text(&lead).contains("I only know a few sentences"));
}

#[test]
fn a_scout_left_alone_stops_filling_its_transcript() {
    let mut learner = Learner::started();
    learner.say(CODER, "wrong file");
    learner.pass(10_000.0);
    learner.permit(PermissionReply::Once, None);
    learner.pass(20_000.0);
    learner.answer("light");
    learner.pass(3_600_000.0);
    let count = learner.seen.transcript(SCOUT).unwrap().messages.len();
    assert!(learner.run(SCOUT).is_live());
    learner.pass(3_600_000.0);
    assert_eq!(learner.seen.transcript(SCOUT).unwrap().messages.len(), count);
    assert_eq!(learner.practice.due(), None);
    learner.stop(SCOUT);
    assert_eq!(learner.goal(), Some(Goal::FollowUp));
}

#[test]
fn other_sessions_stay_out_of_the_lesson() {
    let mut learner = Learner::started();
    let lead = learner.practice.lead().unwrap();
    learner.act(Action::Create(CreateSession { title: Some("Mine".into()), ..Default::default() }));
    let mine = learner.seen.roots().iter().find(|session| session.info.id != lead).unwrap().info.id.clone();
    learner.say(&mine, EXAMPLE);
    learner.pass(10_000.0);
    assert!(learner.text(&mine).contains("I am scripted"));
    assert!(learner.seen.children(&mine).is_empty());
    assert_eq!(learner.refused(Action::Delete { session: lead }).status, 409);
    learner.act(Action::Delete { session: mine.clone() });
    assert!(learner.seen.session(&mine).is_none());
    assert_eq!(learner.refused(Action::Interrupt { session: mine }).status, 404);
}
