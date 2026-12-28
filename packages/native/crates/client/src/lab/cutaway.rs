//! One file cut open: its symbols in line order, who uses each of them, and what they use.

use std::collections::BTreeMap;

use serde_json::Value;

use super::atlas::Atlas;
use super::touches;
use crate::model::{Id, MessageBody, Millis, Part, ToolKind, ToolPart};
use crate::store::Store;

/// A floor: a symbol, or lines that belong to none.
#[derive(Clone, Debug, PartialEq)]
pub struct Floor {
    pub symbol: Option<u32>,
    pub first: u32,
    pub last: u32,
    /// Lines of its own, without those of the symbols inside it.
    pub lines: u32,
    /// How many symbols it sits inside of.
    pub depth: u8,
    /// Uses from other files.
    pub outside: u32,
    /// Uses from within the file.
    pub inside: u32,
}

/// Another file and the floors it is tied to, with how often. The busiest floor comes first.
#[derive(Clone, Debug, PartialEq)]
pub struct Neighbour {
    pub file: u32,
    pub ties: Vec<(usize, u32)>,
}

impl Neighbour {
    pub fn uses(&self) -> u32 {
        self.ties.iter().map(|tie| tie.1).sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub floors: Vec<Floor>,
    /// Files that use this one, most uses first.
    pub users: Vec<Neighbour>,
    /// Files this one uses, most uses first.
    pub used: Vec<Neighbour>,
    /// Uses between two floors: from, to, how often.
    pub lifts: Vec<(usize, usize, u32)>,
}

impl Section {
    pub fn new(atlas: &Atlas, file: u32) -> Self {
        let mut section = Self { floors: floors(atlas, file), ..Self::default() };
        let mut floor_of = BTreeMap::new();
        for (ix, floor) in section.floors.iter().enumerate() {
            if let Some(symbol) = floor.symbol {
                floor_of.insert(symbol, ix);
            }
        }
        let mut users: BTreeMap<u32, BTreeMap<usize, u32>> = BTreeMap::new();
        let mut used = users.clone();
        let mut lifts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
        for call in &atlas.calls {
            match (floor_of.get(&call.from), floor_of.get(&call.to)) {
                (Some(from), Some(to)) if from != to => {
                    *lifts.entry((*from, *to)).or_default() += 1;
                    section.floors[*to].inside += 1;
                }
                (None, Some(to)) => {
                    *users.entry(atlas.symbols[call.from as usize].file).or_default().entry(*to).or_default() += 1;
                    section.floors[*to].outside += 1;
                }
                (Some(from), None) => {
                    *used.entry(atlas.symbols[call.to as usize].file).or_default().entry(*from).or_default() += 1;
                }
                _ => {}
            }
        }
        (section.users, section.used) = (neighbours(users), neighbours(used));
        section.lifts = lifts.into_iter().map(|((from, to), count)| (from, to, count)).collect();
        section
    }

    /// The main thing about the file in one or two sentences.
    pub fn sentence(&self, atlas: &Atlas) -> String {
        let symbols: Vec<&Floor> = self.floors.iter().filter(|floor| floor.symbol.is_some()).collect();
        let visited = symbols.iter().filter(|floor| floor.outside > 0).count();
        let total: u32 = symbols.iter().map(|floor| floor.outside).sum();
        let idle = symbols.iter().filter(|floor| floor.outside + floor.inside == 0).count();
        let plural = |count: usize| if count == 1 { "symbol" } else { "symbols" };
        if symbols.is_empty() {
            return "The code map knows no symbols in this file.".into();
        }
        if total == 0 {
            return format!("No other file uses any of its {} {}.", symbols.len(), plural(symbols.len()));
        }
        let mut text = if symbols.len() == 1 {
            "Its only symbol is used from outside.".to_owned()
        } else {
            let verb = if visited == 1 { "is" } else { "are" };
            format!("{visited} of {} symbols {verb} used from outside.", symbols.len())
        };
        let busiest = symbols.iter().max_by_key(|floor| (floor.outside, std::cmp::Reverse(floor.first)));
        if let Some(floor) = busiest
            && let Some(symbol) = floor.symbol
        {
            let name = &atlas.symbols[symbol as usize].name;
            let share = if visited == 1 { format!("all {total}") } else { format!("{} of the {total}", floor.outside) };
            let uses = if total == 1 { "the only use".into() } else { format!("{share} uses") };
            text += &format!(" {name} carries {uses}.");
        }
        if idle > 0 {
            text += &if idle == 1 { " Nobody uses 1 of them.".into() } else { format!(" Nobody uses {idle} of them.") };
        }
        text
    }

    /// The floor a line is on.
    pub fn floor_at(&self, line: u32) -> Option<usize> {
        // The innermost one, which is the last to start.
        let holds = |floor: &Floor| floor.first <= line && line <= floor.last;
        self.floors.iter().rposition(holds)
    }
}

fn neighbours(ties: BTreeMap<u32, BTreeMap<usize, u32>>) -> Vec<Neighbour> {
    let mut all: Vec<Neighbour> = ties
        .into_iter()
        .map(|(file, ties)| {
            let mut ties: Vec<(usize, u32)> = ties.into_iter().collect();
            ties.sort_by_key(|tie| std::cmp::Reverse(tie.1));
            Neighbour { file, ties }
        })
        .collect();
    all.sort_by_key(|neighbour| (std::cmp::Reverse(neighbour.uses()), neighbour.file));
    all
}

fn floors(atlas: &Atlas, file: u32) -> Vec<Floor> {
    let Some(known) = atlas.files.get(file as usize) else { return Vec::new() };
    let mut symbols: Vec<u32> = known.symbols.clone();
    let line = |ix: u32| (atlas.symbols[ix as usize].start_line, atlas.symbols[ix as usize].end_line);
    symbols.sort_by_key(|ix| (line(*ix).0, std::cmp::Reverse(line(*ix).1)));
    let mut floors: Vec<Floor> = Vec::new();
    // The graph may hold the file itself as a symbol. It gets a floor only when something is tied to it.
    let whole = |ix: &u32| atlas.symbols[*ix as usize].kind == "file";
    for symbol in symbols.iter().filter(|ix| whole(ix)) {
        if atlas.calls.iter().any(|call| (call.from == *symbol) != (call.to == *symbol)) {
            floors.push(Floor { symbol: Some(*symbol), first: 0, last: 0, lines: 0, depth: 0, outside: 0, inside: 0 });
        }
    }
    let mut open: Vec<usize> = Vec::new();
    let mut end = 0;
    for symbol in symbols.iter().copied().filter(|ix| !whole(ix)) {
        let (first, last) = line(symbol);
        while open.last().is_some_and(|ix| floors[*ix].last < last || floors[*ix].last < first) {
            open.pop();
        }
        match open.last() {
            // Lines count for the innermost symbol only.
            Some(outer) => floors[*outer].lines = floors[*outer].lines.saturating_sub(last + 1 - first).max(1),
            None if first > end + 1 => floors.push(Floor {
                symbol: None,
                first: end + 1,
                last: first - 1,
                lines: first - 1 - end,
                depth: 0,
                outside: 0,
                inside: 0,
            }),
            None => {}
        }
        let depth = open.len().min(4) as u8;
        open.push(floors.len());
        let lines = last + 1 - first;
        floors.push(Floor { symbol: Some(symbol), first, last, lines, depth, outside: 0, inside: 0 });
        end = end.max(last);
    }
    floors
}

/// A read or an edit of one file.
#[derive(Clone, Copy, Debug)]
pub struct Visit<'a> {
    pub session: &'a Id,
    pub tool: &'a ToolPart,
}

impl Visit<'_> {
    pub fn is_edit(&self) -> bool {
        ToolKind::of(&self.tool.name) == ToolKind::Edit
    }

    /// The files it works on, as the agent wrote them. A patch names them only in what it reports back.
    pub fn paths(&self) -> Vec<String> {
        if let Some(path) = touches::file(self.tool) {
            return vec![path];
        }
        let files = self.tool.state.metadata().and_then(|metadata| metadata.get("files")?.as_array());
        files.into_iter().flatten().filter_map(|file| Some(file.get("file")?.as_str()?.to_owned())).collect()
    }
}

/// Every read and edit of these sessions up to `moment`, oldest first.
pub fn visits<'a>(store: &'a Store, sessions: &'a [Id], moment: Option<Millis>) -> Vec<Visit<'a>> {
    let mut visits: Vec<Visit> = sessions
        .iter()
        .filter_map(|session| Some((session, store.transcript(session)?)))
        .flat_map(|(session, transcript)| transcript.messages.iter().map(move |message| (session, message)))
        .filter_map(|(session, message)| match &message.body {
            MessageBody::Assistant(assistant) => Some((session, &assistant.content)),
            _ => None,
        })
        .flat_map(|(session, parts)| parts.iter().map(move |part| (session, part)))
        .filter_map(|(session, part)| if let Part::Tool(tool) = part { Some(Visit { session, tool }) } else { None })
        .filter(|visit| matches!(ToolKind::of(&visit.tool.name), ToolKind::Read | ToolKind::Edit))
        .filter(|visit| moment.is_none_or(|moment| visit.tool.time.created <= moment))
        .collect();
    visits.sort_by(|a, b| a.tool.time.created.total_cmp(&b.tool.time.created));
    visits
}

/// Lines a call changed in a file, counted in the file as it is after the change, when the tool says so.
pub fn changed_lines(tool: &ToolPart, path: &str) -> Vec<(u32, u32)> {
    let Some(metadata) = tool.state.metadata() else { return Vec::new() };
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let same = |file: &str| {
        let file = file.replace('\\', "/");
        file == path || file.ends_with(&format!("/{path}")) || path.ends_with(&format!("/{file}"))
    };
    let files = metadata.get("files").and_then(Value::as_array).into_iter().flatten();
    let patches = files.filter(|file| text(file, "file").is_some_and(|name| same(&name)));
    let patch = patches.filter_map(|file| text(file, "patch")).next().or_else(|| text(metadata, "diff"));
    patch.map(|patch| patch_lines(&patch)).unwrap_or_default()
}

/// The runs of added or replaced lines in a unified diff. Where lines only went away, the line now there.
fn patch_lines(patch: &str) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let mut at = None;
    for text in patch.lines() {
        if let Some(rest) = text.strip_prefix("@@") {
            let start = rest.split('+').nth(1).and_then(|part| part.split([',', ' ']).next());
            at = start.and_then(|start| start.parse::<u32>().ok());
            continue;
        }
        let Some(line) = &mut at else { continue };
        let changed = *line;
        match text.chars().next() {
            Some('+') => *line += 1,
            Some('-') => {}
            Some('\\') => continue,
            _ => {
                *line += 1;
                continue;
            }
        }
        match runs.last_mut() {
            Some(run) if changed <= run.1 + 1 && text.starts_with('+') => run.1 = run.1.max(changed),
            Some(run) if changed <= run.1 + 1 => {}
            _ => runs.push((changed.max(1), changed.max(1))),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::lab::atlas::{AtlasFile, Call, Symbol};
    use crate::model::{PartTime, ToolState};

    fn atlas(symbols: &[(u32, &str, &str, u32, u32)], calls: &[(u32, u32)]) -> Atlas {
        let count = symbols.iter().map(|symbol| symbol.0 + 1).max().unwrap_or(1);
        let mut files: Vec<AtlasFile> =
            (0..count).map(|ix| AtlasFile { path: format!("src/{ix}.ts"), ..Default::default() }).collect();
        let mut all = Vec::new();
        for (ix, (file, name, kind, start_line, end_line)) in symbols.iter().copied().enumerate() {
            files[file as usize].symbols.push(ix as u32);
            let (name, kind) = (name.to_owned(), kind.to_owned());
            all.push(Symbol { file, name, kind, start_line, end_line, ..Default::default() });
        }
        let calls = calls.iter().map(|(from, to)| Call { from: *from, to: *to, kind: "calls".into() }).collect();
        Atlas { files, symbols: all, calls, links: Vec::new() }
    }

    #[test]
    fn floors_follow_the_lines_with_gaps_and_nested_symbols() {
        let atlas = atlas(
            &[
                (0, "late", "function", 40, 50),
                (0, "Shop", "class", 5, 30),
                (0, "open", "method", 8, 12),
                (0, "close", "method", 14, 20),
            ],
            &[],
        );
        let floors = Section::new(&atlas, 0).floors;
        let seen: Vec<_> = floors.iter().map(|floor| (floor.symbol, floor.lines, floor.depth)).collect();
        assert_eq!(
            seen,
            [(None, 4, 0), (Some(1), 14, 0), (Some(2), 5, 1), (Some(3), 7, 1), (None, 9, 0), (Some(0), 11, 0)]
        );
        let section = Section::new(&atlas, 0);
        assert_eq!((section.floor_at(10), section.floor_at(6), section.floor_at(35)), (Some(2), Some(1), Some(4)));
        assert_eq!(section.floor_at(99), None);
    }

    #[test]
    fn uses_are_counted_per_floor_and_neighbour() {
        let atlas = atlas(
            &[
                (0, "createSession", "function", 1, 10),
                (0, "sign", "function", 11, 20),
                (0, "Old", "type", 21, 25),
                (1, "login", "function", 1, 9),
                (2, "route", "endpoint", 1, 9),
            ],
            &[(3, 0), (3, 0), (4, 0), (4, 1), (0, 1), (0, 4), (0, 0)],
        );
        let section = Section::new(&atlas, 0);
        let counts: Vec<_> = section.floors.iter().map(|floor| (floor.outside, floor.inside)).collect();
        assert_eq!(counts, [(3, 0), (1, 1), (0, 0)]);
        assert_eq!(section.lifts, [(0, 1, 1)]);
        assert_eq!(section.users.iter().map(|user| (user.file, user.uses())).collect::<Vec<_>>(), [(1, 2), (2, 2)]);
        assert_eq!(section.used, [Neighbour { file: 2, ties: vec![(0, 1)] }]);
        let sentence =
            "2 of 3 symbols are used from outside. createSession carries 3 of the 4 uses. Nobody uses 1 of them.";
        assert_eq!(section.sentence(&atlas), sentence);
        assert_eq!(Section::new(&atlas, 9), Section::default());
    }

    #[test]
    fn a_file_symbol_shows_only_when_something_is_tied_to_it() {
        let symbols = [(0, "0.ts", "file", 1, 30), (0, "run", "function", 3, 9), (1, "1.ts", "file", 1, 9)];
        let floors = Section::new(&atlas(&symbols, &[]), 0).floors;
        assert_eq!(floors.iter().map(|floor| floor.symbol).collect::<Vec<_>>(), [None, Some(1)]);
        let section = Section::new(&atlas(&symbols, &[(2, 0)]), 0);
        assert_eq!(section.floors[0].outside, 1);
        assert_eq!(section.floor_at(4), Some(2));
    }

    #[test]
    fn demo_visits_come_in_order_and_name_files() {
        let seed = crate::demo::seed(1_000_000_000.0);
        let mut store = Store::default();
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let ids: Vec<Id> = seed.messages.iter().map(|(id, _)| id.clone()).collect();
        let all = visits(&store, &ids, None);
        assert!(all.len() > 3 && all.iter().any(Visit::is_edit));
        assert!(all.iter().all(|visit| visit.paths().len() == 1));
        assert!(all.windows(2).all(|pair| pair[0].tool.time.created <= pair[1].tool.time.created));
        assert_eq!(visits(&store, &ids, Some(all[0].tool.time.created)).len(), 1);
    }

    #[test]
    fn changed_lines_come_from_the_patch_of_that_file() {
        let patch = "--- a/x.ts\n+++ b/x.ts\n@@ -3,4 +3,5 @@\n keep\n-old\n+new\n+more\n keep\n@@ -40,2 +41,1 @@\n keep\n-gone\n";
        assert_eq!(patch_lines(patch), [(4, 5), (42, 42)]);
        let tool = |metadata: Value| ToolPart {
            id: "1".into(),
            name: "edit".into(),
            state: ToolState::Completed { input: Value::Null, content: Vec::new(), metadata },
            time: PartTime::default(),
        };
        let files = json!({"files": [{"file": "a.ts", "patch": ""}, {"file": "/work/src/x.ts", "patch": patch}]});
        assert_eq!(changed_lines(&tool(files), "src/x.ts").len(), 2);
        assert_eq!(changed_lines(&tool(json!({"diff": patch})), "src/x.ts").len(), 2);
        assert!(changed_lines(&tool(json!({})), "src/x.ts").is_empty());
    }
}
