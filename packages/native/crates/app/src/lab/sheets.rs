//! What the views that end in an SVG file share: the session as a tree, the colours, the preview and the way out.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::story::{Hand, Stand, Story};
use banyan_client::{Change, Millis, ToolKind};
use banyan_scene::lab::sheet::{Align, Bar, Ink, Mark, Rgb, Sheet};
use banyan_scene::math::{V2, v2};
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Role, Tone, Tree};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Selectable, Sizable, Theme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, SharedString, Task, TextAlign, TextRun, Window, canvas, div, font, point, px, rgb as solid,
};

use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::{Palette, effective};

/// Steps the tree has room for. The newest are kept.
pub const LEAVES: usize = 1400;
/// Between two pictures of a session that is still going on.
const REST: Duration = Duration::from_millis(900);
/// What the user may leave out: its id, its label, and how to reach it.
type Part = (&'static str, &'static str, fn(&mut Options) -> &mut bool);
const PARTS: [Part; 4] = [
    ("sheet-title", "Title", |options| &mut options.title),
    ("sheet-project", "Project name", |options| &mut options.project),
    ("sheet-names", "What agents were asked", |options| &mut options.names),
    ("sheet-cost", "Cost", |options| &mut options.cost),
];

/// How the sheet looks and what the user lets it say.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub dark: bool,
    pub title: bool,
    pub project: bool,
    /// Agents by what they were asked to do, or only by their role.
    pub names: bool,
    pub cost: bool,
    /// How far the tree is turned and tilted.
    pub turn: V2,
}

impl Options {
    pub fn new(cx: &App) -> Self {
        let turn = v2(0.0, 0.0);
        Self { dark: Palette::of(cx).dark, title: true, project: true, names: true, cost: true, turn }
    }

    /// The user's own colours, in the mode picked for the sheet.
    pub fn palette(&self, cx: &App) -> Palette {
        let settings = Settings::get(cx);
        effective(settings, &settings.scheme, self.dark)
    }
}

pub fn rgb(color: Hsla) -> Rgb {
    let color = color.to_rgb();
    [color.r, color.g, color.b].map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn hsla([r, g, b]: Rgb) -> Hsla {
    solid(u32::from_be_bytes([0, r, g, b])).into()
}

pub fn ink(p: Palette) -> Ink {
    Ink {
        bg: rgb(p.bg),
        raised: rgb(p.raised),
        line: rgb(p.line_strong),
        text: rgb(p.text),
        muted: rgb(p.muted),
        faint: rgb(p.faint),
    }
}

/// The colour a step has on the tree.
fn role(kind: ToolKind) -> Role {
    match kind {
        ToolKind::Read | ToolKind::Other => Role::Read,
        ToolKind::Search => Role::Search,
        ToolKind::Edit => Role::Edit,
        ToolKind::Shell => Role::Shell,
        ToolKind::Verify => Role::Verify,
        ToolKind::Web => Role::Web,
        ToolKind::Agent => Role::Agent,
    }
}

pub fn tint(p: Palette) -> impl Fn(&Tone) -> Rgb {
    move |tone| rgb(p.tone(tone))
}

/// The agents and steps the way the grove feeds them to its tree, in seconds since the session began.
pub fn inputs(story: &Story) -> (Vec<LimbInput>, Vec<LeafInput>) {
    let clock = |at: Millis| ((at - story.start) / 1000.0) as f32;
    let limbs = story
        .hands
        .iter()
        .map(|hand| LimbInput {
            id: hand.id.to_string(),
            parent: hand.parent,
            born: clock(hand.start),
            ended: hand.end.map(clock),
            state: match hand.stand {
                Stand::Working => Growth::Growing,
                Stand::Idle => Growth::Resting,
                Stand::Done => Growth::Done,
                Stand::Failed => Growth::Failed,
            },
        })
        .collect();
    let leaves = story
        .steps
        .iter()
        .map(|step| LeafInput {
            key: step.key.clone(),
            limb: step.hand,
            role: role(step.kind),
            born: clock(step.at),
            failed: step.failed,
            live: step.live,
        })
        .collect();
    (limbs, leaves)
}

pub fn plant(story: &Story) -> Tree {
    let (limbs, leaves) = inputs(story);
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs, &leaves);
    tree
}

/// Every kind of step that occurred, in the colour it has on the tree.
pub fn bars(story: &Story, p: Palette) -> Vec<Bar> {
    let kinds = story.kinds().into_iter();
    kinds
        .map(|(kind, name, count)| Bar {
            name: name.to_owned(),
            color: rgb(p.role(role(kind))),
            count,
            ticks: Vec::new(),
        })
        .collect()
}

/// A name for every agent. The lead is called what the session is, so its real name would give away a hidden title.
pub fn names(story: &Story, options: &Options) -> Vec<String> {
    let name = |(ix, hand): (usize, &Hand)| match (ix, options.names) {
        (0, _) => "Lead agent, the trunk".to_owned(),
        (_, true) => hand.name.clone(),
        (_, false) => format!("Agent {ix}"),
    };
    story.hands.iter().enumerate().map(name).collect()
}

pub fn figures(story: &Story, options: &Options) -> Vec<(String, String)> {
    story.figures(options.cost).into_iter().map(|(value, label)| (value, label.to_owned())).collect()
}

/// A view that turns the open session into a sheet away from the UI thread.
pub trait Studio: Sized + 'static {
    type Made: Send + 'static;
    fn press(&mut self) -> &mut Press;
    fn options(&mut self) -> &mut Options;
    /// The work to do off the UI thread, or None when no session is open.
    fn job(&self, cx: &App) -> Option<Box<dyn FnOnce() -> Self::Made + Send>>;
    fn made(&mut self, made: Option<Self::Made>, cx: &mut Context<Self>);
    /// The picture as a file and a name for it, made on the spot.
    fn file(&self) -> Option<(String, String)>;
}

#[derive(Default)]
pub struct Press {
    /// The session changed since the last picture.
    stale: bool,
    again: bool,
    work: Option<Task<()>>,
    rest: Option<Task<()>>,
    drag: Option<Point<Pixels>>,
    /// What became of the last save or copy.
    said: Option<SharedString>,
    _saving: Option<Task<()>>,
}

impl Press {
    pub fn new() -> Self {
        Self { stale: true, ..Self::default() }
    }

    /// Notes that the session may look different now. The picture follows when the view is next drawn.
    pub fn hear(&mut self, signal: &Signal) -> bool {
        let changed = match signal {
            Signal::Active | Signal::Playhead => true,
            Signal::Store(change) => !matches!(change, Change::Inbox(_) | Change::Catalog),
            _ => false,
        };
        self.stale |= changed;
        changed
    }
}

/// Call from `render`. Starts a new picture when the session changed, but not too often while agents work.
pub fn follow<V: Studio>(view: &mut V, cx: &mut Context<V>) {
    let press = view.press();
    if press.stale && press.rest.is_none() {
        press.stale = false;
        press.rest = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            this.update(cx, |view, cx| {
                view.press().rest = None;
                if view.press().stale {
                    cx.notify();
                }
            })
            .ok();
        }));
        redo(view, cx);
    }
}

/// Makes the picture anew. While one is being made, the next waits for it, and only the newest wish counts.
pub fn redo<V: Studio>(view: &mut V, cx: &mut Context<V>) {
    if view.press().work.is_some() {
        view.press().again = true;
        return;
    }
    let Some(job) = view.job(cx) else { return view.made(None, cx) };
    let made = cx.background_executor().spawn(async move { job() });
    view.press().work = Some(cx.spawn(async move |this, cx| {
        let made = made.await;
        this.update(cx, |view, cx| {
            view.press().work = None;
            view.made(Some(made), cx);
            if std::mem::take(&mut view.press().again) {
                redo(view, cx);
            }
            cx.notify();
        })
        .ok();
    }));
}

/// The sheet as large as fits, in the middle of its parent. Drag it to turn the tree.
pub fn preview<V: Studio>(sheet: Rc<Sheet>, tick: u16, p: Palette, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let turns = Settings::get(cx).effects.three_d;
    div()
        .id("sheet-preview")
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .when(turns, |view| view.cursor_grab())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                if turns && event.click_count == 2 {
                    view.options().turn = v2(0.0, 0.0);
                    return redo(view, cx);
                }
                view.press().drag = turns.then_some(event.position);
            }),
        )
        .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            let Some(last) = view.press().drag else { return };
            if !event.dragging() {
                view.press().drag = None;
                return;
            }
            let by = event.position - last;
            view.press().drag = Some(event.position);
            let turn = &mut view.options().turn;
            *turn = v2(turn.x + f32::from(by.x) * 0.008, (turn.y + f32::from(by.y) * 0.006).clamp(-0.1, 1.2));
            redo(view, cx);
        }))
        .child(
            canvas(|_, _, _| {}, move |bounds, _, window, cx| draw(&sheet, tick, bounds, p, window, cx))
                .absolute()
                .size_full(),
        )
}

fn draw(sheet: &Sheet, tick: u16, bounds: Bounds<Pixels>, p: Palette, window: &mut Window, cx: &mut App) {
    const EDGE: f32 = 20.0;
    let room = v2(f32::from(bounds.size.width), f32::from(bounds.size.height));
    let scale = ((room.x - EDGE * 2.0) / sheet.size.x).min((room.y - EDGE * 2.0) / sheet.size.y).max(0.01);
    let by = (room - sheet.size * scale) * 0.5;
    let mut shapes = Shapes::new(bounds.origin, p);
    let (low, high) = (by - v2(1.0, 1.0), by + sheet.size * scale + v2(1.0, 1.0));
    shapes.face([low, v2(high.x, low.y), high, v2(low.x, high.y)], p.line_strong);
    let family = Theme::global(cx).font_family.clone();
    let mut lines = Vec::new();
    for piece in &sheet.pieces {
        if tick < piece.from || piece.until.is_some_and(|until| tick >= until) {
            continue;
        }
        match &piece.mark {
            Mark::Face { corners, color } => shapes.face(corners.map(|corner| corner * scale + by), hsla(*color)),
            Mark::Text { at, text, style } => lines.push((*at * scale + by, text, style)),
        }
    }
    shapes.paint(window);
    for (at, text, style) in lines {
        let run = TextRun {
            len: text.len(),
            font: gpui_kit::Font { weight: FontWeight(f32::from(style.weight)), ..font(family.clone()) },
            color: hsla(style.color),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line =
            window.text_system().shape_line(text.clone().into(), px((style.size * scale).max(1.0)), &[run], None);
        let left = match style.align {
            Align::Start => px(at.x),
            Align::Middle => px(at.x) - line.width() / 2.0,
            Align::End => px(at.x) - line.width(),
        };
        let origin = bounds.origin + point(left, px(at.y) - line.ascent);
        // A glyph the font lacks is no reason to stop drawing.
        line.paint(origin, line.ascent + line.descent, TextAlign::Left, None, window, cx).ok();
    }
}

/// Buttons of which one is picked.
pub fn choice(id: &'static str, label: &'static str, active: bool) -> Button {
    let button = Button::new(id).small().label(label).selected(active);
    if active { button } else { button.ghost() }
}

pub fn heading(p: Palette, text: &'static str) -> Div {
    div().text_xs().text_color(p.faint).child(text)
}

/// The strip of settings beside the preview.
pub fn side(p: Palette, panel: Div) -> impl IntoElement {
    div()
        .w(px(264.))
        .flex_none()
        .h_full()
        .border_l_1()
        .border_color(p.line)
        .bg(p.raised)
        .overflow_y_scrollbar()
        .child(panel)
}

pub fn hint(p: Palette, cx: &App) -> Option<Div> {
    let text = "Drag the picture to turn the tree. Double click to turn it back.";
    Settings::get(cx).effects.three_d.then(|| div().text_xs().text_color(p.muted).child(text))
}

/// Light or dark, and what the sheet may say.
pub fn settings<V: Studio>(options: Options, p: Palette, cx: &mut Context<V>) -> Div {
    let mode = |id, label, dark: bool, cx: &mut Context<V>| {
        choice(id, label, options.dark == dark).on_click(cx.listener(move |view, _, _, cx| {
            view.options().dark = dark;
            redo(view, cx);
        }))
    };
    let mut known = options;
    let switches = PARTS.map(|(id, label, part)| {
        let on = *part(&mut known);
        h_flex().justify_between().gap_2().child(div().min_w_0().truncate().child(label)).child(
            Switch::new(id).small().checked(on).on_click(cx.listener(move |view, on: &bool, _, cx| {
                *part(view.options()) = *on;
                redo(view, cx);
            })),
        )
    });
    v_flex()
        .gap_2()
        .child(heading(p, "Colours"))
        .child(h_flex().gap_1().child(mode("sheet-dark", "Dark", true, cx)).child(mode(
            "sheet-light",
            "Light",
            false,
            cx,
        )))
        .child(heading(p, "Show").pt_2())
        .children(switches)
}

/// Save and copy, and what became of it.
pub fn actions<V: Studio>(ready: bool, bytes: usize, p: Palette, view: &mut V, cx: &mut Context<V>) -> Div {
    let said = view.press().said.clone();
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("sheet-save")
                        .primary()
                        .small()
                        .label("Save as SVG")
                        .disabled(!ready)
                        .on_click(cx.listener(|view, _, _, cx| save(view, cx))),
                )
                .child(Button::new("sheet-copy").small().label("Copy SVG").disabled(!ready).on_click(cx.listener(
                    |view, _, _, cx| {
                        let Some((_, svg)) = view.file() else { return };
                        cx.write_to_clipboard(ClipboardItem::new_string(svg));
                        view.press().said = Some("Copied the SVG file as text.".into());
                        cx.notify();
                    },
                ))),
        )
        .child(div().text_xs().text_color(p.muted).child(said.unwrap_or_else(|| {
            let size = bytes.div_ceil(1000);
            format!("One file of {size} KB with no links in it. Nothing is sent anywhere.").into()
        })))
}

fn save<V: Studio>(view: &mut V, cx: &mut Context<V>) {
    let Some((name, svg)) = view.file() else { return };
    let folder = dirs::picture_dir().or_else(dirs::home_dir).unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(&name));
    view.press()._saving = Some(cx.spawn(async move |this, cx| {
        let path = match chosen.await {
            Ok(Ok(Some(path))) => path,
            // The user closed the dialog, or the window went away.
            Ok(Ok(None)) | Err(_) => return,
            Ok(Err(error)) => return tell(&this, format!("Could not open the save dialog: {error}"), cx),
        };
        let written = cx.background_executor().spawn(async move { write(path, &svg) }).await;
        let said = match written {
            Ok(path) => format!("Saved {}.", path.display()),
            Err(error) => format!("Could not save the file: {error}"),
        };
        tell(&this, said, cx);
    }));
}

fn write(mut path: PathBuf, svg: &str) -> std::io::Result<PathBuf> {
    if path.extension().is_none() {
        path.set_extension("svg");
    }
    std::fs::write(&path, svg)?;
    Ok(path)
}

fn tell<V: Studio>(view: &gpui_kit::WeakEntity<V>, text: String, cx: &mut gpui_kit::AsyncApp) {
    view.update(cx, |view, cx| {
        view.press().said = Some(text.into());
        cx.notify();
    })
    .ok();
}

/// The open session in numbers, as of the moment being looked at.
pub fn story(state: &AppState) -> Option<Story> {
    let story = Story::of(&state.store, &state.family(), state.playhead);
    (!story.hands.is_empty()).then_some(story)
}

/// A file name every system accepts, from a title when the user shares it.
pub fn file_name(title: Option<&str>, what: &str) -> String {
    let title = title.unwrap_or("session").to_lowercase();
    let words: Vec<&str> =
        title.split(|letter: char| !letter.is_alphanumeric()).filter(|word| !word.is_empty()).take(6).collect();
    format!("{}-{what}.svg", if words.is_empty() { "session".to_owned() } else { words.join("-") })
}

#[cfg(test)]
pub mod tests {
    use banyan_client::{Id, Store, demo};

    use super::*;

    /// The whole demo session.
    pub fn session() -> Story {
        const NOW: f64 = 1_798_480_000_000.0;
        let seed = demo::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        for beat in demo::script(NOW) {
            store.apply(&beat.event);
        }
        let children: Vec<Id> = store.children(&seed.active).iter().map(|child| child.info.id.clone()).collect();
        let family: Vec<Id> = std::iter::once(seed.active.clone()).chain(children).collect();
        Story::of(&store, &family, None)
    }

    pub fn options(all: bool) -> Options {
        Options { dark: true, title: all, project: all, names: all, cost: all, turn: v2(0.0, 0.0) }
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name(Some("Add passkey: sign-in / \"v2\"?"), "poster"), "add-passkey-sign-in-v2-poster.svg");
        assert_eq!(file_name(Some("../.."), "card"), "session-card.svg");
        assert_eq!(file_name(None, "poster"), "session-poster.svg");
    }

    #[test]
    fn a_name_without_an_ending_gets_one() {
        let folder = std::env::temp_dir();
        let path = write(folder.join(format!("banyan-sheet-{}", std::process::id())), "<svg/>").unwrap();
        assert_eq!(path.extension().and_then(|end| end.to_str()), Some("svg"));
        std::fs::remove_file(path).unwrap();
    }
}
