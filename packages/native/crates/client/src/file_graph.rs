//! The code graph added up per file: which file uses which, how often and how.
//!
//! The service adds it up, because the symbols behind it are a hundred times
//! larger. For a service that cannot yet, [`FileGraph::add_up`] does the same here.

use std::collections::HashMap;

use serde::Deserialize;

use crate::model::{GraphEdge, GraphFile, GraphNode};

/// How one file uses another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Import,
    Call,
    Test,
    /// Types it names, classes it extends and the like.
    Reference,
}

impl LinkKind {
    pub const ALL: [LinkKind; 4] = [Self::Import, Self::Call, Self::Test, Self::Reference];

    fn of(kind: &str) -> Self {
        match kind {
            "imports" => Self::Import,
            "calls" => Self::Call,
            "tested_by" => Self::Test,
            _ => Self::Reference,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FileLink {
    /// Places in [`FileGraph::files`]: the file that uses, and the one it uses.
    pub user: u32,
    pub used: u32,
    counts: [u32; LinkKind::ALL.len()],
}

impl FileLink {
    pub fn count(&self, kind: LinkKind) -> u32 {
        self.counts[kind as usize]
    }

    pub fn weight(&self) -> u32 {
        self.counts.iter().sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileGraph {
    pub files: Vec<GraphFile>,
    /// Symbols per file, in the order of `files`.
    pub symbols: Vec<u32>,
    /// One per pair of files, by user and then by used.
    pub links: Vec<FileLink>,
}

/// The service's answer: rows instead of named fields, since there are thousands.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Wire {
    pub version: String,
    pub unchanged: bool,
    files: Vec<(String, String, String, f64, u32)>,
    kinds: Vec<String>,
    /// Four numbers per link: user, used, place in `kinds`, how many.
    links: Vec<u32>,
}

impl From<Wire> for FileGraph {
    fn from(wire: Wire) -> Self {
        let kinds: Vec<LinkKind> = wire.kinds.iter().map(|kind| LinkKind::of(kind)).collect();
        let mut symbols = Vec::with_capacity(wire.files.len());
        let files: Vec<GraphFile> = wire
            .files
            .into_iter()
            .map(|(id, path, language, size, count)| {
                symbols.push(count);
                GraphFile { id, path, language, size: Some(size) }
            })
            .collect();
        let rows = wire.links.as_chunks().0.iter().filter_map(|&[user, used, kind, count]| {
            let known = (user as usize) < files.len() && (used as usize) < files.len();
            let kind = kinds.get(kind as usize).copied().unwrap_or(LinkKind::Reference);
            known.then_some(((user, used), kind, count))
        });
        let links = merged(rows);
        Self { files, symbols, links }
    }
}

impl FileGraph {
    pub fn add_up(files: Vec<GraphFile>, nodes: &[GraphNode], edges: &[GraphEdge]) -> Self {
        let place: HashMap<&str, u32> =
            files.iter().enumerate().map(|(ix, file)| (file.id.as_str(), ix as u32)).collect();
        let mut symbols = vec![0u32; files.len()];
        let mut home: HashMap<&str, u32> = HashMap::with_capacity(nodes.len());
        for node in nodes {
            if let Some(ix) = place.get(node.file.as_str()) {
                symbols[*ix as usize] += 1;
                home.insert(node.id.as_str(), *ix);
            }
        }
        let links = merged(edges.iter().filter_map(|edge| {
            let (user, used) = edge.uses();
            let pair = (*home.get(user)?, *home.get(used)?);
            (pair.0 != pair.1).then(|| (pair, LinkKind::of(&edge.kind), 1))
        }));
        Self { files, symbols, links }
    }
}

fn merged(rows: impl Iterator<Item = ((u32, u32), LinkKind, u32)>) -> Vec<FileLink> {
    let mut counts: HashMap<(u32, u32), [u32; LinkKind::ALL.len()]> = HashMap::new();
    for (pair, kind, count) in rows {
        counts.entry(pair).or_default()[kind as usize] += count;
    }
    let mut links: Vec<FileLink> =
        counts.into_iter().map(|((user, used), counts)| FileLink { user, used, counts }).collect();
    links.sort_unstable_by_key(|link| (link.user, link.used));
    links
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(id: &str) -> GraphFile {
        GraphFile { id: id.into(), path: format!("src/{id}.ts"), language: "typescript".into(), size: Some(10.0) }
    }

    fn node(id: &str, file: &str) -> GraphNode {
        GraphNode { id: id.into(), file: file.into(), kind: "function".into(), ..Default::default() }
    }

    fn edge(from: &str, to: &str, kind: &str) -> GraphEdge {
        GraphEdge { id: format!("{from}{to}"), from: from.into(), to: to.into(), kind: kind.into() }
    }

    fn added() -> FileGraph {
        let nodes = [node("a1", "a"), node("a2", "a"), node("b1", "b"), node("t1", "t"), node("lost", "gone")];
        let edges = [
            edge("a1", "b1", "calls"),
            edge("a2", "b1", "calls"),
            edge("a2", "b1", "imports"),
            edge("a1", "a2", "calls"),
            edge("b1", "t1", "tested_by"),
            edge("a1", "lost", "calls"),
            edge("t1", "b1", "extends"),
        ];
        FileGraph::add_up(vec![file("a"), file("b"), file("t")], &nodes, &edges)
    }

    #[test]
    fn symbols_and_links_add_up_per_file() {
        let graph = added();
        assert_eq!(graph.symbols, [2, 1, 1]);
        let [uses, tests] = graph.links[..] else { panic!("two pairs of files are linked: {:?}", graph.links) };
        assert_eq!((uses.user, uses.used, uses.weight()), (0, 1, 3));
        assert_eq!((uses.count(LinkKind::Call), uses.count(LinkKind::Import)), (2, 1));
        // The service writes this link from the code to its test.
        assert_eq!((tests.user, tests.used), (2, 1));
        assert_eq!((tests.count(LinkKind::Test), tests.count(LinkKind::Reference)), (1, 1));
    }

    #[test]
    fn the_services_answer_reads_the_same() {
        let wire: Wire = serde_json::from_value(json!({
            "version": "7.1",
            "unchanged": false,
            "files": [
                ["a", "src/a.ts", "typescript", 10, 2],
                ["b", "src/b.ts", "typescript", 10, 1],
                ["t", "src/t.ts", "typescript", 10, 1],
            ],
            "kinds": ["calls", "imports", "tested_by", "extends"],
            "links": [0, 1, 0, 2, 0, 1, 1, 1, 2, 1, 2, 1, 2, 1, 3, 1],
        }))
        .unwrap();
        assert_eq!(wire.version, "7.1");
        assert_eq!(FileGraph::from(wire), added());
    }

    #[test]
    fn links_to_files_that_are_not_there_are_left_out() {
        let wire: Wire = serde_json::from_value(json!({
            "files": [["a", "a.ts", "typescript", 1, 1], ["b", "b.ts", "typescript", 1, 1]],
            "kinds": ["calls"],
            "links": [0, 9, 0, 1, 1, 0, 5, 2, 0, 1],
        }))
        .unwrap();
        let links = FileGraph::from(wire).links;
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].user, links[0].used, links[0].count(LinkKind::Reference)), (1, 0, 2));
    }
}
