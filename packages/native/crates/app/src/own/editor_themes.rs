//! Brings a colour theme from another editor or terminal: reads it, works out what is missing,
//! repairs what could not be read, and shows the result before anything is saved.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, ExternalPaths, FocusHandle, Focusable, FontWeight, Hsla, PathPromptOptions,
    SharedString, Subscription, Window, div, px,
};

use crate::own::editor_formats::{Found, read};
use crate::own::tint::{oklab, readable, relight};
use crate::own::{Command, Feature, trial};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::{self, Palette, ROLES, SCHEMES};

pub const FEATURE: Feature = Feature {
    key: "editor-themes",
    name: "Editor themes",
    line: "Bring a colour theme from VS Code, iTerm2, Windows Terminal, Alacritty, Ghostty, Kitty or base16.",
    commands: &[Command { id: "editor-themes.open", label: "Bring a theme from another editor", run: open }],
    open: Some(open),
    ..Feature::EMPTY
};

const SOURCES: [(&str, &str); 6] = [
    ("VS Code", "The theme's .json file, in the themes folder of its extension."),
    ("Windows Terminal", "One scheme, or the whole settings.json."),
    ("iTerm2", "An .itermcolors file. Files with a dark and a light set fill both."),
    ("Alacritty", "The .toml file with the colours."),
    ("Ghostty and Kitty", "A theme file, or the part of your settings with the colours."),
    ("base16 and base24", "The scheme's .yaml file."),
];

/// Theme files are small. Anything larger is some other file.
const LARGEST: u64 = 4 * 1024 * 1024;

/// A palette built from a file, and what had to be done to it.
#[derive(Clone)]
struct Made {
    palette: Palette,
    /// Role, colour in the file, colour used instead.
    changed: Vec<(&'static str, Hsla, Hsla)>,
    /// Main colours the file does not have.
    missing: usize,
}

/// The marks a theme should bring, with the place of each in a built-in scheme.
const MAIN: [&str; 9] = ["text", "accent", "leaf", "lime", "sky", "violet", "amber", "coral", "bark"];

fn make(found: &Found) -> Made {
    let dark = found.dark();
    let (bg, spare) = (found.bg, SCHEMES[0].palette(dark));
    let own = |role: &str| found.roles.get(role).copied();
    let mut changed = Vec::new();
    let mut fix = |role: &'static str, color: Hsla, surfaces: &[Hsla], min: f32| {
        let fixed = readable(color, surfaces, min);
        if own(role).is_some() && theme::to_hex(fixed) != theme::to_hex(color) {
            changed.push((role, color, fixed));
        }
        fixed
    };
    let text = fix("text", own("text").unwrap_or(spare.text), &[bg], 7.0);
    // Selected rows in a strong colour, or in none, would hide the text or the row.
    let close = |role: &str, least: f32, most: f32| {
        own(role).filter(|color| {
            let step = theme::contrast(*color, bg);
            (least..=most).contains(&step) && theme::contrast(text, *color) >= 4.5
        })
    };
    let mut colors = [bg; 10];
    colors[1] = text;
    for (slot, role) in colors[2..].iter_mut().zip(&MAIN[1..]) {
        *slot = own(role).or_else(|| spare.get(role)).unwrap_or(text);
    }
    let first = trial::derive(colors, dark, false, (0.16, 0.18));
    let raised = close("raised", 1.0, 1.35).unwrap_or(first.raised);
    let lifted = close("lifted", 1.05, 1.9).unwrap_or(first.lifted);
    for (slot, role) in colors[2..].iter_mut().zip(&MAIN[1..]) {
        *slot = fix(role, *slot, &[bg, raised], 4.5);
    }
    let mut palette = trial::derive(colors, dark, false, (0.16, 0.18));
    let surfaces = [bg, raised, lifted];
    palette.raised = raised;
    palette.lifted = lifted;
    palette.muted = fix("muted", own("muted").unwrap_or(palette.muted), &surfaces, 4.5);
    palette.faint = fix("faint", own("faint").unwrap_or(palette.faint), &surfaces, 4.5);
    palette.moss = fix("moss", own("moss").unwrap_or(palette.moss), &surfaces, 3.0);
    palette.line = close("line", 1.05, 3.0).unwrap_or(palette.line);
    palette.line_strong = close("line_strong", 1.2, 4.5).unwrap_or(palette.line_strong);
    palette.added = close("added", 1.03, 4.0).unwrap_or(palette.added);
    palette.removed = close("removed", 1.03, 4.0).unwrap_or(palette.removed);
    let missing = MAIN.iter().filter(|role| own(role).is_none()).count();
    Made { palette, changed, missing }
}

/// The other mode of a palette: the same hues on a window at the other end.
fn turned(p: &Palette) -> Palette {
    let dark = !p.dark;
    let (window, text, mark) = if dark { (0.20, 0.92, 0.78) } else { (0.975, 0.25, 0.50) };
    let bg = relight(p.bg, window, if dark { 0.03 } else { 0.012 });
    let text = readable(relight(p.text, text, 0.03), &[bg], 7.0);
    let raised = trial::derive([text; 10], dark, false, (0.0, 0.0));
    let surface = crate::paint::mix(bg, raised.text, 0.075);
    let marks = [p.accent, p.leaf, p.lime, p.sky, p.violet, p.amber, p.coral, p.bark].map(|color| {
        // A button in the colour of the text stays that way.
        if color == p.text || oklab(color)[1].hypot(oklab(color)[2]) < 0.02 {
            return text;
        }
        readable(relight(color, mark, 0.16), &[bg, surface], 4.5)
    });
    let mut colors = [bg; 10];
    colors[1] = text;
    colors[2..].copy_from_slice(&marks);
    trial::derive(colors, dark, false, (0.16, 0.18))
}

fn label(role: &str) -> &'static str {
    ROLES.iter().find(|(key, _)| *key == role).map_or("Colour", |(_, label)| label)
}

/// One mode that came from a file.
#[derive(Clone)]
struct Side {
    made: Made,
    format: &'static str,
}

struct Import {
    name: Entity<InputState>,
    dark: Option<Side>,
    light: Option<Side>,
    /// Themes to choose from, when a file has several.
    several: Vec<Found>,
    chosen: usize,
    problem: Option<SharedString>,
    done: Option<SharedString>,
    trying: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

pub fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Import::new(window, cx));
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(620.));
        dialog
            .title("Bring a theme from another editor")
            .w((size.width - px(48.)).min(px(860.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .on_close(|_, window, cx| trial::show(None, window, cx))
            .child(div().h(height).child(view.clone()))
    });
    // The dialog takes focus as it opens, so the paste shortcut is ready only afterwards.
    window.defer(cx, move |window, cx| focus.focus(window, cx));
}

impl Import {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let subscriptions = vec![
            cx.subscribe(&name, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            // Another dialog can replace this one without closing it first.
            cx.on_release_in(window, |_, window, cx| trial::show(None, window, cx)),
        ];
        Self {
            name,
            dark: None,
            light: None,
            several: Vec::new(),
            chosen: 0,
            problem: None,
            done: None,
            trying: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return self.refuse("The clipboard is empty.", cx) };
        let text = item.text().unwrap_or_default();
        self.take(&text, "", window, cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Read".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            this.update_in(cx, |this, window, cx| this.load(paths, window, cx)).ok();
        })
        .detach();
    }

    /// Reads files in the background, so a slow disk does not hold the window up.
    fn load(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let texts = cx.background_executor().spawn(async move {
            // A theme has two modes, so more than two files at once cannot all be used.
            paths.iter().take(2).map(|path| (stem(path), text_of(path))).collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let texts = texts.await;
            this.update_in(cx, |this, window, cx| {
                for (name, text) in texts {
                    match text {
                        Ok(text) => this.take(&text, &name, window, cx),
                        Err(problem) => this.refuse(problem, cx),
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn refuse(&mut self, problem: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.problem = Some(problem.into());
        self.done = None;
        cx.notify();
    }

    fn take(&mut self, text: &str, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut found = match read(text) {
            Ok(found) => found,
            Err(problem) => return self.refuse(problem, cx),
        };
        for theme in found.iter_mut().filter(|theme| theme.name.is_empty()) {
            file.clone_into(&mut theme.name);
        }
        self.problem = None;
        self.done = None;
        // Two modes of one theme belong together; other sets are separate themes to choose from.
        let pair = found.len() == 2 && found[0].name == found[1].name && found[0].dark() != found[1].dark();
        if pair {
            self.several.clear();
            for theme in &found {
                self.put(theme, window, cx);
            }
            return;
        }
        self.chosen = 0;
        self.put(&found[0], window, cx);
        self.several = if found.len() > 1 { found } else { Vec::new() };
    }

    fn put(&mut self, found: &Found, window: &mut Window, cx: &mut Context<Self>) {
        let side = Some(Side { made: make(found), format: found.format });
        if found.dark() {
            self.dark = side;
        } else {
            self.light = side;
        }
        let typed = self.name.read(cx).value().trim().is_empty();
        if typed || !self.several.is_empty() {
            let name = if found.name.trim().is_empty() { "Imported" } else { found.name.trim() };
            let name: String = name.chars().take(60).collect();
            self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        self.sync(window, cx);
    }

    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.several.get(ix).cloned() else { return };
        self.chosen = ix;
        self.done = None;
        (self.dark, self.light) = (None, None);
        self.put(&found, window, cx);
    }

    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.dark, self.light, self.problem, self.done) = (None, None, None, None);
        self.several.clear();
        self.trying = false;
        self.name.update(cx, |input, cx| input.set_value("", window, cx));
        self.focus.focus(window, cx);
        self.sync(window, cx);
    }

    /// Dark, then light. A mode without a file is worked out from the other one.
    fn palettes(&self) -> Option<[Palette; 2]> {
        let [dark, light] = [&self.dark, &self.light].map(|side| side.as_ref().map(|side| side.made.palette));
        let dark = dark.or_else(|| light.map(|light| turned(&light)))?;
        Some([dark, light.unwrap_or_else(|| turned(&dark))])
    }

    /// Brings the scheme on trial up to date with what is loaded.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_trial = self.palettes().filter(|_| self.trying).map(|[dark, light]| {
            let mode = match (&self.dark, &self.light) {
                (Some(_), None) => true,
                (None, Some(_)) => false,
                _ => Palette::of(cx).dark,
            };
            (trial::scheme("On trial", &dark, &light), mode)
        });
        trial::show(on_trial, window, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some([dark, light]) = self.palettes() else { return };
        let typed = self.name.read(cx).value().trim().to_owned();
        let name = if typed.is_empty() { "Imported".to_owned() } else { typed };
        let mut edits = None;
        Settings::change(cx, |s| edits = trial::keep(s, trial::scheme(&name, &dark, &light)));
        self.trying = false;
        self.sync(window, cx);
        let settings = Settings::get(cx);
        let name =
            settings.custom_schemes.iter().find(|own| own.id() == settings.scheme).map_or(name, |own| own.name.clone());
        self.done = Some(match edits {
            Some(edits) => format!("\"{name}\" is in use. The colours you had edited are saved as \"{edits}\".").into(),
            None => format!("\"{name}\" is in use. You find it in Settings, Appearance.").into(),
        });
        cx.notify();
    }

    fn buttons(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap_2()
            .flex_none()
            .child(
                Button::new("theme-file")
                    .small()
                    .label("Open a file")
                    .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
            )
            .child(
                Button::new("theme-paste")
                    .small()
                    .label("Paste")
                    .tooltip("Read the theme from the clipboard")
                    .on_click(cx.listener(|this, _, window, cx| this.paste(window, cx))),
            )
    }

    fn empty(&self, p: Palette) -> Div {
        v_flex()
            .gap_3()
            .child(small(
                "Copy the text of a theme and paste it here, open its file, or drop the file on this window.",
                p,
            ))
            .child(v_flex().border_t_1().border_color(p.line).children(SOURCES.map(|(name, line)| {
                h_flex()
                    .gap_3()
                    .items_start()
                    .py_2()
                    .border_b_1()
                    .border_color(p.line)
                    .text_sm()
                    .child(div().w(px(150.)).flex_none().child(name))
                    .child(div().flex_1().min_w_0().text_color(p.muted).child(line))
            })))
    }

    fn side(&self, dark: bool, palette: Palette, p: Palette, cx: &App) -> Div {
        let side = if dark { &self.dark } else { &self.light };
        let (mode, other) = if dark { ("Dark", "light") } else { ("Light", "dark") };
        let from = match side {
            Some(side) => format!("From the {}", side.format),
            None => format!("Worked out from the {other} one"),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(div().font_weight(FontWeight::MEDIUM).child(mode))
                    .child(div().min_w_0().truncate().text_color(p.muted).child(from)),
            )
            .child(trial::sample(palette, 140., cx))
            .children(side.as_ref().map(|side| repairs(&side.made, dark, p)))
            .when(side.is_none(), |column| {
                column.child(small(
                    format!("Same hues, new lightness. If the theme has a {} file, open it too.", mode.to_lowercase()),
                    p,
                ))
            })
    }

    fn choices(&self, cx: &mut Context<Self>) -> Div {
        h_flex().gap_1().flex_wrap().children(self.several.iter().take(40).enumerate().map(|(ix, found)| {
            let name = if found.name.is_empty() { format!("Theme {}", ix + 1) } else { found.name.clone() };
            let button = Button::new(("theme-choice", ix))
                .xsmall()
                .label(name)
                .selected(self.chosen == ix)
                .on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)));
            if self.chosen == ix { button } else { button.ghost() }
        }))
    }

    fn result(&self, [dark, light]: [Palette; 2], p: Palette, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap_4()
            .when(!self.several.is_empty(), |body| {
                body.child(
                    v_flex()
                        .gap_1()
                        .child(small(format!("This file has {} themes. Choose one.", self.several.len()), p))
                        .child(self.choices(cx)),
                )
            })
            .child(
                h_flex()
                    .items_start()
                    .gap_5()
                    .child(self.side(true, dark, p, cx))
                    .child(self.side(false, light, p, cx)),
            )
    }
}

/// What was changed in one mode, in words and as pairs of colours.
fn repairs(made: &Made, dark: bool, p: Palette) -> Div {
    let count = made.changed.len();
    let line = match count {
        0 => "Every colour from the file is used as it is.".to_owned(),
        1 => "1 colour was changed so it can be read.".to_owned(),
        _ => format!("{count} colours were changed so they can be read."),
    };
    let missing = match made.missing {
        0 => None,
        1 => Some("1 colour is not in the file. A neutral one stands in.".to_owned()),
        n => Some(format!("{n} colours are not in the file. Neutral ones stand in.")),
    };
    let swatch = |color: Hsla| div().size(px(12.)).rounded(px(3.)).border_1().border_color(p.line_strong).bg(color);
    v_flex().gap_1().child(small(line, p)).children(missing.map(|line| small(line, p))).child(
        v_flex().id(SharedString::from(format!("repairs-{dark}"))).children(made.changed.iter().map(
            |(role, before, after)| {
                h_flex()
                    .gap_2()
                    .h(px(22.))
                    .text_sm()
                    .child(swatch(*before))
                    .child(div().text_color(p.faint).child("to"))
                    .child(swatch(*after))
                    .child(div().min_w_0().truncate().child(label(role)))
                    .child(div().flex_1())
                    .child(div().flex_none().text_xs().text_color(p.faint).child(format!(
                        "{} to {}",
                        theme::to_hex(*before),
                        theme::to_hex(*after)
                    )))
            },
        )),
    )
}

fn small(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn text_of(path: &Path) -> Result<String, String> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let size = std::fs::metadata(path).map(|file| file.len()).unwrap_or(0);
    if size > LARGEST {
        return Err(format!("{name} is too large to be a theme."));
    }
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) => Err(format!("{name} could not be opened: {error}.")),
    }
}

impl Render for Import {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let palettes = self.palettes();
        let loaded = palettes.is_some();
        let body: AnyElement = match palettes {
            Some(palettes) => self.result(palettes, p, cx).into_any_element(),
            None => self.empty(p).into_any_element(),
        };
        let trying = self.trying;
        v_flex()
            .size_full()
            .pt_2()
            .gap_3()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                // The name field has its own paste.
                if event.keystroke.modifiers.secondary(cx)
                    && event.keystroke.key == "v"
                    && !this.name.focus_handle(cx).is_focused(window)
                {
                    cx.stop_propagation();
                    this.paste(window, cx);
                }
            }))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(p.lifted))
            .on_drop(
                cx.listener(|this, paths: &ExternalPaths, window, cx| this.load(paths.paths().to_vec(), window, cx)),
            )
            .child(h_flex().gap_3().child(self.buttons(cx)).child(div().flex_1()).when(loaded, |row| {
                row.child(
                    Button::new("theme-reset")
                        .ghost()
                        .small()
                        .label("Start over")
                        .on_click(cx.listener(|this, _, window, cx| this.start_over(window, cx))),
                )
            }))
            .children(self.problem.clone().map(|problem| div().text_sm().text_color(p.coral).child(problem)))
            .child(div().id("theme-body").flex_1().min_h_0().overflow_y_scroll().child(body))
            .children(self.done.clone().map(|done| small(done, p)))
            .when(loaded, |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .pt_3()
                        .border_t_1()
                        .border_color(p.line)
                        .child(div().w(px(220.)).child(Input::new(&self.name).small()))
                        .child(div().flex_1())
                        .child(
                            Button::new("theme-try")
                                .small()
                                .label(if trying { "Put my colours back" } else { "Try it in the window" })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.trying = !this.trying;
                                    this.sync(window, cx);
                                })),
                        )
                        .child(
                            Button::new("theme-save")
                                .primary()
                                .small()
                                .label("Save and use")
                                .disabled(self.done.is_some())
                                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Found {
        read(text).unwrap().remove(0)
    }

    fn readable_everywhere(p: &Palette) {
        // As the app paints it: through whole bytes.
        let whole = |color: Hsla| theme::parse_hex(&theme::to_hex(color)).unwrap();
        for surface in [p.bg, p.raised, p.lifted] {
            for color in [p.text, p.muted, p.faint] {
                assert!(theme::contrast(whole(color), whole(surface)) >= 4.49);
            }
        }
        for color in [p.accent, p.leaf, p.lime, p.sky, p.violet, p.amber, p.coral, p.bark] {
            assert!(theme::contrast(whole(color), whole(p.bg)) >= 4.49, "{}", theme::to_hex(color));
        }
        for surface in [p.added, p.removed] {
            assert!(theme::contrast(whole(p.text), whole(surface)) >= 4.49);
        }
    }

    const DIM: &str = r##"{"colors":{"editor.background":"#101418","editor.foreground":"#d8dee6",
        "list.activeSelectionBackground":"#2060ff","button.background":"#203050","terminal.ansiGreen":"#77bb77"},
        "tokenColors":[{"scope":"comment","settings":{"foreground":"#303840"}}]}"##;

    #[test]
    fn weak_colours_are_repaired_and_counted() {
        let made = make(&found(DIM));
        let roles: Vec<_> = made.changed.iter().map(|(role, ..)| *role).collect();
        assert_eq!(roles, ["accent", "faint"]);
        assert_eq!(made.missing, 6);
        assert_eq!(theme::to_hex(made.palette.leaf), "#77bb77");
        assert!(theme::contrast(made.palette.lifted, made.palette.bg) < 1.9);
        readable_everywhere(&made.palette);
    }

    #[test]
    fn a_good_theme_is_left_alone() {
        let scheme = r##"{"name":"Fine","background":"#101418","foreground":"#e0e4e8","black":"#101418",
            "red":"#ee8877","green":"#88cc88","yellow":"#ddbb66","blue":"#88bbff","purple":"#bbaaee","cyan":"#88ccdd"}"##;
        let made = make(&found(scheme));
        assert!(made.changed.is_empty());
        assert_eq!(made.missing, 0);
        assert_eq!(theme::to_hex(made.palette.coral), "#ee8877");
        readable_everywhere(&made.palette);
    }

    #[test]
    fn the_other_mode_is_readable_and_keeps_the_hues() {
        for text in [DIM, "background = fdf6ea\nforeground = 332211\npalette = 1=#aa3322\npalette = 4=#2255aa"] {
            let made = make(&found(text));
            readable_everywhere(&made.palette);
            let other = turned(&made.palette);
            assert_ne!(other.dark, made.palette.dark);
            assert_eq!(oklab(other.bg)[0] < 0.5, other.dark);
            readable_everywhere(&other);
            let hue = |color: Hsla| {
                let [_, a, b] = oklab(color);
                b.atan2(a)
            };
            let turn = (hue(other.coral) - hue(made.palette.coral)).abs();
            assert!(turn < 0.12, "{turn}");
        }
    }

    #[test]
    fn hopeless_themes_still_become_readable() {
        for text in [
            "background = 808080\nforeground = 808080\npalette = 1=#808080",
            "background = ffff00\nforeground = ffffff\npalette = 2=#ffff00",
            "background = 000000",
        ] {
            let made = make(&found(text));
            assert!(theme::contrast(made.palette.text, made.palette.bg) >= 4.5, "{text}");
            assert!(theme::contrast(made.palette.coral, made.palette.bg) >= 4.4, "{text}");
        }
    }
}
