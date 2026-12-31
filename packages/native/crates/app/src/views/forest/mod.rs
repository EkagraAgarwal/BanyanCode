//! Every session at once: an island for each, the newest in front, the oldest at the horizon.
//!
//! It exists only while it is open. The trees are drawn once on a background thread and shared by all islands that
//! look alike, so a frame only moves pictures, and a view at rest draws nothing.

mod place;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use banyan_client::store::Change;
use banyan_client::{Id, Millis, Outcome};
use banyan_scene::anim::{Follow, frame_dt};
use banyan_scene::math::{V2, v2};
use banyan_scene::tree::Growth;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveLeft, MoveRight, MoveUp};
use gpui_kit::component::{Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, Div, Entity, EventEmitter, FontWeight, Hsla, ImageSource, Pixels, Render, RenderImage,
    Role, ScrollDelta, ScrollEvent, SharedString, Subscription, Task, TestSupportExt, Window, canvas, div, img, px,
};
use image::Frame;

use self::place::{Eye, FAR, ISLAND, NEAR, Seen, Spot, Stretch, arrange, columns, stature};
use super::fleet::portrait::{self, Look, Whose};
use super::glance::Glance;
use super::insight::kit;
use super::sessions::{brief, folder, needs_you, title_of, unread};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::{Palette, SceneColours};

/// Rows a turn of the wheel by one line moves.
const PER_LINE: f32 = 0.3;
/// Names need this much room, else only the island under the pointer has one.
const NAMED: f32 = 108.0;
/// How far a name and its line of details reach down from the island.
const NAME_HIGH: f32 = 38.0;
const ARRIVE: Duration = Duration::from_millis(420);
const LEAVE: Duration = Duration::from_millis(300);
/// How many trees are drawn at the same time.
const PAINTERS: usize = 3;
/// Tree pictures are drawn at these shares of the full size, and the next larger one is used.
const LEVELS: [f32; 3] = [0.25, 0.5, 1.0];

pub enum Left {
    /// The user picked this session.
    For(Id),
    Back,
}

struct Island {
    id: Id,
    name: SharedString,
    note: SharedString,
    tree: Whose,
    state: Growth,
    size: f32,
    sign: Option<(Hsla, SharedString)>,
    fresh: bool,
    /// Ended well since it was last looked at. It stands in blossom, which shows from afar.
    bloom: bool,
    /// Whether the search found it.
    found: bool,
    row: Follow,
    across: Follow,
    clear: Follow,
}

/// Whose tree, how it does, whether it is in blossom, and which of [`LEVELS`].
type Sprite = (Whose, Growth, bool, usize);

pub struct Forest {
    state: Entity<AppState>,
    search: Entity<InputState>,
    islands: Vec<Island>,
    stretches: Vec<Stretch>,
    rows: usize,
    columns: usize,
    eye: Follow,
    room: V2,
    origin: V2,
    chosen: Option<Id>,
    hovered: Option<Id>,
    /// What the hovered or else the chosen session is about.
    glance: Entity<Glance>,
    colours: Option<SceneColours>,
    drawn: HashMap<Sprite, Arc<RenderImage>>,
    drawing: HashMap<Sprite, Task<()>>,
    opened: Instant,
    leaving: Option<(Id, Instant)>,
    last: Instant,
    _subscriptions: Vec<Subscription>,
}

/// Below this width the far trees need the corner.
const TELLS: f32 = 1150.0;

impl EventEmitter<Left> for Forest {}

/// How much of a name to show when nearer trees stand before it: all of it, or less the more they cover, down to none.
fn uncovered(name: Seen, letters: usize, nearer: impl Iterator<Item = (Seen, f32)>) -> f32 {
    let half = (letters as f32 * 6.4 + 16.0).min(name.space - 14.0) * 0.5;
    let covered = nearer.map(|(tree, size)| {
        // The crown leaves the corners of its picture empty.
        let reach = ISLAND.x * tree.scale * size * 0.4;
        let beside = half + reach - (tree.foot.x - name.foot.x).abs();
        let below = name.foot.y + NAME_HIGH - (tree.foot.y - ISLAND.y * tree.scale * size * 0.94);
        beside.min(below)
    });
    (1.0 - covered.fold(0.0, f32::max) / 8.0).clamp(0.0, 1.0)
}

impl Forest {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a session"));
        search.update(cx, |search, cx| search.focus(window, cx));
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| {
                if matches!(
                    signal,
                    Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms)
                ) {
                    this.read(cx);
                }
            }),
            cx.subscribe(&search, |this, search, event, cx| match event {
                InputEvent::Change => {
                    this.read(cx);
                    // What was found moves to the front, so that is where to look.
                    if !search.read(cx).value().trim().is_empty() {
                        this.eye.target = 0.0;
                        this.chosen = this.islands.iter().find(|island| island.found).map(|island| island.id.clone());
                    }
                    this.tell(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.enter(this.chosen.clone(), cx),
                _ => {}
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            // The pictures belong to the window's image store, which has to be told to let go of them.
            cx.on_release(|this, cx| this.drop_pictures(cx)),
        ];
        let chosen = state.read(cx).active.clone();
        let mut forest = Self {
            glance: cx.new(|cx| Glance::new(state.clone(), cx)),
            state,
            search,
            islands: Vec::new(),
            stretches: Vec::new(),
            rows: 0,
            columns: columns(f32::from(window.viewport_size().width)),
            eye: Follow::at(0.0),
            room: v2(f32::from(window.viewport_size().width), f32::from(window.viewport_size().height) - 44.0),
            origin: v2(0.0, 44.0),
            chosen,
            hovered: None,
            colours: None,
            drawn: HashMap::new(),
            drawing: HashMap::new(),
            opened: Instant::now(),
            leaving: None,
            last: Instant::now(),
            _subscriptions: subscriptions,
        };
        forest.read(cx);
        if forest.at(&forest.chosen).is_none() {
            forest.chosen = forest.islands.first().map(|island| island.id.clone());
        }
        // Starts a little way off, so the rows come toward the user, at the open session's row.
        let row = forest.at(&forest.chosen).map_or(0.0, |ix| forest.islands[ix].row.value);
        forest.eye = Follow::at(row - 1.3);
        forest.eye.target = row;
        forest.tell(cx);
        forest
    }

    fn tell(&self, cx: &mut Context<Self>) {
        let id = self.hovered.clone().or_else(|| self.chosen.clone());
        self.glance.update(cx, |glance, cx| glance.show(id, cx));
    }

    fn drop_pictures(&mut self, cx: &mut gpui_kit::App) {
        self.drawing.clear();
        for (_, picture) in self.drawn.drain() {
            cx.drop_image(picture, None);
        }
    }

    fn at(&self, id: &Option<Id>) -> Option<usize> {
        let id = id.as_ref()?;
        self.islands.iter().position(|island| island.id == *id)
    }

    /// Reads every session again and gives each a place. Known islands walk to theirs.
    fn read(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let state = self.state.read(cx);
        let p = Palette::of(cx);
        let at = now();
        let roots = state.store.roots();
        let mut projects: Vec<&str> = roots.iter().map(|root| folder(&root.info.location.directory)).collect();
        projects.sort_unstable();
        projects.dedup();
        let busy: HashSet<&Id> = (state.store.sessions.values())
            .filter(|session| session.run.is_live())
            .filter_map(|session| state.store.root_of(&session.info.id))
            .map(|root| &root.info.id)
            .collect();
        // What a session costs is what all of its agents cost, as in the title bar.
        let mut costs: HashMap<&Id, f64> = HashMap::new();
        for session in state.store.sessions.values().filter(|session| session.info.cost > 0.0) {
            if let Some(root) = state.store.root_of(&session.info.id) {
                *costs.entry(&root.info.id).or_default() += session.info.cost;
            }
        }
        let mut known: HashMap<Id, Island> = self.islands.drain(..).map(|island| (island.id.clone(), island)).collect();
        let mut islands: Vec<(Island, Millis)> = roots
            .iter()
            .map(|root| {
                let info = &root.info;
                let project = folder(&info.location.directory);
                let name = title_of(info.title.as_deref());
                let (asks, works) = (needs_you(state, &info.id), busy.contains(&info.id));
                let failed = info.outcome == Some(Outcome::Failed);
                let (growth, sign) = match () {
                    _ if asks => (Growth::Waiting, Some((p.amber, "Needs you".into()))),
                    _ if works => (Growth::Growing, Some((p.lime, "Working".into()))),
                    _ if failed => (Growth::Failed, Some((p.coral, "Failed".into()))),
                    _ => (Growth::Resting, None),
                };
                let mut note = vec![brief(info.time.updated, at)];
                note.extend(costs.get(&info.id).map(|cost| kit::money(*cost)));
                if projects.len() > 1 {
                    note.push(project.to_owned());
                }
                let size = stature(info.tokens.total());
                // The same session always has the same tree.
                let pick = info.id.bytes().fold(7u32, |sum, byte| sum.wrapping_mul(31) ^ u32::from(byte)) as u8;
                let old = known.remove(&info.id);
                let found =
                    query.is_empty() || name.to_lowercase().contains(&query) || project.to_lowercase().contains(&query);
                let fresh = unread(info.time.idle, info.time.viewed, None) && !works;
                let island = Island {
                    id: info.id.clone(),
                    name: name.to_owned().into(),
                    note: note.join(" · ").into(),
                    tree: if size > 0.84 { Whose::Lead(pick % 4) } else { Whose::Agent(1 + pick % 5) },
                    state: growth,
                    size,
                    sign,
                    fresh,
                    bloom: fresh && info.outcome == Some(Outcome::Succeeded),
                    found,
                    row: old.as_ref().map_or(Follow::at(f32::NAN), |old| old.row),
                    across: old.as_ref().map_or(Follow::at(0.0), |old| old.across),
                    clear: old.as_ref().map_or(Follow::at(0.0), |old| old.clear),
                };
                (island, info.time.updated)
            })
            .collect();
        let offset = crate::words::local_offset(at);
        let updated: Vec<Millis> = islands.iter().filter(|(island, _)| island.found).map(|(_, at)| *at).collect();
        let (spots, stretches) = arrange(&updated, at, offset, self.columns);
        self.rows = spots.last().map_or(0, |spot| spot.row as usize + 1);
        let mut spots = spots.into_iter();
        for (island, _) in &mut islands {
            island.clear.target = if island.found { 1.0 } else { 0.0 };
            let Some(spot) = island.found.then(|| spots.next()).flatten() else { continue };
            if island.row.value.is_nan() || island.clear.value <= 0.0 {
                (island.row, island.across) = (Follow::at(spot.row), Follow::at(spot.across));
            }
            (island.row.target, island.across.target) = (spot.row, spot.across);
        }
        self.islands = islands.into_iter().map(|(island, _)| island).collect();
        self.stretches = stretches;
        self.look_to(self.eye.target);
        cx.notify();
    }

    fn look_to(&mut self, row: f32) {
        self.eye.target = row.clamp(0.0, self.rows.saturating_sub(1) as f32);
    }

    /// Moves the choice: `across` islands along the row, or `rows` rows further back.
    fn step(&mut self, across: isize, rows: isize, cx: &mut Context<Self>) {
        let found: Vec<usize> = (0..self.islands.len()).filter(|ix| self.islands[*ix].found).collect();
        let now = self.at(&self.chosen).and_then(|ix| found.iter().position(|found| *found == ix));
        let next = match now {
            None => found.first().copied(),
            Some(now) if rows == 0 => now.checked_add_signed(across).and_then(|next| found.get(next)).copied(),
            Some(now) => {
                let here = &self.islands[found[now]];
                let row = here.row.target + rows as f32;
                let away = |ix: &usize| (self.islands[*ix].across.target - here.across.target).abs();
                let beside = found.iter().filter(|ix| self.islands[**ix].row.target == row);
                beside.min_by(|a, b| away(a).total_cmp(&away(b))).copied()
            }
        };
        if let Some(next) = next {
            self.chosen = Some(self.islands[next].id.clone());
            self.look_to(self.islands[next].row.target);
            self.tell(cx);
            cx.notify();
        }
    }

    fn enter(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        let Some(id) = id.filter(|_| self.leaving.is_none()) else { return };
        self.chosen = Some(id.clone());
        if !Settings::get(cx).effects.motion {
            return cx.emit(Left::For(id));
        }
        self.leaving = Some((id, Instant::now()));
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).value().is_empty() {
            return cx.emit(Left::Back);
        }
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / 40.0,
        };
        self.look_to(self.eye.target - lines * PER_LINE);
        cx.notify();
    }

    /// The best picture there is for an island at this scale. A better one is drawn when there is none.
    fn picture(&mut self, ix: usize, scale: f32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let island = &self.islands[ix];
        let (tree, state, bloom) = (island.tree, island.state, island.bloom);
        let scale = scale * island.size;
        let level = LEVELS.iter().position(|level| *level >= scale).unwrap_or(LEVELS.len() - 1);
        let sprite = (tree, state, bloom, level);
        if !self.drawn.contains_key(&sprite)
            && !self.drawing.contains_key(&sprite)
            && self.drawing.len() < PAINTERS
            && let Some(colours) = self.colours
        {
            let look = Look { tree, state, leaves: Vec::new(), colours, bloom };
            let size = (ISLAND.x * LEVELS[level], ISLAND.y * LEVELS[level]);
            let task = cx.spawn(async move |this, cx| {
                let picture = cx.background_executor().spawn(async move { portrait::draw(&look, size) }).await;
                this.update(cx, |this, cx| {
                    this.drawing.remove(&sprite);
                    this.drawn.insert(sprite, Arc::new(RenderImage::new(vec![Frame::new(picture)])));
                    cx.notify();
                })
                .ok();
            });
            self.drawing.insert(sprite, task);
        }
        let others = (0..LEVELS.len()).rev().filter_map(|level| self.drawn.get(&(tree, state, bloom, level)));
        self.drawn.get(&sprite).or_else(|| others.into_iter().next()).cloned()
    }

    /// Moves everything on by one frame. True while something still moves.
    fn advance(&mut self, motion: bool) -> bool {
        let dt = if motion { frame_dt(self.last.elapsed().as_secs_f32()) } else { 10.0 };
        self.last = Instant::now();
        let mut moving = self.eye.step(dt, 9.0);
        for island in &mut self.islands {
            if island.row.value.is_nan() {
                continue;
            }
            moving |= island.row.step(dt, 10.0);
            moving |= island.across.step(dt, 10.0);
            moving |= island.clear.step(dt, 12.0);
        }
        moving
    }

    /// The camera's last dive into the chosen island: how much larger everything is, and around which point.
    fn dive(&self, eye: &Eye) -> Option<(f32, V2, f32)> {
        let (id, since) = self.leaving.as_ref()?;
        let t = (since.elapsed().as_secs_f32() / LEAVE.as_secs_f32()).min(1.0);
        let island = &self.islands[self.at(&Some(id.clone()))?];
        let seen = eye.see(Spot { row: island.row.value, across: island.across.value })?;
        Some((1.0 + 5.0 * t.powi(3), seen.foot - v2(0.0, ISLAND.y * seen.scale * 0.55), t))
    }

    fn island(&self, ix: usize, seen: Seen, picture: Arc<RenderImage>, cx: &mut Context<Self>) -> AnyElement {
        let island = &self.islands[ix];
        let lifted = self.hovered.as_ref() == Some(&island.id) || self.chosen.as_ref() == Some(&island.id);
        let (wide, high) = (ISLAND.x * seen.scale * island.size, ISLAND.y * seen.scale * island.size);
        let lift = if lifted { 5.0 * seen.scale } else { 0.0 };
        let id = island.id.clone();
        div()
            .id(SharedString::from(format!("island-{}", island.id)))
            .test_support()
            .role(Role::Button)
            .aria_label(island.name.clone())
            .tab_index(0)
            .focus_visible(|spot| spot.opacity(island.clear.value))
            .absolute()
            .left(px(seen.foot.x - wide * 0.5))
            .top(px(seen.foot.y - high - lift))
            .w(px(wide))
            .h(px(high))
            .cursor_pointer()
            .opacity(if lifted { island.clear.value } else { seen.clear * island.clear.value })
            .on_hover(self.hovering(&id, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.enter(Some(id.clone()), cx)))
            .child(img(ImageSource::Render(picture)).size_full())
            .into_any_element()
    }

    fn hovering(&self, id: &Id, cx: &mut Context<Self>) -> impl Fn(&bool, &mut Window, &mut gpui_kit::App) + 'static {
        let id = id.clone();
        cx.listener(move |this, over: &bool, _, cx| {
            match over {
                true => this.hovered = Some(id.clone()),
                // The pointer may be on the next one already.
                false if this.hovered.as_ref() == Some(&id) => this.hovered = None,
                false => return,
            }
            this.tell(cx);
            cx.notify();
        })
    }

    fn label(&self, ix: usize, seen: Seen, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let island = &self.islands[ix];
        let hovered = self.hovered.as_ref() == Some(&island.id);
        let chosen = self.chosen.as_ref() == Some(&island.id);
        if seen.space < NAMED && !hovered && !chosen {
            return None;
        }
        let wide = if hovered || chosen { 230.0 } else { seen.space - 14.0 };
        let id = island.id.clone();
        // Something new to read is a dot and a bold name, as in the list of sessions.
        let sign = island.sign.clone().map(|(color, words)| (color, Some(words)));
        let sign = sign.or_else(|| island.fresh.then_some((p.text, None)));
        let row = v_flex()
            .id(SharedString::from(format!("island-name-{}", island.id)))
            .max_w(px(wide))
            .px_1p5()
            .py_0p5()
            .items_center()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(if chosen { p.line_strong } else { gpui_kit::transparent_black() })
            .when(hovered || chosen, |label| label.bg(p.raised))
            .cursor_pointer()
            .on_hover(self.hovering(&id, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.enter(Some(id.clone()), cx)))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_xs()
                    .font_weight(if island.fresh { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .text_color(p.text)
                    .child(island.name.clone()),
            )
            .child(
                h_flex()
                    .max_w_full()
                    .gap_1()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .when_some(sign, |note, (color, words)| {
                        note.child(kit::dot(color))
                            .children(words.map(|words| div().flex_none().text_color(color).child(words)))
                    })
                    .child(div().min_w_0().truncate().child(island.note.clone())),
            );
        let clear = if hovered || chosen { 1.0 } else { seen.clear.powf(0.5) };
        Some(
            div()
                .absolute()
                .left(px(seen.foot.x - 130.0))
                .top(px(seen.foot.y + 1.0))
                .w(px(260.))
                .flex()
                .justify_center()
                .opacity(clear * island.clear.value)
                .child(row)
                .into_any_element(),
        )
    }

    /// A line on the ground where each stretch of time begins. They crowd together toward the horizon.
    fn lines(&self, eye: &Eye, p: Palette) -> Vec<Div> {
        let lines = self.stretches.iter().filter(|stretch| stretch.row > 0);
        lines
            .filter_map(|stretch| {
                let (y, clear) = eye.begins(stretch.row)?;
                let line = div().absolute().left_0().right_0().top(px(y)).h(px(1.)).bg(p.line).opacity(clear);
                Some(line)
            })
            .collect()
    }

    /// The stretches of time along the right edge, to jump to one.
    fn times(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let here = self.stretches.iter().rposition(|stretch| stretch.row as f32 <= self.eye.target + 0.5);
        // A long history shows the part around where the user is.
        let most = ((self.room.y - 160.0) / 26.0).max(3.0) as usize;
        let first = here.unwrap_or(0).saturating_sub(most / 2).min(self.stretches.len().saturating_sub(most));
        let shown = self.stretches.iter().enumerate().skip(first).take(most);
        v_flex().absolute().right_4().top(px(72.)).items_end().children(shown.map(|(ix, stretch)| {
            let row = stretch.row as f32;
            h_flex()
                .id(("forest-time", ix))
                .test_support()
                .role(Role::Button)
                .aria_label(stretch.name.clone())
                .aria_selected(here == Some(ix))
                .tab_index(0)
                .focus_visible(|time| time.text_color(p.text).bg(p.lifted))
                .h(px(26.))
                .px_2()
                .gap_2()
                .rounded(p.corners.small)
                .text_xs()
                .cursor_pointer()
                .text_color(if here == Some(ix) { p.text } else { p.faint })
                .hover(|time| time.text_color(p.text).bg(p.lifted))
                .child(stretch.name.clone())
                .child(div().min_w(px(16.)).text_right().text_color(p.faint).child(stretch.count.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.look_to(row);
                    cx.notify();
                }))
        }))
    }

    fn head(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let found = self.islands.iter().filter(|island| island.found).count();
        let searching = !self.search.read(cx).value().trim().is_empty();
        let count = match (searching, found) {
            (true, 0) => "Nothing found".to_owned(),
            (_, 1) => "1 session".to_owned(),
            (_, found) => format!("{found} sessions"),
        };
        h_flex()
            .absolute()
            .top_3()
            .left_0()
            .right_0()
            .px_4()
            .gap_3()
            .child(div().flex_1().text_sm().text_color(p.muted).child(count))
            .child(div().w(px(300.)).flex_none().bg(p.bg).rounded(p.corners.normal).child(
                Input::new(&self.search).small().prefix(Icon::new(IconName::Search).size(px(14.)).text_color(p.faint)),
            ))
            .child(
                h_flex().flex_1().justify_end().child(
                    Button::new("forest-close")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip("Back to the session")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Left::Back))),
                ),
            )
    }
}

impl Render for Forest {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let effects = Settings::get(cx).effects;
        let colours = SceneColours::for_choice(effects.tree_colours, &p);
        if self.colours != Some(colours) {
            self.drop_pictures(cx);
            self.colours = Some(colours);
        }
        if self.columns != columns(self.room.x) {
            self.columns = columns(self.room.x);
            self.read(cx);
        }
        let mut moving = self.advance(effects.motion);
        let eye = Eye { at: self.eye.value, room: self.room };
        let dive = self.dive(&eye);
        let mut seen: Vec<(usize, Seen)> = (0..self.islands.len())
            .filter(|ix| {
                let island = &self.islands[*ix];
                island.clear.value > 0.01 && (NEAR..FAR).contains(&(island.row.value - eye.at))
            })
            .filter_map(|ix| {
                let island = &self.islands[ix];
                let mut seen = eye.see(Spot { row: island.row.value, across: island.across.value })?;
                if let Some((larger, middle, _)) = dive {
                    seen.foot = middle + (seen.foot - middle) * larger;
                    seen.scale *= larger;
                }
                Some((ix, seen))
            })
            .collect();
        // Far ones first, so near ones cover them.
        seen.sort_by(|a, b| a.1.foot.y.total_cmp(&b.1.foot.y));
        let mut pictures = Vec::with_capacity(seen.len());
        for (ix, seen) in seen.iter().rev() {
            if let Some(picture) = self.picture(*ix, seen.scale, cx) {
                pictures.push((*ix, *seen, picture));
            }
        }
        let lines: Vec<Div> = if dive.is_some() { Vec::new() } else { self.lines(&eye, p) };
        let trees: Vec<AnyElement> =
            pictures.into_iter().rev().map(|(ix, seen, picture)| self.island(ix, seen, picture, cx)).collect();
        // The chosen and the hovered name lie over the others.
        let raised = |ix: usize| {
            let id = Some(&self.islands[ix].id);
            (self.hovered.as_ref() == id) as u8 * 2 + (self.chosen.as_ref() == id) as u8
        };
        let mut names = seen.clone();
        for (at, (ix, name)) in names.iter_mut().enumerate() {
            if name.space >= NAMED && raised(*ix) == 0 {
                let nearer = seen[at + 1..].iter().map(|(ix, seen)| (*seen, self.islands[*ix].size));
                let letters = self.islands[*ix].name.chars().count().max(self.islands[*ix].note.chars().count());
                name.clear *= uncovered(*name, letters, nearer);
            }
        }
        names.sort_by_key(|(ix, _)| raised(*ix));
        let names: Vec<AnyElement> = match dive {
            Some(_) => Vec::new(),
            None => names.into_iter().filter_map(|(ix, seen)| self.label(ix, seen, p, cx)).collect(),
        };
        let arrived = (self.opened.elapsed().as_secs_f32() / ARRIVE.as_secs_f32()).min(1.0);
        let veil = match dive {
            Some((_, _, t)) => t.powi(2),
            None if effects.motion => (1.0 - arrived).powi(2),
            None => 0.0,
        };
        moving |= dive.is_some() || (effects.motion && arrived < 1.0);
        if let Some((id, since)) = &self.leaving
            && since.elapsed() >= LEAVE
        {
            let id = id.clone();
            cx.emit(Left::For(id));
            moving = false;
        }
        if moving {
            window.request_animation_frame();
        } else {
            // The next move starts now, not when this one ended.
            self.last = Instant::now();
        }
        let this = cx.entity();
        let measure = canvas(
            move |bounds: Bounds<Pixels>, window, cx| {
                let room = v2(f32::from(bounds.size.width), f32::from(bounds.size.height));
                let origin = v2(f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                if this.read(cx).room != room || this.read(cx).origin != origin {
                    window.on_next_frame(move |_, cx| {
                        this.update(cx, |this, cx| {
                            (this.room, this.origin) = (room, origin);
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        );
        let empty = self.islands.is_empty();
        // In the corner no tree reaches: the rows far back are narrow, and the near ones stand lower.
        let told = (self.room.x > TELLS && !empty && dive.is_none()).then(|| {
            let corner = v_flex().absolute().left(px(4.)).top(px(44.)).w(px(330.)).max_h(px(self.room.y * 0.42));
            corner.overflow_hidden().child(self.glance.clone())
        });
        div()
            .id("forest")
            .test_support()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(if Settings::get(cx).window.see_stage { Palette::sheer(p.bg, cx) } else { p.bg })
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(0, 1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(0, -1, cx)))
            .capture_action(cx.listener(|this, _: &MoveLeft, _, cx| this.step(-1, 0, cx)))
            .capture_action(cx.listener(|this, _: &MoveRight, _, cx| this.step(1, 0, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.escape(window, cx);
            }))
            .child(measure.absolute().size_full())
            .children(lines)
            .children(trees)
            .children(names)
            .children(told)
            .child(self.times(p, cx))
            .child(self.head(p, cx))
            .when(empty, |forest| {
                forest.child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(p.muted)
                        .child("No sessions yet. Each one you start grows a tree here."),
                )
            })
            .when(veil > 0.0, |forest| forest.child(div().absolute().size_full().bg(p.bg.opacity(veil))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_fades_as_a_nearer_tree_grows_over_it() {
        let seen = |x: f32, y: f32| Seen { foot: v2(x, y), scale: 1.0, clear: 1.0, space: 200.0 };
        let name = seen(400.0, 200.0);
        let shown = |tree: Seen| uncovered(name, 24, std::iter::once((tree, 1.0)));
        let top = ISLAND.y * 0.94;
        assert_eq!(uncovered(name, 24, std::iter::empty()), 1.0);
        assert_eq!(shown(seen(400.0, 200.0 + NAME_HIGH + top)), 1.0, "it ends below the name");
        assert_eq!(shown(seen(700.0, 260.0)), 1.0, "it stands beside the name");
        assert_eq!(shown(seen(400.0, 260.0)), 0.0);
        let edge = shown(seen(400.0, 200.0 + NAME_HIGH + top - 4.0));
        assert!((0.4..0.6).contains(&edge), "{edge}");
    }
}
