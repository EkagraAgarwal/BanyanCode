//! Adds the facts up: a grid of kinds and models, a sentence per kind, and what to do with it.

use std::cmp::Ordering;

use super::beta::Beta;
use super::*;

/// How many sessions a model's record at other work is worth when it is new to a kind.
const PRIOR: f64 = 2.0;
/// A cheaper or faster model still has to come this close to the best odds.
const CLOSE: f64 = 0.2;
/// From here on the board calls a winner.
const SURE: f64 = 0.8;

/// What "best" means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lens {
    #[default]
    Value,
    Odds,
    Speed,
}

impl Lens {
    pub const ALL: [Self; 3] = [Self::Value, Self::Odds, Self::Speed];

    pub fn name(self) -> &'static str {
        match self {
            Self::Value => "Best value",
            Self::Odds => "Best odds",
            Self::Speed => "Fastest",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Value => "Least money per finished task, among models close to the best odds",
            Self::Odds => "Most likely to finish the task well",
            Self::Speed => "Least working time per finished task, among models close to the best odds",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub model: usize,
    pub odds: f64,
    /// The middle 80 percent of what the odds may really be.
    pub band: (f64, f64),
    pub good: usize,
    pub bad: usize,
    /// Newest first.
    pub sessions: Vec<String>,
    /// Per finished task, with the failed tries paid for. None while nothing was finished.
    pub cost: Option<f64>,
    pub minutes: Option<f64>,
    beta: Beta,
    /// The cheapest and the most expensive session.
    spent: (f64, f64),
}

impl Cell {
    pub fn count(&self) -> usize {
        self.sessions.len()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub sessions: usize,
    /// One slot per column.
    pub cells: Vec<Option<Cell>>,
}

impl Row {
    fn tried(&self) -> Vec<&Cell> {
        let mut cells: Vec<_> = self.cells.iter().flatten().collect();
        cells.sort_by(|a, b| b.odds.total_cmp(&a.odds));
        cells
    }
}

/// A model's record over time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    /// When a session ended and the running average of how well sessions went, oldest first.
    pub points: Vec<(Millis, f32)>,
    /// Set when the latest sessions went clearly worse than the ones before.
    pub slipping: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub model: ModelRef,
    pub sessions: usize,
    pub form: Form,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub model: ModelRef,
    pub odds: f64,
    pub band: (f64, f64),
    pub count: usize,
    pub reason: String,
    pub cost: (f64, f64),
    pub minutes: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub kind: Kind,
    pub why: String,
    /// Best first.
    pub picks: Vec<Pick>,
}

/// The next session that would teach the board most.
#[derive(Clone, Debug, PartialEq)]
pub struct Idea {
    pub kind: Kind,
    pub model: ModelRef,
    pub text: String,
    worth: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub facts: IndexMap<String, Facts>,
    /// Most used first.
    pub columns: Vec<Column>,
    /// Kinds with at least one session, most frequent first.
    pub rows: Vec<Row>,
}

/// One session's part in one cell.
struct Try<'a> {
    facts: &'a Facts,
    share: f64,
    column: usize,
}

impl Try<'_> {
    /// A race compared models on the very same task, so it says more than a session alone.
    fn weight(&self) -> f64 {
        self.share * if self.facts.race.is_some() { 2.0 } else { 1.0 }
    }

    fn good(&self) -> f64 {
        self.weight() * self.facts.odds
    }
}

impl Board {
    /// `until` hides sessions that ended after the moment being looked at.
    pub fn new(book: &Book, until: Option<Millis>) -> Self {
        let mut facts: Vec<Facts> = book
            .facts
            .values()
            .filter(|facts| until.is_none_or(|until| facts.ended <= until))
            .map(|facts| book.corrected(facts))
            .collect();
        facts.sort_by(|a, b| b.ended.total_cmp(&a.ended));

        // The newest reference wins, so a suggestion uses the provider the user is on now.
        let mut used: IndexMap<&str, (ModelRef, usize)> = IndexMap::new();
        for share in facts.iter().flat_map(|facts| &facts.models) {
            let model = ModelRef { variant: None, ..share.model.clone() };
            used.entry(share.model.id.as_str()).or_insert((model, 0)).1 += 1;
        }
        used.sort_by(|a_id, a, b_id, b| b.1.cmp(&a.1).then_with(|| a_id.cmp(b_id)));
        let tries: Vec<Try> = facts
            .iter()
            .flat_map(|facts| {
                let steps: u32 = facts.models.iter().map(|share| share.steps).sum();
                let used = &used;
                facts.models.iter().filter_map(move |share| {
                    let part = f64::from(share.steps) / f64::from(steps.max(1));
                    Some(Try { facts, share: part, column: used.get_index_of(share.model.id.as_str())? })
                })
            })
            .collect();
        let columns = used
            .values()
            .enumerate()
            .map(|(ix, (model, sessions))| Column {
                model: model.clone(),
                sessions: *sessions,
                form: form(&tries.iter().filter(|entry| entry.column == ix).rev().collect::<Vec<_>>()),
            })
            .collect::<Vec<_>>();
        let mut rows: Vec<Row> = Kind::ALL
            .into_iter()
            .map(|kind| Row {
                kind,
                sessions: facts.iter().filter(|facts| facts.kind == kind).count(),
                cells: (0..columns.len()).map(|column| cell(&tries, kind, column)).collect(),
            })
            .filter(|row| row.sessions > 0)
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.sessions));
        let facts = facts.iter().map(|facts| (facts.session.clone(), facts.clone())).collect();
        Self { facts, columns, rows }
    }

    pub fn row(&self, kind: Kind) -> Option<&Row> {
        self.rows.iter().find(|row| row.kind == kind)
    }

    pub fn cell(&self, kind: Kind, model: &str) -> Option<&Cell> {
        let column = self.columns.iter().position(|column| column.model.id == model)?;
        self.row(kind)?.cells[column].as_ref()
    }

    pub fn missing(&self) -> Vec<Kind> {
        Kind::ALL.into_iter().filter(|kind| self.row(*kind).is_none()).collect()
    }

    fn name(&self, cell: &Cell) -> &str {
        &self.columns[cell.model].model.id
    }

    /// The best cell of a row and whether that is safe to say.
    pub fn leader<'a>(&self, row: &'a Row, lens: Lens) -> Option<(&'a Cell, bool)> {
        let cells = row.tried();
        let top = *cells.first()?;
        if cells.len() == 1 {
            return Some((top, false));
        }
        let others = |cell: &Cell| -> Vec<Beta> {
            cells.iter().filter(|other| other.model != cell.model).map(|other| other.beta).collect()
        };
        let price = |cell: &Cell| if lens == Lens::Speed { cell.minutes } else { cell.cost };
        if lens == Lens::Odds {
            return Some((top, top.count() > 1 && top.beta.beats(&others(top)) >= SURE));
        }
        let mut close: Vec<_> = cells
            .iter()
            .filter(|cell| cell.odds >= top.odds - CLOSE)
            .filter_map(|cell| Some((*cell, price(cell)?)))
            .collect();
        close.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (best, least) = *close.first()?;
        let ahead = close.get(1).is_none_or(|next| least <= next.1 * 0.8);
        Some((best, best.count() > 2 && ahead))
    }

    /// The row in one or two sentences.
    pub fn headline(&self, row: &Row, lens: Lens) -> String {
        let cells = row.tried();
        let (work, start) = (row.kind.plural(), sentence_start(row.kind.plural()));
        let Some((best, sure)) = self.leader(row, lens) else {
            return format!("No model has finished {work} yet.");
        };
        let (name, score) = (self.name(best), format!("{} of {}", best.good, best.count()));
        if cells.len() == 1 {
            return format!("Only {name} has tried {work}. It finished {score}.");
        }
        let Some(rival) = self.rival(row, best, lens) else {
            let (value, less) = match lens {
                Lens::Speed => (best.minutes.map(minutes), "Faster"),
                _ => (best.cost.map(money), "Cheaper"),
            };
            let value = value.unwrap_or_default();
            return format!("For {work}, {name} takes {value} per finished task. {less} ones fail more often.");
        };
        let other = self.name(rival);
        match lens {
            Lens::Odds if sure => {
                let price = best.cost.zip(rival.cost).and_then(|(own, other)| times(own, other));
                let price = price.map(|price| format!(" {price}")).unwrap_or_default();
                format!("For {work}, {name} finishes {score}{price}.")
            }
            Lens::Odds => match sessions_needed(best.beta, rival.beta) {
                Some(1) => format!("{start}: too close to call. 1 more session would tell."),
                Some(more) => format!("{start}: too close to call. About {more} more sessions would tell."),
                None => format!("{start}: too close to call. {name} and {other} may be equally good."),
            },
            Lens::Value | Lens::Speed => {
                let show = |cell: &Cell| match lens {
                    Lens::Speed => cell.minutes.map(minutes),
                    _ => cell.cost.map(money),
                };
                let own = show(best).unwrap_or_default();
                let rest = show(rival).map(|value| format!(", {other} {value}")).unwrap_or_default();
                let early = if sure { "" } else { " Too close or too early to be sure." };
                format!("For {work}, {name} takes {own} per finished task{rest}.{early}")
            }
        }
    }

    /// The cell to compare the best one with: the next in line, by the same measure. None when the
    /// others only cost less because they fail.
    fn rival<'a>(&self, row: &'a Row, best: &Cell, lens: Lens) -> Option<&'a Cell> {
        let price = |cell: &Cell| match lens {
            Lens::Odds => 1.0 - cell.odds,
            Lens::Value => cell.cost.unwrap_or(f64::MAX),
            Lens::Speed => cell.minutes.unwrap_or(f64::MAX),
        };
        let others = row.cells.iter().flatten().filter(|cell| cell.model != best.model && price(cell) >= price(best));
        others.min_by(|a, b| price(a).total_cmp(&price(b)))
    }

    /// What is known about a model at a kind of work, from its cell or from its other work.
    fn outlook(&self, kind: Kind, column: usize) -> Outlook {
        if let Some(cell) = self.row(kind).and_then(|row| row.cells[column].as_ref()) {
            let shown = |value: Option<f64>, fallback: f64| value.unwrap_or(fallback);
            let (low, high) = cell.spent;
            let middle = (low + high) / 2.0;
            let range = if cell.count() > 1 { (low, high) } else { (low * 0.6, high * 1.6) };
            return Outlook {
                beta: cell.beta,
                count: cell.count(),
                elsewhere: self.elsewhere(kind, column),
                price: shown(cell.cost, middle * 2.0),
                minutes: shown(cell.minutes, self.usual(Some(kind), None).1 * 2.0),
                cost: range,
            };
        }
        let elsewhere = self.elsewhere(kind, column);
        let all = self.usual(None, None);
        let (own, here) = (self.usual(None, Some(column)), self.usual(Some(kind), None));
        let scale = |own: f64, here: f64, all: f64| if all > 0.0 && here > 0.0 { own * here / all } else { own };
        let (cost, minutes) = (scale(own.0, here.0, all.0), scale(own.1, here.1, all.1));
        let beta = prior(elsewhere.good_weight, elsewhere.weight, self.average());
        Outlook {
            beta,
            count: 0,
            elsewhere,
            price: cost / beta.mean(),
            minutes: minutes / beta.mean(),
            cost: (cost * 0.5, cost * 2.0),
        }
    }

    fn average(&self) -> f64 {
        let good: f64 = self.facts.values().map(|facts| facts.odds).sum();
        average(good, self.facts.len() as f64)
    }

    fn elsewhere(&self, kind: Kind, column: usize) -> Record {
        let id = &self.columns[column].model.id;
        let mut record = Record::default();
        for facts in self.facts.values().filter(|facts| facts.kind != kind) {
            if facts.models.iter().any(|share| share.model.id == *id) {
                record.count += 1;
                record.good += usize::from(Verdict::of(facts.odds) == Verdict::Good);
                record.weight += 1.0;
                record.good_weight += facts.odds;
            }
        }
        record
    }

    /// The average cost and minutes of a session.
    fn usual(&self, kind: Option<Kind>, column: Option<usize>) -> (f64, f64) {
        let id = column.map(|column| &self.columns[column].model.id);
        let known: Vec<_> = self
            .facts
            .values()
            .filter(|facts| kind.is_none_or(|kind| facts.kind == kind))
            .filter(|facts| id.is_none_or(|id| facts.models.first().is_some_and(|share| share.model.id == *id)))
            .collect();
        let count = known.len().max(1) as f64;
        let sum = |value: fn(&Facts) -> f64| known.iter().map(|facts| value(facts)).sum::<f64>() / count;
        (sum(|facts| facts.cost), sum(|facts| facts.minutes))
    }

    /// Ranks the models for a task the user describes.
    pub fn suggest(&self, task: &str, lens: Lens) -> Suggestion {
        let (kind, why) = classify(task, "", None);
        let known: Vec<_> = (0..self.columns.len()).map(|column| (column, self.outlook(kind, column))).collect();
        let top = known.iter().map(|(_, outlook)| outlook.beta.mean()).fold(0.0, f64::max);
        let rank = |outlook: &Outlook| {
            let odds = outlook.beta.mean();
            // An untried model may be a good experiment, but it is no safe advice.
            let far = lens != Lens::Odds && (odds < top - CLOSE || outlook.count == 0);
            let by = match lens {
                Lens::Value if !far => outlook.price,
                Lens::Speed if !far => outlook.minutes,
                _ => -odds,
            };
            (far, by)
        };
        let mut ranked = known;
        ranked.sort_by(|(_, a), (_, b)| {
            let (a, b) = (rank(a), rank(b));
            a.0.cmp(&b.0).then_with(|| a.1.partial_cmp(&b.1).unwrap_or(Ordering::Equal))
        });
        let picks = ranked.into_iter().map(|(column, outlook)| Pick {
            model: self.columns[column].model.clone(),
            odds: outlook.beta.mean(),
            band: outlook.beta.band(),
            count: outlook.count,
            reason: self.reason(kind, column, &outlook),
            cost: outlook.cost,
            minutes: outlook.minutes,
        });
        Suggestion { kind, why, picks: picks.collect() }
    }

    fn reason(&self, kind: Kind, column: usize, outlook: &Outlook) -> String {
        let work = kind.plural();
        if let Some(cell) = self.row(kind).and_then(|row| row.cells[column].as_ref()) {
            return format!("It finished {} of {} {work} here.", cell.good, cell.count());
        }
        match outlook.elsewhere.count {
            0 => format!("Not tried on {work} yet."),
            count => format!("Not tried on {work}. At other work it finished {} of {count}.", outlook.elsewhere.good),
        }
    }

    /// Next sessions by how much they could change which model you should use, best first.
    pub fn ideas(&self) -> Vec<Idea> {
        let total = self.facts.len().max(1) as f64;
        let mut ideas: Vec<Idea> = Vec::new();
        for row in &self.rows {
            let Some((best, _)) = self.leader(row, Lens::Odds) else { continue };
            let incumbent = self.outlook(row.kind, best.model);
            for column in (0..self.columns.len()).filter(|column| *column != best.model) {
                let outlook = self.outlook(row.kind, column);
                let cheaper = 1.0 - outlook.price / incumbent.price.max(1e-6);
                // A cheaper model wins already by doing the work about as well.
                let bar = best.odds - 0.15 * cheaper.clamp(0.0, 1.0);
                let often = row.sessions as f64 / total;
                ideas.push(Idea {
                    kind: row.kind,
                    model: self.columns[column].model.clone(),
                    text: self.pitch(row.kind, column, &outlook, cheaper),
                    worth: outlook.beta.upside(bar) * often.sqrt(),
                });
            }
        }
        ideas.sort_by(|a, b| b.worth.total_cmp(&a.worth));
        ideas.retain(|idea| idea.worth > 0.005);
        ideas
    }

    fn pitch(&self, kind: Kind, column: usize, outlook: &Outlook, cheaper: f64) -> String {
        let known = match outlook.count {
            0 => "untested there",
            1 => "tested there only once",
            _ => "still hard to judge there",
        };
        let record = outlook.elsewhere;
        let draw = if cheaper >= 0.4 {
            "It is cheap and".to_owned()
        } else if record.count >= 3 && record.good * 4 >= record.count * 3 {
            format!("It finished {} of {} at other work and is", record.good, record.count)
        } else {
            "It is".to_owned()
        };
        format!("Try {} on {}. {draw} {known}.", self.columns[column].model.id, kind.plural())
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Record {
    count: usize,
    good: usize,
    weight: f64,
    good_weight: f64,
}

struct Outlook {
    beta: Beta,
    count: usize,
    elsewhere: Record,
    /// Per finished task.
    price: f64,
    minutes: f64,
    /// The range one session is likely to cost.
    cost: (f64, f64),
}

/// A share that starts a little above even, as most sessions go well.
fn average(good: f64, weight: f64) -> f64 {
    (good + 1.2) / (weight + 2.0)
}

/// What a model's other work says before it has done this kind: weak, so a few sessions outweigh it.
fn prior(good: f64, weight: f64, everyone: f64) -> Beta {
    Beta::prior((good + 2.0 * everyone) / (weight + 2.0), PRIOR)
}

fn sums<'a>(tries: impl Iterator<Item = &'a Try<'a>>) -> (f64, f64) {
    tries.fold((0.0, 0.0), |(good, weight), entry| (good + entry.good(), weight + entry.weight()))
}

fn cell(tries: &[Try], kind: Kind, column: usize) -> Option<Cell> {
    let own: Vec<_> = tries.iter().filter(|entry| entry.column == column && entry.facts.kind == kind).collect();
    if own.is_empty() {
        return None;
    }
    let (all_good, all) = sums(tries.iter());
    let (other_good, other) = sums(tries.iter().filter(|entry| entry.column == column && entry.facts.kind != kind));
    let (good, weight) = sums(own.iter().copied());
    let beta = prior(other_good, other, average(all_good, all)).with(good, weight - good);
    let finished: f64 = own.iter().map(|entry| entry.share * entry.facts.odds).sum();
    let per_task = |value: fn(&Facts) -> f64| {
        let spent: f64 = own.iter().map(|entry| entry.share * value(entry.facts)).sum();
        (finished >= 0.4).then(|| spent / finished)
    };
    let verdicts = |wanted: Verdict| own.iter().filter(|entry| Verdict::of(entry.facts.odds) == wanted).count();
    let costs = || own.iter().map(|entry| entry.facts.cost);
    Some(Cell {
        model: column,
        odds: beta.mean(),
        band: beta.band(),
        good: verdicts(Verdict::Good),
        bad: verdicts(Verdict::Bad),
        sessions: own.iter().map(|entry| entry.facts.session.clone()).collect(),
        cost: per_task(|facts| facts.cost),
        minutes: per_task(|facts| facts.minutes),
        beta,
        spent: (costs().fold(f64::MAX, f64::min), costs().fold(0.0, f64::max)),
    })
}

/// `tries` is oldest first.
fn form(tries: &[&Try]) -> Form {
    let mut average = None;
    let points = tries
        .iter()
        .map(|entry| {
            let odds = entry.facts.odds;
            let next = average.map_or(odds, |known: f64| known + (odds - known) * 0.35);
            average = Some(next);
            (entry.facts.ended, next as f32)
        })
        .collect();
    let recent = (tries.len() / 3).clamp(3, 6);
    let slipping =
        (tries.len() >= recent + 3).then(|| tries.split_at(tries.len() - recent)).and_then(|(before, late)| {
            let belief = |part: &[&Try]| {
                let good: f64 = part.iter().map(|entry| entry.facts.odds).sum();
                Beta::new(1.0 + good, 1.0 + part.len() as f64 - good)
            };
            let good =
                |part: &[&Try]| part.iter().filter(|entry| Verdict::of(entry.facts.odds) == Verdict::Good).count();
            let (old, new) = (belief(before), belief(late));
            let worse = old.beats(&[new]) >= 0.9 && old.mean() - new.mean() >= 0.2;
            worse.then(|| {
                format!(
                    "Slipping: {} of the last {} went well, {} of {} before.",
                    good(late),
                    recent,
                    good(before),
                    before.len()
                )
            })
        });
    Form { points, slipping }
}

/// How many more sessions, shared between both, would make the better one clear if nothing changes.
fn sessions_needed(best: Beta, rival: Beta) -> Option<usize> {
    let more = |beta: Beta, count: f64| beta.with(beta.mean() * count, (1.0 - beta.mean()) * count);
    (1..=24).find(|count| {
        let each = *count as f64 / 2.0;
        more(best, each).beats(&[more(rival, each)]) >= SURE
    })
}

/// "at a third of the cost", or nothing when both cost about the same.
fn times(own: f64, other: f64) -> Option<String> {
    if own <= 0.0 || other <= 0.0 {
        return None;
    }
    Some(match own / other {
        ..0.15 => "at a fraction of the cost".into(),
        ..0.225 => "at a fifth of the cost".into(),
        ..0.29 => "at a quarter of the cost".into(),
        ..0.42 => "at a third of the cost".into(),
        ..0.6 => "at half the cost".into(),
        ..0.85 => "for less money".into(),
        ..1.2 => return None,
        ..1.8 => "but costs more".into(),
        ratio => format!("but costs {ratio:.0} times as much"),
    })
}

fn sentence_start(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

pub fn money(dollars: f64) -> String {
    match dollars {
        ..=0.0 => "$0".into(),
        ..0.01 => "under $0.01".into(),
        ..100.0 => format!("${dollars:.2}"),
        _ => format!("${dollars:.0}"),
    }
}

pub fn minutes(minutes: f64) -> String {
    match minutes {
        ..1.0 => "under 1 min".into(),
        ..90.0 => format!("{minutes:.0} min"),
        _ => format!("{:.1} h", minutes / 60.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: f64 = 86_400_000.0;

    fn session(ix: usize, kind: Kind, model: &str, odds: f64, cost: f64) -> Facts {
        Facts {
            session: format!("ses_{ix}"),
            ended: ix as f64 * DAY,
            kind,
            models: vec![Share { model: ModelRef { id: model.into(), ..Default::default() }, steps: 4 }],
            odds,
            cost,
            minutes: 5.0,
            ..Default::default()
        }
    }

    fn book(facts: Vec<Facts>) -> Book {
        let facts = facts.into_iter().map(|facts| (facts.session.clone(), facts)).collect();
        Book { version: VERSION, facts, ..Default::default() }
    }

    /// `good` of `count` sessions went well.
    fn runs(book: &mut Vec<Facts>, kind: Kind, model: &str, good: usize, count: usize, cost: f64) {
        for ix in 0..count {
            book.push(session(book.len(), kind, model, if ix < good { 0.9 } else { 0.1 }, cost));
        }
    }

    #[test]
    fn few_sessions_leave_a_wide_band() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Fix, "once", 1, 1, 0.1);
        runs(&mut facts, Kind::Fix, "often", 10, 12, 0.1);
        let board = Board::new(&book(facts), None);
        let width = |model: &str| {
            let band = board.cell(Kind::Fix, model).unwrap().band;
            band.1 - band.0
        };
        assert!(width("once") > 1.8 * width("often"));
        assert!(board.cell(Kind::Fix, "once").unwrap().odds < 0.9);
        let (best, _) = board.leader(board.row(Kind::Fix).unwrap(), Lens::Odds).unwrap();
        assert_eq!(best.count(), 12, "one lucky session must not lead");
    }

    #[test]
    fn a_clear_row_names_the_winner_and_its_price() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Fix, "flash", 6, 6, 0.1);
        runs(&mut facts, Kind::Fix, "opus", 2, 6, 0.2);
        let board = Board::new(&book(facts), None);
        let row = board.row(Kind::Fix).unwrap();
        assert_eq!(board.headline(row, Lens::Odds), "For bug fixes, flash finishes 6 of 6 at a fifth of the cost.");
        assert!(board.headline(row, Lens::Value).starts_with("For bug fixes, flash takes $0.11 per finished task"));
    }

    #[test]
    fn a_close_row_says_how_many_sessions_would_tell() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Docs, "a", 2, 2, 0.1);
        runs(&mut facts, Kind::Docs, "b", 2, 3, 0.1);
        let board = Board::new(&book(facts), None);
        let headline = board.headline(&board.rows[0], Lens::Odds);
        assert!(headline.starts_with("Docs: too close to call.") && headline.contains("more session"), "{headline}");
        assert!(!board.leader(&board.rows[0], Lens::Odds).unwrap().1);
    }

    #[test]
    fn cheap_and_bad_is_not_good_value() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Fix, "junk", 1, 6, 0.01);
        runs(&mut facts, Kind::Fix, "solid", 6, 6, 0.2);
        let board = Board::new(&book(facts), None);
        let (best, _) = board.leader(&board.rows[0], Lens::Value).unwrap();
        assert_eq!(board.columns[best.model].model.id, "solid");
        assert_eq!(board.suggest("Fix the login bug", Lens::Value).picks[0].model.id, "solid");
    }

    #[test]
    fn several_models_share_a_session_by_steps() {
        let mut mixed = session(1, Kind::Feature, "lead", 0.9, 1.0);
        mixed.models.push(Share { model: ModelRef { id: "guest".into(), ..Default::default() }, steps: 1 });
        let board = Board::new(&book(vec![mixed]), None);
        let (lead, guest) = (board.cell(Kind::Feature, "lead").unwrap(), board.cell(Kind::Feature, "guest").unwrap());
        assert!(lead.beta.good > guest.beta.good);
        assert!(guest.cost.is_none(), "a fifth of a task is no finished task");
    }

    #[test]
    fn a_suggestion_covers_untried_models_with_a_wider_range() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Fix, "a", 5, 5, 0.1);
        runs(&mut facts, Kind::Docs, "b", 4, 5, 0.1);
        let board = Board::new(&book(facts), None);
        let answer = board.suggest("Fix the crash in the parser", Lens::Odds);
        assert_eq!((answer.kind, answer.picks.len()), (Kind::Fix, 2));
        assert_eq!(answer.picks[0].reason, "It finished 5 of 5 bug fixes here.");
        let untried = &answer.picks[1];
        assert_eq!(untried.reason, "Not tried on bug fixes. At other work it finished 4 of 5.");
        assert!(untried.cost.1 > 2.0 * untried.cost.0);
    }

    #[test]
    fn the_next_try_is_the_cheap_untested_model() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Tests, "known", 4, 6, 1.0);
        runs(&mut facts, Kind::Tests, "poor", 0, 6, 1.0);
        runs(&mut facts, Kind::Docs, "cheap", 4, 4, 0.1);
        let ideas = Board::new(&book(facts), None).ideas();
        assert_eq!(ideas[0].text, "Try cheap on tests. It is cheap and untested there.");
    }

    #[test]
    fn notices_a_model_that_gets_worse() {
        let mut facts = Vec::new();
        for ix in 0..12 {
            facts.push(session(ix, Kind::Fix, "fading", if ix < 8 { 0.95 } else { 0.1 }, 0.1));
        }
        let board = Board::new(&book(facts.clone()), None);
        let form = &board.columns[0].form;
        assert_eq!(form.slipping.as_deref(), Some("Slipping: 0 of the last 4 went well, 8 of 8 before."));
        assert!(form.points.first().unwrap().1 > form.points.last().unwrap().1);
        let earlier = Board::new(&book(facts), Some(7.0 * DAY));
        assert_eq!((earlier.facts.len(), earlier.columns[0].form.slipping.clone()), (8, None));
    }

    #[test]
    fn a_correction_moves_the_cell() {
        let mut facts = Vec::new();
        runs(&mut facts, Kind::Fix, "a", 3, 3, 0.1);
        let mut book = book(facts);
        let before = Board::new(&book, None).rows[0].cells[0].clone().unwrap();
        book.correct("ses_0", |correction| correction.good = Some(false));
        book.correct("ses_1", |correction| correction.kind = Some(Kind::Ui));
        let board = Board::new(&book, None);
        let after = board.cell(Kind::Fix, "a").unwrap();
        assert_eq!((after.good, after.bad, after.count()), (1, 1, 2));
        assert!(after.odds < before.odds && board.cell(Kind::Ui, "a").is_some());
    }

    #[test]
    fn no_sessions_is_an_empty_board() {
        let board = Board::new(&Book::default(), None);
        assert!(board.rows.is_empty() && board.ideas().is_empty());
        assert_eq!(board.missing().len(), Kind::ALL.len());
        assert!(board.suggest("Fix it", Lens::Value).picks.is_empty());
    }
}
