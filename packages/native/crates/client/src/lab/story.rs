//! One session told in numbers: who worked, what they did and when, ready to print on a sheet.

use std::collections::BTreeSet;

use serde_json::Value;

use super::touches;
use crate::model::{Id, MessageBody, Millis, Outcome, Part, ToolKind, ToolPart, ToolState};
use crate::store::{RunState, Session, Store};

/// Every kind of step in the order it is shown, with its plain name.
pub const KINDS: [(ToolKind, &str); 8] = [
    (ToolKind::Read, "Reading"),
    (ToolKind::Search, "Searching"),
    (ToolKind::Edit, "Editing"),
    (ToolKind::Shell, "Commands"),
    (ToolKind::Verify, "Checks"),
    (ToolKind::Web, "Web"),
    (ToolKind::Agent, "Delegating"),
    (ToolKind::Other, "Other"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    Working,
    Idle,
    Done,
    Failed,
}

/// One agent. The first is the lead, and a parent always comes before its children.
#[derive(Clone, Debug, PartialEq)]
pub struct Hand {
    pub id: Id,
    pub parent: Option<usize>,
    pub name: String,
    /// The agent's role, such as `coder`.
    pub agent: String,
    pub start: Millis,
    pub end: Option<Millis>,
    pub stand: Stand,
    pub steps: usize,
}

/// One tool call.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub key: String,
    pub hand: usize,
    pub kind: ToolKind,
    pub at: Millis,
    pub failed: bool,
    pub live: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Story {
    pub title: Option<String>,
    pub project: String,
    pub start: Millis,
    /// The last thing that happened, so a session left alone does not grow longer.
    pub end: Millis,
    pub live: bool,
    pub hands: Vec<Hand>,
    /// In the order they began.
    pub steps: Vec<Step>,
    pub files: usize,
    /// Lines added and removed. None when no edit reported them.
    pub lines: Option<(u64, u64)>,
    pub cost: f64,
    pub tokens: f64,
    pub models: Vec<String>,
    /// Older messages or a whole transcript are not loaded, so the counts are too low.
    pub partial: bool,
}

impl Story {
    /// `family` lists the lead first and parents before children. Nothing after `moment` counts.
    pub fn of(store: &Store, family: &[Id], moment: Option<Millis>) -> Self {
        let seen = |at: Millis| moment.is_none_or(|moment| at <= moment);
        let mut story = Self::default();
        let mut known: Vec<&Id> = Vec::new();
        let mut files = BTreeSet::new();
        for id in family {
            let Some(session) = store.session(id).filter(|session| seen(session.info.time.created)) else { continue };
            let ix = story.hands.len();
            let info = &session.info;
            if ix == 0 {
                story.title = info.title.clone().filter(|title| !title.trim().is_empty());
                story.project = folder(&info.location.directory);
                (story.start, story.end) = (info.time.created, info.time.created);
            }
            story.start = story.start.min(info.time.created);
            let transcript = store.transcript(id);
            let messages = transcript.map(|known| known.messages.as_slice()).unwrap_or_default();
            story.partial |= transcript.is_none_or(|known| known.older.is_some());
            let mut end = info.time.created;
            let mut steps = 0;
            let (mut cost, mut tokens) = (0.0, 0.0);
            for message in messages.iter().filter(|message| seen(message.time.created)) {
                end = end.max(message.time.created);
                end = message.time.completed.filter(|done| seen(*done)).map_or(end, |done| end.max(done));
                let MessageBody::Assistant(assistant) = &message.body else { continue };
                if message.time.completed.is_some_and(seen) {
                    cost += assistant.cost.unwrap_or_default();
                    tokens += assistant.tokens.map_or(0.0, |tokens| tokens.total());
                }
                if !assistant.model.id.is_empty() && !story.models.contains(&assistant.model.id) {
                    story.models.push(assistant.model.id.clone());
                }
                for part in &assistant.content {
                    let Part::Tool(tool) = part else { continue };
                    if !seen(tool.time.created) {
                        continue;
                    }
                    let done = tool.time.completed.filter(|done| seen(*done));
                    end = end.max(done.unwrap_or(tool.time.created));
                    steps += 1;
                    let kind = ToolKind::of(&tool.name);
                    let failed = matches!(tool.state, ToolState::Error { .. }) && done.is_some();
                    if kind == ToolKind::Edit && !failed && done.is_some() {
                        let edit = Edit::of(tool);
                        files.extend(edit.files.iter().map(|file| inside(file, &info.location.directory)));
                        if let Some((added, removed)) = edit.lines {
                            let (a, r) = story.lines.unwrap_or_default();
                            story.lines = Some((a + added, r + removed));
                        }
                    }
                    story.steps.push(Step {
                        key: tool.id.clone(),
                        hand: ix,
                        kind,
                        at: tool.time.created,
                        failed,
                        live: moment.is_none() && tool.state.is_live() && session.run.is_live(),
                    });
                }
            }
            // The service keeps the true totals. They only cover now, so the past is added up from the messages.
            story.cost += if moment.is_none() { info.cost } else { cost };
            story.tokens += if moment.is_none() { info.tokens.total() } else { tokens };
            story.end = story.end.max(end);
            let stand = stand(session, end, moment, messages.iter().any(|message| !seen(message.time.created)));
            story.live |= stand == Stand::Working;
            let agent = info.agent.clone().unwrap_or_default();
            let name = info.title.clone().filter(|title| !title.trim().is_empty());
            story.hands.push(Hand {
                id: id.clone(),
                parent: info.parent.as_ref().and_then(|parent| known.iter().position(|one| *one == parent)),
                name: name.unwrap_or_else(|| if agent.is_empty() { "Agent".into() } else { agent.clone() }),
                agent,
                start: info.time.created,
                end: (matches!(stand, Stand::Done | Stand::Failed)).then_some(end),
                stand,
                steps,
            });
            known.push(id);
        }
        story.steps.sort_by(|a, b| a.at.total_cmp(&b.at));
        story.files = files.len();
        story
    }

    /// Steps of each kind that occurred, in the order of [`KINDS`].
    pub fn kinds(&self) -> Vec<(ToolKind, &'static str, usize)> {
        let count = |kind| self.steps.iter().filter(|step| step.kind == kind).count();
        KINDS.iter().map(|(kind, name)| (*kind, *name, count(*kind))).filter(|(.., count)| *count > 0).collect()
    }

    /// The big numbers, each with what it counts.
    pub fn figures(&self, cost: bool) -> Vec<(String, &'static str)> {
        let plural = |count: usize, one: &'static str, many: &'static str| if count == 1 { one } else { many };
        let mut figures = vec![
            (span(self.end - self.start), if self.live { "so far" } else { "from start to end" }),
            (grouped(self.hands.len() as u64), plural(self.hands.len(), "agent", "agents")),
            (grouped(self.steps.len() as u64), plural(self.steps.len(), "step", "steps")),
            (grouped(self.files as u64), plural(self.files, "file changed", "files changed")),
        ];
        if let Some((added, removed)) = self.lines {
            figures.push((format!("+{} \u{2212}{}", grouped(added), grouped(removed)), "lines edited"));
        }
        if self.tokens > 0.0 {
            figures.push((short(self.tokens), "tokens"));
        }
        if cost && self.cost > 0.0 {
            figures.push((money(self.cost), "cost"));
        }
        figures
    }
}

fn stand(session: &Session, end: Millis, moment: Option<Millis>, more: bool) -> Stand {
    let lead = session.info.parent.is_none();
    let over = if lead { Stand::Idle } else { Stand::Done };
    if let Some(moment) = moment {
        // Something later is known, or it still ran: at that moment it was not over yet.
        return if more || (session.run.is_live() && end <= moment) { Stand::Working } else { over };
    }
    if session.run.is_live() {
        return Stand::Working;
    }
    if session.run == RunState::Failed || session.info.outcome == Some(Outcome::Failed) {
        return Stand::Failed;
    }
    over
}

struct Edit {
    files: Vec<String>,
    lines: Option<(u64, u64)>,
}

impl Edit {
    fn of(tool: &ToolPart) -> Self {
        let count = |value: &Value| {
            let of = |key: &str| value.get(key).and_then(Value::as_u64);
            Some((of("additions")?, of("deletions").unwrap_or_default()))
        };
        let metadata = tool.state.metadata();
        let changed = metadata.and_then(|data| data.get("files")?.as_array()).map(Vec::as_slice).unwrap_or_default();
        let named: Vec<String> =
            changed.iter().filter_map(|file| Some(file.get("file")?.as_str()?.to_owned())).collect();
        let each: Vec<(u64, u64)> = changed.iter().filter_map(count).collect();
        Self {
            files: if named.is_empty() { touches::file(tool).into_iter().collect() } else { named },
            lines: if each.is_empty() {
                metadata.and_then(count)
            } else {
                Some(each.iter().fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1)))
            },
        }
    }
}

/// One spelling for one file, whether the agent wrote it relative or absolute.
fn inside(path: &str, directory: &str) -> String {
    let (path, directory) = (path.replace('\\', "/"), directory.replace('\\', "/"));
    let rest = path.strip_prefix(directory.trim_end_matches('/')).filter(|_| !directory.is_empty());
    rest.unwrap_or(&path).trim_start_matches("./").trim_start_matches('/').to_owned()
}

fn folder(directory: &str) -> String {
    directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or_default().to_owned()
}

/// "48s", "27m", "3h 05m", "2d 4h".
pub fn span(ms: Millis) -> String {
    let seconds = (ms / 1000.0).max(0.0) as u64;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
        _ => format!("{}d {}h", seconds / 86_400, seconds / 3600 % 24),
    }
}

/// "12,480".
pub fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// "940", "12.5k", "3.4M".
pub fn short(value: f64) -> String {
    let value = value.max(0.0);
    let one = |value: f64, unit: &str| format!("{value:.1}{unit}").replace(".0", "");
    match value {
        ..1000.0 => format!("{value:.0}"),
        ..100_000.0 => one(value / 1e3, "k"),
        ..999_500.0 => format!("{:.0}k", value / 1e3),
        ..1e9 => one(value / 1e6, "M"),
        _ => one(value / 1e9, "B"),
    }
}

fn money(cost: f64) -> String {
    if cost < 0.01 { "< $0.01".into() } else { format!("${cost:.2}") }
}

/// "28 Dec 2026, 18:05 UTC". The standard library knows no other zone, and a shared picture has readers in many.
pub fn date(at: Millis) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let minutes = (at.max(0.0) / 60_000.0) as i64;
    // Days to a calendar date, counted from 1 March of year 0 so that leap days come last.
    let days = minutes / 1440 + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let name = MONTHS.get(month as usize - 1).copied().unwrap_or_default();
    format!("{day} {name} {year}, {:02}:{:02} UTC", minutes / 60 % 24, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    const NOW: Millis = 1_798_480_000_000.0;

    /// The demo session after `beats` of its script.
    fn session(beats: usize) -> (Store, Vec<Id>) {
        let seed = demo::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        for beat in demo::script(NOW).iter().take(beats) {
            store.apply(&beat.event);
        }
        let mut family = vec![seed.active.clone()];
        family.extend(store.children(&seed.active).iter().map(|child| child.info.id.clone()));
        (store, family)
    }

    #[test]
    fn numbers_add_up_to_what_the_transcripts_say() {
        let (store, family) = session(usize::MAX);
        let story = Story::of(&store, &family, None);
        let cost: f64 = family.iter().map(|id| store.session(id).unwrap().info.cost).sum();
        assert_eq!(story.hands.len(), 5);
        assert_eq!(story.steps.len(), story.hands.iter().map(|hand| hand.steps).sum::<usize>());
        assert_eq!(story.steps.len(), story.kinds().iter().map(|(.., count)| count).sum::<usize>());
        assert!((story.cost - cost).abs() < 1e-9);
        assert_eq!(story.files, 5);
        assert_eq!(story.lines, Some((46, 3)));
        assert!(!story.partial);
        assert!(story.steps.windows(2).all(|pair| pair[0].at <= pair[1].at));
        let figures = story.figures(true);
        assert!(figures.contains(&(story.steps.len().to_string(), "steps")));
        assert!(figures.contains(&(format!("${cost:.2}"), "cost")));
        assert!(story.figures(false).iter().all(|(_, label)| *label != "cost"));
    }

    #[test]
    fn the_past_shows_nothing_newer() {
        let (store, family) = session(usize::MAX);
        let all = Story::of(&store, &family, None);
        let middle = all.steps[all.steps.len() / 2].at;
        let then = Story::of(&store, &family, Some(middle));
        assert!(then.steps.len() < all.steps.len());
        assert!(then.steps.iter().all(|step| step.at <= middle));
        assert!(then.end <= middle && then.cost < all.cost);
    }

    #[test]
    fn missing_pages_are_admitted() {
        let (mut store, family) = session(0);
        let messages = store.transcript(&family[0]).unwrap().messages.clone();
        store.set_messages(&family[0], messages, Some("more".into()));
        assert!(Story::of(&store, &family, None).partial);
    }

    #[test]
    fn numbers_and_dates_read_plainly() {
        assert_eq!(span(3.0 * 3_600_000.0 + 5.0 * 60_000.0), "3h 05m");
        assert_eq!(span(-5.0), "0s");
        assert_eq!((grouped(1_234_567), grouped(999)), ("1,234,567".into(), "999".into()));
        assert_eq!([940.0, 12_500.0, 640_000.0, 3_400_000.0].map(short), ["940", "12.5k", "640k", "3.4M"]);
        assert_eq!(date(0.0), "1 Jan 1970, 00:00 UTC");
        assert_eq!(date(951_782_400_000.0), "29 Feb 2000, 00:00 UTC");
        assert_eq!(date(1_798_480_000_000.0), "28 Dec 2026, 17:46 UTC");
        assert_eq!(inside(r"C:\work\harbor\src\a.ts", r"C:\work\harbor"), "src/a.ts");
        assert_eq!(inside("./src/a.ts", "/home/me"), "src/a.ts");
    }
}
