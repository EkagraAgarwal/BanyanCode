//! Steps of a macro, how they are recorded, and the runner that goes through them.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::settings::Appearance;
use crate::state::Stage;

/// A run is over when it has been quiet this long. Between two steps an agent can look idle.
const QUIET: f64 = 1500.0;
const LONGEST_WAIT: f64 = 2.0 * 60.0 * 60.0 * 1000.0;
const LOOK_AGAIN: f64 = 500.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Step {
    Go {
        stage: String,
    },
    Panel {
        panel: Panel,
        on: bool,
    },
    Scheme {
        id: String,
    },
    Mode {
        mode: Appearance,
    },
    /// The newest session with this title, or with a title that holds it.
    Session {
        title: String,
    },
    NewSession,
    Live,
    /// A command of another optional feature.
    Command {
        id: String,
    },
    WaitDone,
    Pause {
        seconds: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    Sessions,
    Chat,
    Timeline,
}

impl Panel {
    pub const ALL: [Self; 3] = [Self::Sessions, Self::Chat, Self::Timeline];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Chat => "chat",
            Self::Timeline => "timeline",
        }
    }
}

const STAGES: [(Stage, &str); 5] = [
    (Stage::Grove, "grove"),
    (Stage::Map, "map"),
    (Stage::Fleet, "agents"),
    (Stage::Review, "review"),
    (Stage::Terminal, "terminal"),
];

pub fn stage(id: &str) -> Option<Stage> {
    STAGES.iter().find(|(_, known)| *known == id).map(|(stage, _)| *stage)
}

pub fn stage_id(stage: Stage) -> &'static str {
    STAGES.iter().find(|(known, _)| *known == stage).map_or("grove", |(_, id)| id)
}

/// Macros do not run macros: two could call each other for ever.
pub fn own(command: &str) -> bool {
    command.starts_with("macros.")
}

/// Reads the steps this version knows and passes over the others.
pub fn known<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Step>, D::Error> {
    let Value::Array(steps) = Value::deserialize(from)? else { return Ok(Vec::new()) };
    Ok(steps.into_iter().filter_map(|step| serde_json::from_value(step).ok()).collect())
}

pub fn examples() -> [(&'static str, &'static str, Vec<Step>); 3] {
    let go = |stage: &str| Step::Go { stage: stage.into() };
    let panel = |panel, on| Step::Panel { panel, on };
    [
        (
            "Review when done",
            "Watch the grove, wait until the run finishes, then go to Review.",
            vec![Step::Live, go("grove"), Step::WaitDone, go("review"), panel(Panel::Chat, true)],
        ),
        (
            "Just the tree",
            "Hide everything around the grove.",
            vec![go("grove"), panel(Panel::Sessions, false), panel(Panel::Chat, false), panel(Panel::Timeline, false)],
        ),
        (
            "Everything back",
            "Show all panels again and follow live.",
            vec![panel(Panel::Sessions, true), panel(Panel::Chat, true), panel(Panel::Timeline, true), Step::Live],
        ),
    ]
}

/// What a recording watches.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub stage: Stage,
    /// Id and title of the open session.
    pub session: Option<(String, String)>,
    pub live: bool,
    pub scheme: String,
    pub mode: Appearance,
    pub sessions: bool,
    pub chat: bool,
    pub timeline: bool,
}

/// The steps that lead from one scene to the next.
pub fn between(before: &Scene, after: &Scene) -> Vec<Step> {
    let mut steps = Vec::new();
    let id = |scene: &Scene| scene.session.as_ref().map(|(id, _)| id.clone());
    if id(before) != id(after) {
        match &after.session {
            None => steps.push(Step::NewSession),
            // A session without a name could not be found again.
            Some((_, title)) if title.is_empty() => {}
            Some((_, title)) => steps.push(Step::Session { title: title.clone() }),
        }
    } else if after.live && !before.live {
        // Opening a session goes live by itself.
        steps.push(Step::Live);
    }
    if before.stage != after.stage {
        steps.push(Step::Go { stage: stage_id(after.stage).into() });
    }
    for (panel, was, on) in [
        (Panel::Sessions, before.sessions, after.sessions),
        (Panel::Chat, before.chat, after.chat),
        (Panel::Timeline, before.timeline, after.timeline),
    ] {
        if was != on {
            steps.push(Step::Panel { panel, on });
        }
    }
    if before.scheme != after.scheme {
        steps.push(Step::Scheme { id: after.scheme.clone() });
    }
    if before.mode != after.mode {
        steps.push(Step::Mode { mode: after.mode });
    }
    steps
}

/// Adds a step. One that only undoes or repeats the step just before it takes its place.
pub fn push(steps: &mut Vec<Step>, step: Step) {
    let replaces = match (steps.last(), &step) {
        (Some(Step::Panel { panel: last, .. }), Step::Panel { panel, .. }) => last == panel,
        (Some(Step::Go { .. }), Step::Go { .. })
        | (Some(Step::Scheme { .. }), Step::Scheme { .. })
        | (Some(Step::Mode { .. }), Step::Mode { .. })
        | (Some(Step::Session { .. } | Step::NewSession), Step::Session { .. } | Step::NewSession)
        | (Some(Step::Live), Step::Live)
        | (Some(Step::WaitDone), Step::WaitDone) => true,
        _ => false,
    };
    if replaces {
        steps.pop();
    }
    if steps.len() < super::MOST_STEPS {
        steps.push(step);
    }
}

pub fn swap(steps: &mut [Step], a: usize, b: usize) {
    if a < steps.len() && b < steps.len() {
        steps.swap(a, b);
    }
}

/// Place of the first title that is the wanted one, else of the first that holds it.
pub fn closest(titles: &[&str], wanted: &str) -> Option<usize> {
    let wanted = wanted.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    let titles: Vec<String> = titles.iter().map(|title| title.trim().to_lowercase()).collect();
    titles.iter().position(|title| *title == wanted).or_else(|| titles.iter().position(|title| title.contains(&wanted)))
}

#[derive(Clone, Copy, Debug)]
pub struct World {
    pub now: f64,
    /// An agent of the open session is at work.
    pub working: bool,
}

#[derive(Debug, PartialEq)]
pub enum Turn {
    Do(Step),
    /// Nothing to do for this many milliseconds.
    Wait(u64),
    Done,
    GaveUp,
}

pub struct Runner {
    steps: Vec<Step>,
    at: usize,
    /// When the step at `at` began.
    since: f64,
    quiet: Option<f64>,
}

impl Runner {
    pub fn new(steps: Vec<Step>, now: f64) -> Self {
        Self { steps, at: 0, since: now, quiet: None }
    }

    pub fn step(&self) -> Option<&Step> {
        self.steps.get(self.at).or(self.steps.last())
    }

    /// The step in hand, counted from one, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        ((self.at + 1).min(self.steps.len()), self.steps.len())
    }

    fn advance(&mut self, now: f64) {
        self.at += 1;
        self.since = now;
        self.quiet = None;
    }

    pub fn turn(&mut self, world: World) -> Turn {
        loop {
            let Some(step) = self.steps.get(self.at) else { return Turn::Done };
            match step {
                Step::Pause { seconds } => {
                    let left = self.since + f64::from((*seconds).min(3600)) * 1000.0 - world.now;
                    if left > 0.0 {
                        // Long waits are cut up, so that a stop or a sleeping computer is noticed.
                        return Turn::Wait(left.min(5000.0).ceil() as u64);
                    }
                }
                Step::WaitDone => {
                    if world.now - self.since > LONGEST_WAIT {
                        return Turn::GaveUp;
                    }
                    if world.working {
                        self.quiet = None;
                        return Turn::Wait(LOOK_AGAIN as u64);
                    }
                    let left = *self.quiet.get_or_insert(world.now) + QUIET - world.now;
                    if left > 0.0 {
                        return Turn::Wait(left.min(LOOK_AGAIN).ceil() as u64);
                    }
                }
                step => {
                    let step = step.clone();
                    self.advance(world.now);
                    return Turn::Do(step);
                }
            }
            self.advance(world.now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(now: f64) -> World {
        World { now, working: false }
    }

    fn busy(now: f64) -> World {
        World { now, working: true }
    }

    fn go(stage: &str) -> Step {
        Step::Go { stage: stage.into() }
    }

    fn scene() -> Scene {
        Scene {
            stage: Stage::Grove,
            session: Some(("a".into(), "First".into())),
            live: true,
            scheme: "neutral".into(),
            mode: Appearance::Dark,
            sessions: true,
            chat: true,
            timeline: true,
        }
    }

    #[test]
    fn steps_run_once_and_in_order() {
        let mut runner = Runner::new(vec![go("map"), Step::Live, go("review")], 0.0);
        assert_eq!(runner.progress(), (1, 3));
        assert_eq!(runner.turn(at(0.0)), Turn::Do(go("map")));
        assert_eq!(runner.turn(at(1.0)), Turn::Do(Step::Live));
        assert_eq!(runner.turn(at(2.0)), Turn::Do(go("review")));
        assert_eq!(runner.progress(), (3, 3));
        assert_eq!(runner.turn(at(3.0)), Turn::Done);
        assert_eq!(runner.turn(at(4.0)), Turn::Done);
        assert_eq!(Runner::new(Vec::new(), 0.0).turn(at(0.0)), Turn::Done);
    }

    #[test]
    fn a_pause_counts_from_its_own_start() {
        let mut runner = Runner::new(vec![Step::Live, Step::Pause { seconds: 2 }, go("map")], 0.0);
        assert_eq!(runner.turn(at(10_000.0)), Turn::Do(Step::Live));
        assert_eq!(runner.turn(at(10_500.0)), Turn::Wait(1500));
        assert_eq!(runner.turn(at(11_999.0)), Turn::Wait(1));
        assert_eq!(runner.turn(at(12_000.0)), Turn::Do(go("map")));
        let mut long = Runner::new(vec![Step::Pause { seconds: u32::MAX }], 0.0);
        assert_eq!(long.turn(at(0.0)), Turn::Wait(5000));
        assert_eq!(long.turn(at(3_600_000.0)), Turn::Done);
    }

    #[test]
    fn waiting_ends_only_after_a_quiet_moment() {
        let mut runner = Runner::new(vec![Step::WaitDone, go("review")], 0.0);
        assert_eq!(runner.turn(busy(0.0)), Turn::Wait(500));
        assert_eq!(runner.turn(at(500.0)), Turn::Wait(500));
        // The lead was only between two steps.
        assert_eq!(runner.turn(busy(1000.0)), Turn::Wait(500));
        assert_eq!(runner.turn(at(1500.0)), Turn::Wait(500));
        assert_eq!(runner.turn(at(2900.0)), Turn::Wait(100));
        assert_eq!(runner.turn(at(3000.0)), Turn::Do(go("review")));
    }

    #[test]
    fn a_wait_that_never_ends_is_given_up() {
        let mut runner = Runner::new(vec![Step::WaitDone, go("review")], 0.0);
        assert_eq!(runner.turn(busy(LONGEST_WAIT)), Turn::Wait(500));
        assert_eq!(runner.turn(busy(LONGEST_WAIT + 1.0)), Turn::GaveUp);
    }

    #[test]
    fn two_waits_in_a_row_each_need_quiet() {
        let mut runner = Runner::new(vec![Step::WaitDone, Step::WaitDone], 0.0);
        assert_eq!(runner.turn(at(0.0)), Turn::Wait(500));
        assert_eq!(runner.turn(at(1500.0)), Turn::Wait(500));
        assert_eq!(runner.turn(at(3000.0)), Turn::Done);
    }

    #[test]
    fn doing_things_becomes_steps() {
        assert!(between(&scene(), &scene()).is_empty());
        let after = Scene { stage: Stage::Fleet, chat: false, scheme: "tide".into(), ..scene() };
        assert_eq!(
            between(&scene(), &after),
            [go("agents"), Step::Panel { panel: Panel::Chat, on: false }, Step::Scheme { id: "tide".into() }]
        );
        let other = Scene { session: Some(("b".into(), "Second".into())), ..scene() };
        assert_eq!(between(&scene(), &other), [Step::Session { title: "Second".into() }]);
        assert_eq!(between(&scene(), &Scene { session: None, ..scene() }), [Step::NewSession]);
        assert!(between(&scene(), &Scene { session: Some(("c".into(), String::new())), ..scene() }).is_empty());
        let renamed = Scene { session: Some(("a".into(), "First, renamed".into())), ..scene() };
        assert!(between(&scene(), &renamed).is_empty());
        let past = Scene { live: false, ..scene() };
        assert!(between(&scene(), &past).is_empty());
        assert_eq!(between(&past, &scene()), [Step::Live]);
        assert_eq!(between(&past, &other), [Step::Session { title: "Second".into() }]);
    }

    #[test]
    fn trying_things_out_records_only_the_last() {
        let mut steps = Vec::new();
        for step in [
            go("map"),
            go("review"),
            Step::Panel { panel: Panel::Chat, on: false },
            Step::Panel { panel: Panel::Chat, on: true },
            Step::Panel { panel: Panel::Timeline, on: false },
            Step::WaitDone,
            Step::WaitDone,
            go("map"),
        ] {
            push(&mut steps, step);
        }
        assert_eq!(
            steps,
            [
                go("review"),
                Step::Panel { panel: Panel::Chat, on: true },
                Step::Panel { panel: Panel::Timeline, on: false },
                Step::WaitDone,
                go("map")
            ]
        );
        let mut many = Vec::new();
        for ix in 0..200 {
            push(&mut many, if ix % 2 == 0 { Step::Live } else { Step::WaitDone });
        }
        assert_eq!(many.len(), super::super::MOST_STEPS);
    }

    #[test]
    fn a_session_is_found_by_its_name_or_a_part() {
        let titles = ["Fix the login flow", "Fix", "fix the build"];
        assert_eq!(closest(&titles, "fix"), Some(1));
        assert_eq!(closest(&titles, " Fix the B"), Some(2));
        assert_eq!(closest(&titles, "deploy"), None);
        assert_eq!(closest(&titles, "  "), None);
    }

    #[test]
    fn steps_survive_the_file_and_every_stage_has_a_name() {
        for (_, _, steps) in examples() {
            let text = serde_json::to_string(&steps).unwrap();
            assert_eq!(serde_json::from_str::<Vec<Step>>(&text).unwrap(), steps);
        }
        for (known, _) in Stage::ALL {
            assert_eq!(stage(stage_id(known)), Some(known));
        }
        assert!(own("macros.run-1") && !own("looks.open"));
    }

    #[test]
    fn moving_past_the_ends_does_nothing() {
        let mut steps = vec![go("map"), Step::Live];
        swap(&mut steps, 0, 0usize.wrapping_sub(1));
        swap(&mut steps, 1, 2);
        assert_eq!(steps, [go("map"), Step::Live]);
        swap(&mut steps, 1, 0);
        assert_eq!(steps, [Step::Live, go("map")]);
    }
}
