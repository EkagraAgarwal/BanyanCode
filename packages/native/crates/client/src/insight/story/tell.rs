//! Writes every episode down as a chapter.

use rustc_hash::FxHashSet;

use super::episode::{Act, Deed, Episode, Trouble, episodes, trouble};
use super::words::{Line, article, capital, clip, list, many, number, opening, plural, span, times};
use super::{Actor, Change, Chapter, Quote, Story, Strip, Tone, Turning};
use crate::insight::case::{Case, Record};
use crate::model::*;

/// A busy agent that has been silent for this long is no longer called running.
const PAUSE: Millis = 10.0 * 60_000.0;

/// The story of a session as it stood at `moment`.
pub fn tell(case: &Case, moment: Millis) -> Story {
    let Some(root) = case.root() else { return Story::default() };
    let cast = cast(case);
    let episodes = episodes(case);
    let ended = root.info.time.idle.unwrap_or(root.info.time.updated) <= moment;
    let outcome = root.info.outcome.filter(|_| ended);
    let from = episodes.iter().map(Episode::from).fold(f64::INFINITY, f64::min);
    let from = if from.is_finite() { from } else { root.info.time.created };
    let to = episodes.iter().map(Episode::to).fold(from, f64::max);
    let live = |episode: &Episode| outcome.is_none() && episode.steps.iter().any(|step| step.open);
    // Between two steps nothing is open, but an agent that is busy goes on.
    let busy = |record: &Record| {
        let time = &record.info.time;
        time.busy.is_some_and(|busy| busy <= moment && busy > time.idle.filter(|idle| *idle <= moment).unwrap_or(0.0))
    };
    let between = outcome.is_none() && moment - to < PAUSE && case.records.iter().any(busy);
    let running = between || episodes.iter().any(live);
    let request =
        episodes.iter().filter_map(|episode| episode.asked.as_ref()).map(|asked| asked.text).collect::<String>();
    let mut teller = Teller {
        case,
        cast: &cast,
        noun: if mends(&request) { "fix" } else { "version" },
        titles: FxHashSet::default(),
        told: FxHashSet::default(),
        requests: 0,
        last_check: None,
        done: outcome.is_some(),
        worked: episodes.iter().flat_map(Episode::deeds).next().is_some(),
    };
    let mut chapters: Vec<Chapter> = Vec::new();
    for (ix, episode) in episodes.iter().enumerate() {
        let meanwhile = chapters.last().is_some_and(|last| last.to - episode.from() > 2_000.0);
        let mut chapter = teller.chapter(episode, meanwhile, ix + 1 == episodes.len());
        chapter.open = live(episode);
        chapters.push(chapter);
    }
    let files = merge(chapters.iter().flat_map(|chapter| chapter.files.iter().cloned()));
    let placed: f64 = chapters.iter().filter_map(|chapter| chapter.cost).sum();
    // Looking back, the session's own total already holds what came later.
    let total = if ended || running { case.records.iter().map(|record| record.info.cost).sum() } else { placed };
    let cost = f64::max(total, placed);
    let mut story = Story {
        title: root.title().to_owned(),
        directory: root.info.location.directory.clone(),
        from,
        to,
        running,
        outcome,
        partial: case.is_partial(),
        cost,
        unplaced: Some(cost - placed).filter(|rest| *rest > cost * 0.03).unwrap_or_default(),
        strip: Strip::new(case, &cast, moment),
        summary: Line::default(),
        ending: Vec::new(),
        cast: Vec::new(),
        chapters,
        files,
    };
    story.summary = summary(&story, &episodes, case.records.len());
    story.ending = ending(&story, &teller, &episodes);
    let untold = case.records.iter().filter(|record| record.info.cost > 0.0 && record.assistants().next().is_none());
    let untold = untold.count();
    if untold > 0 && !story.chapters.is_empty() {
        let agents = many(untold, "agent");
        story.ending.push(Line::new(format!("The steps of {agents} are not loaded, so no chapter tells of them.")));
    }
    story.cast = cast;
    story
}

/// Whether the user asked for something to be mended.
fn mends(request: &str) -> bool {
    let request = request.to_lowercase();
    let mut words = request.split(|c: char| !c.is_alphanumeric());
    words.any(|word| {
        matches!(word, "fix" | "fixes" | "bug" | "bugs" | "broken" | "repair" | "crash" | "crashes" | "regression")
    })
}

const ORDINALS: [&str; 9] = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth"];

/// The agent's kind as a noun: "scout", "build agent".
fn role(agent: &str) -> String {
    const NOUNS: &[&str] = &[
        "scout",
        "coder",
        "tester",
        "reviewer",
        "writer",
        "planner",
        "researcher",
        "orchestrator",
        "architect",
        "explorer",
        "debugger",
        "designer",
        "critic",
        "librarian",
        "advisor",
        "builder",
        "worker",
        "agent",
        "engineer",
        "analyst",
        "editor",
        "auditor",
    ];
    let name = agent.trim().to_lowercase().replace(['_', '-'], " ");
    let last = name.split(' ').next_back().unwrap_or_default();
    if NOUNS.contains(&last) { name } else { format!("{name} agent") }
}

fn cast(case: &Case) -> Vec<Actor> {
    let roles: Vec<String> = case.records.iter().map(|record| role(record.agent())).collect();
    let alone = case.records.len() == 1;
    case.records
        .iter()
        .enumerate()
        .map(|(ix, record)| {
            let role = &roles[ix];
            let same = |ix: &usize| *ix > 0 && roles[*ix] == *role;
            let (before, all) = ((0..ix).filter(same).count(), (0..roles.len()).filter(same).count());
            let name = match () {
                () if ix == 0 && !alone => "the lead".into(),
                () if ix == 0 || all == 1 => format!("the {role}"),
                () => ORDINALS
                    .get(before)
                    .map_or_else(|| format!("{role} {}", before + 1), |ordinal| format!("the {ordinal} {role}")),
            };
            Actor {
                session: record.info.id.clone(),
                name,
                agent: record.agent().to_owned(),
                model: record.info.model.as_ref().map(|model| model.id.clone()).unwrap_or_default(),
                task: if ix == 0 { String::new() } else { record.title().to_owned() },
                cost: record.info.cost,
            }
        })
        .collect()
}

struct Teller<'a> {
    case: &'a Case,
    cast: &'a [Actor],
    /// What a change is called: "fix" when the user asked for one.
    noun: &'static str,
    titles: FxHashSet<String>,
    /// Agents whose task the reader knows already.
    told: FxHashSet<usize>,
    requests: usize,
    /// The last check that ended so far: its command, whether it passed, and when.
    last_check: Option<(String, bool, Millis)>,
    /// The lead has ended, so the last chapter is really the last one.
    done: bool,
    /// Any tool was used at all.
    worked: bool,
}

impl Teller<'_> {
    fn name(&self, ix: usize) -> &str {
        self.cast.get(ix).map_or("the agent", |actor| &actor.name)
    }

    /// "a scout", "a second coder".
    fn some(&self, ix: usize) -> String {
        let name = self.name(ix);
        let Some(rest) = name.strip_prefix("the ") else { return name.to_owned() };
        if ix == 0 {
            return name.to_owned();
        }
        match rest.strip_prefix("first ") {
            Some(role) => format!("{} {role}", article(role)),
            None => format!("{} {rest}", article(rest)),
        }
    }

    fn chapter(&mut self, episode: &Episode, meanwhile: bool, last: bool) -> Chapter {
        let who = episode.records();
        let lead = who[0] == 0;
        let trouble = trouble(episode);
        let files = files(self.case, episode);
        let closing = last && lead && self.done;
        let (title, tone) = self.title(episode, trouble.as_ref(), &files, closing);
        let opener = match episode.quiet {
            Some(quiet) => format!("After {} of quiet, ", span(quiet)),
            None if meanwhile && episode.asked.is_none() => "Meanwhile, ".into(),
            None => String::new(),
        };
        let mut prose = self.introduce(episode, &title);
        prose = prose.join(self.account(episode, trouble.as_ref(), closing));
        prose = open_with(&opener, prose);
        let turning = self.turning(episode, trouble.as_ref());
        let costs: Vec<f64> =
            episode.steps.iter().chain(&episode.handed).filter_map(|step| step.assistant.cost).collect();
        for deed in episode.deeds().filter(|deed| deed.act == Act::Check && !deed.is_open()) {
            self.last_check = Some((deed.target().to_owned(), deed.failed.is_none(), deed.end()));
        }
        Chapter {
            title,
            tone,
            from: episode.from(),
            to: episode.to(),
            cost: (!costs.is_empty()).then(|| costs.iter().sum()),
            asked: episode.asked.as_ref().and_then(|asked| {
                let text = opening(asked.text, 420).unwrap_or_else(|| clip(asked.text, 420));
                let session = self.case.records.get(asked.record)?.info.id.clone();
                (!text.is_empty()).then(|| Quote { by: "You".into(), text, session, at: asked.at })
            }),
            prose,
            quotes: self.quotes(episode, trouble.as_ref()),
            turning,
            files,
            open: false,
            who,
        }
    }

    fn title(
        &mut self,
        episode: &Episode,
        trouble: Option<&Trouble>,
        files: &[Change],
        closing: bool,
    ) -> (String, Tone) {
        let ix = episode.record();
        let hands = self.children(episode);
        let task = self.cast.get(ix).map(|actor| actor.task.clone()).unwrap_or_default();
        let checks: Vec<&Deed> = episode.deeds().filter(|deed| deed.act == Act::Check && !deed.is_open()).collect();
        let tests = checks.last().is_some_and(|deed| deed.target().contains("test"));
        let (passes, pass) = if tests { ("the tests passed", "tests") } else { ("the check passed", "check") };
        let names: Vec<String> = files.iter().map(|file| short(&file.path)).collect();
        let new = episode.deeds().filter(|deed| deed.act == Act::Change).all(makes_file);
        let changed = match names.len() {
            0 => String::new(),
            1 if new => format!("A new {}", names[0]),
            1 | 2 => format!("Changes to {}", list(&names)),
            count => format!("Changes to {}", many(count, "file")),
        };
        let mut options: Vec<String> = Vec::new();
        let tone;
        if let Some(asked) = &episode.asked {
            self.requests += 1;
            let start = match self.requests {
                _ if asked.cut_in => "You stepped in",
                1 => "The request",
                2 => "A second request",
                3 => "A third request",
                _ => "Another request",
            };
            let rest = match (&hands[..], trouble) {
                (_, Some(Trouble { passed: None, .. })) => ", and a check that failed".into(),
                (_, Some(_)) => format!(", and a {} that did not hold at first", self.noun),
                ([], _) if !files.is_empty() && !checks.is_empty() => {
                    format!(", a change, and a passing {}", pass.trim_end_matches('s'))
                }
                ([], _) if !files.is_empty() => {
                    if self.requests == 1 {
                        ", and the first changes".into()
                    } else {
                        ", and more changes".into()
                    }
                }
                ([], _) if episode.deeds().next().is_some() => ", and a first look".into(),
                ([], _) => String::new(),
                ([child], _) => format!(", handed to {}", self.some(*child)),
                (hands, _) => format!(", split between {}", crowd(self, hands)),
            };
            options.push(format!("{start}{rest}"));
            options.push(start.to_owned());
            tone = Tone::Asked;
        } else if let Some(trouble) = trouble {
            let deeds: Vec<&Deed> = episode.deeds().collect();
            let before =
                || deeds[..trouble.first].iter().filter(|deed| deed.act == Act::Change).flat_map(|deed| &deed.touches);
            let only_tests = before().next().is_some() && before().all(|touch| is_test(&touch.path));
            let tries = trouble.count + usize::from(trouble.passed.is_some());
            let same = same_check(&deeds, trouble);
            match trouble.passed {
                Some(_) if trouble.count == 1 => {
                    options.push(match before().next() {
                        Some(_) if only_tests => "The new test failed first, then passed".into(),
                        Some(_) => format!("The first {} did not hold", self.noun),
                        None => "A failing check came first".into(),
                    });
                    options.push(format!("{changed}, on the second try"));
                }
                Some(_) if same => options.push(format!("It took {} tries", number(tries))),
                Some(_) => options.push(format!("{} failed checks, then a pass", capital(&number(trouble.count)))),
                None if trouble.count == 1 => options.push("The check failed".into()),
                None if same => options.push(format!("{} tries, and it still failed", capital(&number(trouble.count)))),
                None => options.push(format!("{} checks failed", capital(&number(trouble.count)))),
            }
            if let Some(name) = names.last() {
                options.push(format!("{}, this time with {name}", options[0]));
            }
            tone = if trouble.passed.is_some() { Tone::Recovered } else { Tone::Failed };
        } else if episode.records().len() > 1 {
            options.push(format!("{} looked around", capital(&crowd(self, &episode.records()))));
            tone = Tone::Looked;
        } else if ix > 0 && episode.first && !task.is_empty() {
            let who = capital(&self.some(ix));
            options.push(match imperative(&task) {
                Some(task) => format!("{who} set out to {task}"),
                None => format!("{who} took on \u{201c}{}\u{201d}", clip(&task, 70)),
            });
            tone = if !files.is_empty() {
                Tone::Changed
            } else if checks.is_empty() {
                Tone::Looked
            } else {
                Tone::Checked
            };
            self.told.insert(ix);
        } else if !files.is_empty() {
            if checks.is_empty() {
                options.push(changed.clone());
            } else {
                options.push(format!("{changed}, and {passes}"));
                options.push(format!("{changed}, and {passes} again"));
            }
            options.push(format!("More changes to {}", list(&names[..names.len().min(2)])));
            options.push(format!("{changed}, once more"));
            tone = Tone::Changed;
        } else if !hands.is_empty() {
            options.push(format!("More work was handed to {}", crowd(self, &hands)));
            tone = Tone::Handed;
        } else if !checks.is_empty() {
            options.push(if closing {
                "Checked, and handed back".into()
            } else {
                format!("{} checked the work", capital(self.name(ix)))
            });
            tone = Tone::Checked;
        } else if closing && episode.steps.iter().any(|step| step.said().next().is_some()) {
            options.push("The work was handed back".into());
            tone = Tone::Said;
        } else if episode.deeds().next().is_some() {
            options.push(format!("{} looked again", capital(self.name(ix))));
            options.push(format!("{} took another look", capital(self.name(ix))));
            tone = Tone::Looked;
        } else if episode.steps.iter().any(|step| step.open) {
            options.push(format!("{} began its next step", capital(self.name(ix))));
            tone = Tone::Said;
        } else {
            options.push(format!("{} gave an update", capital(self.name(ix))));
            tone = Tone::Said;
        }
        let fresh = options.iter().find(|title| !title.starts_with(',') && !self.titles.contains(*title));
        let title = capital(fresh.or(options.first()).map_or("", String::as_str));
        self.titles.insert(title.clone());
        (title, tone)
    }

    /// Agents started in this episode, each once.
    fn children(&self, episode: &Episode) -> Vec<usize> {
        let mut children = Vec::new();
        for child in episode.deeds().filter_map(|deed| deed.child) {
            if !children.contains(&child) {
                children.push(child);
            }
        }
        children
    }

    /// Who the chapter is about and what they were asked to do, unless the reader knows.
    fn introduce(&mut self, episode: &Episode, title: &str) -> Line {
        let records = episode.records();
        if records.len() > 1 {
            let tasks: Vec<String> = records.iter().filter_map(|ix| self.task(*ix)).collect();
            let line = Line::new(format!("{} agents worked side by side", capital(&number(records.len()))));
            self.told.extend(records);
            if tasks.is_empty() {
                return line.say(".");
            }
            return tasks_line(line.say(", on "), &tasks[..tasks.len().min(3)], tasks.len()).say(".");
        }
        let ix = episode.record();
        if ix == 0 || !episode.first || title.contains(" set out to ") || title.contains(" took on ") {
            return Line::default();
        }
        let Some(task) = self.task(ix).filter(|_| self.told.insert(ix)) else { return Line::default() };
        let parent = self.case.records[ix].info.parent.as_deref().and_then(|id| self.case.position(id));
        match parent.filter(|_| episode.handed.is_some()) {
            Some(parent) => Line::new(format!("{} brought in {} for ", capital(self.name(parent)), self.some(ix)))
                .quote(&task)
                .say("."),
            None => Line::new(format!("The task of {} was ", self.name(ix))).quote(&task).say("."),
        }
    }

    fn task(&self, ix: usize) -> Option<String> {
        self.cast.get(ix).map(|actor| clip(&actor.task, 90)).filter(|task| !task.is_empty())
    }

    fn account(&mut self, episode: &Episode, trouble: Option<&Trouble>, closing: bool) -> Line {
        let group = episode.records().len() > 1;
        let name = if group { "together they".to_owned() } else { self.name(episode.record()).to_owned() };
        let all: Vec<&Deed> = episode.deeds().collect();
        let split = trouble.map_or(all.len(), |trouble| trouble.first);
        let early: Vec<&Deed> = all[..split].iter().copied().filter(|deed| !deed.is_open()).collect();
        let mut line = Line::default();
        let mut subject = Subject { name, used: false, group };

        for group in groups(&early) {
            let next = match group {
                Group::Work(deeds) => work(&deeds, &mut subject),
                Group::Hand => self.hand_out(episode, &mut subject).unwrap_or_default(),
                Group::Checks(deeds) => passed(&deeds, &mut subject),
            };
            line = line.join(next);
        }
        if let Some(trouble) = trouble {
            line = line.join(self.struggle(&all, trouble, &mut subject));
            // Work handed out after the first failure is still worth a word.
            if !early.iter().any(|deed| deed.act == Act::Hand) {
                line = line.join(self.hand_out(episode, &mut subject).unwrap_or_default());
            }
        }
        let failed = episode.deeds().filter(|deed| deed.act != Act::Check && deed.failed.is_some()).count();
        if failed > 0 {
            let calls = many(failed, if trouble.is_some() { "other call" } else { "call" });
            line = line.join(Line::new(format!("{} ended with an error along the way.", capital(&calls))));
        }
        let broken: Vec<&str> = episode
            .steps
            .iter()
            .filter_map(|step| step.assistant.error.as_ref())
            .map(|error| error.message.lines().next().unwrap_or_default())
            .collect();
        if let Some(last) = broken.last() {
            let often = if broken.len() == 1 { "A step".to_owned() } else { capital(&many(broken.len(), "step")) };
            let line_ = Line::new(format!("{often} broke off with an error"));
            let end = if last.is_empty() { line_.say(".") } else { line_.say(": ").quote(&clip(last, 140)).say(".") };
            line = line.join(end);
        }
        if episode.condensed {
            line = line.join(Line::new("Older messages were summed up here to make room."));
        }
        if line.text.is_empty() && !episode.steps.is_empty() {
            let open = episode.steps.iter().any(|step| step.open);
            line = match self.last_check.as_ref().filter(|_| closing) {
                _ if open => Line::new(format!("{} had only just begun.", capital(&subject.name))),
                Some((command, false, at)) => Line::new(format!(
                    "{} closed with a report and ran nothing more. The last check before it, ",
                    capital(&subject.name)
                ))
                .code(&clip(command, 80))
                .say(format!(", had failed {} earlier.", span(episode.from() - at))),
                _ if closing && self.worked => {
                    Line::new(format!("{} closed with a report and ran nothing more.", capital(&subject.name)))
                }
                _ if closing => Line::new(format!(
                    "{} answered in words. The transcript shows no edits and no commands.",
                    capital(&subject.name)
                )),
                _ => Line::new(format!("{} wrote a message and used no tools.", capital(&subject.name))),
            };
        }
        if let Some(deed) = episode.deeds().filter(|deed| deed.is_open()).last() {
            line = line.join(ongoing(deed));
        }
        line
    }

    fn hand_out(&mut self, episode: &Episode, subject: &mut Subject) -> Option<Line> {
        let children = self.children(episode);
        if children.is_empty() {
            let unknown = episode.deeds().filter(|deed| deed.act == Act::Hand).count();
            return (unknown > 0)
                .then(|| Line::new(format!("{} handed out {}.", subject.next(), many(unknown, "task"))));
        }
        let mut line = Line::new(format!("{} handed ", subject.next()));
        let shown = children.len().min(3);
        for (place, child) in children.iter().take(shown).enumerate() {
            let task = self.task(*child).unwrap_or_else(|| "a task".into());
            let between = match place {
                0 => "",
                _ if place + 1 == shown && shown == children.len() => " and ",
                _ => ", ",
            };
            line = line.say(between).quote(&task).say(format!(" to {}", self.some(*child)));
            self.told.insert(*child);
        }
        let more = children.len() - shown;
        Some(if more > 0 { line.say(format!(", and {} more to others.", many(more, "task"))) } else { line.say(".") })
    }

    /// The failures of an episode and how they ended.
    fn struggle(&self, deeds: &[&Deed], trouble: &Trouble, subject: &mut Subject) -> Line {
        let last = deeds[trouble.last];
        let command = clip(last.target(), 80);
        let command = if command.is_empty() { format!("the {} tool", last.tool.name) } else { command };
        let between: Vec<&Deed> = deeds[trouble.first..trouble.last].to_vec();
        let same = same_check(deeds, trouble);
        let mut line = if trouble.count == 1 {
            Line::default().code(&command).say(" failed")
        } else if same {
            Line::default().code(&command).say(format!(" failed {}", times(trouble.count)))
        } else {
            Line::new(format!("{} checks failed, the last one ", capital(&number(trouble.count)))).code(&command)
        };
        let words = detail(last);
        let repeated = trouble.count > 1
            && same
            && between.iter().chain([&last]).filter(|deed| deed.failed.is_some()).all(|deed| detail(deed) == words);
        line = match words {
            Some(words) if repeated => line.say(", each time with ").quote(&words).say("."),
            Some(words) if trouble.count > 1 && same => line.say(", at the end with ").quote(&words).say("."),
            Some(words) => line.say(" with ").quote(&words).say("."),
            None => line.say("."),
        };
        let tried = changes(&between);
        if !tried.is_empty() {
            line = line.join(Line::new(format!("Between tries {} {}.", subject.after(), list(&tried))));
        }
        let end = trouble.passed.unwrap_or(deeds.len());
        let after = changes(&deeds[trouble.last + 1..end]);
        let took = trouble.passed.map(|passed| span(deeds[passed].end() - last.end()));
        let rest = match (took, after.is_empty()) {
            (Some(took), false) => {
                format!("{} then {}, and the same check passed {took} later.", subject.next(), list(&after))
            }
            (Some(took), true) => {
                format!(
                    "{} ran the same check again without changing a file, and it passed {took} later.",
                    subject.next()
                )
            }
            (None, false) => {
                format!("{} then {}, and did not run that check again here.", subject.next(), list(&after))
            }
            (None, true) => "It did not pass here.".into(),
        };
        line = line.join(Line::new(rest));
        let later: Vec<&Deed> = trouble.passed.map(|passed| deeds[passed + 1..].to_vec()).unwrap_or_default();
        let made = changes(&later);
        if !made.is_empty() {
            line = line.join(Line::new(format!("After that {} {}.", subject.after(), list(&made))));
        }
        line.join(passed(&later, subject))
    }

    fn turning(&self, episode: &Episode, trouble: Option<&Trouble>) -> Option<Turning> {
        let trouble = trouble?;
        let passed = trouble.passed?;
        let deeds: Vec<(&Deed, usize)> =
            episode.steps.iter().flat_map(|step| step.deeds.iter().map(|deed| (deed, step.record))).collect();
        let (deed, record) = deeds[trouble.last + 1..passed].iter().rev().find(|(deed, _)| deed.act == Act::Change)?;
        let touched: Vec<&str> = deed.touches.iter().map(|touch| touch.path.as_str()).collect();
        let what = if touched.is_empty() { "a file".to_owned() } else { some_files(&touched) };
        let text = Line::new(format!("the edit to {what}. The next run of the check passed."));
        Some(Turning { text, session: self.case.records[*record].info.id.clone(), at: deed.end() })
    }

    /// The agents' own words: the thought at the turn, and what was said at the end.
    fn quotes(&self, episode: &Episode, trouble: Option<&Trouble>) -> Vec<Quote> {
        let by = |record: usize| capital(self.name(record));
        let id = |record: usize| self.case.records[record].info.id.clone();
        let mut quotes: Vec<Quote> = Vec::new();
        if let Some(trouble) = trouble {
            let mut seen = 0;
            let mut turn = None;
            for step in &episode.steps {
                // The thought behind the change that worked: the last one that follows a failure.
                if seen > trouble.first && seen <= trouble.passed.unwrap_or(trouble.last) {
                    turn = step.thought().next().map(|(text, at)| (text, at, step)).or(turn);
                }
                seen += step.deeds.len();
            }
            quotes.extend(turn.and_then(|(text, at, step)| {
                let at = if at > 0.0 { at } else { step.from };
                Some(Quote {
                    by: format!("{}, thinking", by(step.record)),
                    text: opening(text, 260)?,
                    session: id(step.record),
                    at,
                })
            }));
        }
        let records = episode.records();
        for record in records.iter().take(3) {
            let steps = || episode.steps.iter().filter(|step| step.record == *record).rev();
            let said = steps().find_map(|step| Some((opening(step.said().last()?, 340)?, step)));
            let closing = said.map(|(text, step)| Quote { by: by(*record), text, session: id(*record), at: step.to });
            let thought = || {
                let (text, at, step) =
                    steps().rev().find_map(|step| step.thought().next().map(|(text, at)| (text, at, step)))?;
                let at = if at > 0.0 { at } else { step.from };
                Some(Quote {
                    by: format!("{}, thinking", by(*record)),
                    text: opening(text, 260)?,
                    session: id(*record),
                    at,
                })
            };
            quotes.extend(closing.or_else(|| if quotes.is_empty() { thought() } else { None }));
        }
        if quotes.is_empty() {
            quotes.extend(episode.handed.as_ref().and_then(|step| {
                let text = opening(step.said().last()?, 260)?;
                Some(Quote { by: by(step.record), text, session: id(step.record), at: step.to })
            }));
        }
        quotes
    }
}

/// The one doing things. Named once, then "it", so sentences do not repeat the name.
struct Subject {
    name: String,
    used: bool,
    group: bool,
}

impl Subject {
    fn next(&mut self) -> String {
        capital(&self.after())
    }

    fn after(&mut self) -> String {
        let used = std::mem::replace(&mut self.used, true);
        match (used, self.group) {
            (false, _) => self.name.clone(),
            (true, true) => "they".into(),
            (true, false) => "it".into(),
        }
    }
}

/// "a scout and a coder", "three scouts".
fn crowd(teller: &Teller, records: &[usize]) -> String {
    let mut roles: Vec<(String, usize)> = Vec::new();
    for ix in records {
        let role = teller.cast.get(*ix).map_or_else(|| "agent".into(), |actor| role(&actor.agent));
        match roles.iter_mut().find(|(known, _)| *known == role) {
            Some((_, count)) => *count += 1,
            None => roles.push((role, 1)),
        }
    }
    let named: Vec<String> = roles
        .into_iter()
        .map(|(role, count)| if count == 1 { format!("{} {role}", article(&role)) } else { many(count, &role) })
        .collect();
    list(&named)
}

fn tasks_line(mut line: Line, tasks: &[String], all: usize) -> Line {
    for (ix, task) in tasks.iter().enumerate() {
        let last = ix + 1 == tasks.len() && all == tasks.len();
        line = line
            .say(if ix == 0 {
                ""
            } else if last {
                " and "
            } else {
                ", "
            })
            .quote(task);
    }
    if all > tasks.len() { line.say(format!(" and {} more", number(all - tasks.len()))) } else { line }
}

fn open_with(opener: &str, prose: Line) -> Line {
    if opener.is_empty() || prose.text.is_empty() {
        return prose;
    }
    let start = prose.text.chars().next().map_or(0, char::len_utf8);
    let marked = prose.marks.first().is_some_and(|(range, _)| range.start == 0);
    let mut line = prose;
    if !marked {
        line.text = line.text[..start].to_lowercase() + &line.text[start..];
    }
    let by = opener.len();
    line.text.insert_str(0, opener);
    for (range, _) in &mut line.marks {
        *range = range.start + by..range.end + by;
    }
    line
}

/// A stretch of an episode that one or two sentences tell.
enum Group<'a, 'b> {
    /// Reading, running and changing.
    Work(Vec<&'b Deed<'a>>),
    Hand,
    Checks(Vec<&'b Deed<'a>>),
}

/// Work, hand-overs and checks, each told once, in the order they began.
fn groups<'a, 'b>(deeds: &[&'b Deed<'a>]) -> Vec<Group<'a, 'b>> {
    let first = |act: Act| deeds.iter().position(|deed| deed.act == act);
    let mut stops: Vec<(usize, Act)> =
        [Act::Hand, Act::Check].into_iter().filter_map(|act| Some((first(act)?, act))).collect();
    stops.sort_by_key(|(place, _)| *place);
    let work = |from: usize, to: usize| {
        let part: Vec<&Deed> =
            deeds[from..to].iter().copied().filter(|deed| !matches!(deed.act, Act::Hand | Act::Check)).collect();
        (!part.is_empty()).then_some(Group::Work(part))
    };
    let mut found = Vec::new();
    let mut at = 0;
    for (place, act) in stops {
        found.extend(work(at, place));
        at = place;
        found.push(match act {
            Act::Hand => Group::Hand,
            _ => Group::Checks(deeds.iter().copied().filter(|deed| deed.act == Act::Check).collect()),
        });
    }
    found.extend(work(at, deeds.len()));
    found
}

/// One sentence about reading, running and changing, in the order each of them began.
fn work(deeds: &[&Deed], subject: &mut Subject) -> Line {
    let place = |acts: &[Act]| {
        let of = |deed: &&&Deed| acts.contains(&deed.act);
        let first = deeds.iter().position(|deed| of(&deed))?;
        Some((first, deeds.iter().rposition(|deed| of(&deed)).unwrap_or(first)))
    };
    let looked = place(&[Act::Read, Act::Search, Act::Web]);
    let ran = place(&[Act::Run]);
    let made = place(&[Act::Change]);
    let mut parts: Vec<((usize, usize), Vec<String>)> = Vec::new();
    parts.extend(looked.map(|place| (place, looks(deeds))));
    parts.extend(ran.map(|place| (place, runs(deeds))));
    parts.extend(made.map(|place| (place, changes(deeds))));
    parts.retain(|(_, clauses)| !clauses.is_empty());
    parts.sort_by_key(|(place, _)| *place);
    if parts.is_empty() {
        return Line::default();
    }
    if let [(_, looks), (_, changes), rest @ ..] = &parts[..]
        && let ([read], [change]) = (&looks[..], &changes[..])
        && read.strip_prefix("read `").is_some_and(|names| change.strip_prefix("changed `") == Some(names))
    {
        let them = if read.contains(" and ") { "them" } else { "it" };
        let tail = rest.iter().map(|(_, clauses)| format!(", then {}", list(clauses))).collect::<String>();
        return Line::new(format!("{} {read} and changed {them}{tail}.", subject.next()));
    }
    let mut text = subject.next();
    let mut last: Option<usize> = None;
    let long = parts.iter().map(|(_, clauses)| clauses.len()).sum::<usize>() > 3;
    for (ix, ((from, to), clauses)) in parts.iter().enumerate() {
        if ix == 1 && long {
            text += &format!(". {} ", subject.next());
            text += &list(clauses);
            last = Some(*to);
            continue;
        }
        text += match last {
            None => " ",
            // "Then" only when the one was over before the other began.
            Some(last) if last < *from => ", then ",
            Some(_) if ix + 1 == parts.len() => " and ",
            Some(_) => ", ",
        };
        text += &list(clauses);
        last = Some(last.map_or(*to, |last| last.max(*to)));
    }
    Line::new(text + ".")
}

fn runs(deeds: &[&Deed]) -> Vec<String> {
    let commands: Vec<&str> = deeds.iter().filter(|deed| deed.act == Act::Run).map(|deed| deed.target()).collect();
    vec![match commands[..] {
        [one] if !one.is_empty() && !one.contains('`') => format!("ran `{}`", clip(one, 70)),
        _ => format!("ran {}", many(commands.len(), "command")),
    }]
}

/// What was read and searched, as clauses without a subject.
fn looks(deeds: &[&Deed]) -> Vec<String> {
    let mut clauses: Vec<(usize, String)> = Vec::new();
    let of = |act: Act| deeds.iter().enumerate().filter(move |(_, deed)| deed.act == act);
    if let Some((place, _)) = of(Act::Read).next() {
        let mut paths: Vec<&str> =
            of(Act::Read).flat_map(|(_, deed)| &deed.touches).map(|touch| touch.path.as_str()).collect();
        let mut seen = FxHashSet::default();
        paths.retain(|path| seen.insert(*path));
        if !paths.is_empty() {
            clauses.push((place, format!("read {}", some_files(&paths))));
        }
    }
    if let Some((place, first)) = of(Act::Search).next() {
        let count = of(Act::Search).count();
        let pattern = first.target();
        let simple = pattern.chars().count() <= 32 && !pattern.is_empty() && !pattern.contains(['|', '\\', '`']);
        clauses.push((
            place,
            match count {
                1 if simple => format!("searched for `{pattern}`"),
                1 => "searched the code".into(),
                count => format!("searched the code {}", times(count)),
            },
        ));
    }
    if let Some((place, first)) = of(Act::Web).next() {
        let count = of(Act::Web).count();
        let host = first.target().split_once("://").and_then(|(_, rest)| rest.split(['/', '?', '#']).next());
        clauses.push((
            place,
            match host.filter(|_| count == 1) {
                Some(host) => format!("looked up a page on {host}"),
                None => format!("looked up {}", many(count, "page")),
            },
        ));
    }
    clauses.sort_by_key(|(place, _)| *place);
    clauses.into_iter().map(|(_, clause)| clause).collect()
}

/// What was changed and what was written new, as clauses without a subject.
fn changes(deeds: &[&Deed]) -> Vec<String> {
    let mut edited: Vec<&str> = Vec::new();
    let mut written: Vec<&str> = Vec::new();
    for deed in deeds.iter().filter(|deed| deed.act == Act::Change && deed.failed.is_none()) {
        for touch in &deed.touches {
            let path = touch.path.as_str();
            if edited.contains(&path) || written.contains(&path) {
                continue;
            }
            if deed.tool.name == "write" || makes_file(deed) { written.push(path) } else { edited.push(path) }
        }
    }
    let mut clauses = Vec::new();
    if !edited.is_empty() {
        clauses.push(format!("changed {}", some_files(&edited)));
    }
    if !written.is_empty() {
        clauses.push(format!("wrote {}", some_files(&written)));
    }
    clauses
}

/// Whether the diff of an edit shows that the file was not there before.
fn makes_file(deed: &Deed) -> bool {
    let new = |patch: &str| patch.lines().take(6).any(|line| line == "--- /dev/null" || line.starts_with("@@ -0,0 "));
    let patches: Vec<&str> = deed.touches.iter().filter_map(|touch| touch.patch.as_deref()).collect();
    !patches.is_empty() && patches.iter().all(|patch| new(patch))
}

/// Checks that all passed, in one sentence.
fn passed(deeds: &[&Deed], subject: &mut Subject) -> Line {
    let checks: Vec<&&Deed> = deeds.iter().filter(|deed| deed.act == Act::Check && deed.failed.is_none()).collect();
    let mut commands: Vec<&str> =
        checks.iter().map(|deed| deed.target()).filter(|command| !command.is_empty()).collect();
    commands.dedup();
    match commands[..] {
        [] if checks.is_empty() => Line::default(),
        [one] => Line::default().code(&clip(one, 80)).say(" passed."),
        [one, two] => Line::default().code(&clip(one, 60)).say(" and ").code(&clip(two, 60)).say(" both passed."),
        _ => Line::new(format!("{} ran {}, and all of them passed.", subject.next(), many(checks.len(), "check"))),
    }
}

fn ongoing(deed: &Deed) -> Line {
    let target = clip(deed.target(), 70);
    match deed.act {
        Act::Check | Act::Run if !target.is_empty() => Line::new("Right now it is running ").code(&target).say("."),
        Act::Change => match deed.touches.first() {
            Some(touch) => Line::new("Right now it is changing ").code(&short(&touch.path)).say("."),
            None => Line::new("Right now it is changing a file."),
        },
        Act::Hand => Line::new("Right now it is waiting for an agent it started."),
        _ => Line::new("Right now it is still at work."),
    }
}

/// What a failed check said, taken word for word from its output.
fn detail(deed: &Deed) -> Option<String> {
    let text = deed.tool.state.text();
    let count = |line: &str| {
        let mut words = line.split_whitespace();
        words.next().is_some_and(|word| word.chars().all(|c| c.is_ascii_digit())) && words.count() <= 2
    };
    let told = |line: &&str| {
        let line = line.to_lowercase();
        ["error", "expected", "not ", "cannot", "could not", "failed", "missing", "undefined", "panicked"]
            .iter()
            .any(|word| line.contains(word))
    };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty() && !count(line)).collect();
    let line = lines.iter().copied().find(told).or(lines.last().copied());
    let line = line.or_else(|| match &deed.tool.state {
        ToolState::Error { error, .. } => error.message.lines().next(),
        _ => None,
    })?;
    // "src/a.ts(4,17): error TS2554: Expected 2 arguments" says it best at the end.
    let line = line.split_once("error TS").and_then(|(_, rest)| rest.split_once(": ")).map_or(line, |(_, rest)| rest);
    Some(clip(line.trim_end_matches('.'), 150)).filter(|line| line.chars().any(char::is_alphabetic))
}

fn same_check(deeds: &[&Deed], trouble: &Trouble) -> bool {
    let target = deeds[trouble.last].target();
    deeds.iter().filter(|deed| deed.act == Act::Check && deed.failed.is_some()).all(|deed| deed.target() == target)
}

fn is_test(path: &str) -> bool {
    let path = path.to_lowercase();
    path.split(['/', '.', '_', '-']).any(|piece| matches!(piece, "test" | "tests" | "spec" | "specs"))
}

pub(super) fn short(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn some_files(paths: &[&str]) -> String {
    let names: Vec<String> = paths.iter().map(|path| short(path)).collect();
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    if names.len() > 3 {
        return many(names.len(), "file");
    }
    // Two files of one name are told apart by their folders.
    let shown = if unique.len() == names.len() { names } else { paths.iter().map(|path| (*path).to_owned()).collect() };
    list(&shown.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>())
}

/// The task as it reads after "set out to", when it opens with a plain verb.
fn imperative(task: &str) -> Option<String> {
    const VERBS: &[&str] = &[
        "add",
        "analyse",
        "analyze",
        "apply",
        "audit",
        "build",
        "change",
        "check",
        "clean",
        "compare",
        "confirm",
        "convert",
        "create",
        "cut",
        "debug",
        "decide",
        "delete",
        "describe",
        "design",
        "document",
        "draft",
        "drop",
        "ensure",
        "explain",
        "explore",
        "extend",
        "extract",
        "find",
        "finish",
        "fix",
        "gather",
        "handle",
        "implement",
        "improve",
        "inspect",
        "integrate",
        "investigate",
        "learn",
        "list",
        "locate",
        "look",
        "make",
        "map",
        "measure",
        "merge",
        "migrate",
        "move",
        "optimise",
        "optimize",
        "plan",
        "port",
        "prepare",
        "profile",
        "propose",
        "prove",
        "read",
        "rebuild",
        "recheck",
        "record",
        "reduce",
        "refactor",
        "remove",
        "rename",
        "repair",
        "replace",
        "report",
        "reproduce",
        "research",
        "resolve",
        "restore",
        "review",
        "rewrite",
        "run",
        "search",
        "set",
        "show",
        "simplify",
        "speed",
        "split",
        "study",
        "summarise",
        "summarize",
        "switch",
        "test",
        "trace",
        "tune",
        "update",
        "upgrade",
        "validate",
        "verify",
        "wire",
        "write",
    ];
    let task = task.trim().trim_end_matches('.');
    let (verb, rest) = task.split_once(' ')?;
    let known = VERBS.contains(&verb.to_lowercase().as_str()) && !rest.trim().is_empty() && !task.contains(['\n', ':']);
    (known && task.chars().count() <= 90).then(|| format!("{} {rest}", verb.to_lowercase()))
}

fn files(case: &Case, episode: &Episode) -> Vec<Change> {
    let made = episode.steps.iter().flat_map(|step| {
        let session = case.records[step.record].info.id.clone();
        step.deeds.iter().filter(|deed| deed.act == Act::Change && deed.failed.is_none() && !deed.is_open()).flat_map(
            move |deed| {
                let session = session.clone();
                deed.touches.iter().map(move |touch| Change {
                    path: touch.path.clone(),
                    additions: touch.additions,
                    deletions: touch.deletions,
                    patches: touch.patch.iter().map(|patch| patch.trim_end().to_owned()).collect(),
                    session: session.clone(),
                    at: deed.end(),
                })
            },
        )
    });
    merge(made)
}

fn merge(changes: impl Iterator<Item = Change>) -> Vec<Change> {
    let mut files: indexmap::IndexMap<String, Change> = indexmap::IndexMap::new();
    for change in changes {
        match files.get_mut(&change.path) {
            Some(known) => {
                known.additions += change.additions;
                known.deletions += change.deletions;
                known.patches.extend(change.patches);
                (known.session, known.at) = (change.session, change.at);
            }
            None => {
                files.insert(change.path.clone(), change);
            }
        }
    }
    files.into_values().collect()
}

fn summary(story: &Story, episodes: &[Episode], agents: usize) -> Line {
    if story.chapters.is_empty() {
        return Line::default();
    }
    let failed =
        episodes.iter().flat_map(Episode::deeds).filter(|deed| deed.act == Act::Check && deed.failed.is_some()).count();
    let who = if agents == 1 { "One agent".to_owned() } else { format!("{} agents", capital(&number(agents))) };
    let files = match story.files.len() {
        0 => "changed no files".to_owned(),
        count => format!("changed {}", many(count, "file")),
    };
    let verb = if story.running { "have" } else { "" };
    let start = match (story.running, agents) {
        (true, 1) => format!("{who} has {files} so far, {} in.", span(story.to - story.from)),
        (true, _) => format!("{who} {verb} {files} so far, {} in.", span(story.to - story.from)),
        _ => format!("{who} {files} in {}.", span(story.to - story.from)),
    };
    let rest = match failed {
        0 => String::new(),
        1 => " One check failed on the way.".to_owned(),
        count => format!(" {} checks failed on the way.", capital(&number(count))),
    };
    Line::new(start + &rest)
}

fn ending(story: &Story, teller: &Teller, episodes: &[Episode]) -> Vec<Line> {
    let mut lines = Vec::new();
    if story.chapters.is_empty() {
        return lines;
    }
    let took = span(story.to - story.from);
    lines.push(Line::new(match story.outcome {
        _ if story.running => format!("This session is still running, {took} after it began."),
        Some(Outcome::Succeeded) => format!("The session finished by itself after {took}."),
        Some(Outcome::Failed) => format!("The session ended in failure after {took}."),
        Some(Outcome::Interrupted) => format!("The session was stopped after {took}, before it finished by itself."),
        None => format!(
            "Nothing is running at this point, {took} after the start, and the session has not reported an end."
        ),
    }));
    let count =
        |count: u32, what: &str| (count > 0).then(|| format!("{count} {} {what}", plural(count as usize, "line")));
    let added = count(story.files.iter().map(|file| file.additions).sum(), "added");
    let removed = count(story.files.iter().map(|file| file.deletions).sum(), "removed");
    let sizes: Vec<String> = added.into_iter().chain(removed).collect();
    if !story.files.is_empty() {
        let size = if sizes.is_empty() { String::new() } else { format!(", with {} over all edits", list(&sizes)) };
        lines.push(Line::new(format!("It changed {}{size}.", many(story.files.len(), "file"))));
    }
    lines.push(match &teller.last_check {
        Some((command, passed, at)) => {
            let edits = episodes
                .iter()
                .flat_map(Episode::deeds)
                .filter(|deed| deed.act == Act::Change && deed.failed.is_none());
            let since = edits.filter(|deed| deed.end() > *at).count();
            let command = if command.is_empty() { "a check".to_owned() } else { clip(command, 80) };
            let line = Line::new("The last check on record, ").code(&command).say(if *passed {
                ", passed"
            } else {
                ", failed"
            });
            match since {
                0 => line.say("."),
                since => line.say(format!(". {} came after it.", capital(&many(since, "edit")))),
            }
        }
        None if story.files.is_empty() => return lines,
        None => Line::new("No test, build or other check ran, so nothing here shows that the changes work."),
    });
    lines
}
