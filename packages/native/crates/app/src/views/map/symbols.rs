//! What the files define: every symbol with its place, and who uses which.
//! Links are kept as two flat lists with offsets, so a graph of a hundred
//! thousand links costs a few arrays and a lookup never walks all of them.

use std::cmp::Reverse;
use std::collections::HashMap;

use banyan_client::{GraphEdge, GraphNode};
use gpui_kit::SharedString;

pub(super) struct Symbol {
    pub name: SharedString,
    pub kind: SharedString,
    pub signature: Option<SharedString>,
    pub start: u32,
    pub end: u32,
    /// Graph node index of the file that defines it.
    pub file: u32,
}

#[derive(Default)]
pub(super) struct Symbols {
    /// Ordered by file, then by line.
    all: Vec<Symbol>,
    /// Lowercase names, for searching without allocating on every keystroke.
    lower: Vec<Box<str>>,
    by_file: Links,
    uses: Links,
    used_by: Links,
}

/// Targets per source: the targets of `ix` are `targets[starts[ix]..starts[ix + 1]]`.
#[derive(Default)]
struct Links {
    starts: Vec<u32>,
    targets: Vec<u32>,
}

impl Links {
    /// Takes pairs of source and target, sorted by source.
    fn new(sources: usize, pairs: &[(u32, u32)]) -> Self {
        let mut starts = vec![0u32; sources + 1];
        for (source, _) in pairs {
            starts[*source as usize + 1] += 1;
        }
        for ix in 1..starts.len() {
            starts[ix] += starts[ix - 1];
        }
        Self { starts, targets: pairs.iter().map(|pair| pair.1).collect() }
    }

    fn of(&self, ix: u32) -> &[u32] {
        let at = ix as usize;
        match (self.starts.get(at), self.starts.get(at + 1)) {
            (Some(from), Some(to)) => &self.targets[*from as usize..*to as usize],
            _ => &[],
        }
    }
}

impl Symbols {
    /// `file_of` gives the graph node index for a file id. Nodes that stand
    /// for a whole file are left out: the map already draws those.
    pub fn new(nodes: Vec<GraphNode>, edges: &[GraphEdge], file_of: &HashMap<String, u32>, files: usize) -> Self {
        let mut kept: Vec<(u32, GraphNode)> = nodes
            .into_iter()
            .filter(|node| node.kind != "file")
            .filter_map(|node| Some((*file_of.get(&node.file)?, node)))
            .collect();
        kept.sort_by(|a, b| {
            (a.0, a.1.start_line, Reverse(a.1.end_line)).cmp(&(b.0, b.1.start_line, Reverse(b.1.end_line)))
        });
        let at: HashMap<&str, u32> =
            kept.iter().enumerate().map(|(ix, (_, node))| (node.id.as_str(), ix as u32)).collect();
        let mut pairs: Vec<(u32, u32)> = edges
            .iter()
            .filter_map(|edge| {
                let (user, used) = edge.uses();
                Some((*at.get(user)?, *at.get(used)?))
            })
            .filter(|(user, used)| user != used)
            .collect();
        pairs.sort_unstable();
        pairs.dedup();
        let uses = Links::new(kept.len(), &pairs);
        for pair in &mut pairs {
            *pair = (pair.1, pair.0);
        }
        pairs.sort_unstable();
        let used_by = Links::new(kept.len(), &pairs);
        let defined: Vec<(u32, u32)> = kept.iter().enumerate().map(|(ix, (file, _))| (*file, ix as u32)).collect();
        Self {
            lower: kept.iter().map(|(_, node)| node.name.to_lowercase().into()).collect(),
            by_file: Links::new(files, &defined),
            uses,
            used_by,
            all: kept
                .into_iter()
                .map(|(file, node)| Symbol {
                    name: node.name.into(),
                    kind: node.kind.into(),
                    signature: node.signature.filter(|text| !text.trim().is_empty()).map(|text| one_line(&text).into()),
                    start: node.start_line,
                    end: node.end_line.max(node.start_line),
                    file,
                })
                .collect(),
        }
    }

    /// Whether the symbols have arrived. The files show before them.
    pub fn known(&self) -> bool {
        !self.by_file.starts.is_empty()
    }

    pub fn get(&self, ix: u32) -> Option<&Symbol> {
        self.all.get(ix as usize)
    }

    /// The symbols a file defines, in reading order.
    pub fn in_file(&self, file: u32) -> &[u32] {
        self.by_file.of(file)
    }

    pub fn uses(&self, ix: u32) -> &[u32] {
        self.uses.of(ix)
    }

    pub fn used_by(&self, ix: u32) -> &[u32] {
        self.used_by.of(ix)
    }

    /// The other files among these symbols, each with how many of the symbols it holds, most first.
    pub fn files(&self, symbols: &[u32], own: u32) -> Vec<(u32, f32)> {
        let mut counts: HashMap<u32, f32> = HashMap::new();
        for symbol in symbols.iter().filter_map(|ix| self.get(*ix)).filter(|symbol| symbol.file != own) {
            *counts.entry(symbol.file).or_default() += 1.0;
        }
        let mut files: Vec<(u32, f32)> = counts.into_iter().collect();
        files.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        files
    }

    /// Symbols whose name holds the query: whole names first, then names that
    /// start with it, then the rest; the most used first within each.
    pub fn search(&self, query: &str, limit: usize) -> Vec<u32> {
        let query = query.trim().to_lowercase();
        if query.chars().count() < 2 || limit == 0 {
            return Vec::new();
        }
        let mut found: Vec<(usize, Reverse<usize>, usize, u32)> = self
            .lower
            .iter()
            .enumerate()
            .filter_map(|(ix, name)| {
                let at = name.find(&query)?;
                let tier = if name.len() == query.len() { 0 } else { 1 + at.min(1) };
                Some((tier, Reverse(self.used_by(ix as u32).len()), name.len(), ix as u32))
            })
            .collect();
        if found.len() > limit {
            found.select_nth_unstable(limit);
            found.truncate(limit);
        }
        found.sort_unstable();
        found.into_iter().map(|entry| entry.3).collect()
    }
}

/// Signatures can span lines; the panel wraps them itself.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where a symbol sits, for people: one line or a range.
pub(super) fn lines(start: u32, end: u32) -> String {
    if start == end { format!("Line {start}") } else { format!("Lines {start} to {end}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, file: &str, kind: &str, name: &str, line: u32) -> GraphNode {
        GraphNode {
            id: id.into(),
            file: file.into(),
            kind: kind.into(),
            name: name.into(),
            signature: Some("fn a(\n  b)".into()),
            start_line: line,
            end_line: line + 2,
            in_degree: None,
        }
    }

    fn edge(from: &str, to: &str, kind: &str) -> GraphEdge {
        GraphEdge { id: format!("{from}{to}{kind}"), from: from.into(), to: to.into(), kind: kind.into() }
    }

    fn sample() -> Symbols {
        let files = HashMap::from([("fa".to_owned(), 1), ("fb".to_owned(), 0)]);
        let nodes = vec![
            node("whole", "fa", "file", "a.ts", 1),
            node("late", "fa", "function", "signOut", 30),
            node("early", "fa", "function", "sign", 4),
            node("user", "fb", "class", "Design", 9),
            node("test", "fb", "test", "signs out", 20),
            node("lost", "gone", "function", "sign", 1),
        ];
        let edges = [
            edge("user", "early", "calls"),
            edge("user", "early", "references"),
            edge("early", "test", "tested_by"),
            edge("late", "early", "calls"),
            edge("late", "late", "calls"),
            edge("whole", "user", "imports"),
        ];
        Symbols::new(nodes, &edges, &files, 2)
    }

    fn names(symbols: &Symbols, list: &[u32]) -> Vec<String> {
        list.iter().filter_map(|ix| symbols.get(*ix)).map(|symbol| symbol.name.to_string()).collect()
    }

    #[test]
    fn a_file_lists_its_symbols_in_reading_order() {
        let symbols = sample();
        assert_eq!(names(&symbols, symbols.in_file(1)), ["sign", "signOut"]);
        assert_eq!(names(&symbols, symbols.in_file(0)), ["Design", "signs out"]);
        assert!(symbols.in_file(9).is_empty());
        assert_eq!(symbols.get(symbols.in_file(1)[0]).unwrap().signature.as_ref().unwrap(), "fn a( b)");
    }

    #[test]
    fn users_are_counted_once_and_a_test_uses_what_it_tests() {
        let symbols = sample();
        let sign = symbols.in_file(1)[0];
        assert_eq!(names(&symbols, symbols.used_by(sign)), ["Design", "signs out", "signOut"]);
        assert!(symbols.uses(sign).is_empty());
        assert_eq!(symbols.files(symbols.used_by(sign), 1), [(0, 2.0)]);
        let out = symbols.in_file(1)[1];
        assert_eq!(names(&symbols, symbols.uses(out)), ["sign"]);
        assert!(symbols.used_by(out).is_empty());
    }

    #[test]
    fn search_puts_whole_names_first() {
        let symbols = sample();
        assert_eq!(names(&symbols, &symbols.search(" SIGN ", 9)), ["sign", "signOut", "signs out", "Design"]);
        assert_eq!(names(&symbols, &symbols.search("sign", 1)), ["sign"]);
        assert!(symbols.search("s", 9).is_empty());
    }
}
