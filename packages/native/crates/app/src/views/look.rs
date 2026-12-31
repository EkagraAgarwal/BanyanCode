//! Quick look: hold alt and point at a file, in any view, to see inside it.
//!
//! The panel lasts as long as alt does. Moving onto it keeps it open, for scrolling and copying.

use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use banyan_client::{Api, Part, ToolKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::component::{ActiveTheme, Rope, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, ClipboardItem, Context, Entity, HighlightStyle, Image, Modifiers,
    ObjectFit, Pixels, Point, ScrollStrategy, SharedString, Size, StyledText, Subscription, Task,
    UniformListScrollHandle, Window, div, img, px, size, uniform_list,
};

use crate::settings::Settings;
use crate::state::{AppState, PointedFile, Signal};
use crate::theme::Palette;
use crate::views::chat::picture;
use crate::views::lapse;
use crate::views::map::paths;
use crate::words;

const ROW: f32 = 19.0;
/// The space between the pointer and the panel, and around the panel.
const GAP: f32 = 20.0;
const EDGE: f32 = 12.0;
const HEAD: f32 = 37.0;
/// More than this is not worth reading in a panel, and takes a moment to colour.
const LARGEST: usize = 2_000_000;
const COLOURED: usize = 400_000;
/// A generated line can be a megabyte long.
const LONGEST: usize = 600;
/// How long a file has to stay highlighted before it is read.
const PASSING: Duration = Duration::from_millis(70);

pub struct Look {
    state: Entity<AppState>,
    held: bool,
    /// The pointer is on the panel, which keeps it open.
    over: bool,
    open: Option<Open>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 2],
}

struct Open {
    file: PointedFile,
    at: Point<Pixels>,
    body: Body,
    _load: Task<()>,
}

enum Body {
    Loading,
    Lines(Rc<Vec<Line>>),
    Picture(Arc<Image>),
    Nothing(SharedString),
}

/// What a file turned out to be, made off the main thread.
enum Found {
    Lines(Vec<Line>),
    Picture(Arc<Image>),
    Nothing(String),
}

pub struct Line {
    pub text: SharedString,
    pub colours: Vec<(Range<usize>, HighlightStyle)>,
}

impl Look {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pointed = cx.subscribe_in(&state, window, |this, _, signal, window, cx| match signal {
            Signal::PointedFile => this.show(window, cx),
            Signal::Active => {
                this.close(cx);
            }
            _ => {}
        });
        // Escape means something in most views, so it is taken before any of them sees it.
        let (this, here) = (cx.weak_entity(), window.window_handle());
        let escape = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key == "escape"
                && window.window_handle() == here
                && this.update(cx, |this, cx| this.close(cx)).is_ok_and(|closed| closed)
            {
                cx.stop_propagation();
            }
        });
        Self {
            state,
            held: false,
            over: false,
            open: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: [pointed, escape],
        }
    }

    /// Follows the keys that are down.
    pub fn follow(&mut self, down: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        let held = down == Modifiers::alt();
        if held == self.held {
            return;
        }
        self.held = held;
        if held {
            return self.show(window, cx);
        }
        if self.over || !self.close(cx) {
            cx.notify();
        }
    }

    /// True when there was a panel to close.
    pub fn close(&mut self, cx: &mut Context<Self>) -> bool {
        self.over = false;
        let was = self.open.take().is_some();
        if was {
            cx.notify();
        }
        was
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A key let go in another window is not seen here, so ask the window.
        self.held = window.modifiers() == Modifiers::alt();
        let state = self.state.read(cx);
        let Some(file) = state.pointed_file.clone().filter(|_| self.held) else { return };
        if self.open.as_ref().is_some_and(|open| open.file == file) {
            return;
        }
        let found = find(state, &file, cx);
        let load = cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| this.fill(found, cx)).ok();
        });
        self.over = false;
        self.scroll = UniformListScrollHandle::new();
        self.open = Some(Open { file, at: window.mouse_position(), body: Body::Loading, _load: load });
        cx.notify();
    }

    fn fill(&mut self, found: Found, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        if let (Found::Lines(lines), Some((first, _))) = (&found, open.file.lines) {
            let row = (first.saturating_sub(1) as usize).min(lines.len().saturating_sub(1));
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        open.body = found.into();
        cx.notify();
    }

    fn header(&self, open: &Open, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let path = shown_path(&open.file);
        let name = words::file_name(&path);
        let folder = path.strip_suffix(name.as_str()).unwrap_or_default().trim_end_matches('/').to_owned();
        let whole = paths::resolve(&open.file.path, &open.file.folder);
        let copied = path.clone();
        let hint = if self.held && !self.over { "Move here to keep it open" } else { "" };
        h_flex()
            .h(px(HEAD))
            .flex_none()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .child(div().flex_none().text_sm().font_medium().child(name))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(folder))
            .child(div().flex_none().text_xs().text_color(p.faint).child(hint))
            .child(
                Button::new("look-lapse")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Play)
                    .tooltip("Watch how agents wrote this file")
                    .on_click({
                        let file = open.file.clone();
                        cx.listener(move |this, _, window, cx| {
                            this.close(cx);
                            lapse::open(&this.state, &file, window, cx);
                        })
                    }),
            )
            .child(
                Button::new("look-copy")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Copy)
                    .tooltip("Copy the path")
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
            )
            .child(
                Button::new("look-open")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ExternalLink)
                    .tooltip("Open in your editor")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if Path::new(&whole).is_file() {
                            cx.open_with_system(Path::new(&whole));
                            this.close(cx);
                            return;
                        }
                        this.state.update(cx, |state, cx| state.notice("The file is not on this computer.", cx));
                    })),
            )
            .into_any_element()
    }
}

fn shown(
    body: &Body,
    marked: Option<(u32, u32)>,
    scroll: &UniformListScrollHandle,
    p: Palette,
    cx: &App,
) -> AnyElement {
    match body {
        Body::Loading => div().flex_1().into_any_element(),
        Body::Nothing(why) => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .text_sm()
            .text_color(p.muted)
            .child(why.clone())
            .into_any_element(),
        Body::Picture(image) => div()
            .flex_1()
            .min_h_0()
            .p_4()
            .child(img(image.clone()).size_full().object_fit(ObjectFit::ScaleDown))
            .into_any_element(),
        Body::Lines(lines) => {
            let marked = marked.map_or(0..0, |(first, last)| first as usize..last as usize + 1);
            let gutter = 20.0 + 7.6 * lines.len().max(1).ilog10().max(1) as f32 + 7.6;
            let (count, lines) = (lines.len(), lines.clone());
            uniform_list("look-lines", count, move |range, _, _| {
                range
                    .filter_map(|ix| {
                        let line = lines.get(ix)?;
                        let lit = marked.contains(&(ix + 1));
                        Some(
                            h_flex()
                                .h(px(ROW))
                                .w_full()
                                .when(lit, |row| row.bg(p.lifted))
                                .child(
                                    div()
                                        .w(px(gutter))
                                        .flex_none()
                                        .pr_3()
                                        .text_right()
                                        .text_color(if lit { p.text } else { p.faint })
                                        .child((ix + 1).to_string()),
                                )
                                .child(
                                    div().whitespace_nowrap().child(
                                        StyledText::new(line.text.clone()).with_highlights(line.colours.clone()),
                                    ),
                                ),
                        )
                    })
                    .collect()
            })
            .track_scroll(scroll)
            .flex_1()
            .min_h_0()
            .py_1()
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(12.5))
            .into_any_element()
        }
    }
}

impl From<Found> for Body {
    fn from(found: Found) -> Self {
        match found {
            Found::Lines(lines) => Self::Lines(Rc::new(lines)),
            Found::Picture(image) => Self::Picture(image),
            Found::Nothing(why) => Self::Nothing(why.into()),
        }
    }
}

/// The start of one file, for a list that is walked with the keyboard.
#[derive(Default)]
pub struct Peek {
    file: Option<PointedFile>,
    body: Option<Body>,
    scroll: UniformListScrollHandle,
    load: Option<Task<()>>,
}

impl Peek {
    /// What was shown stays until the next file is read, so that walking a list does not flicker.
    pub fn show(&mut self, file: Option<PointedFile>, state: &Entity<AppState>, cx: &mut Context<Self>) {
        if file == self.file {
            return;
        }
        self.file = file.clone();
        cx.notify();
        let Some(file) = file else {
            (self.body, self.load) = (None, None);
            return;
        };
        let state = state.clone();
        self.load = Some(cx.spawn(async move |this, cx| {
            // Held arrow keys pass over many files that nobody looks at.
            cx.background_executor().timer(PASSING).await;
            let found = cx.update(|cx| find(state.read(cx), &file, cx)).await;
            this.update(cx, |this, cx| {
                this.scroll = UniformListScrollHandle::new();
                this.body = Some(found.into());
                cx.notify();
            })
            .ok();
        }));
    }
}

impl Render for Peek {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = self.body.as_ref().map(|body| shown(body, None, &self.scroll, p, cx));
        v_flex().size_full().overflow_hidden().children(body)
    }
}

impl Render for Look {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let motion = Settings::get(cx).effects.motion;
        let Some(open) = &self.open else { return div().into_any_element() };
        let place = place(open.at, window.viewport_size(), height_of(&open.body));
        let panel = v_flex()
            .id("look")
            .absolute()
            .left(place.0.x)
            .top(place.0.y)
            .w(place.1.width)
            .h(place.1.height)
            .occlude()
            .overflow_hidden()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_color(p.text)
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.over = *over;
                if !this.over && !this.held {
                    this.close(cx);
                }
                cx.notify();
            }))
            .child(self.header(open, p, cx))
            .child(shown(&open.body, open.file.lines, &self.scroll, p, cx));
        if !motion {
            return panel.into_any_element();
        }
        let (top, name) = (place.0.y, SharedString::from(format!("look-{}", open.file.path)));
        panel
            .with_animation(name, Animation::new(Duration::from_millis(110)), move |panel, along| {
                let left = (1.0 - along).powi(3);
                panel.opacity(1.0 - left).top(top + px(8.0 * left))
            })
            .into_any_element()
    }
}

/// For `on_hover` of anything that stands for one file.
pub fn pointing(
    state: &Entity<AppState>,
    file: impl Fn(&AppState) -> Option<PointedFile> + 'static,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let state = state.clone();
    move |over, _, cx| {
        state.update(cx, |state, cx| match file(state) {
            Some(file) if *over => state.point_at_file(Some(file), cx),
            Some(file) if state.pointed_file.as_ref() == Some(&file) => state.point_at_file(None, cx),
            _ => {}
        });
    }
}

/// The path as the project names it.
fn shown_path(file: &PointedFile) -> String {
    let whole = paths::resolve(&file.path, &file.folder);
    paths::within(&whole, &file.folder).unwrap_or(whole)
}

/// Reads a file off the main thread.
fn find(state: &AppState, file: &PointedFile, cx: &App) -> Task<Found> {
    let theme = cx.theme().highlight_theme.clone();
    let demo = state.demo.is_some().then(|| demo_text(state, &file.path));
    let (api, wanted) = (state.api.clone(), file.clone());
    cx.background_spawn(async move {
        match (demo, api) {
            (Some(Some(text)), _) => read_text(&wanted.path, text, &theme),
            (Some(None), _) => Found::Nothing("The demo has no text for this file.".to_owned()),
            (None, Some(api)) => read(&api, &wanted, &theme).await,
            (None, None) => Found::Nothing("Not connected to BanyanCode.".to_owned()),
        }
    })
}

async fn read(api: &Api, file: &PointedFile, theme: &HighlightTheme) -> Found {
    let whole = paths::resolve(&file.path, &file.folder);
    if picture::is_picture(Path::new(&whole))
        && let Some(image) = picture::read(Path::new(&whole))
    {
        return Found::Picture(image);
    }
    let text = match paths::within(&whole, &file.folder) {
        Some(inside) => api.fs_read(&file.folder, &inside).await.map_err(|error| error.to_string()),
        // The service only reads inside the project. An agent may have been elsewhere.
        None => std::fs::read(&whole)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|_| "This file is outside the project and not on this computer.".to_owned()),
    };
    match text {
        Ok(text) => read_text(&file.path, text, theme),
        Err(why) => Found::Nothing(why),
    }
}

fn read_text(path: &str, text: String, theme: &HighlightTheme) -> Found {
    if text.is_empty() {
        return Found::Nothing("This file is empty.".to_owned());
    }
    if text.len() > LARGEST {
        return Found::Nothing("This file is too large to look into here.".to_owned());
    }
    if text.contains('\0') {
        return Found::Nothing("This file is not text.".to_owned());
    }
    Found::Lines(coloured(path, &text, theme))
}

pub fn plain(line: &str) -> Line {
    let kept = line.char_indices().nth(LONGEST).map_or(line, |(at, _)| &line[..at]);
    Line { text: kept.replace('\t', "    ").into(), colours: Vec::new() }
}

/// A text as lines in the colours of its language. A very long text stays plain.
pub fn coloured(path: &str, text: &str, theme: &HighlightTheme) -> Vec<Line> {
    let mut colours = Vec::new();
    if text.len() <= COLOURED {
        let ending = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        let language = match ending.as_str() {
            "mts" | "cts" => "ts",
            "jsx" | "mjs" | "cjs" => "js",
            "htm" | "vue" | "svelte" => "html",
            "bash" | "zsh" => "sh",
            other => other,
        };
        // Working out a language's rules takes far longer than colouring a file with them, and one file's history is
        // coloured many times, so the rules are kept for the next text. Two texts at once need two of them.
        static KEPT: Mutex<Vec<(String, SyntaxHighlighter)>> = Mutex::new(Vec::new());
        const MOST: usize = 12;
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let known = kept.iter().position(|(name, _)| name == language).map(|ix| kept.remove(ix).1);
        drop(kept);
        let mut highlighter = known.unwrap_or_else(|| SyntaxHighlighter::new(language));
        highlighter.update(None, &Rope::from_str(text), None);
        colours = highlighter.styles(&(0..text.len()), theme);
        // What it keeps of the text goes now, and not with the next one.
        highlighter.update(None, &Rope::new(), None);
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= MOST {
            kept.remove(0);
        }
        kept.push((language.to_owned(), highlighter));
    }
    cut(text, &colours)
}

/// Cuts a text and its colours into lines. Tabs become spaces, since they have no width of their own here.
fn cut(text: &str, colours: &[(Range<usize>, HighlightStyle)]) -> Vec<Line> {
    let mut lines = Vec::new();
    let (mut start, mut next) = (0, 0);
    for whole in text.split_inclusive('\n') {
        let line = whole.trim_end_matches(['\n', '\r']);
        let kept = line.char_indices().nth(LONGEST).map_or(line, |(at, _)| &line[..at]);
        let end = start + kept.len();
        // A colour can go on over many lines, so only those that end before this line are done with.
        while colours.get(next).is_some_and(|(range, _)| range.end <= start) {
            next += 1;
        }
        let tabs = |upto: usize| kept.as_bytes()[..upto].iter().filter(|byte| **byte == b'\t').count() * 3;
        let mut runs = Vec::new();
        for (range, style) in colours[next..].iter().take_while(|(range, _)| range.start < end) {
            let (from, to) = (range.start.max(start) - start, range.end.min(end).saturating_sub(start));
            if from < to && *style != HighlightStyle::default() {
                runs.push((from + tabs(from)..to + tabs(to), *style));
            }
        }
        lines.push(Line { text: kept.replace('\t', "    ").into(), colours: runs });
        start += whole.len();
    }
    lines
}

/// What the demo's agents read in this file, or wrote in it.
fn demo_text(state: &AppState, path: &str) -> Option<String> {
    let ids = state.family();
    let transcripts = ids.iter().filter_map(|id| state.store.transcript(id));
    let parts = transcripts.flat_map(|known| known.messages.iter()).filter_map(|message| match &message.body {
        banyan_client::MessageBody::Assistant(assistant) => Some(&assistant.content),
        _ => None,
    });
    let read = parts.flatten().find_map(|part| match part {
        Part::Tool(tool) if ToolKind::of(&tool.name) == ToolKind::Read => {
            let named = tool.state.input()?.get("path")?.as_str()? == path;
            named.then(|| tool.state.text())
        }
        _ => None,
    });
    read.filter(|text| !text.is_empty())
}

fn height_of(body: &Body) -> Pixels {
    match body {
        Body::Lines(lines) => px(HEAD + 12.0 + ROW * lines.len() as f32),
        Body::Nothing(_) => px(120.),
        Body::Loading | Body::Picture(_) => px(f32::MAX),
    }
}

/// Beside the pointer, on the side with more room, and never over it.
fn place(at: Point<Pixels>, window: Size<Pixels>, wanted: Pixels) -> (Point<Pixels>, Size<Pixels>) {
    let right = at.x < window.width / 2.;
    let room = if right { window.width - at.x } else { at.x } - px(GAP + EDGE);
    let width = room.min(px(780.)).max(px(280.)).min(window.width - px(2. * EDGE));
    let height = wanted.min(window.height * 0.62).min(window.height - px(2. * EDGE));
    let x = if right { at.x + px(GAP) } else { at.x - px(GAP) - width };
    let x = x.min(window.width - width - px(EDGE)).max(px(EDGE));
    let y = (at.y - height * 0.35).min(window.height - height - px(EDGE)).max(px(EDGE));
    (Point { x, y }, size(width, height))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{hsla, point};

    use super::*;

    #[test]
    fn colours_follow_their_text_over_lines_and_tabs() {
        let red = HighlightStyle { color: Some(hsla(0., 1., 0.5, 1.)), ..Default::default() };
        let text = "\tlet a = 1;\r\n/* b\n   c */ d\n";
        let comment = text.find("/*").unwrap()..text.find(" d").unwrap();
        let lines = cut(text, &[(1..4, red), (comment, red)]);
        let seen: Vec<(&str, Vec<&str>)> = lines
            .iter()
            .map(|line| (&*line.text, line.colours.iter().map(|(range, _)| &line.text[range.clone()]).collect()))
            .collect();
        assert_eq!(seen, [("    let a = 1;", vec!["let"]), ("/* b", vec!["/* b"]), ("   c */ d", vec!["   c */"])]);
    }

    #[test]
    fn rules_used_before_colour_the_next_text_like_new_ones() {
        let theme = HighlightTheme::default_dark();
        let long = "export const a = `b ${c}`\n/* over\nlines */\n".repeat(40);
        // The last two leave something open, which must not reach into the text after them.
        for text in [&*long, "const a = 1\n", "", "/* never closed", "let b = `open", "type A = { b: string }\n"] {
            let mut fresh = SyntaxHighlighter::new("ts");
            fresh.update(None, &Rope::from_str(text), None);
            let expected = cut(text, &fresh.styles(&(0..text.len()), &*theme));
            let seen = coloured("a.ts", text, &theme);
            assert_eq!(seen.len(), expected.len());
            for (seen, expected) in seen.iter().zip(&expected) {
                assert_eq!(seen.colours, expected.colours, "{text}");
            }
        }
    }

    #[test]
    fn an_endless_line_is_cut_at_a_whole_character() {
        let lines = cut(&"é".repeat(5000), &[]);
        assert_eq!(lines[0].text.chars().count(), LONGEST);
    }

    #[test]
    fn code_is_coloured_and_other_files_say_what_they_are() {
        let theme = HighlightTheme::default_dark();
        let Found::Lines(lines) = read_text("src/a.ts", "export const a = 1\n".into(), &theme) else { panic!() };
        assert!(!lines[0].colours.is_empty());
        for (text, why) in [("", "empty"), ("PK\0\0", "not text"), (&*"x".repeat(LARGEST + 1), "too large")] {
            let Found::Nothing(said) = read_text("a.bin", text.into(), &theme) else { panic!("{why}") };
            assert!(said.contains(why), "{said}");
        }
    }

    #[test]
    fn the_panel_stays_in_the_window_and_off_the_pointer() {
        for (width, height) in [(1440., 900.), (640., 480.), (3000., 1000.)] {
            let window = size(px(width), px(height));
            for at in [(0., 0.), (width * 0.3, height * 0.5), (width * 0.8, height * 0.98)] {
                let at = point(px(at.0), px(at.1));
                let (corner, panel) = place(at, window, px(5000.));
                assert!(corner.x >= px(0.) && corner.y >= px(0.));
                assert!(corner.x + panel.width <= window.width && corner.y + panel.height <= window.height);
                assert!(at.x < corner.x || at.x > corner.x + panel.width, "{at:?} is under the panel");
            }
        }
    }
}

// Needs the toolkit's headless windows, which come with the driver feature.
#[cfg(all(test, feature = "driver"))]
mod window_tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::state::Source;

    #[gpui_kit::test]
    fn alt_opens_the_file_under_the_pointer_and_letting_go_closes_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::load(cx);
        });
        let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo(None), cx)));
        let (look, cx) = cx.add_window_view(|window, cx| Look::new(state.clone(), window, cx));
        let hold = |cx: &mut gpui_kit::VisualTestContext, keys: Modifiers| {
            cx.simulate_modifiers_change(keys);
            cx.update(|window, cx| look.update(cx, |look, cx| look.follow(keys, window, cx)));
        };
        let point = |cx: &mut gpui_kit::VisualTestContext, path: Option<&str>| {
            let file = path.map(|path| PointedFile { folder: String::new(), path: path.to_owned(), lines: None });
            state.update(cx, |state, cx| state.point_at_file(file, cx));
            cx.run_until_parked();
        };
        let shown = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| look.read(cx).open.as_ref().map(|open| open.file.path.clone()))
        };

        point(cx, Some("src/a.ts"));
        assert_eq!(shown(cx), None, "pointing alone opens nothing");
        hold(cx, Modifiers::alt());
        assert_eq!(shown(cx).as_deref(), Some("src/a.ts"));
        point(cx, Some("src/b.ts"));
        assert_eq!(shown(cx).as_deref(), Some("src/b.ts"), "it follows the pointer");
        point(cx, None);
        assert_eq!(shown(cx).as_deref(), Some("src/b.ts"), "and stays on the way to the panel");
        hold(cx, Modifiers::none());
        assert_eq!(shown(cx), None);

        // Alt with another key is a shortcut, not a look.
        point(cx, Some("src/a.ts"));
        hold(cx, Modifiers { shift: true, ..Modifiers::alt() });
        assert_eq!(shown(cx), None);
        // The pointer on the panel keeps it open without alt, until it leaves.
        let panel = |cx: &mut gpui_kit::VisualTestContext| {
            hold(cx, Modifiers::none());
            hold(cx, Modifiers::alt());
            let at = cx.update(|window, cx| {
                let (corner, panel) = place(window.mouse_position(), window.viewport_size(), px(120.));
                look.update(cx, |_, cx| cx.notify());
                corner + gpui_kit::point(panel.width * 0.5, panel.height * 0.5)
            });
            cx.run_until_parked();
            cx.simulate_mouse_move(at, None, Modifiers::alt());
            hold(cx, Modifiers::none());
        };
        panel(cx);
        assert_eq!(shown(cx).as_deref(), Some("src/a.ts"));
        cx.simulate_mouse_move(gpui_kit::point(px(1.), px(1.)), None, Modifiers::none());
        assert_eq!(shown(cx), None);
        panel(cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(cx), None);
    }

    #[gpui_kit::test]
    fn a_list_shows_the_file_it_stops_at(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::load(cx);
        });
        let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo(None), cx)));
        let peek = cx.update(|cx| cx.new(|_| Peek::default()));
        let file = |path: &str| Some(PointedFile { folder: String::new(), path: path.to_owned(), lines: None });
        let show = |cx: &mut TestAppContext, file| {
            cx.update(|cx| peek.update(cx, |peek, cx| peek.show(file, &state, cx)));
        };
        let is_read = |cx: &mut TestAppContext| cx.update(|cx| peek.read(cx).body.is_some());

        show(cx, file("src/a.ts"));
        cx.run_until_parked();
        assert!(!is_read(cx), "a file that is only passed is not read");
        show(cx, file("src/b.ts"));
        cx.executor().advance_clock(PASSING);
        cx.run_until_parked();
        assert!(is_read(cx));
        assert_eq!(cx.update(|cx| peek.read(cx).file.clone()), file("src/b.ts"));
        show(cx, None);
        assert!(!is_read(cx));
    }
}
