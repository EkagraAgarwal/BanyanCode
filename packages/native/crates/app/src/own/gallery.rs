//! A gallery of extra colour schemes to browse, try in the whole window and keep.

use std::sync::LazyLock;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, FontWeight, Hsla, KeyDownEvent, ScrollHandle, SharedString, Stateful,
    Subscription, Window, div, px, rgb,
};

use crate::own::gallery_data::{ENTRIES, Entry, Kind};
use crate::own::tint::{Vision, distance, see};
use crate::own::{Command, Feature, trial};
use crate::settings::{CustomScheme, Settings};
use crate::state::AppState;
use crate::theme::{self, Palette};

pub const FEATURE: Feature = Feature {
    key: "scheme-gallery",
    name: "Scheme gallery",
    line: "24 more colour schemes: neutral, colourful, high contrast and colour-blind safe. Try one before you keep it.",
    commands: &[Command { id: "gallery.open", label: "Open the scheme gallery", run: open }],
    open: Some(open),
    ..Feature::EMPTY
};

const KINDS: [(Option<Kind>, &str); 5] = [
    (None, "All"),
    (Some(Kind::Neutral), "Neutral"),
    (Some(Kind::Colourful), "Colourful"),
    (Some(Kind::HighContrast), "High contrast"),
    (Some(Kind::Safe), "Colour-blind safe"),
];

type Apart = fn(&Palette) -> [Hsla; 2];

/// Statuses that mean opposite things or stand next to each other, so they must not be mixed up.
const APART: [(&str, Apart); 4] = [
    ("Edits and errors", |p| [p.leaf, p.coral]),
    ("Active and needs you", |p| [p.lime, p.amber]),
    ("Reading and web", |p| [p.sky, p.violet]),
    ("Needs you and errors", |p| [p.amber, p.coral]),
];

/// Two marks at least this far apart are told apart at a glance.
const CLEAR: f32 = 0.08;

const CARD: f32 = 214.;
const GAP: f32 = 10.;
const DETAIL: f32 = 248.;

/// Dark first, then light, in the order of [`ENTRIES`].
static PALETTES: LazyLock<Vec<[Palette; 2]>> =
    LazyLock::new(|| ENTRIES.iter().map(|entry| [entry.palette(true), entry.palette(false)]).collect());

impl Entry {
    fn palette(&self, dark: bool) -> Palette {
        let colors = if dark { self.dark } else { self.light }.map(|hex| Hsla::from(rgb(hex)));
        // Dark and light tints of different strength keep the two kinds of lines apart by lightness.
        let tint = match (self.kind, dark) {
            (Kind::Safe, true) => (0.26, 0.17),
            (Kind::Safe, false) => (0.12, 0.32),
            _ => (0.16, 0.18),
        };
        trial::derive(colors, dark, self.kind == Kind::HighContrast, tint)
    }

    fn matches(&self, kind: Option<Kind>, query: &str) -> bool {
        let label = KINDS.iter().find(|(other, _)| *other == Some(self.kind)).map_or("", |(_, label)| label);
        let sight = Vision::ALL.iter().filter(|(vision, ..)| self.safe.contains(vision)).map(|(_, name, _)| *name);
        let text = sight.fold(format!("{} {} {label}", self.name, self.line), |text, name| text + " " + name);
        let text = text.to_lowercase();
        kind.is_none_or(|kind| kind == self.kind)
            && query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

fn scheme(ix: usize) -> CustomScheme {
    let [dark, light] = &PALETTES[ix];
    trial::scheme(ENTRIES[ix].name, dark, light)
}

/// The same palette as somebody with another kind of sight sees it.
fn seen(p: Palette, vision: Vision) -> Palette {
    let see = |color| see(color, vision);
    Palette {
        dark: p.dark,
        corners: p.corners,
        bg: see(p.bg),
        raised: see(p.raised),
        lifted: see(p.lifted),
        line: see(p.line),
        line_strong: see(p.line_strong),
        text: see(p.text),
        muted: see(p.muted),
        faint: see(p.faint),
        accent: see(p.accent),
        leaf: see(p.leaf),
        lime: see(p.lime),
        moss: see(p.moss),
        sky: see(p.sky),
        sky_light: see(p.sky_light),
        violet: see(p.violet),
        amber: see(p.amber),
        coral: see(p.coral),
        bark: see(p.bark),
        wood: see(p.wood),
        foliage: see(p.foliage),
        grass: see(p.grass),
        soil: see(p.soil),
        added: see(p.added),
        removed: see(p.removed),
    }
}

/// Whether a pair of statuses stays apart for somebody with this kind of sight.
fn apart(pair: [Hsla; 2], vision: Vision) -> bool {
    distance(see(pair[0], vision), see(pair[1], vision)) >= CLEAR
}

struct Gallery {
    search: Entity<InputState>,
    kind: Option<Kind>,
    vision: Vision,
    /// The mode of the cards and of the scheme on trial, until the gallery closes.
    dark: bool,
    /// Entries that pass the search and the filter.
    shown: Vec<usize>,
    selected: Option<usize>,
    columns: usize,
    note: Option<SharedString>,
    list: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

pub fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Gallery::new(window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(120.)).clamp(px(320.), px(760.));
        dialog
            .title("Scheme gallery")
            .w((size.width - px(48.)).min(px(1190.)))
            .margin_top(((size.height - height - px(80.)) / 2.).max(px(12.)))
            .on_close(|_, window, cx| trial::show(None, window, cx))
            .child(div().h(height).child(view.clone()))
    });
}

impl Gallery {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search schemes"));
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter(cx);
                }
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            // Another dialog can replace this one without closing it first.
            cx.on_release_in(window, |_, window, cx| trial::show(None, window, cx)),
        ];
        Self {
            search,
            kind: None,
            vision: Vision::Full,
            dark: Palette::of(cx).dark,
            shown: (0..ENTRIES.len()).collect(),
            selected: None,
            columns: 1,
            note: None,
            list: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        self.shown = (0..ENTRIES.len()).filter(|&ix| ENTRIES[ix].matches(self.kind, &query)).collect();
        cx.notify();
    }

    fn try_out(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(ix);
        self.note = None;
        if let Some(at) = self.shown.iter().position(|&shown| shown == ix) {
            self.scroll.scroll_to_item(at / self.columns);
        }
        trial::show(Some((scheme(ix), self.dark)), window, cx);
        cx.notify();
    }

    fn show_mode(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dark = dark;
        if let Some(ix) = self.selected {
            trial::show(Some((scheme(ix), dark)), window, cx);
        }
        cx.notify();
    }

    fn put_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        trial::show(None, window, cx);
        self.dark = Palette::of(cx).dark;
        cx.notify();
    }

    fn take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        let mut saved = None;
        Settings::change(cx, |s| saved = trial::keep(s, scheme(ix)));
        self.note = Some(match saved {
            Some(name) => format!("In use. The colours you had edited are saved as \"{name}\".").into(),
            None => "In use. It is also in Settings, Appearance.".into(),
        });
        // The mode is only borrowed for the trial, so the scheme stays on trial until the gallery closes.
        trial::show(Some((scheme(ix), self.dark)), window, cx);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "enter" && self.selected.is_some() {
            cx.stop_propagation();
            return self.take(window, cx);
        }
        let at = self.selected.and_then(|ix| self.shown.iter().position(|&shown| shown == ix));
        let Some(next) = step(at, key, self.columns, self.shown.len()) else { return };
        cx.stop_propagation();
        self.try_out(self.shown[next], window, cx);
    }

    fn card(&self, ix: usize, width: f32, in_use: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let entry = &ENTRIES[ix];
        let colors = seen(PALETTES[ix][usize::from(!self.dark)], self.vision);
        let selected = self.selected == Some(ix);
        v_flex()
            .id(SharedString::from(format!("gallery-{}", entry.id)))
            .role(gpui_kit::Role::Button)
            .aria_label(entry.name)
            .w(px(width))
            .flex_none()
            .p(px(5.))
            .gap(px(5.))
            .rounded(p.corners.large)
            .border_1()
            .border_color(if selected { p.lime } else { p.line })
            .when(selected, |card| card.bg(p.lifted))
            .cursor_pointer()
            .hover(|card| card.border_color(if selected { p.lime } else { p.faint }))
            .child(trial::sample(colors, 122., cx))
            .child(
                h_flex()
                    .px_1()
                    .gap_2()
                    .justify_between()
                    .child(div().min_w_0().truncate().text_sm().child(entry.name))
                    .when(in_use, |row| row.child(div().flex_none().text_xs().text_color(p.muted).child("In use"))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.list.focus(window, cx);
                this.try_out(ix, window, cx);
            }))
    }

    fn detail(&self, in_use: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let pane = v_flex()
            .id("gallery-detail")
            .w(px(DETAIL))
            .flex_none()
            .h_full()
            .pl_4()
            .gap_3()
            .border_l_1()
            .border_color(p.line)
            .overflow_y_scroll();
        let Some(ix) = self.selected else {
            return pane.child(heading("Pick a scheme")).child(small(
                "Click a scheme to see the whole app in it. Nothing is saved until you choose Use this scheme.",
                p,
            ));
        };
        let entry = &ENTRIES[ix];
        let colors = &PALETTES[ix][usize::from(!self.dark)];
        let marks = [colors.leaf, colors.lime, colors.sky, colors.violet, colors.amber, colors.coral, colors.bark];
        let weakest = |colors: &[Hsla]| {
            colors.iter().map(|color| theme::contrast(*color, colors_under(self, ix))).fold(f32::INFINITY, f32::min)
        };
        let figure = |label: &'static str, ratio: f32| {
            h_flex()
                .justify_between()
                .text_sm()
                .child(div().text_color(p.muted).child(label))
                .child(format!("{:.1} to 1", (ratio * 10.0).floor() / 10.0))
        };
        let sight = Vision::ALL.map(|(vision, name, line)| {
            let lost: Vec<&str> =
                APART.iter().filter(|(_, pair)| !apart(pair(colors), vision)).map(|(name, _)| *name).collect();
            let swatches = APART.map(|(_, pair)| {
                h_flex().children(pair(colors).map(|color| div().w(px(9.)).h(px(12.)).bg(see(color, vision))))
            });
            let told: SharedString = if lost.is_empty() {
                format!("{line}. Every pair stays apart.").into()
            } else {
                format!("{line}. Close to each other: {}.", lost.join(", ").to_lowercase()).into()
            };
            h_flex()
                .id(name)
                .justify_between()
                .gap_2()
                .text_sm()
                .child(div().text_color(if lost.is_empty() { p.text } else { p.faint }).child(name))
                .child(h_flex().gap(px(5.)).children(swatches))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(told.clone()).build(window, cx))
        });
        let away = Settings::get(cx);
        let edited = !away.dark_colors.is_empty() || !away.light_colors.is_empty();
        pane.child(v_flex().gap_1().child(heading(entry.name)).child(small(entry.line, p)))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Button::new("gallery-use")
                            .primary()
                            .small()
                            .w_full()
                            .label(if in_use { "In use" } else { "Use this scheme" })
                            .disabled(in_use)
                            .on_click(cx.listener(|this, _, window, cx| this.take(window, cx))),
                    )
                    .when(!in_use, |buttons| {
                        buttons.child(
                            Button::new("gallery-back")
                                .ghost()
                                .small()
                                .w_full()
                                .label("Put my scheme back")
                                .on_click(cx.listener(|this, _, window, cx| this.put_back(window, cx))),
                        )
                    }),
            )
            .children(self.note.clone().map(|note| small(note, p)))
            .when(edited && !in_use, |pane| {
                pane.child(small("You have edited colours. They are saved as a scheme of their own first.", p))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(label("Lowest contrast"))
                    .child(figure("Text", weakest(&[colors.text])))
                    .child(figure("Hints", weakest(&[colors.muted, colors.faint])))
                    .child(figure("Status colours", weakest(&marks))),
            )
            .child(v_flex().gap_1().child(label("Status pairs by eyesight")).children(sight).child(small(
                "From left to right: edits and errors, active and needs you, reading and web, needs you and \
                         errors. A grey name means some pairs look alike. Point at it to read which.",
                p,
            )))
    }
}

/// The surface where contrast is lowest: a selected row.
fn colors_under(gallery: &Gallery, ix: usize) -> Hsla {
    PALETTES[ix][usize::from(!gallery.dark)].lifted
}

/// Where a key moves the selection in a grid read left to right.
fn step(at: Option<usize>, key: &str, columns: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let moves = ["left", "right", "up", "down", "home", "end"];
    if !moves.contains(&key) {
        return None;
    }
    let Some(at) = at else { return Some(if key == "end" { last } else { 0 }) };
    Some(match key {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(last),
        "up" => at.checked_sub(columns).unwrap_or(at),
        "down" if at + columns <= last => at + columns,
        // From the last full row, down goes to the end of the short one.
        "down" if at / columns < last / columns => last,
        "home" => 0,
        "end" => last,
        _ => at,
    })
}

fn heading(text: &'static str) -> Div {
    div().text_base().font_weight(FontWeight::MEDIUM).child(text)
}

fn label(text: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

fn small(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}

fn choice(id: &'static str, label: &'static str, active: bool) -> Button {
    let button = Button::new(id).small().label(label).selected(active);
    if active { button } else { button.ghost() }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let room = f32::from((window.viewport_size().width - px(48.)).min(px(1190.))) - 32.0 - DETAIL - 16.0;
        self.columns = (((room + GAP) / (CARD + GAP)) as usize).max(1);
        let width = ((room - 12.0 - GAP * (self.columns - 1) as f32) / self.columns as f32).floor();
        let settings = Settings::get(cx);
        let used = settings.custom_schemes.iter().find(|own| own.id() == settings.scheme).cloned();
        let edited = !settings.dark_colors.is_empty() || !settings.light_colors.is_empty();
        let in_use = |ix: usize| {
            !edited
                && used.as_ref().is_some_and(|own| {
                    let scheme = scheme(ix);
                    own.dark == scheme.dark && own.light == scheme.light
                })
        };
        let rows: Vec<Div> = self
            .shown
            .chunks(self.columns)
            .map(|row| {
                let cards: Vec<_> = row.iter().map(|&ix| self.card(ix, width, in_use(ix), p, cx)).collect();
                h_flex().flex_none().gap(px(GAP)).children(cards)
            })
            .collect();
        let empty = rows.is_empty();
        let focused = self.list.is_focused(window);
        let selected_in_use = self.selected.is_some_and(in_use);
        let kinds = KINDS.map(|(kind, name)| {
            choice(name, name, self.kind == kind).on_click(cx.listener(move |this, _, _, cx| {
                this.kind = kind;
                this.filter(cx);
            }))
        });
        let modes = [(true, "Dark"), (false, "Light")].map(|(dark, name)| {
            choice(name, name, self.dark == dark)
                .on_click(cx.listener(move |this, _, window, cx| this.show_mode(dark, window, cx)))
        });
        let visions = Vision::ALL.map(|(vision, name, line)| {
            choice(name, name, self.vision == vision).tooltip(line).on_click(cx.listener(move |this, _, _, cx| {
                this.vision = vision;
                cx.notify();
            }))
        });
        v_flex()
            .size_full()
            .pt_2()
            .gap_3()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(div().w(px(200.)).child(Input::new(&self.search).small()))
                            .child(h_flex().gap_1().children(kinds))
                            .child(div().flex_1())
                            .child(h_flex().gap_1().children(modes)),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(div().pr_2().text_sm().text_color(p.muted).child("Show cards as seen with"))
                            .children(visions),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_4()
                    .child(
                        v_flex()
                            .id("gallery-list")
                            .track_focus(&self.list)
                            .tab_index(0)
                            .role(gpui_kit::Role::Group)
                            .aria_label("Schemes")
                            .on_key_down(cx.listener(Self::key))
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .min_w_0()
                            .gap(px(GAP))
                            .overflow_y_scroll()
                            .rounded(p.corners.large)
                            .border_1()
                            .border_color(if focused && self.selected.is_none() { p.lime } else { p.bg.opacity(0.0) })
                            .children(rows)
                            .when(empty, |list| {
                                list.child(small("No scheme fits. Try another word or choose All.", p))
                            }),
                    )
                    .child(self.detail(selected_in_use, p, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::own::tint::oklab;

    /// Every palette as the app paints it: through the hex colours that end up in the settings.
    fn every(mut check: impl FnMut(&str, &Entry, Palette)) {
        for (ix, entry) in ENTRIES.iter().enumerate() {
            for dark in [true, false] {
                let settings = Settings { custom_schemes: vec![scheme(ix)], ..Default::default() };
                let id = settings.custom_schemes[0].id();
                let name = format!("{} {}", entry.name, if dark { "dark" } else { "light" });
                check(&name, entry, theme::effective(&settings, &id, dark));
            }
        }
    }

    fn at_least(name: &str, what: &str, value: f32, min: f32) {
        assert!(value >= min, "{name}: {what} is {value:.3}, needs {min}");
    }

    #[test]
    fn text_and_marks_are_readable_on_every_surface() {
        every(|name, entry, p| {
            let strong = entry.kind == Kind::HighContrast;
            let small = if strong { 7.0 } else { 4.5 };
            for surface in [p.bg, p.raised, p.lifted] {
                at_least(name, "text", theme::contrast(p.text, surface), 7.0);
                for (what, color) in [("muted", p.muted), ("faint", p.faint)] {
                    at_least(name, what, theme::contrast(color, surface), small);
                }
                let marks = [
                    ("accent", p.accent),
                    ("edits", p.leaf),
                    ("active", p.lime),
                    ("reading", p.sky),
                    ("searching", p.sky_light),
                    ("web", p.violet),
                    ("needs you", p.amber),
                    ("errors", p.coral),
                    ("commands", p.bark),
                ];
                for (what, color) in marks {
                    at_least(name, what, theme::contrast(color, surface), small);
                }
                at_least(name, "finished", theme::contrast(p.moss, surface), if strong { 4.5 } else { 3.0 });
            }
            for surface in [p.added, p.removed] {
                at_least(name, "text on a changed line", theme::contrast(p.text, surface), 7.0);
            }
            if strong {
                at_least(name, "borders", theme::contrast(p.line_strong, p.bg), 3.0);
            }
        });
    }

    #[test]
    fn statuses_are_told_apart_in_every_scheme() {
        every(|name, _, p| {
            for (what, pair) in APART {
                let [a, b] = pair(&p);
                at_least(name, what, distance(a, b), CLEAR);
            }
            at_least(name, "active and errors", distance(p.lime, p.coral), CLEAR);
            at_least(name, "added and removed lines", distance(p.added, p.removed), 0.02);
        });
    }

    #[test]
    fn colour_blind_safe_schemes_keep_their_promise() {
        let safe: Vec<_> = ENTRIES.iter().filter(|entry| entry.kind == Kind::Safe).collect();
        assert!(safe.len() >= 3);
        for vision in [Vision::Protan, Vision::Deutan, Vision::Tritan, Vision::Mono] {
            assert!(safe.iter().any(|entry| entry.safe.contains(&vision)), "{vision:?}");
        }
        every(|name, entry, p| {
            assert_eq!(entry.kind == Kind::Safe, !entry.safe.is_empty(), "{name}");
            for &vision in entry.safe {
                let name = format!("{name} {vision:?}");
                for (what, pair) in APART {
                    let [a, b] = pair(&p).map(|color| see(color, vision));
                    at_least(&name, what, distance(a, b), CLEAR);
                }
                let [a, b] = [p.lime, p.coral].map(|color| see(color, vision));
                at_least(&name, "active and errors", distance(a, b), 0.12);
                let [a, b] = [p.leaf, p.coral].map(|color| see(color, vision));
                at_least(&name, "edits and errors", distance(a, b), 0.12);
                let [a, b] = [p.added, p.removed].map(|color| see(color, vision));
                at_least(&name, "added and removed lines", distance(a, b), 0.06);
            }
        });
    }

    #[test]
    fn the_scheme_without_colour_works_by_lightness_alone() {
        let ix = ENTRIES.iter().position(|entry| entry.safe.contains(&Vision::Mono)).unwrap();
        for p in PALETTES[ix] {
            for (what, pair) in APART {
                let [a, b] = pair(&p).map(|color| oklab(see(color, Vision::Mono))[0]);
                at_least(ENTRIES[ix].name, what, (a - b).abs(), 0.12);
            }
            let [a, b] = [p.added, p.removed].map(|color| oklab(see(color, Vision::Mono))[0]);
            at_least(ENTRIES[ix].name, "added and removed lines", (a - b).abs(), 0.06);
        }
    }

    #[test]
    fn the_gallery_has_what_it_says() {
        let count = |kind| ENTRIES.iter().filter(|entry| entry.kind == kind).count();
        assert!(FEATURE.line.starts_with(&ENTRIES.len().to_string()));
        assert!(count(Kind::Neutral) >= 5 && count(Kind::HighContrast) >= 2);
        assert!(ENTRIES.iter().any(|entry| entry.dark[0] == 0 && entry.kind == Kind::Neutral));
        for (ix, entry) in ENTRIES.iter().enumerate() {
            assert!(ENTRIES[..ix].iter().all(|other| other.id != entry.id && other.name != entry.name));
            assert!(theme::SCHEMES.iter().all(|other| other.name != entry.name));
            let [dark, light] = PALETTES[ix];
            assert!(oklab(dark.bg)[0] < 0.35 && oklab(light.bg)[0] > 0.9, "{}", entry.name);
        }
    }

    #[test]
    fn search_and_filter_find_schemes() {
        let find = |kind, query: &str| ENTRIES.iter().filter(|entry| entry.matches(kind, query)).count();
        assert_eq!(find(None, ""), ENTRIES.len());
        assert_eq!(find(None, "OLED"), 1);
        assert!(find(None, "tritanopia") >= 2);
        assert_eq!(find(Some(Kind::Neutral), "tritanopia"), 0);
        assert_eq!(find(None, "no such words"), 0);
    }

    #[test]
    fn arrows_walk_the_grid() {
        assert_eq!(step(None, "down", 3, 8), Some(0));
        assert_eq!(step(Some(4), "down", 3, 8), Some(7));
        assert_eq!(step(Some(5), "down", 3, 8), Some(7));
        assert_eq!(step(Some(7), "down", 3, 8), Some(7));
        assert_eq!(step(Some(1), "up", 3, 8), Some(1));
        assert_eq!(step(Some(0), "left", 3, 8), Some(0));
        assert_eq!(step(Some(0), "a", 3, 8), None);
        assert_eq!(step(None, "right", 3, 0), None);
    }
}
