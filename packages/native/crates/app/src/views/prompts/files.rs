//! Files that fit the draft: found by its words and the code graph, and mentioned with one press.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use banyan_client::Change;
use banyan_client::prompts::files::{Hints, Index, Row, mentions, relative, search_words, size_label, touched};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, Group, Tool, kit};
use crate::state::Signal;
use crate::theme::Palette;

pub const TOOL: Option<Tool> = Some(Tool {
    id: "files",
    name: "Files that fit",
    about: "Finds the project files your prompt is about, so you can mention them.",
    group: Group::Add,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Typing pauses this long before the list is worked out again.
const PAUSE: Duration = Duration::from_millis(350);
/// Files asked for each word when there is no code graph.
const PER_WORD: u32 = 30;
/// Files that could break, before the user asks for all.
const FEW: usize = 6;
const MANY: usize = 200;

enum Graph {
    /// Not asked for yet: the service is not connected.
    Away,
    Loading,
    Building,
    Ready(Arc<Index>),
    /// The service has no graph of this folder. Names are looked up instead.
    Missing,
    Failed(SharedString),
}

struct View {
    desk: Entity<Desk>,
    graph: Graph,
    /// The folder the graph and the changes are of.
    directory: String,
    changed: BTreeSet<String>,
    ticked: BTreeSet<String>,
    rows: Vec<Row>,
    /// Files that could break, and what would change.
    callers: Vec<Row>,
    changing: Vec<String>,
    all_callers: bool,
    /// Without a graph: the files found by name for each word.
    by_word: BTreeMap<String, Vec<String>>,
    /// A look up by name failed.
    trouble: Option<SharedString>,
    /// The list belongs to the draft as it stands.
    settled: bool,
    ranking: Option<Task<()>>,
    loading: Option<Task<()>>,
    status: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| match event {
                DeskEvent::Draft => this.later(cx),
                DeskEvent::Session => {
                    this.ticked.clear();
                    this.all_callers = false;
                    this.follow(cx);
                    this.later(cx);
                }
                DeskEvent::Handed(_) => this.ticked.clear(),
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Connection if matches!(this.graph, Graph::Away | Graph::Failed(_)) => this.load(false, cx),
                Signal::Store(Change::Files) => this.read_changes(cx),
                Signal::Store(Change::Transcript(_)) => this.later(cx),
                _ => {}
            }),
        ];
        let mut view = Self {
            desk,
            graph: Graph::Away,
            directory: String::new(),
            changed: BTreeSet::new(),
            ticked: BTreeSet::new(),
            rows: Vec::new(),
            callers: Vec::new(),
            changing: Vec::new(),
            all_callers: false,
            by_word: BTreeMap::new(),
            trouble: None,
            settled: false,
            ranking: None,
            loading: None,
            status: None,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Reads the graph of the open folder, unless it is the one at hand.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let directory = self.desk.read(cx).state.read(cx).directory.clone();
        if directory != self.directory || matches!(self.graph, Graph::Away) {
            self.directory = directory;
            self.load(false, cx);
        }
    }

    fn load(&mut self, build: bool, cx: &mut Context<Self>) {
        self.by_word.clear();
        self.read_changes(cx);
        let state = self.desk.read(cx).state.read(cx);
        if let Some(seed) = state.demo.clone() {
            self.graph = Graph::Loading;
            self.loading = Some(cx.spawn(async move |this, cx| {
                let index = cx
                    .background_executor()
                    .spawn(async move { Index::new(&seed.files, &seed.nodes, &seed.edges) })
                    .await;
                this.update(cx, |this, cx| this.loaded(Graph::Ready(Arc::new(index)), cx)).ok();
            }));
            return;
        }
        let Some(api) = state.api.clone() else {
            self.graph = Graph::Away;
            return cx.notify();
        };
        self.graph = if build { Graph::Building } else { Graph::Loading };
        let dir = self.directory.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let failed = |error: banyan_client::ApiError| Graph::Failed(error.to_string().into());
            let built = if build { api.graph_build(&dir).await } else { Ok(()) };
            let graph = match built {
                Err(error) => failed(error),
                Ok(()) => match api.graph_files(&dir).await {
                    Ok(files) if !files.is_empty() => {
                        let nodes = api.graph_nodes(&dir, usize::MAX).await.unwrap_or_default();
                        let edges = api.graph_edges(&dir, usize::MAX).await.unwrap_or_default();
                        let index =
                            cx.background_executor().spawn(async move { Index::new(&files, &nodes, &edges) }).await;
                        Graph::Ready(Arc::new(index))
                    }
                    Ok(_) => Graph::Missing,
                    // A service that knows its status but has no files has not built the graph yet.
                    Err(error) => match api.graph_status(&dir).await {
                        Ok(_) => Graph::Missing,
                        Err(_) => failed(error),
                    },
                },
            };
            this.update(cx, |this, cx| this.loaded(graph, cx)).ok();
        }));
        cx.notify();
    }

    fn loaded(&mut self, graph: Graph, cx: &mut Context<Self>) {
        self.graph = graph;
        self.rank(cx);
        cx.notify();
    }

    fn read_changes(&mut self, cx: &mut Context<Self>) {
        let state = self.desk.read(cx).state.read(cx);
        if let Some(seed) = &state.demo {
            self.changed = seed.diffs.iter().map(|diff| diff.file.clone()).collect();
            return;
        }
        let Some(api) = state.api.clone() else { return };
        let dir = self.directory.clone();
        self.status = Some(cx.spawn(async move |this, cx| {
            // A folder without version control has no changes to show, which is no failure here.
            let files = api.vcs_status(&dir).await.unwrap_or_default();
            this.update(cx, |this, cx| {
                let changed = files.iter().map(|file| relative(&file.file, &dir)).collect();
                if this.changed != changed {
                    this.changed = changed;
                    this.later(cx);
                }
            })
            .ok();
        }));
    }

    /// Works the list out again once typing pauses.
    fn later(&mut self, cx: &mut Context<Self>) {
        self.settled = false;
        self.ranking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| this.rank(cx)).ok();
        }));
    }

    fn hints(&self, cx: &Context<Self>) -> Hints {
        let state = self.desk.read(cx).state.read(cx);
        let mut hints = Hints { changed: self.changed.clone(), ticked: self.ticked.clone(), ..Default::default() };
        for id in state.family() {
            if let Some(transcript) = state.store.transcript(&id) {
                touched(&transcript.messages, &self.directory, &mut hints);
            }
        }
        hints
    }

    fn rank(&mut self, cx: &mut Context<Self>) {
        let names_only = match &self.graph {
            Graph::Ready(_) => false,
            Graph::Missing | Graph::Failed(_) | Graph::Building => true,
            Graph::Away | Graph::Loading => return,
        };
        let draft = self.desk.read(cx).text(cx);
        let hints = self.hints(cx);
        let known = if let Graph::Ready(index) = &self.graph { Some(index.clone()) } else { None };
        let (api, dir) = (self.desk.read(cx).state.read(cx).api.clone(), self.directory.clone());
        let missing: Vec<String> = if names_only {
            search_words(&draft).into_iter().filter(|word| !self.by_word.contains_key(word)).collect()
        } else {
            Vec::new()
        };
        self.ranking = Some(cx.spawn(async move |this, cx| {
            let mut trouble = None;
            for word in missing {
                let Some(api) = &api else { break };
                match api.fs_find(&dir, &word, PER_WORD).await {
                    Ok(entries) => {
                        let files = entries.into_iter().filter(|entry| entry.kind != "directory");
                        let files = files.map(|entry| relative(&entry.path, &dir)).collect();
                        if this.update(cx, |this, _| this.by_word.insert(word, files)).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        trouble = Some(SharedString::from(format!("Files could not be looked up: {error}")));
                        break;
                    }
                }
            }
            let index = match known {
                Some(index) => index,
                None => {
                    let Ok(paths) = this.update(cx, |this, _| {
                        let extra = this.changed.iter().chain(&this.ticked).cloned();
                        this.by_word.values().flatten().cloned().chain(extra).collect::<BTreeSet<_>>()
                    }) else {
                        return;
                    };
                    Arc::new(Index::names(paths.iter().map(String::as_str)))
                }
            };
            let rows = cx.background_executor().spawn(async move { index.rank(&draft, &hints) }).await;
            this.update(cx, |this, cx| {
                this.rows = rows;
                this.trouble = trouble;
                this.settled = true;
                this.find_callers(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Looks at what uses the picked files, or the best three while none is picked.
    fn find_callers(&mut self, cx: &mut Context<Self>) {
        let picked = |row: &&Row| row.mentioned || self.ticked.contains(&row.path);
        let mut changing: Vec<String> = self.rows.iter().filter(picked).map(|row| row.path.clone()).collect();
        if changing.is_empty() && !self.desk.read(cx).text(cx).trim().is_empty() {
            changing = self.rows.iter().take(3).map(|row| row.path.clone()).collect();
        }
        let draft = self.desk.read(cx).text(cx);
        self.callers = match &self.graph {
            Graph::Ready(index) => index.callers(&changing, &draft),
            _ => Vec::new(),
        };
        self.changing = changing;
    }

    fn tick(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.ticked.remove(path) {
            self.ticked.insert(path.to_owned());
        }
        let from_callers = !self.rows.iter().any(|row| row.path == path);
        // A tick in the lower list must not take that row away from under the pointer.
        if !from_callers {
            self.find_callers(cx);
        }
        cx.notify();
    }

    fn mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // In the order they are listed, so the best one is read first.
        let listed = self.rows.iter().chain(&self.callers).map(|row| row.path.clone());
        let mut paths: Vec<String> = Vec::new();
        for path in listed.chain(self.ticked.iter().cloned()) {
            if self.ticked.contains(&path) && !paths.contains(&path) {
                paths.push(path);
            }
        }
        if paths.is_empty() {
            return;
        }
        self.ticked.clear();
        let line = mentions(paths.iter().map(String::as_str));
        self.desk.update(cx, |desk, cx| {
            desk.add(&line, window, cx);
            desk.say(format!("Added {} to the prompt.", files(paths.len())), cx);
        });
        self.rank(cx);
    }

    fn row(
        &self,
        ix: usize,
        kind: &'static str,
        row: &Row,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (folder, name) = row.path.rsplit_once('/').unwrap_or(("", &row.path));
        let ticked = row.mentioned || self.ticked.contains(&row.path);
        let reason = if row.mentioned { "Already in the prompt".to_owned() } else { row.reason.clone() };
        let path = row.path.clone();
        let pick = row.path.clone();
        let shown = SharedString::from(row.path.clone());
        kit::row((kind, ix), ticked && !row.mentioned, p)
            .items_start()
            .aria_label(shown.clone())
            .when(row.mentioned, |row| row.cursor_default())
            .child(
                div().pt(px(2.)).child(
                    Checkbox::new((SharedString::from(format!("{kind}-tick")), ix))
                        .checked(ticked)
                        .disabled(row.mentioned)
                        .tab_stop(false)
                        .accessibility_label(format!("Mention {path}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tick(&path, cx);
                        })),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .child(div().flex_none().max_w_full().truncate().child(name.to_owned()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(p.faint)
                                    .child(folder.to_owned()),
                            ),
                    )
                    .child(div().truncate().text_xs().text_color(p.muted).child(reason)),
            )
            .children(
                row.size.map(|size| div().flex_none().pt(px(2.)).text_xs().text_color(p.faint).child(size_label(size))),
            )
            .when(!row.mentioned, |row| row.on_click(cx.listener(move |this, _, _, cx| this.tick(&pick, cx))))
    }

    /// Says why the list may be thin, with the way out.
    fn notice(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (text, action): (SharedString, Option<(&'static str, bool)>) = match &self.graph {
            Graph::Missing => (
                "The code graph is not built for this folder, so only file names are compared.".into(),
                Some(("Build the code graph", true)),
            ),
            Graph::Building => {
                ("Building the code graph. Until it is done, only file names are compared.".into(), None)
            }
            Graph::Failed(reason) => (
                format!("The code graph could not be read, so only file names are compared. {reason}").into(),
                Some(("Try again", false)),
            ),
            _ => return None,
        };
        Some(kit::card(p).flex_none().child(kit::small(text, p)).children(action.map(|(label, build)| {
            div().child(
                Button::new("files-graph")
                    .xsmall()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.load(build, cx))),
            )
        })))
    }
}

fn files(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

/// The names of what would change, for the heading of what could break.
fn named(paths: &[String]) -> String {
    let name = |path: &String| path.rsplit('/').next().unwrap_or(path).to_owned();
    match paths {
        [] => String::new(),
        [one] => name(one),
        [one, two] => format!("{} or {}", name(one), name(two)),
        [one, rest @ ..] => format!("{} or {} more", name(one), rest.len()),
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let empty_draft = self.desk.read(cx).text(cx).trim().is_empty();
        let picked = self.ticked.len();
        let fitting = self.rows.iter().filter(|row| !row.mentioned).count();
        let (away, loading) = (matches!(self.graph, Graph::Away), matches!(self.graph, Graph::Loading));
        let title = match (empty_draft, fitting) {
            _ if self.rows.is_empty() => String::new(),
            (true, _) => "Worked on in this session".into(),
            (false, 0) => "Nothing more fits".into(),
            (false, count) => format!("{} {} your words", files(count), if count == 1 { "fits" } else { "fit" }),
        };
        let top: Vec<String> =
            self.rows.iter().filter(|row| !row.mentioned).take(3).map(|row| row.path.clone()).collect();
        let bar = kit::bar()
            .child(div().flex_1().min_w(px(120.)).truncate().text_sm().text_color(p.muted).child(title))
            .when(picked > 0, |bar| {
                bar.child(Button::new("files-none").ghost().small().label("Untick all").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.ticked.clear();
                        this.rank(cx);
                        cx.notify();
                    },
                )))
            })
            .when(picked == 0 && top.len() == 3 && !empty_draft, |bar| {
                bar.child(Button::new("files-top").ghost().small().label("Tick the first 3").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.ticked.extend(top.iter().cloned());
                        this.find_callers(cx);
                        cx.notify();
                    },
                )))
            })
            .child(
                Button::new("files-mention")
                    .primary()
                    .small()
                    .disabled(picked == 0)
                    .label(if picked == 0 { "Mention files".into() } else { format!("Mention {}", files(picked)) })
                    .tooltip("Add the ticked files to the prompt as a line of @paths")
                    .on_click(cx.listener(|this, _, window, cx| this.mention(window, cx))),
            )
            .child(
                Button::new("files-reload")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .disabled(loading || matches!(self.graph, Graph::Building))
                    .tooltip("Read the code graph again")
                    .on_click(cx.listener(|this, _, _, cx| this.load(false, cx))),
            );
        let nothing = if away {
            Some("Not connected to the service yet. The files show up once it is.")
        } else if loading {
            Some("Reading the code graph")
        } else if !self.rows.is_empty() {
            None
        } else if empty_draft {
            Some("Write below what you want done. The files it is about show up here when you pause.")
        } else if !self.settled {
            Some("Looking for files")
        } else {
            Some("No file fits these words. Name a feature, a file or a function from the project.")
        };
        let rows: Vec<_> = if nothing.is_some() { Vec::new() } else { self.rows.clone() };
        let rows: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.row(ix, "fitting-file", row, p, cx).into_any_element())
            .collect();
        let total = if nothing.is_some() { 0 } else { self.callers.len() };
        let limit = if self.all_callers { MANY } else { FEW };
        let callers: Vec<_> = self.callers[..total.min(limit)].to_vec();
        let callers: Vec<_> = callers
            .iter()
            .enumerate()
            .map(|(ix, row)| self.row(ix, "calling-file", row, p, cx).into_any_element())
            .collect();
        kit::fixed()
            .child(bar)
            .children(self.notice(p, cx))
            .children(self.trouble.clone().map(|text| kit::small(text, p)))
            .child(
                v_flex()
                    .id("files-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(2.))
                    .children(nothing.map(|text| kit::empty(text, p)))
                    .children(rows)
                    .when(total > 0, |list| {
                        list.child(v_flex().px_2().pt_3().child(kit::heading("Could break")).child(kit::small(
                            format!(
                                "{} {} {}.",
                                files(total),
                                if total == 1 { "uses" } else { "use" },
                                named(&self.changing)
                            ),
                            p,
                        )))
                        .children(callers)
                        .when(total > FEW, |list| {
                            let all = self.all_callers;
                            list.child(
                                div().px_1().child(
                                    Button::new("files-callers")
                                        .ghost()
                                        .xsmall()
                                        .label(if all {
                                            "Show fewer".into()
                                        } else {
                                            format!("Show all {}", total.min(MANY))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.all_callers = !this.all_callers;
                                            cx.notify();
                                        })),
                                ),
                            )
                        })
                    }),
            )
    }
}
