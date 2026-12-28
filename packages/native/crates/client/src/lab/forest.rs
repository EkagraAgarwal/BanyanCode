//! Every session of one project with what it did and cost, in rows by week or month.

use std::collections::HashMap;

use crate::model::{Id, Millis, Outcome, SessionInfo};
use crate::store::{RunState, Store};

const DAY: Millis = 86_400_000.0;
/// Longer histories get one row a month, so the land stays wide enough to read.
const WEEKS: i64 = 8;
/// As many trees as the service lists at once.
pub const MOST: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Working,
    Waiting,
    Done,
    Failed,
    Interrupted,
    Archived,
}

/// What the size of a tree means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Measure {
    #[default]
    Tokens,
    Cost,
    Time,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plant {
    pub id: Id,
    pub title: String,
    pub model: String,
    /// Cost and tokens include the subagents that are known.
    pub cost: f64,
    pub tokens: f64,
    pub agents: usize,
    pub created: Millis,
    pub updated: Millis,
    pub mood: Mood,
    pub failed: bool,
    /// Made up for the demo, so it cannot be opened.
    pub sample: bool,
}

impl Plant {
    pub fn measure(&self, by: Measure) -> f64 {
        match by {
            Measure::Tokens => self.tokens,
            Measure::Cost => self.cost,
            Measure::Time => (self.updated - self.created).max(0.0),
        }
    }
}

/// Sessions the list in the store leaves out: archived ones and subagents of sessions never opened.
pub type More = HashMap<Id, SessionInfo>;

/// The top-level sessions of a project up to `moment`, newest first.
///
/// A session belongs when it ran in `directory`, or in another worktree of the same project.
pub fn plants(store: &Store, more: &More, directory: &str, moment: Option<Millis>, now: Millis) -> Vec<Plant> {
    let known = store.sessions.values().map(|session| (&session.info, session.run));
    let rest = more.values().filter(|info| store.session(&info.id).is_none()).map(|info| (info, RunState::Idle));
    let all: Vec<(&SessionInfo, RunState)> = known.chain(rest).collect();
    let project = all
        .iter()
        .find(|(info, _)| info.location.directory == directory && !info.project.is_empty())
        .map(|(info, _)| info.project.clone());
    let parents: HashMap<&Id, &Id> =
        all.iter().filter_map(|(info, _)| Some((&info.id, info.parent.as_ref()?))).collect();
    let top = |id: &Id| {
        let mut at = id;
        // Bounded, because nothing promises that parents never form a circle.
        for _ in 0..32 {
            let Some(parent) = parents.get(at) else { break };
            at = parent;
        }
        at.clone()
    };
    let mut asking: Vec<Id> = store.permissions.iter().map(|ask| top(&ask.session)).collect();
    asking.extend(store.forms.iter().map(|form| top(&form.session)));
    let mut below: HashMap<Id, (usize, f64, f64, bool, Millis)> = HashMap::new();
    for (info, run) in all.iter().filter(|(info, _)| info.parent.is_some()) {
        let sum = below.entry(top(&info.id)).or_default();
        *sum = (
            sum.0 + 1,
            sum.1 + info.cost,
            sum.2 + info.tokens.total(),
            sum.3 || run.is_live(),
            sum.4.max(info.time.updated),
        );
    }
    let mut plants: Vec<Plant> = all
        .iter()
        .filter(|(info, _)| info.parent.is_none())
        .filter(|(info, _)| {
            info.location.directory == directory || project.as_ref().is_some_and(|project| *project == info.project)
        })
        .filter(|(info, _)| moment.is_none_or(|moment| info.time.created <= moment))
        .map(|(info, run)| {
            let (agents, cost, tokens, busy, updated) = below.get(&info.id).copied().unwrap_or_default();
            let failed = *run == RunState::Failed || info.outcome == Some(Outcome::Failed);
            let live = run.is_live() || busy;
            let mood = if info.time.archived.is_some() {
                Mood::Archived
            } else if asking.contains(&info.id) {
                Mood::Waiting
            } else if live {
                Mood::Working
            } else if failed {
                Mood::Failed
            } else if *run == RunState::Interrupted || info.outcome == Some(Outcome::Interrupted) {
                Mood::Interrupted
            } else {
                Mood::Done
            };
            let title = info.title.clone().filter(|title| !title.is_empty());
            Plant {
                id: info.id.clone(),
                title: title.unwrap_or_else(|| "Untitled session".into()),
                model: info.model.as_ref().map(|model| model.id.clone()).unwrap_or_default(),
                cost: info.cost + cost,
                tokens: info.tokens.total() + tokens,
                agents,
                created: info.time.created,
                updated: if live { now } else { info.time.updated.max(updated) },
                mood,
                failed,
                sample: false,
            }
        })
        .collect();
    plants.sort_by(|a, b| b.created.total_cmp(&a.created));
    plants
}

/// The sessions that began in one week or month.
#[derive(Clone, Debug, PartialEq)]
pub struct Season {
    pub label: String,
    /// Places in the list the seasons were made from, oldest first.
    pub plants: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Week,
    Month,
}

/// Rows of the land, newest first. `plants` must be newest first. Weeks start on Monday and go by its date.
pub fn seasons(plants: &[Plant], now: Millis) -> (Span, Vec<Season>) {
    let today = (now / DAY).floor() as i64;
    let day = |plant: &Plant| (plant.created / DAY).floor() as i64;
    let span = match plants.last() {
        Some(oldest) if today - day(oldest) > WEEKS * 7 => Span::Month,
        _ => Span::Week,
    };
    let this_year = civil(today).0;
    let mut seasons: Vec<(i64, Season)> = Vec::new();
    for (ix, plant) in plants.iter().enumerate() {
        let (year, month, date) = civil(day(plant));
        // Day zero of the epoch was a Thursday.
        let monday = (day(plant) + 3).div_euclid(7) * 7 - 3;
        let key = if span == Span::Week { monday } else { day(plant) - i64::from(date) };
        if seasons.last().is_none_or(|(last, _)| *last != key) {
            let label = match span {
                Span::Week if (0..7).contains(&(today - monday)) => "This week".to_owned(),
                Span::Week => {
                    let (_, month, date) = civil(monday);
                    format!("{date} {}", month_name(month))
                }
                Span::Month if year == this_year => month_name(month).to_owned(),
                Span::Month => format!("{} {year}", month_name(month)),
            };
            seasons.push((key, Season { label, plants: Vec::new() }));
        }
        if let Some((_, season)) = seasons.last_mut() {
            season.plants.push(ix);
        }
    }
    let mut seasons: Vec<Season> = seasons.into_iter().map(|(_, season)| season).collect();
    seasons.iter_mut().for_each(|season| season.plants.reverse());
    (span, seasons)
}

fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    NAMES[(month as usize).saturating_sub(1).min(11)]
}

/// Year, month and day of a day number since 1970, in UTC.
fn civil(day: i64) -> (i64, u32, u32) {
    // Howard Hinnant's algorithm: years start in March, so the leap day comes last.
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let part = (5 * of_year + 2) / 153;
    let date = (of_year - (153 * part + 2) / 5 + 1) as u32;
    let month = if part < 10 { part + 3 } else { part - 9 } as u32;
    (year + era * 400 + i64::from(month <= 2), month, date)
}

/// Made-up older sessions for the demo project, which itself has too few for a forest.
pub fn demo(now: Millis) -> Vec<Plant> {
    const WORK: [&str; 8] = [
        "Fix flaky tests in",
        "Add filters to",
        "Speed up",
        "Write docs for",
        "Clean up errors in",
        "Migrate types of",
        "Add audit log to",
        "Review access in",
    ];
    const PARTS: [&str; 9] = [
        "the berth map",
        "booking holds",
        "invoice export",
        "harbor alerts",
        "the tide feed",
        "owner accounts",
        "price rules",
        "the admin table",
        "the email queue",
    ];
    let mut seed = 11_u64;
    let mut roll = move |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let mut plants = Vec::new();
    for week in 1..14_u64 {
        for _ in 0..2 + roll(5) {
            let created = now - (week * 7 + roll(6)) as f64 * DAY - roll(36_000_000) as f64;
            let tokens = 20_000.0 + (roll(1_300) as f64 / 1_000.0).powi(3) * 1_500_000.0;
            let mood = match roll(20) {
                0..=2 => Mood::Failed,
                3 | 4 => Mood::Interrupted,
                5..=7 if week > 4 => Mood::Archived,
                _ => Mood::Done,
            };
            let model = ["muse-ember-1.1", "deepseek-v4.1-flash", "gpt-5.2-mini"][roll(3) as usize];
            let ix = plants.len();
            plants.push(Plant {
                id: format!("sample-{ix}").into(),
                title: format!("{} {}", WORK[(ix * 3 + ix / 8) % WORK.len()], PARTS[ix % PARTS.len()]),
                model: model.into(),
                cost: tokens * (1.5 + roll(30) as f64 / 10.0) / 1_000_000.0,
                tokens,
                agents: if tokens > 250_000.0 { roll(7) as usize } else { 0 },
                created,
                updated: created + 240_000.0 + tokens * (4 + roll(12)) as f64,
                mood,
                failed: mood == Mood::Failed,
                sample: true,
            });
        }
    }
    plants
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Millis = 1_798_000_000_000.0;

    fn store() -> Store {
        let mut store = Store::default();
        store.set_sessions(crate::demo::seed(NOW).sessions);
        store
    }

    #[test]
    fn dates_come_out_right() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(20_815), (2026, 12, 28));
    }

    #[test]
    fn a_project_has_its_own_sessions_and_counts_their_agents() {
        let store = store();
        let plants = plants(&store, &More::new(), r"C:\work\harbor", None, NOW);
        assert!(plants.len() >= 5);
        assert!(plants.iter().all(|plant| !plant.title.starts_with("Tidepool")));
        assert!(plants.windows(2).all(|pair| pair[0].created >= pair[1].created));
        let lead = plants.iter().find(|plant| &*plant.id == "ses_demo_lead").unwrap();
        assert_eq!(lead.agents, 4);
        let own: f64 = store.children("ses_demo_lead").iter().map(|child| child.info.cost).sum();
        assert!((lead.cost - own - store.session("ses_demo_lead").unwrap().info.cost).abs() < 1e-9);
    }

    #[test]
    fn archived_sessions_from_the_service_become_stumps_and_the_past_hides_later_ones() {
        let store = store();
        let mut old = store.session("ses_other_search").unwrap().info.clone();
        old.id = "old".into();
        old.time.archived = Some(NOW);
        let more = More::from([(old.id.clone(), old)]);
        let all = plants(&store, &more, r"C:\work\harbor", None, NOW);
        assert_eq!(all.iter().find(|plant| &*plant.id == "old").unwrap().mood, Mood::Archived);
        let past = plants(&store, &more, r"C:\work\harbor", Some(NOW - 8.5 * DAY), NOW);
        assert!(!past.is_empty() && past.len() < all.len());
    }

    #[test]
    fn every_session_lands_in_one_season() {
        let mut all = demo(NOW);
        all.sort_by(|a, b| b.created.total_cmp(&a.created));
        let (span, rows) = seasons(&all, NOW);
        assert_eq!(span, Span::Month);
        let mut seen: Vec<usize> = rows.iter().flat_map(|row| row.plants.clone()).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..all.len()).collect::<Vec<_>>());
        all.retain(|plant| NOW - plant.created < 40.0 * DAY);
        let (span, weeks) = seasons(&all, NOW);
        assert_eq!(span, Span::Week);
        assert!((5..=6).contains(&weeks.len()), "{weeks:?}");
        assert_eq!(seasons(&[], NOW).1, []);
    }
}
