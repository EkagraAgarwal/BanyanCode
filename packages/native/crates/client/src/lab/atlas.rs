//! The code graph with its wire ids resolved: files, symbols, and which uses which, by index.

use std::collections::HashMap;

use crate::api::{Api, ApiError};
use crate::model::{GraphEdge, GraphFile, GraphNode};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Atlas {
    pub files: Vec<AtlasFile>,
    pub symbols: Vec<Symbol>,
    /// Between files, merged. `from` uses `to`.
    pub links: Vec<Link>,
    /// Between symbols, as the server sent them. Both ends may be in one file.
    pub calls: Vec<Call>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AtlasFile {
    pub path: String,
    pub language: String,
    pub bytes: f64,
    pub symbols: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Symbol {
    pub file: u32,
    pub name: String,
    pub kind: String,
    pub signature: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub from: u32,
    pub to: u32,
    /// How many symbol edges it stands for.
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub from: u32,
    pub to: u32,
    pub kind: String,
}

impl Atlas {
    pub fn from_wire(files: Vec<GraphFile>, nodes: Vec<GraphNode>, edges: Vec<GraphEdge>) -> Self {
        let file_ix: HashMap<String, u32> =
            files.iter().enumerate().map(|(ix, file)| (file.id.clone(), ix as u32)).collect();
        let mut files: Vec<AtlasFile> = files
            .into_iter()
            .map(|file| AtlasFile {
                path: file.path.replace('\\', "/"),
                language: file.language,
                bytes: file.size.unwrap_or(0.0),
                symbols: Vec::new(),
            })
            .collect();
        let mut symbol_ix = HashMap::new();
        let mut symbols = Vec::new();
        for node in nodes {
            let Some(&file) = file_ix.get(&node.file) else { continue };
            let ix = symbols.len() as u32;
            symbol_ix.insert(node.id, ix);
            files[file as usize].symbols.push(ix);
            symbols.push(Symbol {
                file,
                name: node.name,
                kind: node.kind,
                signature: node.signature,
                start_line: node.start_line,
                end_line: node.end_line.max(node.start_line),
            });
        }
        let calls: Vec<Call> = edges
            .into_iter()
            .filter_map(|edge| {
                Some(Call { from: *symbol_ix.get(&edge.from)?, to: *symbol_ix.get(&edge.to)?, kind: edge.kind })
            })
            .collect();
        let mut merged: HashMap<(u32, u32), f32> = HashMap::new();
        for call in &calls {
            let (from, to) = (symbols[call.from as usize].file, symbols[call.to as usize].file);
            if from != to {
                *merged.entry((from, to)).or_default() += 1.0;
            }
        }
        let mut links: Vec<Link> = merged.into_iter().map(|((from, to), weight)| Link { from, to, weight }).collect();
        links.sort_by_key(|link| (link.from, link.to));
        Self { files, symbols, links, calls }
    }

    /// Reads the whole graph. An empty one means the project has no code map yet.
    pub async fn fetch(api: &Api, directory: &str) -> Result<Self, ApiError> {
        let files = match api.graph_files(directory).await {
            Ok(files) => files,
            Err(error) => {
                // A service that answers for status but not for files has no graph for this folder.
                return api.graph_status(directory).await.map(|_| Self::default()).map_err(|_| error);
            }
        };
        if files.is_empty() {
            return Ok(Self::default());
        }
        let nodes = api.graph_nodes(directory, usize::MAX).await?;
        let edges = api.graph_edges(directory, usize::MAX).await?;
        Ok(Self::from_wire(files, nodes, edges))
    }

    pub fn find(&self, path: &str) -> Option<u32> {
        self.files.iter().position(|file| file.path == path).map(|ix| ix as u32)
    }
}

/// Whether a path looks like a test, by the names test runners look for.
pub fn is_test(path: &str) -> bool {
    let lower = path.to_lowercase().replace('\\', "/");
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let folder = lower.split('/').rev().skip(1).any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec"));
    let stem = name.split('.').next().unwrap_or(name);
    folder
        || name.contains(".test.")
        || name.contains(".spec.")
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_graph_resolves_every_id() {
        let seed = crate::demo::seed(0.0);
        let (files, nodes) = (seed.files.len(), seed.nodes.len());
        let atlas = Atlas::from_wire(seed.files, seed.nodes, seed.edges);
        assert_eq!((atlas.files.len(), atlas.symbols.len()), (files, nodes));
        assert!(!atlas.links.is_empty());
        assert!(atlas.links.iter().all(|link| link.from != link.to));
        let listed: usize = atlas.files.iter().map(|file| file.symbols.len()).sum();
        assert_eq!(listed, nodes);
        assert!(atlas.find("src/auth/session.ts").is_some());
    }

    #[test]
    fn edges_to_unknown_symbols_are_dropped() {
        let file = |id: &str| GraphFile { id: id.into(), path: format!("{id}.ts"), ..Default::default() };
        let node = |id: &str, file: &str| GraphNode { id: id.into(), file: file.into(), ..Default::default() };
        let edge = |from: &str, to: &str| GraphEdge { from: from.into(), to: to.into(), ..Default::default() };
        let atlas = Atlas::from_wire(
            vec![file("a"), file("b")],
            vec![node("1", "a"), node("2", "b"), node("3", "gone")],
            vec![edge("1", "2"), edge("1", "2"), edge("1", "3"), edge("2", "2")],
        );
        assert_eq!(atlas.symbols.len(), 2);
        assert_eq!(atlas.links, vec![Link { from: 0, to: 1, weight: 2.0 }]);
        assert_eq!(atlas.calls.len(), 3);
    }

    #[test]
    fn tests_are_known_by_name_or_folder() {
        for path in ["test/auth/session.ts", "src/a.spec.ts", "pkg/store_test.go", "tests\\x.rs", "py/test_api.py"] {
            assert!(is_test(path), "{path}");
        }
        for path in ["src/latest.ts", "src/contest/a.ts", "src/testing-tools.ts"] {
            assert!(!is_test(path), "{path}");
        }
    }
}
