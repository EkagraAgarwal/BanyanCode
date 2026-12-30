//! How a file came to be: every edit agents made to it, as versions whose lines keep who they are.
//!
//! It starts from the file as it is now and takes the edits back one by one, newest first. A line that
//! stays through an edit is the same line in both versions, so a view can move it instead of redrawing it.

use super::case::touches;
use super::why::{Agent, Hunk, Kind, parse};
use crate::model::*;
use crate::store::Store;

/// Older edits than these are not worth waiting for.
const MOST: usize = 400;

/// One edit as the transcript tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    /// Index in [`Lapse::agents`].
    pub agent: usize,
    pub at: Millis,
    pub patch: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub agent: usize,
    pub at: Millis,
    pub added: u32,
    pub removed: u32,
    /// Where its largest change starts and how many lines that is, in the version after it.
    pub spot: (u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    /// The step that wrote it. None when it was there before.
    pub step: Option<u32>,
}

/// A line on its way from one version to another. No `from` is a new line, no `to` a removed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moved {
    pub line: u32,
    pub from: Option<u32>,
    pub to: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lapse {
    pub agents: Vec<Agent>,
    pub steps: Vec<Step>,
    /// Every line that ever was.
    pub lines: Vec<Line>,
    /// Lines of each version, as places in `lines`. One more than there are steps.
    pub versions: Vec<Vec<u32>>,
    /// Edits before the first step that do not fit the file, because something else changed it as well.
    pub unknown: usize,
}

/// The story the demo tells about a file: a written one for the passkey routes, one edit for the others.
pub fn demo(path: &str, now: Millis, diffs: &[FileDiff]) -> Option<Lapse> {
    #[derive(serde::Deserialize)]
    struct Told {
        path: String,
        agents: std::collections::BTreeMap<String, String>,
        now: String,
        edits: Vec<Change>,
    }
    #[derive(serde::Deserialize)]
    struct Change {
        agent: String,
        minute: f64,
        patch: String,
    }
    let agent = |name: &str, title: &str| Agent {
        session: Id::from(name.to_owned()),
        name: name.to_owned(),
        title: title.to_owned(),
    };
    let told: Told = serde_json::from_str(include_str!("../demo_lapse.json")).ok()?;
    if told.path == path {
        let mut names: Vec<&String> = told.agents.keys().collect();
        names.sort_by_key(|name| told.edits.iter().position(|change| change.agent == **name));
        let agents = names.iter().map(|name| agent(name, &told.agents[*name])).collect();
        let edits = told.edits.iter().map(|change| Raw {
            agent: names.iter().position(|name| **name == change.agent).unwrap_or_default(),
            at: now - (34.0 - change.minute) * 60_000.0,
            patch: Some(change.patch.clone()),
        });
        return Some(Lapse::new(&told.now, agents, edits.collect()));
    }
    let patch = &diffs.iter().find(|diff| diff.file == path)?.patch;
    let lines = parse(patch).hunks.into_iter().flat_map(|hunk| hunk.lines);
    let text =
        lines.filter(|(kind, _)| *kind != Kind::Delete).fold(String::new(), |text, (_, line)| text + &line + "\n");
    let edits = vec![Raw { agent: 0, at: now - 120_000.0, patch: Some(patch.clone()) }];
    Some(Lapse::new(&text, vec![agent("coder", "Make the change")], edits))
}

/// The finished edits to one file by the agents that work in `folder`, oldest first.
pub fn edits<'a>(
    store: &Store,
    family: impl Iterator<Item = &'a Id>,
    folder: &str,
    path: &str,
) -> (Vec<Agent>, Vec<Raw>) {
    let plain = |folder: &str| folder.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let mut found = (Vec::new(), Vec::new());
    for id in family {
        let (Some(session), Some(transcript)) = (store.session(id), store.transcript(id)) else { continue };
        let home = &session.info.location.directory;
        // An agent in a worktree of its own changed another copy of the file.
        if plain(home) != plain(folder) {
            continue;
        }
        let before = found.1.len();
        for message in &transcript.messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                let Part::Tool(tool) = part else { continue };
                if ToolKind::of(&tool.name) != ToolKind::Edit || !matches!(tool.state, ToolState::Completed { .. }) {
                    continue;
                }
                let own = touches(tool, home).into_iter().filter(|touch| touch.path.eq_ignore_ascii_case(path));
                found.1.extend(own.map(|touch| Raw {
                    agent: found.0.len(),
                    at: tool.time.completed.unwrap_or(tool.time.created),
                    patch: touch.patch,
                }));
            }
        }
        if found.1.len() > before {
            let filled = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
            found.0.push(Agent {
                session: id.clone(),
                name: filled(&session.info.agent).unwrap_or_else(|| "agent".to_owned()),
                title: filled(&session.info.title).unwrap_or_else(|| "Untitled session".to_owned()),
            });
        }
    }
    found.1.sort_by(|a, b| a.at.total_cmp(&b.at));
    found
}

impl Lapse {
    /// Takes `edits` back from the file as it is `now`.
    pub fn new(now: &str, agents: Vec<Agent>, mut edits: Vec<Raw>) -> Self {
        let mut found = Self { agents, unknown: edits.len().saturating_sub(MOST), ..Default::default() };
        edits.drain(..found.unknown);
        found.lines = now.lines().map(|text| Line { text: text.to_owned(), step: None }).collect();
        found.versions.push((0..found.lines.len() as u32).collect());
        while let Some(edit) = edits.pop() {
            let patch = edit.patch.as_deref().map(parse).unwrap_or_default();
            let step = edits.len() as u32;
            let undone = (!patch.hunks.is_empty()).then(|| found.undo(&patch.hunks, step)).flatten();
            let Some((before, mut undone)) = undone else {
                found.unknown += edits.len() + 1;
                let gone = edits.len() as u32 + 1;
                for line in &mut found.lines {
                    line.step = line.step.map(|step| step - gone);
                }
                break;
            };
            (undone.agent, undone.at) = (edit.agent, edit.at);
            found.versions.push(before);
            found.steps.push(undone);
        }
        found.versions.reverse();
        found.steps.reverse();
        found
    }

    /// The version before `hunks` were applied to the oldest one known so far.
    fn undo(&mut self, hunks: &[Hunk], step: u32) -> Option<(Vec<u32>, Step)> {
        let now = self.versions.last()?;
        let mut before = Vec::with_capacity(now.len());
        let mut fresh: Vec<Line> = Vec::new();
        let mut wrote = Vec::new();
        let (mut done, mut shift, mut largest) = (0usize, 0i64, 0);
        let mut found = Step { agent: 0, at: 0.0, added: 0, removed: 0, spot: (0, 0) };
        for hunk in hunks {
            let new: Vec<&str> =
                hunk.lines.iter().filter(|(kind, _)| *kind != Kind::Delete).map(|(_, text)| text.trim_end()).collect();
            let expected = hunk.at.map_or(done as i64, |at| i64::from(at) - 1 + shift).max(done as i64) as usize;
            let at = self.locate(now, &new, done, expected)?;
            before.extend(&now[done..at]);
            let mut next = at;
            let (mut run, mut run_at) = (0u32, 0u32);
            for (kind, text) in &hunk.lines {
                match kind {
                    Kind::Same => {
                        before.push(now[next]);
                        next += 1;
                        run = 0;
                        continue;
                    }
                    Kind::Add => {
                        wrote.push(now[next]);
                        next += 1;
                        found.added += 1;
                    }
                    Kind::Delete => {
                        before.push((self.lines.len() + fresh.len()) as u32);
                        fresh.push(Line { text: text.clone(), step: None });
                        found.removed += 1;
                    }
                }
                if run == 0 {
                    run_at = next as u32 - u32::from(*kind == Kind::Add);
                }
                run += 1;
                if run > largest {
                    largest = run;
                    found.spot = (run_at, (next as u32).saturating_sub(run_at));
                }
            }
            shift += hunk.lines.iter().fold(0, |sum, (kind, _)| match kind {
                Kind::Add => sum + 1,
                Kind::Delete => sum - 1,
                Kind::Same => sum,
            });
            done = next;
        }
        before.extend(&now[done..]);
        for line in wrote {
            self.lines[line as usize].step = Some(step);
        }
        self.lines.append(&mut fresh);
        Some((before, found))
    }

    /// Where `text` stands in a version, at `from` or later, as close to `expected` as can be. Later
    /// changes that no agent made may have moved it.
    fn locate(&self, version: &[u32], text: &[&str], from: usize, expected: usize) -> Option<usize> {
        let last = version.len().checked_sub(text.len()).filter(|last| *last >= from)?;
        let expected = expected.min(last);
        let fits = |at: usize| {
            version[at..].iter().zip(text).all(|(line, text)| self.lines[*line as usize].text.trim_end() == *text)
        };
        (0..=(expected - from).max(last - expected)).find_map(|away| {
            let above = expected.checked_sub(away).filter(|at| *at >= from && fits(*at));
            above.or_else(|| Some(expected + away).filter(|at| *at <= last && fits(*at)))
        })
    }

    pub fn text(&self, version: usize) -> String {
        let lines = self.versions.get(version).into_iter().flatten();
        lines.fold(String::new(), |text, line| text + &self.lines[*line as usize].text + "\n")
    }

    /// How every line gets from one version to another: those that stay and arrive in order, then those that go.
    pub fn between(&self, from: usize, to: usize) -> Vec<Moved> {
        let (Some(old), Some(new)) = (self.versions.get(from), self.versions.get(to)) else { return Vec::new() };
        let mut places = vec![None; self.lines.len()];
        for (ix, line) in old.iter().enumerate() {
            places[*line as usize] = Some(ix as u32);
        }
        let mut moved: Vec<Moved> = Vec::with_capacity(new.len() + 16);
        for (ix, line) in new.iter().enumerate() {
            moved.push(Moved { line: *line, from: places[*line as usize].take(), to: Some(ix as u32) });
        }
        moved.extend(old.iter().filter_map(|line| {
            let from = places[*line as usize]?;
            Some(Moved { line: *line, from: Some(from), to: None })
        }));
        moved
    }

    /// The agent that wrote a line, unless it was there before.
    pub fn author(&self, line: u32) -> Option<usize> {
        let step = self.lines.get(line as usize)?.step?;
        Some(self.steps.get(step as usize)?.agent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(patch: &str) -> Raw {
        Raw { agent: 0, at: 0.0, patch: Some(patch.to_owned()) }
    }

    /// A unified diff that puts `new` in place of `count` lines at `at`, with up to three lines around it.
    fn diff(old: &[String], at: usize, count: usize, new: &[String]) -> String {
        let (from, to) = (at.saturating_sub(3), (at + count + 3).min(old.len()));
        let lines = [
            old[from..at].iter().map(|line| format!(" {line}")).collect::<Vec<_>>(),
            old[at..at + count].iter().map(|line| format!("-{line}")).collect(),
            new.iter().map(|line| format!("+{line}")).collect(),
            old[at + count..to].iter().map(|line| format!(" {line}")).collect(),
        ]
        .concat();
        let start = if from == to { 0 } else { from + 1 };
        let (was, is) = (to - from, to - from - count + new.len());
        format!("--- a\n+++ b\n@@ -{start},{was} +{start},{is} @@\n{}\n", lines.join("\n"))
    }

    #[test]
    fn every_version_comes_back_and_lines_that_stay_are_the_same_line() {
        let mut seed = 7u64;
        let mut roll = |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % below.max(1)
        };
        let mut file: Vec<String> = Vec::new();
        let (mut texts, mut edits) = (vec![String::new()], Vec::new());
        for step in 0..60 {
            let at = roll(file.len() + 1);
            let count = roll(4).min(file.len() - at);
            // Few different lines, so the same text stands in many places.
            let new: Vec<String> = (0..1 + roll(5)).map(|_| format!("  line {}", roll(9))).collect();
            edits.push(raw(&diff(&file, at, count, &new)));
            file.splice(at..at + count, new);
            texts.push(file.iter().map(|line| format!("{line}\n")).collect());
            assert_eq!(edits.len(), step + 1);
        }
        let lapse = Lapse::new(&texts[60], Vec::new(), edits);
        assert_eq!((lapse.unknown, lapse.steps.len(), lapse.versions.len()), (0, 60, 61));
        for (version, text) in texts.iter().enumerate() {
            assert_eq!(&lapse.text(version), text, "version {version}");
        }
        for step in 0..60 {
            let moved = lapse.between(step, step + 1);
            let new = moved.iter().filter(|line| line.from.is_none()).count() as u32;
            let gone = moved.iter().filter(|line| line.to.is_none()).count() as u32;
            assert_eq!((new, gone), (lapse.steps[step].added, lapse.steps[step].removed));
            for line in moved.iter().filter(|line| line.from.is_none()) {
                assert_eq!(lapse.lines[line.line as usize].step, Some(step as u32));
            }
            let (at, count) = lapse.steps[step].spot;
            assert!((at + count) as usize <= lapse.versions[step + 1].len());
        }
        let back = lapse.between(60, 0);
        assert!(back.iter().all(|line| line.to.is_none()) && back.len() == file.len());
    }

    #[test]
    fn changes_nobody_reported_move_a_hunk_and_a_stranger_ends_the_story() {
        let edits = vec![
            raw("@@ -1,2 +1,2 @@\n-never here\n+gone since\n x\n"),
            raw("@@ -1,2 +1,3 @@\n a\n+b\n c\n"),
            raw("@@ -2,2 +2,2 @@\n b\n-c\n+d\n"),
        ];
        let lapse = Lapse::new("// added by hand\n//\na\nb\nd\n", Vec::new(), edits);
        assert_eq!(lapse.unknown, 1);
        assert_eq!(lapse.steps.len(), 2);
        assert_eq!(lapse.text(0), "// added by hand\n//\na\nc\n");
        assert_eq!(lapse.steps[1].spot, (4, 1));
        let by: Vec<_> = lapse.versions[2].iter().map(|line| lapse.lines[*line as usize].step).collect();
        assert_eq!(by, [None, None, None, Some(0), Some(1)]);
    }

    #[test]
    fn the_demo_tells_a_whole_story() {
        let seed = crate::demo::seed(1_000_000.0);
        for file in &seed.diffs {
            let lapse = demo(&file.file, 0.0, &seed.diffs).unwrap();
            assert_eq!(lapse.unknown, 0, "{}", file.file);
            assert_eq!(lapse.steps.len(), if file.file.ends_with("passkey-routes.ts") { 9 } else { 1 });
        }
        assert_eq!(demo("nowhere.ts", 0.0, &seed.diffs), None);
    }

    #[test]
    fn a_file_that_was_deleted_comes_back() {
        let edits = vec![raw("@@ -0,0 +1,2 @@\n+a\n+b\n"), raw("--- a\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n")];
        let lapse = Lapse::new("", Vec::new(), edits);
        assert_eq!((lapse.text(0), lapse.text(1), lapse.text(2)), (String::new(), "a\nb\n".into(), String::new()));
        assert_eq!(lapse.steps[1].spot, (0, 0));
    }

    #[test]
    fn an_edit_without_its_diff_stops_there() {
        let edits = vec![Raw { patch: None, ..raw("") }, raw("@@ -1 +1 @@\n-a\n+b\n")];
        let lapse = Lapse::new("b\n", Vec::new(), edits);
        assert_eq!((lapse.unknown, lapse.steps.len()), (1, 1));
        assert_eq!(Lapse::new("b\n", Vec::new(), Vec::new()).versions.len(), 1);
    }
}
