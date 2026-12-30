//! The ready header: can these changes be merged without settling anything first?
//!
//! Four cells name what may still be open (agents, seen files, what can break,
//! checks). The title counts the unsettled ones; "What can break" never counts,
//! because depending on a changed file is a fact to read, not a task to finish.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;

use banyan_client::Id;
use banyan_client::model::{
    GraphEdge, GraphFile, GraphNode, MessageBody, Outcome, Part, ToolKind, ToolPart, ToolState,
};
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Hsla, Role, SharedString, div, px};

use super::Load;
use super::Review;
use crate::state::Stage;
use crate::theme::Palette;
use crate::views::fleet::card::{self, Bucket};
use crate::words;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gate {
    Agents,
    Seen,
    Break,
    Checks,
}

impl Gate {
    pub(super) const ALL: [Self; 4] = [Self::Agents, Self::Seen, Self::Break, Self::Checks];

    fn name(self) -> &'static str {
        match self {
            Self::Agents => "Agents",
            Self::Seen => "Seen",
            Self::Break => "What can break",
            Self::Checks => "Checks",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Ok,
    Wait,
    Bad,
    /// Worth knowing, nothing to settle.
    Fact,
}

impl Tone {
    fn color(self, p: Palette) -> Hsla {
        match self {
            Self::Ok => p.leaf,
            Self::Wait => p.amber,
            Self::Bad => p.coral,
            Self::Fact => p.faint,
        }
    }
}

/// "1 file", "2 files", "1 thing", "2 things".
fn counted(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

/// The title line. `files` is the count of changed files.
pub(super) fn ready_title(unsettled: usize, files: usize) -> String {
    if files == 0 {
        return "Nothing has changed".to_owned();
    }
    if unsettled == 0 {
        return "Ready to commit".to_owned();
    }
    format!("{} to settle before you merge", counted(unsettled, "thing"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentKind {
    Working,
    Waiting,
    Failed,
    Done,
}

impl AgentKind {
    fn tone(self) -> Tone {
        match self {
            Self::Working | Self::Waiting => Tone::Wait,
            Self::Failed => Tone::Bad,
            Self::Done => Tone::Ok,
        }
    }
}

/// The agents cell line, and whether it is settled. Working beats waiting
/// beats failed: the first thing a person would act on is listed first.
/// Shared files are named only once every agent has finished, and they stay
/// settled: worth knowing, never a thing to settle.
fn agents_line(working: usize, waiting: usize, failed: usize, shared: usize) -> (String, bool) {
    if working > 0 {
        (format!("{} still working", counted(working, "agent")), false)
    } else if waiting > 0 {
        (format!("{} {} you", counted(waiting, "agent"), if waiting == 1 { "needs" } else { "need" }), false)
    } else if failed > 0 {
        (format!("{} failed", counted(failed, "agent")), false)
    } else if shared > 0 {
        (format!("{} changed by several", counted(shared, "file")), true)
    } else {
        ("All finished".to_owned(), true)
    }
}

/// One agent that edited a file, with when it first and last did.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Editor {
    pub(super) agent: Id,
    pub(super) first: f64,
    pub(super) last: f64,
}

/// A changed file that more than one agent edited, editors in first-edit order.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SharedFile {
    pub(super) path: String,
    pub(super) editors: Vec<Editor>,
}

/// One edit of a changed file, as plain values for `shared_files`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EditRecord {
    pub(super) path: String,
    pub(super) agent: Id,
    pub(super) time: f64,
    pub(super) failed: bool,
}

/// The files with more than one editor. Failed edits and edits after the
/// moment the person is looking at do not count. Editors are ordered by
/// their first edit of the file, and files by their earliest editor.
pub(super) fn shared_files(edits: &[EditRecord], moment: f64) -> Vec<SharedFile> {
    let mut files: Vec<SharedFile> = Vec::new();
    for edit in edits.iter().filter(|edit| !edit.failed && edit.time <= moment) {
        let ix = match files.iter().position(|file| file.path == edit.path) {
            Some(ix) => ix,
            None => {
                files.push(SharedFile { path: edit.path.clone(), editors: Vec::new() });
                files.len() - 1
            }
        };
        let file = &mut files[ix];
        match file.editors.iter_mut().find(|editor| editor.agent == edit.agent) {
            Some(editor) => {
                editor.first = editor.first.min(edit.time);
                editor.last = editor.last.max(edit.time);
            }
            None => file.editors.push(Editor { agent: edit.agent.clone(), first: edit.time, last: edit.time }),
        }
    }
    for file in &mut files {
        file.editors.sort_by(|a, b| a.first.total_cmp(&b.first));
    }
    files.retain(|file| file.editors.len() > 1);
    files.sort_by(|a, b| {
        let a_first = a.editors.first().map_or(0.0, |editor| editor.first);
        let b_first = b.editors.first().map_or(0.0, |editor| editor.first);
        a_first.total_cmp(&b_first)
    });
    files
}

fn seen_line(seen: usize, total: usize) -> (String, bool) {
    (format!("{seen} of {total} files seen"), total > 0 && seen >= total)
}

/// A file counts as seen when its check is ticked, or every piece of it was kept.
fn file_settled(seen: bool, kept_all: bool) -> bool {
    seen || kept_all
}

/// What uses the changed files, worked out from the code graph rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BreakInfo {
    /// Files that use a changed file, directly or through other files.
    pub(super) users: usize,
    /// Those files that are tests.
    pub(super) tests: usize,
    /// Users no test reaches, by path.
    pub(super) unreached: Vec<String>,
}

fn norm_path(path: &str) -> String {
    let mut s = path.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    s.trim_start_matches('/').to_owned()
}

/// `hay` without `prefix`, when the split falls on a path boundary.
fn strip_ci(hay: &str, prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(hay.to_owned());
    }
    let rest = hay.get(prefix.len()..)?;
    if !hay[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return None;
    }
    if rest.is_empty() {
        return Some(String::new());
    }
    rest.strip_prefix('/').map(str::to_owned)
}

fn ends_with_path(hay: &str, needle: &str) -> bool {
    if hay.len() <= needle.len() {
        return false;
    }
    let at = hay.len() - needle.len();
    hay.get(at..).is_some_and(|tail| tail.eq_ignore_ascii_case(needle))
        && hay.as_bytes().get(at.wrapping_sub(1)) == Some(&b'/')
}

fn suffix_match(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || ends_with_path(a, b) || ends_with_path(b, a)
}

/// Whether a tool call's path names the changed file, however the agent wrote it:
/// absolute under the project, or relative to the folder it works in.
pub(super) fn path_matches(tool_path: &str, folder: &str, root: &str, changed: &str) -> bool {
    let raw = norm_path(tool_path);
    let want = norm_path(changed);
    if raw.is_empty() || want.is_empty() {
        return false;
    }
    if suffix_match(&raw, &want) {
        return true;
    }
    let root_n = norm_path(root);
    if let Some(rel) = strip_ci(&raw, &root_n)
        && suffix_match(&rel, &want)
    {
        return true;
    }
    let folder_n = norm_path(folder);
    let rel_folder = strip_ci(&folder_n, &root_n).unwrap_or(folder_n);
    let joined = if rel_folder.is_empty() { raw.clone() } else { format!("{rel_folder}/{raw}") };
    suffix_match(&joined, &want)
}

fn find_file(graph_paths: &[String], changed: &str) -> Option<usize> {
    let want = norm_path(changed);
    graph_paths.iter().position(|path| suffix_match(path, &want))
}

/// The file-level uses in the graph: the files at each index, and the
/// files that use them. An edge from A to B means A uses B.
fn graph_uses(
    files: &[GraphFile],
    nodes: &[GraphNode],
    edges: &[GraphEdge],
) -> (Vec<HashSet<usize>>, Vec<HashSet<usize>>) {
    let mut file_ix: HashMap<&str, usize> = HashMap::new();
    for (ix, file) in files.iter().enumerate() {
        file_ix.insert(file.id.as_str(), ix);
    }
    let mut file_of_node: HashMap<&str, usize> = HashMap::new();
    for node in nodes {
        if let Some(&ix) = file_ix.get(node.file.as_str()) {
            file_of_node.insert(node.id.as_str(), ix);
        }
    }
    let mut uses: Vec<HashSet<usize>> = vec![HashSet::new(); files.len()];
    let mut used_by: Vec<HashSet<usize>> = vec![HashSet::new(); files.len()];
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();
    for edge in edges {
        let (user, used) = edge.uses();
        let (Some(&from), Some(&to)) = (file_of_node.get(user), file_of_node.get(used)) else {
            continue;
        };
        if from == to || !seen_edges.insert((from, to)) {
            continue;
        }
        uses[from].insert(to);
        used_by[to].insert(from);
    }
    (uses, used_by)
}

/// Which graph file each changed path is, preferring an exact path match.
fn changed_graph_ix(graph_paths: &[String], changed: &[String]) -> Vec<Option<usize>> {
    let mut by_path: HashMap<String, usize> = HashMap::new();
    for (ix, path) in graph_paths.iter().enumerate() {
        by_path.entry(path.to_ascii_lowercase()).or_insert(ix);
    }
    changed
        .iter()
        .map(|path| {
            let want = norm_path(path);
            by_path.get(&want.to_ascii_lowercase()).copied().or_else(|| find_file(graph_paths, path))
        })
        .collect()
}

/// The break count (the files that use the changed files, how many of those
/// are tests, and which users no test reaches) and the (user, used) pairs
/// between the changed files, worked out in one pass over the graph answer.
fn break_and_pairs(
    files: &[GraphFile],
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    changed: &[String],
) -> (BreakInfo, Vec<(usize, usize)>) {
    let (uses, used_by) = graph_uses(files, nodes, edges);
    let graph_paths: Vec<String> = files.iter().map(|file| norm_path(&file.path)).collect();
    let mapped = changed_graph_ix(&graph_paths, changed);
    let seeds: HashSet<usize> = mapped.iter().copied().flatten().collect();
    let info = break_info_from(files, &uses, &used_by, &seeds);
    let mut changed_of: Vec<Option<usize>> = vec![None; files.len()];
    for (changed_ix, graph_ix) in mapped.iter().enumerate() {
        if let Some(graph_ix) = graph_ix
            && changed_of[*graph_ix].is_none()
        {
            changed_of[*graph_ix] = Some(changed_ix);
        }
    }
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (graph_user, used_set) in uses.iter().enumerate() {
        let Some(Some(user)) = changed_of.get(graph_user) else { continue };
        for &graph_used in used_set {
            if let Some(Some(used)) = changed_of.get(graph_used)
                && *used != *user
            {
                pairs.push((*user, *used));
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    (info, pairs)
}

fn break_info_from(
    files: &[GraphFile],
    uses: &[HashSet<usize>],
    used_by: &[HashSet<usize>],
    seeds: &HashSet<usize>,
) -> BreakInfo {
    let mut dependents: HashSet<usize> = HashSet::new();
    let mut stack: Vec<usize> = seeds.iter().copied().collect();
    while let Some(at) = stack.pop() {
        for &user in &used_by[at] {
            if !seeds.contains(&user) && dependents.insert(user) {
                stack.push(user);
            }
        }
    }
    // Everything a test uses, at any depth, starting from every test file.
    let mut reached: HashSet<usize> = HashSet::new();
    let mut stack: Vec<usize> = Vec::new();
    for (ix, file) in files.iter().enumerate() {
        if words::is_test(&file.path) && reached.insert(ix) {
            stack.push(ix);
        }
    }
    while let Some(at) = stack.pop() {
        for &target in &uses[at] {
            if reached.insert(target) {
                stack.push(target);
            }
        }
    }
    let tests = dependents.iter().filter(|&&ix| words::is_test(&files[ix].path)).count();
    let mut unreached: Vec<String> = dependents
        .iter()
        .filter(|&&ix| !words::is_test(&files[ix].path) && !reached.contains(&ix))
        .map(|&ix| norm_path(&files[ix].path))
        .collect();
    unreached.sort();
    BreakInfo { users: dependents.len(), tests, unreached }
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The detail sentence for "What can break".
pub(super) fn break_sentence(info: &BreakInfo) -> String {
    if info.users == 0 {
        return "Nothing else uses what changed.".to_owned();
    }
    let verb = if info.users == 1 { "uses" } else { "use" };
    let first = format!("{} {verb} what changed.", counted(info.users, "file"));
    let tests = match info.tests {
        0 => "None of them is a test.".to_owned(),
        1 => "1 of them is a test.".to_owned(),
        many => format!("{many} of them are tests."),
    };
    if info.unreached.is_empty() {
        return format!("{first} {tests} Every file that uses these changes is reached by a test.");
    }
    let shown: Vec<&str> = info.unreached.iter().take(4).map(|path| base_name(path)).collect();
    let mut list = shown.join(", ");
    if info.unreached.len() > 4 {
        list += &format!(", and {} more", info.unreached.len() - 4);
    }
    format!("{first} {tests} No test reaches {list}.")
}

/// The code graph answer for the current set of changed paths.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum BreakState {
    Idle,
    Loading,
    /// No graph could be had. Settled: there is nothing to count.
    None,
    /// The break count and the (user, used) pairs between the changed
    /// files, as indices into the changed paths the answer was worked out
    /// from.
    Ready(BreakInfo, Vec<(usize, usize)>),
}

/// What the authors cache was worked out from.
#[derive(Clone, PartialEq)]
pub(super) struct AuthorsKey {
    pub(super) paths: Vec<String>,
    pub(super) playhead: Option<f64>,
    /// How many tool calls there are, and how many of them still run.
    pub(super) calls: (usize, usize),
}

#[derive(Clone)]
struct AgentRow {
    id: Id,
    short: String,
    words: String,
    kind: AgentKind,
}

struct Snapshot {
    agents: Vec<AgentRow>,
    agents_text: String,
    agents_tone: Tone,
    seen_text: String,
    seen_ok: bool,
    unseen: Vec<usize>,
    checks_text: String,
    checks_tone: Tone,
    break_text: String,
    break_tone: Tone,
    unsettled: usize,
}

impl Review {
    fn snapshot(&self, cx: &gpui_kit::App) -> Snapshot {
        let state = self.state.read(cx);
        let moment = state.moment();
        let live = state.is_live();
        let family: Vec<Id> = state.active.as_ref().map_or_else(Vec::new, |root| state.store.family(root));
        let mut agents = Vec::new();
        let (mut working, mut waiting, mut failed) = (0usize, 0usize, 0usize);
        for id in &family {
            let Some(session) = state.store.session(id) else { continue };
            let needs = state.store.permissions.iter().any(|ask| &ask.session == id)
                || state.store.forms.iter().any(|form| &form.session == id);
            let card = card::build(session, state.store.transcript(id), needs, moment, live, None);
            let is_failed = session.run == banyan_client::RunState::Failed
                || session.info.outcome == Some(Outcome::Failed)
                || card.words == "Failed"
                || card.words.starts_with("Failed:");
            let kind = match card.bucket {
                Bucket::Working => AgentKind::Working,
                Bucket::NeedsYou => AgentKind::Waiting,
                Bucket::Stopped | Bucket::Done if is_failed => AgentKind::Failed,
                // Stopping an agent settles it: nothing more will change.
                Bucket::Stopped | Bucket::Done => AgentKind::Done,
            };
            match kind {
                AgentKind::Working => working += 1,
                AgentKind::Waiting => waiting += 1,
                AgentKind::Failed => failed += 1,
                AgentKind::Done => {}
            }
            agents.push(AgentRow {
                id: id.clone(),
                short: card::one_line(&card.title, 34),
                words: card.words.clone(),
                kind,
            });
        }
        let (agents_text, agents_ok) = agents_line(working, waiting, failed, self.shared.len());
        let agents_tone = if agents_ok && !self.shared.is_empty() {
            Tone::Fact
        } else if agents_ok {
            Tone::Ok
        } else if failed > 0 && working == 0 && waiting == 0 {
            Tone::Bad
        } else {
            Tone::Wait
        };
        let mut seen = 0usize;
        let mut unseen = Vec::new();
        for (ix, file) in self.files.iter().enumerate() {
            let left: Vec<&super::patch::Hunk> =
                file.hunks.iter().filter(|hunk| !self.marks.undone.contains_key(&hunk.id)).collect();
            let kept_all = !left.is_empty() && left.iter().all(|hunk| self.marks.kept.contains(&hunk.id));
            if file_settled(self.is_seen(file), kept_all) {
                seen += 1;
            } else {
                unseen.push(ix);
            }
        }
        let (seen_text, seen_ok) = seen_line(seen, self.files.len());
        let (checks_text, checks_ok) = self.marks.checks.gate();
        let checks_tone = if checks_ok {
            Tone::Ok
        } else if checks_text.contains("fail") {
            Tone::Bad
        } else {
            Tone::Wait
        };
        let (break_text, break_tone) = match &self.break_state {
            BreakState::Ready(info, _) => {
                (format!("{}, {}", counted(info.users, "file"), counted(info.tests, "test")), Tone::Fact)
            }
            BreakState::None => ("No code graph yet".to_owned(), Tone::Fact),
            BreakState::Idle | BreakState::Loading => ("Looking".to_owned(), Tone::Fact),
        };
        let unsettled = usize::from(!agents_ok) + usize::from(!seen_ok) + usize::from(!checks_ok);
        Snapshot {
            agents,
            agents_text,
            agents_tone,
            seen_text,
            seen_ok,
            unseen,
            checks_text,
            checks_tone,
            break_text,
            break_tone,
            unsettled,
        }
    }

    /// Fetch the code graph once for this set of changed paths. Only the
    /// service's own graph rows are read; nothing is built here.
    fn ensure_break(&mut self, cx: &mut Context<Self>) {
        if self.files.is_empty() || !self.visible(cx) {
            return;
        }
        let key: Vec<String> = self.files.iter().map(|file| file.path.clone()).collect();
        if key == self.break_key && self.break_state != BreakState::Idle {
            return;
        }
        self.break_key = key.clone();
        self.break_state = BreakState::Loading;
        self.break_gen += 1;
        let generation = self.break_gen;
        let state = self.state.read(cx);
        type Fetch = Pin<Box<dyn Future<Output = Option<(BreakInfo, Vec<(usize, usize)>)>> + Send>>;
        let fetch: Fetch = if let Some(seed) = &state.demo {
            let (files, nodes, edges) = (seed.files.clone(), seed.nodes.clone(), seed.edges.clone());
            Box::pin(async move { Some(break_and_pairs(&files, &nodes, &edges, &key)) })
        } else if let Some(api) = &state.api {
            let api = api.clone();
            let dir = state.directory.clone();
            Box::pin(async move {
                let files = api.graph_files(&dir).await.ok()?;
                if files.is_empty() {
                    return None;
                }
                let nodes = api.graph_nodes(&dir, usize::MAX).await.unwrap_or_default();
                let edges = api.graph_edges(&dir, usize::MAX).await.unwrap_or_default();
                Some(break_and_pairs(&files, &nodes, &edges, &key))
            })
        } else {
            Box::pin(async move { None })
        };
        cx.spawn(async move |this, cx| {
            let mapped = cx.background_spawn(fetch).await;
            this.update(cx, |this, cx| {
                if this.break_gen != generation {
                    return;
                }
                this.break_state = mapped.map_or(BreakState::None, |(info, pairs)| BreakState::Ready(info, pairs));
                this.refresh_walk();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Who edited each changed file, from edit tool calls in the family's
    /// transcripts. Reworked only when the files, the playhead or the
    /// transcripts move.
    pub(super) fn refresh_authors(&mut self, cx: &gpui_kit::App) {
        let state = self.state.read(cx);
        let Some(active) = &state.active else {
            self.authors.clear();
            self.shared.clear();
            self.running_edits.clear();
            self.authors_key = None;
            return;
        };
        let family = state.store.family(active);
        let calls = family
            .iter()
            .filter_map(|id| state.store.transcript(id))
            .flat_map(|known| &known.messages)
            .filter_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => Some(&assistant.content),
                _ => None,
            })
            .flatten()
            .fold((0, 0), |(all, live), part| match part {
                Part::Tool(tool) => (all + 1, live + usize::from(tool.state.is_live())),
                _ => (all, live),
            });
        let key = AuthorsKey {
            paths: self.files.iter().map(|file| file.path.clone()).collect(),
            playhead: state.playhead,
            calls,
        };
        if self.authors_key.as_ref() == Some(&key) {
            return;
        }
        let root = state.directory.clone();
        let moment = state.moment();
        let live = state.is_live();
        let mut by_path: HashMap<String, Id> = HashMap::new();
        let mut running: HashSet<String> = HashSet::new();
        let mut edits: Vec<EditRecord> = Vec::new();
        for id in &family {
            let Some(session) = state.store.session(id) else { continue };
            let folder = session.info.location.directory.clone();
            let Some(transcript) = state.store.transcript(id) else { continue };
            for message in &transcript.messages {
                let MessageBody::Assistant(assistant) = &message.body else { continue };
                for part in &assistant.content {
                    let Part::Tool(tool) = part else { continue };
                    if ToolKind::of(&tool.name) != ToolKind::Edit {
                        continue;
                    }
                    let failed = matches!(tool.state, ToolState::Error { .. });
                    let after = tool.time.created > moment;
                    let is_running =
                        live && matches!(tool.state, ToolState::Running { .. } | ToolState::Streaming { .. });
                    for raw in tool_paths(tool) {
                        for changed in &key.paths {
                            if path_matches(&raw, &folder, &root, changed) {
                                edits.push(EditRecord {
                                    path: changed.clone(),
                                    agent: id.clone(),
                                    time: tool.time.created,
                                    failed,
                                });
                                if failed || after {
                                    continue;
                                }
                                by_path.insert(changed.clone(), id.clone());
                                if is_running {
                                    running.insert(changed.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        self.authors = by_path;
        self.shared = shared_files(&edits, moment);
        self.running_edits = running;
        self.authors_key = Some(key);
    }

    /// A short name for the agent who made a file: its task title, cut down.
    pub(super) fn author_label(&self, id: &Id, cx: &gpui_kit::App) -> String {
        let state = self.state.read(cx);
        let Some(session) = state.store.session(id) else { return "Agent".to_owned() };
        let title = session
            .info
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .or_else(|| session.info.agent.clone())
            .unwrap_or_else(|| "Agent".to_owned());
        card::one_line(&title, 34)
    }

    /// Every editor of a shared file, short names joined in first-edit order.
    pub(super) fn editor_line(&self, file: &SharedFile, cx: &gpui_kit::App) -> String {
        file.editors.iter().map(|editor| self.author_label(&editor.agent, cx)).collect::<Vec<_>>().join(", then ")
    }

    fn focus_agent(&self, id: Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus_on(Some(id), cx));
    }

    fn goto_map(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.show(Stage::Map, cx));
    }
}

/// The files a tool call works on, from its input or its metadata.
fn tool_paths(tool: &ToolPart) -> Vec<String> {
    let line = |value: &serde_json::Value| {
        let text = value.as_str()?.trim().lines().next()?;
        (!text.is_empty()).then(|| text.to_owned())
    };
    let keys = ["path", "filePath", "file_path", "file"];
    for value in [tool.state.input(), tool.state.metadata()].into_iter().flatten() {
        if let Some(path) = keys.iter().find_map(|key| value.get(*key).and_then(line)) {
            return vec![path];
        }
        let files = value.get("files").and_then(|files| files.as_array()).into_iter().flatten();
        let files: Vec<String> = files.filter_map(|file| line(file.get("file").unwrap_or(file))).collect();
        if !files.is_empty() {
            return files;
        }
    }
    Vec::new()
}

impl Review {
    /// The block above everything: title, counts, the four cells, and the
    /// detail of the cell that is open.
    pub(super) fn ready_header(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.load != Load::Ready {
            return div().into_any_element();
        }
        self.refresh_authors(cx);
        self.ensure_break(cx);
        let snap = self.snapshot(cx);
        let file_count = self.files.len();
        let additions: u32 = self.files.iter().map(|file| file.additions).sum();
        let deletions: u32 = self.files.iter().map(|file| file.deletions).sum();
        let mut head = v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .px_4()
            .py_3()
            .when(self.stacked, |head| head.px_3().py_2())
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .child(SharedString::from(ready_title(snap.unsettled, file_count))),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .text_color(p.muted)
                            .child(format!("{},", counted(file_count, "file")))
                            .child(div().text_color(p.leaf).child(format!("+{additions}")))
                            .child(div().text_color(p.coral).child(format!("-{deletions}"))),
                    ),
            );
        if file_count > 0 {
            head = head.child(self.gates_row(&snap, p, cx));
            if let Some(gate) = self.gate {
                head = head.child(self.gate_detail(gate, &snap, p, cx));
            }
        }
        head.into_any_element()
    }

    fn gates_row(&self, snap: &Snapshot, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut row = h_flex().flex_none().border_1().border_color(p.line).rounded(p.corners.small);
        let compact = self.stacked;
        for (ix, gate) in Gate::ALL.iter().enumerate() {
            let (text, tone) = match gate {
                Gate::Agents => (snap.agents_text.clone(), snap.agents_tone),
                Gate::Seen => (snap.seen_text.clone(), if snap.seen_ok { Tone::Ok } else { Tone::Wait }),
                Gate::Break => (snap.break_text.clone(), snap.break_tone),
                Gate::Checks => (snap.checks_text.clone(), snap.checks_tone),
            };
            let open = self.gate == Some(*gate);
            let last = ix + 1 == Gate::ALL.len();
            row = row.child(
                div()
                    .id(("gate", ix))
                    .role(Role::Button)
                    .aria_label(format!("{}: {text}", gate.name()))
                    .aria_expanded(open)
                    .tab_index(0)
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .when(compact, |cell| {
                        let words = SharedString::from(format!("{}: {text}", gate.name()));
                        cell.px_2().py_1().tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
                    })
                    .cursor_pointer()
                    .when(!last, |cell| cell.border_r_1().border_color(p.line))
                    .when(open, |cell| cell.bg(p.lifted))
                    .hover(|cell| cell.bg(p.lifted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.gate = if this.gate == Some(*gate) { None } else { Some(*gate) };
                        cx.notify();
                    }))
                    .child(h_flex().items_center().gap_2().child(Self::dot(tone, p)).child(
                        div().min_w_0().truncate().text_xs().text_color(p.muted).child(match gate {
                            Gate::Break if compact => "Can break",
                            _ => gate.name(),
                        }),
                    ))
                    .when(!compact, |cell| {
                        cell.child(div().text_sm().font_semibold().truncate().child(SharedString::from(text)))
                    }),
            );
        }
        row.into_any_element()
    }

    fn dot(tone: Tone, p: Palette) -> impl IntoElement {
        div().w(px(8.)).h(px(8.)).flex_none().rounded_full().bg(tone.color(p))
    }

    fn gate_detail(&self, gate: Gate, snap: &Snapshot, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let inner: AnyElement = match gate {
            Gate::Agents => {
                let rows: Vec<&AgentRow> = snap.agents.iter().filter(|row| row.kind != AgentKind::Done).collect();
                let mut list = v_flex().gap_2();
                if rows.is_empty() {
                    list = list.child(div().text_sm().text_color(p.muted).child("Every agent has finished."));
                } else {
                    let mut agents = v_flex().gap_0();
                    for (ix, row) in rows.iter().enumerate() {
                        let id = row.id.clone();
                        agents = agents.child(
                            div()
                                .id(("gate-agent", ix))
                                .role(Role::Button)
                                .aria_label(format!("Focus {}", row.short))
                                .tab_index(0)
                                .h_flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded(p.corners.small)
                                .cursor_pointer()
                                .hover(|row| row.bg(p.lifted))
                                .on_click(cx.listener(move |this, _, _, cx| this.focus_agent(id.clone(), cx)))
                                .child(Self::dot(row.kind.tone(), p))
                                .child(div().text_sm().font_semibold().flex_none().child(row.short.clone()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(p.muted)
                                        .child(row.words.clone()),
                                ),
                        );
                    }
                    list = list.child(agents);
                }
                if !self.shared.is_empty() {
                    let entries: Vec<(usize, SharedFile)> = self
                        .shared
                        .iter()
                        .filter_map(|file| {
                            self.files.iter().position(|known| known.path == file.path).map(|ix| (ix, file.clone()))
                        })
                        .collect();
                    let mut shared = v_flex().gap_0().child(
                        div().text_xs().font_semibold().text_color(p.muted).pb_1().child("Changed by several agents"),
                    );
                    for (ix, file) in entries.iter().take(8) {
                        let ix = *ix;
                        let names = self.editor_line(file, cx);
                        shared = shared.child(
                            div()
                                .id(("gate-shared", ix))
                                .role(Role::Button)
                                .aria_label(format!("Open {}", file.path))
                                .tab_index(0)
                                .h_flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded(p.corners.small)
                                .cursor_pointer()
                                .hover(|row| row.bg(p.lifted))
                                .on_click(cx.listener(move |this, _, _, cx| this.open_file(ix, cx)))
                                .child(
                                    div()
                                        .flex_none()
                                        .min_w_0()
                                        .max_w(px(240.))
                                        .truncate()
                                        .text_sm()
                                        .font_semibold()
                                        .child(SharedString::from(file.path.clone())),
                                )
                                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(names)),
                        );
                    }
                    let more = entries.len().saturating_sub(8);
                    if more > 0 {
                        shared = shared
                            .child(div().px_2().py_1().text_xs().text_color(p.muted).child(format!("and {more} more")));
                    }
                    list = list.child(shared);
                }
                list.into_any_element()
            }
            Gate::Seen => {
                if snap.unseen.is_empty() {
                    div().text_sm().text_color(p.muted).child("Every file has been seen.").into_any_element()
                } else {
                    let mut list = v_flex().gap_0().child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .pb_1()
                            .child(format!("{} not seen yet.", counted(snap.unseen.len(), "file"))),
                    );
                    for &ix in &snap.unseen {
                        let Some(file) = self.files.get(ix) else { continue };
                        list = list.child(
                            div()
                                .id(("gate-seen", ix))
                                .role(Role::Button)
                                .aria_label(format!("Open {}", file.path))
                                .tab_index(0)
                                .h_flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded(p.corners.small)
                                .cursor_pointer()
                                .hover(|row| row.bg(p.lifted))
                                .on_click(cx.listener(move |this, _, _, cx| this.open_file(ix, cx)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .child(SharedString::from(file.path.clone())),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(p.leaf)
                                        .child(format!("+{}", file.additions)),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(p.coral)
                                        .child(format!("-{}", file.deletions)),
                                ),
                        );
                    }
                    list.into_any_element()
                }
            }
            Gate::Break => match &self.break_state {
                BreakState::Idle | BreakState::Loading => {
                    div().text_sm().text_color(p.muted).child("Looking through the code graph.").into_any_element()
                }
                BreakState::None => v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.muted)
                            .child("No code graph yet, so there is no list of what uses these changes."),
                    )
                    .child(Self::map_button(cx))
                    .into_any_element(),
                BreakState::Ready(info, _) => v_flex()
                    .gap_2()
                    .child(div().text_sm().child(break_sentence(info)))
                    .child(Self::map_button(cx))
                    .into_any_element(),
            },
            Gate::Checks => div().child(self.checks_bar(p, cx)).into_any_element(),
        };
        div()
            .id("gate-detail")
            .flex_none()
            .max_h(px(210.))
            .overflow_y_scroll()
            .px_1()
            .pt_1()
            .child(inner)
            .into_any_element()
    }

    fn map_button(cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("gate-break-map")
            .small()
            .label("Show on the code map")
            .tooltip("Show these changes on the code map")
            .on_click(cx.listener(|this, _, _, cx| this.goto_map(cx)));
        // A column would stretch it over the whole width.
        h_flex().child(button).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_file(id: &str, path: &str) -> GraphFile {
        GraphFile { id: id.to_owned(), path: path.to_owned(), language: "TypeScript".to_owned(), size: None }
    }

    fn graph_node(id: &str, file: &str) -> GraphNode {
        GraphNode {
            id: id.to_owned(),
            file: file.to_owned(),
            kind: "function".to_owned(),
            name: id.to_owned(),
            signature: None,
            start_line: 1,
            end_line: 2,
            in_degree: None,
        }
    }

    fn graph_edge(id: &str, from: &str, to: &str) -> GraphEdge {
        GraphEdge { id: id.to_owned(), from: from.to_owned(), to: to.to_owned(), kind: "calls".to_owned() }
    }

    #[test]
    fn titles_count_the_unsettled_cells() {
        assert_eq!(ready_title(0, 0), "Nothing has changed");
        assert_eq!(ready_title(2, 0), "Nothing has changed");
        assert_eq!(ready_title(0, 7), "Ready to commit");
        assert_eq!(ready_title(1, 7), "1 thing to settle before you merge");
        assert_eq!(ready_title(2, 7), "2 things to settle before you merge");
        assert_eq!(ready_title(3, 1), "3 things to settle before you merge");
    }

    #[test]
    fn agent_lines_pick_the_first_open_thing() {
        assert_eq!(agents_line(3, 1, 1, 0), ("3 agents still working".to_owned(), false));
        assert_eq!(agents_line(1, 0, 0, 0), ("1 agent still working".to_owned(), false));
        assert_eq!(agents_line(0, 1, 2, 0), ("1 agent needs you".to_owned(), false));
        assert_eq!(agents_line(0, 2, 0, 0), ("2 agents need you".to_owned(), false));
        assert_eq!(agents_line(0, 0, 1, 0), ("1 agent failed".to_owned(), false));
        assert_eq!(agents_line(0, 0, 0, 0), ("All finished".to_owned(), true));
        assert_eq!(agents_line(0, 0, 0, 1), ("1 file changed by several".to_owned(), true));
        assert_eq!(agents_line(0, 0, 0, 3), ("3 files changed by several".to_owned(), true));
        assert_eq!(agents_line(2, 0, 0, 3), ("2 agents still working".to_owned(), false));
        assert_eq!(agents_line(0, 1, 0, 1), ("1 agent needs you".to_owned(), false));
        assert_eq!(agents_line(0, 0, 1, 2), ("1 agent failed".to_owned(), false));
    }

    fn edit_record(path: &str, agent: &str, time: f64, failed: bool) -> EditRecord {
        EditRecord { path: path.to_owned(), agent: Id::from(agent), time, failed }
    }

    #[test]
    fn shared_files_need_two_different_editors() {
        let one = edit_record("src/a.ts", "ses_a", 10.0, false);
        assert!(shared_files(std::slice::from_ref(&one), 20.0).is_empty());
        let twice = [one, edit_record("src/a.ts", "ses_a", 15.0, false)];
        assert!(shared_files(&twice, 20.0).is_empty());
        let apart = [edit_record("src/a.ts", "ses_a", 10.0, false), edit_record("src/b.ts", "ses_b", 12.0, false)];
        assert!(shared_files(&apart, 20.0).is_empty());
    }

    #[test]
    fn shared_files_order_editors_by_first_edit() {
        let edits = [
            edit_record("src/a.ts", "ses_server", 20.0, false),
            edit_record("src/a.ts", "ses_client", 10.0, false),
            edit_record("src/a.ts", "ses_server", 30.0, false),
        ];
        assert_eq!(
            shared_files(&edits, 40.0),
            vec![SharedFile {
                path: "src/a.ts".to_owned(),
                editors: vec![
                    Editor { agent: Id::from("ses_client"), first: 10.0, last: 10.0 },
                    Editor { agent: Id::from("ses_server"), first: 20.0, last: 30.0 },
                ],
            }]
        );
    }

    #[test]
    fn shared_files_ignore_failed_and_future_edits() {
        let failed = [edit_record("src/a.ts", "ses_a", 10.0, false), edit_record("src/a.ts", "ses_b", 15.0, true)];
        assert!(shared_files(&failed, 20.0).is_empty());
        let future = [edit_record("src/a.ts", "ses_a", 10.0, false), edit_record("src/a.ts", "ses_b", 25.0, false)];
        assert!(shared_files(&future, 20.0).is_empty());
        let at_the_moment =
            [edit_record("src/a.ts", "ses_a", 10.0, false), edit_record("src/a.ts", "ses_b", 20.0, false)];
        assert_eq!(shared_files(&at_the_moment, 20.0).len(), 1);
    }

    #[test]
    fn seen_lines_and_settled_files() {
        assert_eq!(seen_line(4, 7), ("4 of 7 files seen".to_owned(), false));
        assert_eq!(seen_line(7, 7), ("7 of 7 files seen".to_owned(), true));
        assert_eq!(seen_line(0, 0), ("0 of 0 files seen".to_owned(), false));
        assert!(file_settled(true, false));
        assert!(file_settled(false, true));
        assert!(!file_settled(false, false));
    }

    #[test]
    fn break_counts_users_tests_and_unreached() {
        // b uses a, c uses b, the test uses c, unused uses a.
        let files = [
            graph_file("fa", "src/a.ts"),
            graph_file("fb", "src/b.ts"),
            graph_file("fc", "src/c.ts"),
            graph_file("fu", "src/unused.ts"),
            graph_file("ft", "test/a.spec.ts"),
        ];
        let nodes = [
            graph_node("na", "fa"),
            graph_node("nb", "fb"),
            graph_node("nc", "fc"),
            graph_node("nu", "fu"),
            graph_node("nt", "ft"),
        ];
        let edges = [
            graph_edge("e1", "nb", "na"),
            graph_edge("e2", "nc", "nb"),
            GraphEdge { kind: "tested_by".to_owned(), ..graph_edge("e3", "nc", "nt") },
            graph_edge("e4", "nu", "na"),
            graph_edge("e5", "nb", "na"),
        ];
        let info = break_and_pairs(&files, &nodes, &edges, &["src/a.ts".to_owned()]).0;
        assert_eq!(info.users, 4);
        assert_eq!(info.tests, 1);
        assert_eq!(info.unreached, ["src/unused.ts"]);
        assert_eq!(break_sentence(&info), "4 files use what changed. 1 of them is a test. No test reaches unused.ts.");
    }

    #[test]
    fn break_sentence_covers_the_quiet_cases() {
        let none = BreakInfo { users: 0, tests: 0, unreached: Vec::new() };
        assert_eq!(break_sentence(&none), "Nothing else uses what changed.");
        let covered = BreakInfo { users: 9, tests: 2, unreached: Vec::new() };
        assert_eq!(
            break_sentence(&covered),
            "9 files use what changed. 2 of them are tests. Every file that uses these changes is reached by a test."
        );
        let bare = BreakInfo {
            users: 9,
            tests: 0,
            unreached: vec![
                "src/mailer.ts".to_owned(),
                "src/router.ts".to_owned(),
                "src/a.ts".to_owned(),
                "src/b.ts".to_owned(),
                "src/c.ts".to_owned(),
                "src/d.ts".to_owned(),
            ],
        };
        assert_eq!(
            break_sentence(&bare),
            "9 files use what changed. None of them is a test. No test reaches mailer.ts, router.ts, a.ts, b.ts, and 2 more."
        );
    }

    #[test]
    fn changed_pairs_keeps_only_pairs_between_changed_files() {
        let files = [
            graph_file("fa", "src/a.ts"),
            graph_file("fb", "src/b.ts"),
            graph_file("fc", "src/c.ts"),
            graph_file("fx", "src/outside.ts"),
        ];
        let nodes = [graph_node("na", "fa"), graph_node("nb", "fb"), graph_node("nc", "fc"), graph_node("nx", "fx")];
        let edges = [
            graph_edge("e1", "nb", "na"),
            graph_edge("e2", "nb", "na"),
            graph_edge("e3", "nc", "nb"),
            graph_edge("e4", "nx", "na"),
            graph_edge("e5", "na", "nx"),
        ];
        let changed = ["src/a.ts".to_owned(), "src/b.ts".to_owned(), "src/c.ts".to_owned()];
        assert_eq!(break_and_pairs(&files, &nodes, &edges, &changed).1, [(1, 0), (2, 1)]);
    }

    #[test]
    fn tool_paths_match_however_the_agent_wrote_them() {
        assert!(path_matches("src/auth/session.ts", "", "C:/work/harbor", "src/auth/session.ts"));
        assert!(path_matches(
            r"C:\work\harbor\src\auth\session.ts",
            r"C:\work\harbor",
            r"C:\work\harbor",
            "src/auth/session.ts"
        ));
        assert!(path_matches("auth/session.ts", "C:/work/harbor/src", "C:/work/harbor", "src/auth/session.ts"));
        assert!(path_matches("./src/auth/session.ts", "", "", "src/auth/session.ts"));
        assert!(!path_matches("src/auth/other.ts", "", "", "src/auth/session.ts"));
        assert!(!path_matches("src/auth/session.ts.bak", "", "", "src/auth/session.ts"));
        assert!(!path_matches("", "", "", "src/auth/session.ts"));
    }
}
