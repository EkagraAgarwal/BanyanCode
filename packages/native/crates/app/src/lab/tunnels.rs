//! Hidden couplings as tunnels under the city: files that change together although neither uses the other.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use banyan_client::lab::history::History;
use banyan_client::lab::touches::touches;
use banyan_client::lab::tunnels::{Gap, Known, Pair, demo, gaps, pairs, short_name};
use banyan_client::{Change, ToolKind};
use banyan_scene::lab::tunnels::{away, levels, way};
use banyan_scene::math::{V2, V3, v2, v3};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent, SharedString,
    Subscription, Task, Window, div, px,
};

use super::eye::{Eye, YAW};
use super::library::{Load, Town};
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, mix};
use crate::settings::Settings;
use crate::state::Signal;
use crate::theme::Palette;
use crate::views::map::city::{self, City, Shape};

pub const VIEW: LabView = LabView {
    id: "tunnels",
    name: "Tunnels",
    about: "Files that keep changing together although neither uses the other, as tunnels under the code city. Warns when a session changed only one end.",
    icon: "icons/train-front-tunnel.svg",
    open: |kit, window, cx| cx.new(|cx| Tunnels::new(kit, window, cx)).into(),
};

/// Low enough to see under the city, high enough to tell the folders apart.
const PITCH: f32 = 0.52;
const SHOWN: usize = 40;
const PANEL: f32 = 320.0;

struct Tunnels {
    kit: Kit,
    eye: Eye,
    dug: Option<Rc<Dug>>,
    /// What the tunnels are made of, or are being made of: the files, the history and how many commits of it.
    source: Option<(Rc<Town>, Rc<History>, usize)>,
    task: Option<Task<()>>,
    fitted: bool,
    /// The zoom that shows the whole city.
    whole: f32,
    edited: HashSet<u32>,
    /// Files with changes git has not committed yet.
    tree: HashSet<u32>,
    tree_task: Option<Task<()>>,
    gaps: Vec<Gap>,
    selected: Option<usize>,
    hover: Option<(usize, V2)>,
    picture: Rc<Vec<Shape>>,
    /// The run of every tunnel on screen, by its place in the list.
    runs: Vec<(usize, [V2; 6])>,
    labels: Vec<Label>,
    _subscriptions: Vec<Subscription>,
}

struct Dug {
    town: Rc<Town>,
    pairs: Vec<Pair>,
    ways: Vec<[V3; 6]>,
    commits: usize,
}

impl Dug {
    fn name(&self, file: u32, beside: u32) -> String {
        let path = |file: u32| self.town.atlas.files[file as usize].path.as_str();
        short_name(path(file), path(beside))
    }
}

struct Label {
    at: V2,
    text: SharedString,
    /// Of a file, not of a folder.
    name: bool,
}

impl Tunnels {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&kit.library, |_, _, cx| cx.notify()),
            cx.subscribe(&kit.state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                // Agents write many times a second, and only an edit of another file changes the picture.
                Signal::Store(_) => this.look(cx),
                Signal::Active => {
                    this.read_tree(cx);
                    this.look(cx);
                }
                Signal::Playhead => {
                    this.look(cx);
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let mut eye = Eye::new(YAW, PITCH);
        eye.tilt = (0.2, 1.3);
        Self {
            kit,
            eye,
            dug: None,
            source: None,
            task: None,
            fitted: false,
            whole: 1.0,
            edited: HashSet::new(),
            tree: HashSet::new(),
            tree_task: None,
            gaps: Vec::new(),
            selected: None,
            hover: None,
            picture: Rc::default(),
            runs: Vec::new(),
            labels: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    fn dig(&mut self, town: &Rc<Town>, history: &Rc<History>, cx: &mut Context<Self>) {
        let moment = self.kit.state.read(cx).playhead;
        let upto = moment.map_or(history.commits.len(), |moment| {
            history.commits.iter().rposition(|commit| commit.at <= moment).map_or(0, |ix| ix + 1)
        });
        let same = |(files, commits, count): &(Rc<Town>, Rc<History>, usize)| {
            Rc::ptr_eq(files, town) && Rc::ptr_eq(commits, history) && *count == upto
        };
        if self.source.as_ref().is_some_and(same) {
            return;
        }
        if self.source.as_ref().is_some_and(|(files, ..)| !Rc::ptr_eq(files, town)) {
            (self.dug, self.fitted) = (None, false);
        }
        self.source = Some((town.clone(), history.clone(), upto));
        let known = Known::new(&town.atlas);
        let feet: Vec<V2> = town.node.iter().map(|node| foot(town, *node)).collect();
        let (town, history, is_demo) = (town.clone(), (**history).clone(), self.kit.library.read(cx).is_demo(cx));
        self.task = Some(cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move {
                let history = if is_demo { demo(&history) } else { history };
                let pairs = pairs(&history, &known, moment);
                let ends: Vec<_> =
                    pairs.iter().take(SHOWN).map(|pair| (feet[pair.a as usize], feet[pair.b as usize])).collect();
                let deep = feet.iter().map(|at| at.length()).fold(1.0, f32::max) * 0.08;
                let ways: Vec<_> = levels(&ends)
                    .into_iter()
                    .zip(&ends)
                    .map(|(level, (a, b))| way(*a, *b, deep * (1.0 + 0.5 * level as f32)))
                    .collect();
                let commits = history.commits.iter().filter(|commit| moment.is_none_or(|at| commit.at <= at));
                let commits = commits.count();
                (pairs, ways, commits)
            });
            let (pairs, ways, commits) = found.await;
            this.update(cx, |this, cx| {
                this.dug = Some(Rc::new(Dug { town, pairs, ways, commits }));
                (this.selected, this.hover) = (None, None);
                if this.tree_task.is_none() {
                    this.read_tree(cx);
                }
                this.look(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks which files have changes that are not committed yet.
    fn read_tree(&mut self, cx: &mut Context<Self>) {
        let Some(town) = self.dug.as_ref().map(|dug| dug.town.clone()) else { return };
        let state = self.kit.state.read(cx);
        if let Some(seed) = &state.demo {
            self.tree = seed.diffs.iter().filter_map(|diff| town.file_at(&diff.file)).collect();
            return;
        }
        let Some(request) = state.api.as_ref().map(|api| api.vcs_status(&state.directory)) else { return };
        self.tree_task = Some(cx.spawn(async move |this, cx| {
            // Without git the edits of the session are still known, so there is nothing to report.
            let files = request.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.tree = files.iter().filter_map(|file| town.file_at(&file.file)).collect();
                this.look(cx);
            })
            .ok();
        }));
    }

    /// Finds out which files changed, and draws again when that is news.
    fn look(&mut self, cx: &mut Context<Self>) {
        let Some(dug) = self.dug.clone() else { return };
        let state = self.kit.state.read(cx);
        let edits = touches(&state.store, &state.family(), state.playhead);
        let edits = edits.iter().filter(|touch| touch.kind == ToolKind::Edit);
        let edited: HashSet<u32> = edits.filter_map(|touch| dug.town.file_at(&touch.path)).collect();
        // The working tree is only known as it is now.
        let mut changed = edited.clone();
        if state.is_live() {
            changed.extend(&self.tree);
        }
        let gaps = gaps(&dug.pairs, &changed);
        if (&edited, &gaps) != (&self.edited, &self.gaps) {
            (self.edited, self.gaps) = (edited, gaps);
            cx.notify();
        }
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = Settings::get(cx).effects;
        let Some(dug) = self.dug.clone() else { return };
        let passed = self.eye.tick();
        if !effects.three_d {
            self.eye.camera.yaw.target = YAW;
            self.eye.camera.pitch.target = PITCH;
        }
        if !self.eye.placed() {
            return;
        }
        let first = !std::mem::replace(&mut self.fitted, true);
        if first {
            self.fit();
        }
        let moving = self.eye.camera.step(if first || !effects.motion { 10.0 } else { passed });
        self.draw(&dug, Palette::of(cx));
        if moving {
            eprintln!("DBG");
            window.request_animation_frame();
        }
    }

    fn fit(&mut self) {
        let Some(dug) = &self.dug else { return };
        let plates = dug.town.graph.clusters.iter().flat_map(|cluster| {
            let (at, r) = (cluster.center, cluster.radius);
            [(-r, -r), (r, -r), (r, r), (-r, r)].map(|(x, y)| v3(at.x + x, 0.0, at.y + y))
        });
        self.eye.camera.fit(plates.chain(dug.ways.iter().flatten().copied()), 44.0);
        self.whole = self.eye.camera.zoom.target;
    }

    fn select(&mut self, pair: Option<usize>, cx: &mut Context<Self>) {
        self.selected = pair;
        if let (Some(way), true) = (pair.and_then(|ix| self.dug.as_ref()?.ways.get(ix).copied()), self.eye.placed()) {
            let room = self.eye.size();
            self.eye.camera.fit(way, (room.x.min(room.y) * 0.18).max(60.0));
            // Two neighbours would fill the view and lose their surroundings.
            let zoom = &mut self.eye.camera.zoom;
            zoom.target = zoom.target.min(self.whole * 2.2);
        }
        cx.notify();
    }

    fn draw(&mut self, dug: &Dug, p: Palette) {
        let camera = &self.eye.camera;
        let graph = &dug.town.graph;
        let (zoom, view) = (camera.zoom.value, camera.viewport);
        let mut city = City::new(camera);
        let missing: HashMap<usize, &Gap> = self.gaps.iter().map(|gap| (gap.pair, gap)).collect();
        let marked = self.selected.or(self.hover.map(|(ix, _)| ix));

        // The deepest and the weakest first, so what matters lies on top.
        let mut order: Vec<usize> = (0..dug.ways.len()).collect();
        order.sort_by(|a, b| {
            let depth = |ix: usize| dug.ways[ix][2].y;
            let last = |ix: usize| (Some(ix) == marked, missing.contains_key(&ix));
            last(*a).cmp(&last(*b)).then(depth(*a).total_cmp(&depth(*b))).then(b.cmp(a))
        });
        let tunnel = |city: &mut City, ix: usize| {
            let run = dug.ways[ix].map(|at| city.at(v2(at.x, at.z), at.y));
            let color = if missing.contains_key(&ix) { p.amber } else { p.sky };
            let quiet = marked.is_some() && marked != Some(ix);
            let color = if quiet { mix(color, p.bg, 0.72) } else { color };
            let wide = wide(&dug.pairs[ix]);
            for (width, color) in [(wide + 3.0, p.bg), (wide, color)] {
                for ends in run.windows(2) {
                    // A little longer than the piece, or the corners show a notch.
                    let over = (ends[1] - ends[0]).normalized() * (width * 0.3);
                    city.shapes.push(Shape::Line(ends[0] - over, ends[1] + over, width, color));
                }
            }
            (ix, run)
        };
        self.runs = order.into_iter().map(|ix| tunnel(&mut city, ix)).collect();

        for cluster in &graph.clusters {
            ring(&mut city, v2(cluster.center.x, cluster.center.y), cluster.radius, p.line_strong);
        }

        let mut ends: HashMap<u32, Hsla> = HashMap::new();
        for (ix, pair) in dug.pairs.iter().take(SHOWN).enumerate().rev() {
            let color = if marked.is_some() && marked != Some(ix) { mix(p.sky, p.bg, 0.6) } else { p.sky };
            ends.insert(pair.a, color);
            ends.insert(pair.b, color);
        }
        for gap in self.gaps.iter().filter(|gap| gap.pair < SHOWN) {
            ends.insert(gap.edited, p.leaf);
            ends.insert(gap.missing, p.amber);
        }
        if let Some(pair) = marked.and_then(|ix| dug.pairs.get(ix)) {
            for file in [pair.a, pair.b] {
                ends.entry(file)
                    .and_modify(|color| *color = if *color == p.leaf || *color == p.amber { *color } else { p.sky });
            }
        }
        let mut blocks: Vec<(f32, u32)> = (0..graph.nodes.len() as u32)
            .map(|node| {
                let at = foot(&dug.town, node);
                (camera.depth(v3(at.x, 0.0, at.y)), node)
            })
            .collect();
        blocks.sort_by(|a, b| b.0.total_cmp(&a.0));
        blocks.retain(|(_, node)| {
            let on = city.at(foot(&dug.town, *node), 0.0);
            on.x > -40.0 && on.y > -40.0 && on.x < view.x + 40.0 && on.y < view.y + 40.0
        });
        let plain = mix(p.line_strong, p.bg, 0.35);
        let half = |node: u32| graph.nodes[node as usize].radius * 0.5;
        let end = |node: u32| ends.get(&dug.town.file[node as usize]);
        for (_, node) in blocks.iter().filter(|(_, node)| end(*node).is_none()) {
            city.outline(foot(&dug.town, *node), half(*node), 1.0, plain);
        }
        // The marked one is not crossed by the lines of the ground.
        if let Some(ix) = marked.filter(|ix| *ix < dug.ways.len()) {
            tunnel(&mut city, ix);
        }
        for (_, node) in &blocks {
            if let Some(color) = end(*node) {
                city.tower(foot(&dug.town, *node), half(*node).max(4.0 / zoom), 0.0, &[*color]);
            }
        }

        self.labels = self.name(dug, &city, marked);
        self.picture = Rc::new(city.shapes);
    }

    /// Names the ends of the marked tunnel, of the warnings, then of the strongest, then the folders.
    fn name(&self, dug: &Dug, city: &City, marked: Option<usize>) -> Vec<Label> {
        let (graph, view, zoom) = (&dug.town.graph, self.eye.size(), self.eye.camera.zoom.value);
        // The blocks at the ends are taken from the start, so no name covers one.
        let block = |file: u32| {
            let node = dug.town.node[file as usize];
            let half = (graph.nodes[node as usize].radius * 0.5).max(4.0 / zoom);
            (city.at(foot(&dug.town, node), half), half * zoom)
        };
        let ends = dug.pairs.iter().take(SHOWN).flat_map(|pair| [pair.a, pair.b]);
        let mut taken: Vec<(V2, V2)> = ends
            .map(|file| {
                let (at, half) = block(file);
                (at, v2(half * 1.3, half * 1.2))
            })
            .collect();
        let mut labels = Vec::new();
        let mut place = |at: V2, text: &str, name: bool| {
            let half = v2(width(text) * 0.5 + 3.0, 8.0);
            let clear = |(other, own): &(V2, V2)| {
                (other.x - at.x).abs() > own.x + half.x || (other.y - at.y).abs() > own.y + half.y
            };
            let inside = at.x > half.x && at.y > half.y && at.x < view.x - half.x && at.y < view.y - half.y;
            let fits = inside && taken.iter().all(clear);
            if fits {
                taken.push((at, half));
                labels.push(Label { at, text: text.to_owned().into(), name });
            }
            fits
        };
        let wanted = marked.into_iter().chain(self.gaps.iter().map(|gap| gap.pair));
        let wanted = wanted.chain((0..dug.ways.len()).filter(|_| marked.is_none()));
        let mut seen = HashSet::new();
        for (file, beside) in
            wanted.filter_map(|ix| dug.pairs.get(ix)).flat_map(|pair| [(pair.a, pair.b), (pair.b, pair.a)])
        {
            if !seen.insert(file) {
                continue;
            }
            let ((at, half), text) = (block(file), dug.name(file, beside));
            let (up, side) = (half * 1.2 + 9.0, half * 1.3 + 5.0 + width(&text) * 0.5);
            let _ = place(at - v2(0.0, up), &text, true)
                || place(at + v2(side, 0.0), &text, true)
                || place(at - v2(side, 0.0), &text, true)
                || place(at + v2(0.0, up), &text, true);
        }
        for cluster in graph.clusters.iter().filter(|cluster| cluster.radius * zoom > 14.0) {
            let at = city.at(v2(cluster.center.x, cluster.center.y), 0.0);
            let rise = cluster.radius * zoom * self.eye.camera.pitch.value.sin() + 9.0;
            let text = short_folder(&cluster.path);
            let _ = place(at - v2(0.0, rise), &text, false) || place(at + v2(0.0, rise), &text, false);
        }
        labels
    }

    fn pick(&self, at: V2) -> Option<usize> {
        let gap = |run: &[V2; 6]| run.windows(2).map(|ends| away(at, ends[0], ends[1])).fold(f32::MAX, f32::min);
        let near = self.runs.iter().map(|(ix, run)| (*ix, gap(run))).filter(|(_, gap)| *gap < 9.0);
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(ix, _)| ix)
    }

    fn ask(&self, file: u32, about: u32, cx: &mut Context<Self>) {
        let Some(dug) = &self.dug else { return };
        let path = |file: u32| dug.town.atlas.files[file as usize].path.clone();
        let question =
            format!("@{} usually changes together with @{}. Does it need a change too? ", path(file), path(about));
        self.kit.state.update(cx, |_, cx| cx.emit(Signal::Ask(question.into())));
    }

    fn warning(&self, dug: &Dug, gap: Gap, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (edited, missing) = (dug.name(gap.edited, gap.missing), dug.name(gap.missing, gap.edited));
        let what = if self.edited.contains(&gap.edited) {
            format!("This session changed {edited} but not {missing}.")
        } else {
            format!("{edited} has uncommitted changes and {missing} has none.")
        };
        let chosen = self.selected == Some(gap.pair);
        v_flex()
            .id(("tunnels-gap", gap.pair))
            .p_2()
            .gap_2()
            .rounded(px(8.))
            .border_1()
            .border_color(if chosen { p.text } else { p.amber })
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| this.select((!chosen).then_some(gap.pair), cx)))
            .child(div().font_medium().child(what))
            .child(
                div().text_color(p.muted).child(format!("They changed together {} of {} times.", gap.together, gap.of)),
            )
            .child(h_flex().child(
                Button::new(("tunnels-ask", gap.pair)).small().label("Ask the agent about it").on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ask(gap.missing, gap.edited, cx);
                    },
                )),
            ))
    }

    fn row(&self, dug: &Dug, ix: usize, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pair = dug.pairs[ix];
        let chosen = self.selected == Some(ix);
        v_flex()
            .id(("tunnels-pair", ix))
            .p_2()
            .gap_1()
            .rounded(px(8.))
            .cursor_pointer()
            .when(chosen, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| this.select((!chosen).then_some(ix), cx)))
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().mt(px(8.)).w(px(14.)).h(px(wide(&pair))).flex_none().rounded(px(2.)).bg(p.sky))
                    .child(div().flex_1().min_w_0().child(format!(
                        "{} and {} changed together {} of {} times, and neither uses the other.",
                        dug.name(pair.a, pair.b),
                        dug.name(pair.b, pair.a),
                        pair.together,
                        pair.changes.0
                    ))),
            )
            .when(chosen, |row| {
                let ask = |file: u32, about: u32| {
                    Button::new(("tunnels-ask-file", file))
                        .ghost()
                        .small()
                        .label(format!("Ask about {}", dug.name(file, about)))
                        .tooltip(dug.town.atlas.files[file as usize].path.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.ask(file, about, cx);
                        }))
                };
                row.child(v_flex().items_start().child(ask(pair.a, pair.b)).child(ask(pair.b, pair.a)))
            })
    }

    fn panel(&self, dug: &Dug, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let warned: Vec<_> =
            self.gaps.iter().take(5).map(|gap| self.warning(dug, *gap, p, cx).into_any_element()).collect();
        let rows: Vec<_> =
            (0..dug.pairs.len().min(SHOWN)).map(|ix| self.row(dug, ix, p, cx).into_any_element()).collect();
        let quiet = |text: String| div().text_xs().text_color(p.muted).child(text);
        let title = |text: &'static str| div().text_sm().font_semibold().child(text);
        let none = rows.is_empty().then(|| {
            quiet(format!(
                "No hidden pairs in {} commits. What changes together here also uses each other, or did so fewer than 4 times.",
                dug.commits
            ))
        });
        let calm = (warned.is_empty() && !dug.pairs.is_empty())
            .then(|| quiet("Every changed file had its usual partner changed too, or has none.".into()));
        let list = v_flex()
            .p_3()
            .gap_2()
            .text_sm()
            .child(title("Left alone"))
            .children(calm)
            .children(warned)
            .child(title("Strongest tunnels").pt_2())
            .children(none)
            .children(rows)
            .child(
                quiet(format!(
                    "From {} commits. Counted over the changes of the first file. Commits with more than 30 files do not count, and tests are left out when they only follow their own file.",
                    dug.commits
                ))
                .pt_2(),
            );
        div()
            .w(px(PANEL.min(self.eye.size().x + 40.0).max(260.0)))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(p.line)
            .child(div().size_full().overflow_y_scrollbar().child(list))
    }

    fn scene(&self, dug: &Dug, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let picture = self.picture.clone();
        let canvas = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            city::paint(&picture, &mut shapes);
            shapes.paint(window);
        });
        let names = self.labels.iter().map(|label| {
            let wide = width(&label.text) + 24.0;
            let place = div().absolute().left(px(label.at.x - wide * 0.5)).top(px(label.at.y - 9.0)).w(px(wide));
            let text = div().px_1().child(label.text.clone());
            let text = if label.name { text.rounded(px(4.)).bg(p.bg) } else { text.text_color(p.faint) };
            place.child(h_flex().justify_center().text_xs().whitespace_nowrap().child(text))
        });
        let size = self.eye.size();
        let tip = self.hover.and_then(|(ix, at)| {
            let pair = dug.pairs.get(ix)?;
            Some(
                div()
                    .absolute()
                    .left(px((at.x + 14.0).min((size.x - 330.0).max(0.0))))
                    .top(px((at.y + 16.0).min((size.y - 46.0).max(0.0))))
                    .max_w(px(320.))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.lifted)
                    .text_xs()
                    .child(format!("{} and {}", dug.name(pair.a, pair.b), dug.name(pair.b, pair.a)))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(format!("Together {} of {} times", pair.together, pair.changes.0)),
                    ),
            )
        });
        div()
            .id("tunnels-scene")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, _| this.eye.down(event)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, event: &MouseDownEvent, _, _| this.eye.down(event)))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.eye.cancel()))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|this, _, _, _| this.eye.cancel()))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.eye.scroll(event);
                cx.notify();
            }))
            .child(canvas)
            .children(names)
            .child(
                parts::card(p)
                    .absolute()
                    .top_3()
                    .left_3()
                    .gap_1()
                    .child(parts::legend(p, p.sky, "Change together, thicker is stronger"))
                    .when(!self.gaps.is_empty(), |card| {
                        card.child(parts::legend(p, p.leaf, "Just changed")).child(parts::legend(
                            p,
                            p.amber,
                            "Its partner, left alone",
                        ))
                    }),
            )
            .child(
                Button::new("tunnels-fit")
                    .absolute()
                    .right_3()
                    .bottom_3()
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/maximize.svg"))
                    .tooltip("Fit the whole city")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected = None;
                        this.fit();
                        cx.notify();
                    })),
            )
            .children(tip)
            .into_any_element()
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let turns = Settings::get(cx).effects.three_d && event.pressed_button == Some(MouseButton::Right);
        if self.eye.moved(event, turns) {
            self.hover = None;
            return cx.notify();
        }
        let at = self.eye.local(event.position);
        let hover = self.pick(at).map(|ix| (ix, at));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.eye.up(event)
            && event.button == MouseButton::Left
        {
            let hit = self.pick(at);
            self.select(hit, cx);
        }
    }
}

impl Render for Tunnels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let (town, history) = self.kit.library.update(cx, |library, cx| (library.town(cx), library.history(cx)));
        if let (Load::Ready(town), Load::Ready(history)) = (&town, &history) {
            self.dig(town, history, cx);
        }
        self.step(window, cx);
        let page = h_flex().id("tunnels").size_full().items_start();
        let message = parts::town_message(p, &town, &self.kit.library).or_else(|| parts::history_message(p, &history));
        if let Some(message) = message {
            return page.child(message);
        }
        let Some(dug) = self.dug.clone() else {
            return page.child(parts::message(p, "Looking for files that change together."));
        };
        page.child(self.scene(&dug, p, cx)).child(self.panel(&dug, p, cx))
    }
}

/// Where a file stands on the ground.
fn foot(town: &Town, node: u32) -> V2 {
    let at = town.graph.nodes[node as usize].at;
    v2(at.x, at.y)
}

/// The edge of a folder plate, so the ground stays open.
fn ring(city: &mut City, middle: V2, radius: f32, color: Hsla) {
    const STEPS: usize = 40;
    let at = |step: usize| {
        let (sin, cos) = (step as f32 / STEPS as f32 * std::f32::consts::TAU).sin_cos();
        middle + v2(cos, sin) * radius
    };
    (0..STEPS).for_each(|step| city.line(at(step), at(step + 1), 1.0, color));
}

/// Pixels across a tunnel: from every second time together to always.
fn wide(pair: &Pair) -> f32 {
    let share = pair.together as f32 / pair.changes.0.max(1) as f32;
    2.0 + 6.0 * ((share - 0.5) * 2.0).clamp(0.0, 1.0)
}

fn short_folder(path: &str) -> String {
    let parts: Vec<&str> = path.rsplit('/').take(2).collect();
    if path.is_empty() { "top folder".into() } else { parts.into_iter().rev().collect::<Vec<_>>().join("/") }
}

fn width(text: &str) -> f32 {
    text.chars().count() as f32 * 6.6
}
