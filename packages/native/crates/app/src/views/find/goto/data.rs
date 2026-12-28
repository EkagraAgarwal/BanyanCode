//! What the finder knows: the code graph, who touched which file, and what was opened here before.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use banyan_client::{
    GraphEdge, GraphFile, GraphNode, Id, MessageBody, Millis, Part, Store, ToolKind, ToolPart, ToolState,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rank::{Item, Kind};

pub struct FileInfo {
    pub path: String,
    pub language: String,
    pub size: Option<f64>,
    /// Its symbols, by position in [`Code::symbols`].
    pub symbols: Range<usize>,
    /// Other files with a line into this one. None when the links were not read.
    pub users: Option<usize>,
}

pub struct SymbolInfo {
    pub file: u32,
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub start: u32,
    pub end: u32,
    pub uses: u32,
}

/// One folder's code graph, ready to search.
#[derive(Default)]
pub struct Code {
    /// Every file, then every symbol, in the order of the two lists below.
    pub items: Arc<Vec<Item>>,
    pub files: Vec<FileInfo>,
    pub symbols: Vec<SymbolInfo>,
    paths: FxHashMap<String, u32>,
}

impl Code {
    pub fn build(files: &[GraphFile], nodes: &[GraphNode], edges: Option<&[GraphEdge]>) -> Self {
        let ids: FxHashMap<&str, u32> =
            files.iter().enumerate().map(|(ix, file)| (file.id.as_str(), ix as u32)).collect();
        let mut nodes: Vec<(u32, &GraphNode)> =
            nodes.iter().filter_map(|node| Some((*ids.get(node.file.as_str())?, node))).collect();
        nodes.sort_by_key(|(file, node)| (*file, node.start_line));
        let users = edges.map(|edges| users(&nodes, edges, files.len()));
        let mut items: Vec<Item> = files.iter().map(|file| Item::file(&slashed(&file.path))).collect();
        items.reserve(nodes.len());
        let mut symbols = Vec::with_capacity(nodes.len());
        let mut spans = vec![0..0; files.len()];
        for (ix, (file, node)) in nodes.iter().enumerate() {
            let span: &mut Range<usize> = &mut spans[*file as usize];
            *span = if span.start == span.end { ix..ix + 1 } else { span.start..ix + 1 };
            let uses = node.in_degree.unwrap_or(0.0).max(0.0) as u32;
            let mut item = Item::new(Kind::Symbol, &node.name, slashed(&files[*file as usize].path));
            (item.group, item.weight) = (*file, uses as i32);
            items.push(item);
            symbols.push(SymbolInfo {
                file: *file,
                name: node.name.clone(),
                kind: node.kind.clone(),
                signature: node.signature.clone().unwrap_or_default(),
                start: node.start_line,
                end: node.end_line.max(node.start_line),
                uses,
            });
        }
        let files: Vec<FileInfo> = files
            .iter()
            .zip(spans)
            .enumerate()
            .map(|(ix, (file, symbols))| FileInfo {
                path: slashed(&file.path),
                language: file.language.clone(),
                size: file.size,
                symbols,
                users: users.as_ref().map(|users| users[ix]),
            })
            .collect();
        let paths = files.iter().enumerate().map(|(ix, file)| (file.path.clone(), ix as u32)).collect();
        Self { items: Arc::new(items), files, symbols, paths }
    }

    pub fn file(&self, path: &str) -> Option<u32> {
        self.paths.get(path).copied()
    }

    /// Position in `items`.
    pub fn symbol(&self, path: &str, name: &str) -> Option<u32> {
        let span = self.files[self.file(path)? as usize].symbols.clone();
        let at = span.clone().find(|&ix| self.symbols[ix].name == name)?;
        Some((self.files.len() + at) as u32)
    }

    pub fn symbol_at(&self, ix: u32) -> Option<&SymbolInfo> {
        self.symbols.get((ix as usize).checked_sub(self.files.len())?)
    }
}

/// How many other files reach into each file.
fn users(nodes: &[(u32, &GraphNode)], edges: &[GraphEdge], files: usize) -> Vec<usize> {
    let of: FxHashMap<&str, u32> = nodes.iter().map(|(file, node)| (node.id.as_str(), *file)).collect();
    let pairs: FxHashSet<(u32, u32)> = edges
        .iter()
        .filter_map(|edge| Some((*of.get(edge.from.as_str())?, *of.get(edge.to.as_str())?)))
        .filter(|(from, to)| from != to)
        .collect();
    let mut users = vec![0; files];
    for (_, to) in pairs {
        users[to as usize] += 1;
    }
    users
}

fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

/// A path inside the project folder, with forward slashes. Agents often name files from the root of the disk.
pub fn inside(path: &str, directory: &str) -> String {
    let (path, directory) = (slashed(path.trim()), slashed(directory));
    let directory = directory.trim_end_matches('/');
    let under = path
        .get(..directory.len())
        .is_some_and(|head| !directory.is_empty() && head.eq_ignore_ascii_case(directory))
        .then(|| path[directory.len()..].strip_prefix('/'))
        .flatten();
    under.unwrap_or_else(|| path.strip_prefix("./").unwrap_or(&path)).to_owned()
}

/// What one agent did with one file.
#[derive(Clone, Debug, PartialEq)]
pub struct Touch {
    pub session: Id,
    pub edited: Option<Millis>,
    pub read: Option<Millis>,
    /// Working on it at this moment.
    pub live: bool,
}

impl Touch {
    pub fn last(&self) -> Millis {
        self.edited.unwrap_or(0.0).max(self.read.unwrap_or(0.0))
    }
}

pub type Activity = FxHashMap<String, Vec<Touch>>;

/// Who read and edited which file in these sessions, up to `moment`. The latest agent comes first.
pub fn activity(store: &Store, family: &[Id], directory: &str, moment: Millis) -> Activity {
    let mut activity = Activity::default();
    for id in family {
        let messages = store.transcript(id).map(|transcript| transcript.messages.as_slice()).unwrap_or_default();
        for message in messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                let Part::Tool(tool) = part else { continue };
                note(&mut activity, id, tool, directory, moment);
            }
        }
    }
    for touches in activity.values_mut() {
        touches.sort_by(|a, b| b.last().total_cmp(&a.last()));
    }
    activity
}

fn note(activity: &mut Activity, session: &Id, tool: &ToolPart, directory: &str, moment: Millis) {
    let edits = ToolKind::of(&tool.name) == ToolKind::Edit;
    // The other reading tools list folders.
    if !edits && tool.name != "read" || matches!(tool.state, ToolState::Error { .. }) || tool.time.created > moment {
        return;
    }
    let done = tool.time.completed.filter(|at| *at <= moment);
    let at = done.unwrap_or(tool.time.created);
    for path in files_of(tool) {
        let touches = activity.entry(inside(&path, directory)).or_default();
        let ix = touches.iter().position(|touch| touch.session == *session).unwrap_or_else(|| {
            touches.push(Touch { session: session.clone(), edited: None, read: None, live: false });
            touches.len() - 1
        });
        let touch = &mut touches[ix];
        let slot = if edits { &mut touch.edited } else { &mut touch.read };
        *slot = Some(slot.map_or(at, |known| known.max(at)));
        touch.live |= tool.state.is_live();
    }
}

fn files_of(tool: &ToolPart) -> Vec<String> {
    const KEYS: [&str; 4] = ["path", "filePath", "file_path", "file"];
    let named = |value: &Value| KEYS.iter().find_map(|key| value.get(key)?.as_str().map(str::to_owned));
    let sources = [tool.state.input(), tool.state.metadata()];
    if let Some(path) = sources.iter().flatten().find_map(|value| named(value)).filter(|path| !path.trim().is_empty()) {
        return vec![path];
    }
    // A patch names its files in what it reports back.
    let listed = tool.state.metadata().and_then(|value| value.get("files")).and_then(Value::as_array);
    listed.into_iter().flatten().filter_map(|file| file.as_str().map(str::to_owned).or_else(|| named(file))).collect()
}

/// When things were opened from here, by project folder. Kept in a small file of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visits {
    folders: BTreeMap<String, Vec<Visit>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visit {
    pub key: String,
    /// Oldest first.
    pub at: Vec<Millis>,
}

impl Visits {
    const PER_FOLDER: usize = 200;
    const TIMES: usize = 8;

    /// The last opened comes first.
    pub fn of(&self, folder: &str) -> &[Visit] {
        self.folders.get(folder).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn add(&mut self, folder: &str, key: String, now: Millis) {
        let visits = self.folders.entry(folder.to_owned()).or_default();
        let known = visits.iter().position(|visit| visit.key == key).map(|ix| visits.remove(ix));
        let mut visit = known.unwrap_or(Visit { key, at: Vec::new() });
        visit.at.push(now);
        let extra = visit.at.len().saturating_sub(Self::TIMES);
        visit.at.drain(..extra);
        visits.insert(0, visit);
        visits.truncate(Self::PER_FOLDER);
    }

    pub fn path() -> Option<PathBuf> {
        Some(crate::settings::path()?.with_file_name("native-goto.json"))
    }

    /// A missing file is empty. A damaged one is set aside, not overwritten.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|error| {
            let aside = path.with_extension("damaged.json");
            tracing::warn!(%error, aside = %aside.display(), "what was opened before could not be read");
            if let Err(error) = std::fs::rename(path, aside) {
                tracing::warn!(%error, "the damaged file could not be set aside");
            }
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) {
        let draft = path.with_extension("draft.json");
        let saved = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&draft, serde_json::to_string(self).unwrap_or_default()))
            .and_then(|()| std::fs::rename(&draft, path));
        if let Err(error) = saved {
            tracing::warn!(%error, "what was opened was not saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;

    use super::*;

    const NOW: Millis = 1.0e12;

    fn demo_activity(moment: Millis) -> (demo::Seed, Activity) {
        let seed = demo::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let family: Vec<Id> = seed.sessions.iter().map(|session| session.id.clone()).collect();
        let activity = activity(&store, &family, r"C:\work\harbor", moment);
        (seed, activity)
    }

    #[test]
    fn tells_who_touched_a_file() {
        let (_, activity) = demo_activity(NOW);
        let session: Vec<(&str, bool)> =
            activity["src/auth/session.ts"].iter().map(|touch| (&*touch.session, touch.edited.is_some())).collect();
        assert_eq!(session, [("ses_demo_server", false), ("ses_demo_lead", false)]);
        let routes = &activity["src/auth/passkey-routes.ts"][0];
        assert!(routes.live && routes.edited.is_some());
    }

    #[test]
    fn the_past_has_only_what_had_happened() {
        let (seed, _) = demo_activity(NOW);
        let (_, before) = demo_activity(seed.sessions[0].time.created);
        assert!(before.is_empty());
    }

    #[test]
    fn paths_become_relative_to_the_folder() {
        assert_eq!(inside(r"C:\work\harbor\src\a.ts", r"C:\work\harbor"), "src/a.ts");
        assert_eq!(inside("/home/me/app/src/a.ts", "/home/me/app/"), "src/a.ts");
        assert_eq!(inside("/home/me/apple/a.ts", "/home/me/app"), "/home/me/apple/a.ts");
        assert_eq!(inside("./src/a.ts", "/x"), "src/a.ts");
    }

    #[test]
    fn the_graph_becomes_items_with_their_symbols() {
        let (seed, _) = demo_activity(NOW);
        let code = Code::build(&seed.files, &seed.nodes, Some(&seed.edges));
        assert_eq!(code.items.len(), seed.files.len() + seed.nodes.len());
        let file = &code.files[code.file("src/auth/session.ts").unwrap() as usize];
        assert!(file.symbols.len() >= 5 && file.users.unwrap() > 1);
        let at = code.symbol("src/auth/session.ts", &code.symbols[file.symbols.start].name).unwrap();
        assert_eq!(code.items[at as usize].place, "src/auth/session.ts");
        assert_eq!(code.symbol_at(at).unwrap().start, code.symbols[file.symbols.start].start);
        assert!(code.symbol_at(0).is_none());
    }

    #[test]
    fn visits_are_kept_and_a_damaged_file_is_set_aside() {
        let folder = std::env::temp_dir().join(format!("banyan-goto-{}", std::process::id()));
        let path = folder.join("native-goto.json");
        let mut visits = Visits::load(&path);
        assert_eq!(visits, Visits::default());
        for ix in 0..12 {
            visits.add("harbor", "file:a".into(), f64::from(ix));
        }
        visits.add("harbor", "file:b".into(), 20.0);
        visits.save(&path);
        let known = Visits::load(&path);
        assert_eq!(known, visits);
        assert_eq!(known.of("harbor")[0].key, "file:b");
        assert_eq!(known.of("harbor")[1].at.len(), 8);
        assert!(known.of("other").is_empty());
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Visits::load(&path), Visits::default());
        assert!(folder.join("native-goto.damaged.json").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
