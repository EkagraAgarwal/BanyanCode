//! Breaks an agent's message into the points it makes, and turns the user's answers into one reply.

use std::hash::{Hash, Hasher};

use rustc_hash::{FxHashMap, FxHasher};

use crate::model::{Id, Message, MessageBody, Millis, Part};

mod blocks;

pub use blocks::{Block, Item, parse, plain};

/// More points than anyone answers. The rest of the message is left out.
pub const MOST: usize = 200;
const NAME_WORDS: usize = 8;
const NAME_CHARS: usize = 56;
/// A longer lead before a colon is a sentence, not a name.
const LEAD_CHARS: usize = 48;

/// One message of an agent that says something in words.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub id: Id,
    pub at: Millis,
    pub text: String,
}

/// What an agent wrote in a session up to a moment, oldest first.
pub fn said(messages: &[Message], until: Millis) -> Vec<Said> {
    messages
        .iter()
        .filter(|message| message.time.created <= until)
        .filter_map(|message| {
            let MessageBody::Assistant(assistant) = &message.body else { return None };
            let texts: Vec<&str> = assistant
                .content
                .iter()
                .filter_map(|part| match part {
                    Part::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let text = texts.join("\n\n");
            (!text.is_empty()).then(|| Said { id: message.id.clone(), at: message.time.created, text })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Question,
    /// One of a set where only one can be taken.
    Option,
    Item,
    Row,
    Text,
    Code,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    /// Stays the same while the message grows around it.
    pub key: u64,
    pub kind: Kind,
    /// The whole point, without its Markdown.
    pub text: String,
    /// A few words that tell the agent which point is meant.
    pub name: String,
    /// The number or letter the agent gave it.
    pub mark: Option<String>,
    /// The heading it stands under.
    pub section: Option<String>,
    /// How deep in a list it is.
    pub depth: usize,
    /// The set of options it belongs to, or, for a question, the set that answers it.
    pub set: Option<usize>,
}

struct Reader {
    points: Vec<Point>,
    seen: FxHashMap<u64, u32>,
    section: Option<String>,
    sets: usize,
}

/// The points of a message in the order they are written.
pub fn points(markdown: &str) -> Vec<Point> {
    let mut reader = Reader { points: Vec::new(), seen: FxHashMap::default(), section: None, sets: 0 };
    reader.blocks(&parse(markdown), 0);
    reader.points.truncate(MOST);
    reader.points
}

/// The order they are answered in: what the agent asked first, each question with its own options.
pub fn asked_first(points: &[Point]) -> Vec<usize> {
    let mut order = Vec::with_capacity(points.len());
    for (ix, point) in points.iter().enumerate().filter(|(_, point)| point.kind == Kind::Question) {
        order.push(ix);
        if let Some(set) = point.set {
            order.extend(options(points, set));
        }
    }
    order.extend((0..points.len()).filter(|&ix| points[ix].kind == Kind::Option));
    order.extend(0..points.len());
    let mut taken = vec![false; points.len()];
    order.retain(|&ix| !std::mem::replace(&mut taken[ix], true));
    order
}

fn options(points: &[Point], set: usize) -> impl Iterator<Item = usize> + '_ {
    (0..points.len()).filter(move |&ix| points[ix].kind == Kind::Option && points[ix].set == Some(set))
}

impl Reader {
    fn push(&mut self, kind: Kind, raw: &str, mark: Option<String>, depth: usize, set: Option<usize>) {
        let text = plain(raw);
        if text.is_empty() {
            return;
        }
        let name = name(raw);
        self.add(kind, text, name, mark, depth, set);
    }

    fn add(&mut self, kind: Kind, text: String, name: String, mark: Option<String>, depth: usize, set: Option<usize>) {
        let mut hasher = FxHasher::default();
        text.hash(&mut hasher);
        let plain_key = hasher.finish();
        let count = self.seen.entry(plain_key).or_default();
        let key = plain_key.wrapping_add(u64::from(*count));
        *count += 1;
        let section = self.section.clone().filter(|section| *section != text);
        self.points.push(Point { key, kind, text, name, mark, section, depth, set });
    }

    fn blocks(&mut self, blocks: &[Block], depth: usize) {
        let mut ix = 0;
        while ix < blocks.len() && self.points.len() < MOST {
            ix += match &blocks[ix] {
                Block::Heading(text) => self.heading(text, &blocks[ix + 1..], depth),
                Block::Paragraph(text) => {
                    let set = if offers(text) { self.next_set(blocks.get(ix + 1)) } else { None };
                    let set = set.or_else(|| self.set_above().filter(|_| asks(text) && offers(text)));
                    self.paragraph(text, depth, set);
                    1
                }
                Block::List(items) => {
                    let after = blocks
                        .get(ix + 1)
                        .is_some_and(|block| matches!(block, Block::Paragraph(text) if asks(text) && offers(text)));
                    let before = ix.checked_sub(1).is_some_and(
                        |before| matches!(&blocks[before], Block::Paragraph(text) | Block::Heading(text) if offers(text)),
                    );
                    let choice = can_choose(items) && (lettered(items) || before || after);
                    self.list(items, depth, choice);
                    1
                }
                Block::Table { header, rows } => {
                    self.table(header, rows, depth);
                    1
                }
                Block::Code { language, text } => {
                    self.code(language, text, depth);
                    1
                }
            };
        }
    }

    /// The number the options in the next block will get, when that block can hold options.
    fn next_set(&self, next: Option<&Block>) -> Option<usize> {
        let options = match next? {
            Block::List(items) => can_choose(items),
            Block::Table { header, rows } => rows.len() > 1 && is_choice(header),
            Block::Heading(text) => option_mark(&plain(text)).is_some(),
            _ => false,
        };
        options.then_some(self.sets)
    }

    /// The set of options that was just listed.
    fn set_above(&self) -> Option<usize> {
        self.points.last().filter(|last| last.kind == Kind::Option)?.set
    }

    /// A heading speaks for the paragraph under it. Over anything else it only names the section.
    fn heading(&mut self, raw: &str, rest: &[Block], depth: usize) -> usize {
        let title = plain(raw);
        let title = title.trim_end_matches(':').to_owned();
        if let Some((mark, name)) = option_mark(&title) {
            let used = 1 + rest
                .iter()
                .take_while(|block| match block {
                    Block::Paragraph(text) => !asks(text),
                    block => matches!(block, Block::List(_)),
                })
                .count();
            let body: Vec<String> = rest[..used - 1].iter().map(outline).filter(|text| !text.is_empty()).collect();
            let follows = self.set_above().is_some();
            if !follows {
                self.sets += 1;
            }
            let short = shorten(&name);
            let text = if body.is_empty() { name } else { format!("{name}: {}", body.join(" ")) };
            self.add(Kind::Option, text, short, Some(mark), depth, Some(self.sets - 1));
            return used;
        }
        if asks(&title) {
            let set = offers(&title).then(|| self.next_set(rest.first())).flatten();
            self.section = None;
            self.push(Kind::Question, raw, None, depth, set);
            return 1;
        }
        self.section = Some(title.clone());
        match rest.first() {
            Some(Block::Paragraph(text)) if !asks(text) => {
                self.add(Kind::Text, plain(text), shorten(&title), None, depth, None);
                2
            }
            None | Some(Block::Heading(_)) => {
                self.add(Kind::Text, title.clone(), shorten(&title), None, depth, None);
                1
            }
            _ => 1,
        }
    }

    /// Questions in a paragraph stand alone, so none is buried in the text around it.
    fn paragraph(&mut self, raw: &str, depth: usize, set: Option<usize>) {
        let mut told = String::new();
        let mut questions = Vec::new();
        for sentence in sentences(raw) {
            if sentence.trim_end_matches(['"', '\'', ')', '*', '_', '”']).ends_with('?') {
                questions.push(sentence);
            } else {
                if !told.is_empty() {
                    told.push(' ');
                }
                told.push_str(sentence);
            }
        }
        let leads_in = set.is_some() || (told.ends_with(':') && told.chars().count() <= 80);
        if !told.is_empty() && !(leads_in && questions.is_empty()) {
            self.push(Kind::Text, &told, None, depth, None);
        }
        if questions.is_empty() && set.is_some() {
            self.push(Kind::Question, raw, None, depth, set);
        }
        let last = questions.len().saturating_sub(1);
        for (ix, question) in questions.into_iter().enumerate() {
            self.push(Kind::Question, question, None, depth, set.filter(|_| ix == last));
        }
    }

    fn list(&mut self, items: &[Item], depth: usize, choice: bool) {
        if choice {
            let set = self.sets;
            self.sets += 1;
            for item in items {
                let (mark, text) = option_mark(&item.text)
                    .map_or_else(|| (item.mark.clone(), item.text.clone()), |(mark, text)| (Some(mark), text));
                let nested: Vec<String> = item.children.iter().map(outline).filter(|text| !text.is_empty()).collect();
                let whole = [vec![plain(&text)], nested].concat().join(" ");
                self.add(Kind::Option, whole, name(&text), mark, depth, Some(set));
            }
            return;
        }
        for item in items {
            let kind = if asks(&item.text) { Kind::Question } else { Kind::Item };
            let set =
                (kind == Kind::Question && offers(&item.text)).then(|| self.next_set(item.children.first())).flatten();
            self.push(kind, &item.text, item.mark.clone(), depth, set);
            match item.children.first() {
                Some(Block::List(options)) if set.is_some() => {
                    self.list(options, depth + 1, true);
                    self.blocks(&item.children[1..], depth + 1);
                }
                _ => self.blocks(&item.children, depth + 1),
            }
        }
    }

    fn table(&mut self, header: &[String], rows: &[Vec<String>], depth: usize) {
        let choice = rows.len() > 1 && is_choice(header);
        let set = choice.then_some(self.sets);
        self.sets += usize::from(choice);
        for row in rows {
            let first = row.first().map(|cell| plain(cell)).unwrap_or_default();
            let rest: Vec<String> = row
                .iter()
                .enumerate()
                .skip(1)
                .map(|(column, cell)| (column, plain(cell)))
                .filter(|(_, cell)| !cell.is_empty())
                .map(|(column, cell)| match header.get(column).map(|name| plain(name)) {
                    Some(name) if row.len() > 2 && !name.is_empty() => format!("{name}: {cell}"),
                    _ => cell,
                })
                .collect();
            let text = match (first.is_empty(), rest.is_empty()) {
                (true, true) => continue,
                (true, false) => rest.join(", "),
                (false, true) => first.clone(),
                (false, false) => format!("{first}: {}", rest.join(", ")),
            };
            let short = shorten(if first.is_empty() { &text } else { &first });
            let kind = if choice { Kind::Option } else { Kind::Row };
            self.add(kind, text, short, None, depth, set);
        }
    }

    fn code(&mut self, language: &str, text: &str, depth: usize) {
        if text.trim().is_empty() {
            return;
        }
        let first = text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
        let kind = if language.is_empty() { "code".to_owned() } else { format!("{language} code") };
        let name = format!("the {kind} that starts with `{}`", clip(&first.replace('`', "'"), 40));
        self.add(Kind::Code, text.to_owned(), name, None, depth, None);
    }
}

/// A block on one line, for the details of an option.
fn outline(block: &Block) -> String {
    match block {
        Block::Heading(text) | Block::Paragraph(text) => plain(text),
        Block::List(items) => items
            .iter()
            .map(|item| {
                let nested: Vec<String> = item.children.iter().map(outline).collect();
                [vec![plain(&item.text)], nested].concat().join(" ")
            })
            .map(|text| if text.ends_with(['.', '!', '?', ';', ':', ',']) { text } else { format!("{text}.") })
            .collect::<Vec<_>>()
            .join(" "),
        Block::Table { rows, .. } => rows
            .iter()
            .map(|row| row.iter().map(|cell| plain(cell)).collect::<Vec<_>>().join(", "))
            .collect::<Vec<_>>()
            .join("; "),
        Block::Code { .. } => String::new(),
    }
}

/// Cuts a text into sentences. Marks inside code and inside words, such as `a?.b`, do not end one.
fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let (mut start, mut code) = (0, false);
    let mut marks = text.char_indices().peekable();
    while let Some((ix, c)) = marks.next() {
        if c == '`' {
            code = !code;
        }
        if code || !matches!(c, '.' | '?' | '!') {
            continue;
        }
        let mut end = ix + c.len_utf8();
        while let Some(&(next, close)) = marks.peek() {
            if !matches!(close, '"' | '\'' | ')' | '*' | '_' | '”' | '?' | '!') {
                break;
            }
            end = next + close.len_utf8();
            marks.next();
        }
        let after = text[end..].trim_start().chars().next();
        // "(why?) there" goes on after its bracket.
        let goes_on = text[..end].ends_with(')') && after.is_some_and(char::is_lowercase);
        if !goes_on && marks.peek().is_none_or(|&(_, next)| next.is_whitespace()) {
            found.push(text[start..end].trim());
            start = end;
        }
    }
    found.push(text[start..].trim());
    found.retain(|sentence| !sentence.is_empty());
    found
}

fn asks(text: &str) -> bool {
    sentences(text)
        .iter()
        .any(|sentence| sentence.trim_end_matches(['"', '\'', ')', '*', '_', '”', ' ']).ends_with('?'))
}

/// Whether a text puts a choice to the reader, so the list beside it holds the options.
fn offers(text: &str) -> bool {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let has = |wanted: &[&str]| words.iter().any(|word| wanted.contains(word));
    let question = asks(&text);
    if has(&["option", "options", "alternatives", "ways", "approaches", "choices"])
        && (question || has(&["two", "three", "four", "few", "several", "your", "here", "possible"]))
    {
        return true;
    }
    if has(&["choose", "pick"]) && (question || has(&["one", "which", "between", "from", "you"])) {
        return true;
    }
    (question && has(&["which", "prefer", "rather", "either"])) || (has(&["either"]) && has(&["we", "you", "can"]))
}

fn can_choose(items: &[Item]) -> bool {
    items.len() > 1 && !items.iter().any(|item| asks(&item.text))
}

fn lettered(items: &[Item]) -> bool {
    items.iter().all(|item| option_mark(&item.text).is_some())
}

fn is_choice(header: &[String]) -> bool {
    header.first().is_some_and(|name| {
        let name = plain(name).to_lowercase();
        matches!(name.as_str(), "option" | "options" | "approach" | "alternative" | "choice")
    })
}

/// "Option B: Use SQLite" is ("B", "Use SQLite").
fn option_mark(text: &str) -> Option<(String, String)> {
    let text = text.trim_start_matches(['*', '_', ' ']);
    let (word, rest) = text.split_once(' ')?;
    if !["option", "approach", "alternative", "choice"].contains(&word.to_lowercase().as_str()) {
        return None;
    }
    let end = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
    let mark = &rest[..end];
    let numbered = !mark.is_empty() && mark.chars().all(|c| c.is_ascii_digit()) && mark.len() <= 2;
    let lettered = mark.len() == 1 && mark.chars().all(|c| c.is_ascii_uppercase());
    if !numbered && !lettered {
        return None;
    }
    let after = rest[end..].trim_start();
    let after = after
        .strip_prefix("**")
        .or_else(|| after.strip_prefix("__"))
        .unwrap_or(after)
        .trim_start_matches([':', '.', ')', '-', '–', '—', ' ']);
    let opened = text.len() < after.len() || after.matches("**").count() % 2 == 1;
    let name = if opened { after.replacen("**", "", 1) } else { after.to_owned() };
    let name = if name.trim().is_empty() { format!("{word} {mark}") } else { name.trim().to_owned() };
    Some((mark.to_owned(), name))
}

/// A few words that name a point: its bold start, what stands before its colon, or its first words.
fn name(raw: &str) -> String {
    let raw = raw.trim();
    for quote in ["**", "__"] {
        if let Some((lead, _)) = raw.strip_prefix(quote).and_then(|rest| rest.split_once(quote)) {
            let lead = plain(lead);
            let lead = lead.trim_end_matches([':', '.', ' ']);
            if !lead.is_empty() && lead.chars().count() <= NAME_CHARS {
                return lead.to_owned();
            }
        }
    }
    let text = plain(raw);
    if let Some((lead, _)) = text.split_once(": ")
        && (2..=LEAD_CHARS).contains(&lead.chars().count())
        && lead.matches('`').count() % 2 == 0
    {
        return lead.to_owned();
    }
    shorten(&text)
}

fn shorten(text: &str) -> String {
    let text = text.trim();
    let mut out = String::new();
    for (ix, word) in text.split_whitespace().enumerate() {
        let longer = out.chars().count() + word.chars().count() + 1;
        if ix == NAME_WORDS || (longer > NAME_CHARS && ix > 0) {
            let mut cut = out.trim_end_matches([',', ';', ':', '.']).to_owned();
            if cut.matches('`').count() % 2 == 1 {
                cut.push('`');
            }
            return cut + "…";
        }
        if ix > 0 {
            out.push(' ');
        }
        out.push_str(&clip(word, NAME_CHARS));
    }
    out.trim_end_matches(['.', ':']).to_owned()
}

/// The start of a text, with a mark where it was cut.
pub fn clip(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Yes,
    No,
    Change,
}

/// What the user says to one point.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub verdict: Option<Verdict>,
    /// This option of its set.
    pub taken: bool,
    pub words: String,
}

impl Answer {
    /// A change with no words says nothing the agent could act on.
    pub fn is_given(&self) -> bool {
        self.taken || matches!(self.verdict, Some(Verdict::Yes | Verdict::No)) || !self.words.trim().is_empty()
    }
}

pub type Answers = FxHashMap<u64, Answer>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub answered: usize,
    /// Questions and choices the agent still waits for.
    pub open: usize,
    /// Marked to change, with no words on how.
    pub wordless: usize,
}

pub fn count(points: &[Point], answers: &Answers) -> Count {
    let given = |point: &Point| answers.get(&point.key).is_some_and(Answer::is_given);
    let settled = |set: usize| {
        points.iter().any(|point| {
            point.set == Some(set)
                && if point.kind == Kind::Option {
                    answers.get(&point.key).is_some_and(|answer| answer.taken)
                } else {
                    given(point)
                }
        })
    };
    let mut asked: Vec<usize> = points.iter().filter_map(|point| point.set).collect();
    asked.sort_unstable();
    asked.dedup();
    let loose = points.iter().filter(|point| point.kind == Kind::Question && point.set.is_none());
    Count {
        answered: points.iter().filter(|point| given(point)).count(),
        open: loose.filter(|point| !given(point)).count() + asked.into_iter().filter(|&set| !settled(set)).count(),
        wordless: points
            .iter()
            .filter_map(|point| answers.get(&point.key))
            .filter(|answer| answer.verdict == Some(Verdict::Change) && !answer.is_given())
            .count(),
    }
}

/// Takes one option and lets go of the others in its set.
pub fn take(points: &[Point], answers: &mut Answers, key: u64) {
    let Some(set) = points.iter().find(|point| point.key == key).map(|point| point.set) else { return };
    let was = answers.get(&key).is_some_and(|answer| answer.taken);
    for point in points.iter().filter(|point| point.kind == Kind::Option && point.set == set) {
        if let Some(answer) = answers.get_mut(&point.key) {
            answer.taken = false;
        }
    }
    answers.entry(key).or_default().taken = !was;
}

/// The reply: what is agreed, then the changes, then the answers. Points without an answer stay out.
pub fn write(points: &[Point], answers: &Answers, leave_rest: bool) -> String {
    let given: Vec<(&Point, &Answer)> = points
        .iter()
        .filter_map(|point| Some((point, answers.get(&point.key)?)))
        .filter(|(_, answer)| answer.is_given())
        .collect();
    let called = |point: &Point| label(point, points);
    let plan = || given.iter().filter(|(point, _)| !matches!(point.kind, Kind::Question | Kind::Option));
    let bare = |verdict: Verdict| -> Vec<String> {
        plan()
            .filter(|(_, answer)| answer.verdict == Some(verdict) && answer.words.trim().is_empty())
            .map(|(point, _)| called(point))
            .collect()
    };
    let mut parts = Vec::new();
    parts.extend(listed("Yes to", &bare(Verdict::Yes)));
    parts.extend(listed("No to", &bare(Verdict::No)));

    let changes: Vec<String> = plan()
        .filter(|(_, answer)| !answer.words.trim().is_empty())
        .map(|(point, answer)| {
            let (name, words) = (called(point), indented(&answer.words));
            match answer.verdict {
                Some(Verdict::Yes) => format!("Yes to {name}, with this: {words}"),
                Some(Verdict::No) => format!("No to {name}: {words}"),
                Some(Verdict::Change) => format!("Change {name}: {words}"),
                None => format!("On {name}: {words}"),
            }
        })
        .collect();
    parts.extend(section("Changes:", changes));

    let mut replies = Vec::new();
    for ix in asked_first(points) {
        let point = &points[ix];
        let Some(answer) = answers.get(&point.key).filter(|answer| answer.is_given()) else { continue };
        let words = indented(&answer.words);
        match point.kind {
            Kind::Question => {
                let short = match answer.verdict {
                    Some(Verdict::Yes) => "Yes.",
                    Some(Verdict::No) => "No.",
                    _ => "",
                };
                let gap = if short.is_empty() || words.is_empty() { "" } else { " " };
                replies.push(format!("On \"{}\": {short}{gap}{words}", clip(&point.text, 90)));
            }
            Kind::Option => {
                let name = option_label(point);
                replies.push(match (answer.taken, words.is_empty()) {
                    (true, true) => format!("Take {name}."),
                    (true, false) => format!("Take {name}, with this: {words}"),
                    (false, _) => format!("On {name}: {words}"),
                });
            }
            _ => {}
        }
    }
    parts.extend(section("Answers:", replies));
    if leave_rest && !parts.is_empty() {
        parts.push("Leave the rest as you planned.".to_owned());
    }
    parts.join("\n\n")
}

/// The number the agent gave it says which one is meant only when no other list uses that number too.
fn label(point: &Point, points: &[Point]) -> String {
    let own = point.mark.as_ref().filter(|mark| {
        points.iter().filter(|other| other.kind != Kind::Option && other.mark.as_ref() == Some(mark)).count() == 1
    });
    match own {
        Some(mark) => format!("{mark} ({})", point.name),
        None if point.kind == Kind::Code || is_marked(&point.name) => point.name.clone(),
        None => format!("\"{}\"", point.name),
    }
}

/// Code marks around a whole name already set it apart.
fn is_marked(name: &str) -> bool {
    name.len() > 2 && name.starts_with('`') && name.ends_with('`') && name.matches('`').count() == 2
}

fn option_label(point: &Point) -> String {
    match &point.mark {
        Some(mark) => format!("option {mark} ({})", point.name),
        None if is_marked(&point.name) => point.name.clone(),
        None => format!("\"{}\"", point.name),
    }
}

fn listed(lead: &str, names: &[String]) -> Option<String> {
    let (last, rest) = names.split_last()?;
    let line =
        if rest.is_empty() { format!("{lead} {last}.") } else { format!("{lead} {} and {last}.", rest.join(", ")) };
    if line.chars().count() <= 160 {
        return Some(line);
    }
    Some(format!("{lead}:\n- {}", names.join("\n- ")))
}

fn section(title: &str, mut lines: Vec<String>) -> Option<String> {
    if lines.len() < 2 {
        return lines.pop();
    }
    Some(format!("{title}\n- {}", lines.join("\n- ")))
}

/// Keeps the lines of a longer answer inside its own list item.
fn indented(words: &str) -> String {
    words.trim().replace("\r\n", "\n").replace('\n', "\n  ")
}

/// Puts the reply in the draft, in place of the one written before when that is still there untouched.
pub fn placed(draft: &str, before: Option<&str>, reply: &str) -> String {
    if let Some(before) = before.filter(|before| !before.is_empty())
        && let Some(at) = draft.find(before)
    {
        return format!("{}{reply}{}", &draft[..at], &draft[at + before.len()..]);
    }
    super::joined(draft, reply)
}
