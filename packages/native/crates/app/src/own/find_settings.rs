//! One field over every setting, with the control right in the result.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, ScrollHandle, SharedString, Subscription, Window, div, px,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::controls::{self, Controls};
use super::knobs::{self, KNOBS, Knob};
use super::{Command, FEATURES, Feature};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;

pub const FEATURE: Feature = Feature {
    key: "find",
    name: "Settings search",
    line: "Find any setting by what it does and change it right there.",
    commands: &[
        Command { id: "find.open", label: "Find a setting", run: open },
        Command { id: "find.changed", label: "Show the settings you changed", run: open_changed },
    ],
    open: Some(open),
    ..Feature::EMPTY
};

#[derive(Clone, Copy)]
enum Item {
    Knob(&'static Knob),
    /// The switch of an optional feature.
    Extra(&'static Feature),
    /// Colours edited one by one, for dark or light mode.
    Colors(bool),
}

const EXTRAS: &str = "Make it yours";

impl Item {
    fn all() -> impl Iterator<Item = Self> {
        KNOBS
            .iter()
            .map(Self::Knob)
            .chain([Self::Colors(true), Self::Colors(false)])
            .chain(FEATURES.iter().map(Self::Extra))
    }

    fn label(self) -> &'static str {
        match self {
            Self::Knob(knob) => knob.label,
            Self::Extra(feature) => feature.name,
            Self::Colors(true) => "Edited colours in dark mode",
            Self::Colors(false) => "Edited colours in light mode",
        }
    }

    fn page(self) -> &'static str {
        match self {
            Self::Knob(knob) => knob.page,
            Self::Extra(_) => EXTRAS,
            Self::Colors(_) => "Appearance",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Knob(knob) => knob.words,
            Self::Extra(feature) => feature.line,
            Self::Colors(_) => "color palette custom role swatch",
        }
    }

    fn value(self, settings: &Settings, tree: &serde_json::Value) -> String {
        match self {
            Self::Knob(knob) => {
                knobs::at(tree, knob.path).map(|value| knob.kind.show(value)).unwrap_or_default()
            }
            Self::Extra(feature) => if super::is_on(settings, feature.key) { "On" } else { "Off" }.to_owned(),
            Self::Colors(dark) => match settings.overrides(dark).len() {
                1 => "1 colour".to_owned(),
                count => format!("{count} colours"),
            },
        }
    }

    fn changed(self, settings: &Settings, tree: &serde_json::Value, normal: &serde_json::Value) -> bool {
        match self {
            Self::Knob(knob) => knobs::at(tree, knob.path) != knobs::at(normal, knob.path),
            Self::Extra(feature) => super::is_on(settings, feature.key),
            Self::Colors(dark) => !settings.overrides(dark).is_empty(),
        }
    }

    fn reset(self, settings: &mut Settings) {
        match self {
            Self::Knob(knob) => {
                knobs::put(settings, knob.path, knobs::default_of(knob.path));
            }
            Self::Extra(feature) => super::switch(settings, feature.key, false),
            Self::Colors(true) => settings.dark_colors.clear(),
            Self::Colors(false) => settings.light_colors.clear(),
        }
    }
}

/// How well one item fits what was typed. Every typed word has to fit somewhere: the label counts
/// most, then what else people call it, then its page and its value now.
fn score(query: &str, label: &str, words: &str, rest: &str, matcher: &mut Matcher) -> Option<u32> {
    let mut buffer = Vec::new();
    let mut fuzzy = |word: &str, text: &str| {
        let pattern = Pattern::parse(word, CaseMatching::Ignore, Normalization::Smart);
        // A few letters scattered over a long text are no match.
        pattern.score(Utf32Str::new(text, &mut buffer), matcher).filter(|score| *score >= 14 * word.len() as u32)
    };
    let (words, rest) = (words.to_lowercase(), rest.to_lowercase());
    query
        .split_whitespace()
        .map(|word| {
            let lower = word.to_lowercase();
            let named = fuzzy(word, label).map(|score| score * 3);
            let starts = words.split_whitespace().any(|known| known.starts_with(&lower)).then_some(24 * lower.len() as u32);
            let close = (lower.len() > 3)
                .then(|| words.split_whitespace().filter_map(|known| fuzzy(word, known)).max())
                .flatten();
            let now = rest.contains(&lower).then_some(12 * lower.len() as u32);
            [named, starts, close, now].into_iter().flatten().max()
        })
        .sum()
}

/// What to list: everything in the order of the settings window, or the best matches first.
fn find(query: &str, only_changed: bool, settings: &Settings) -> Vec<Item> {
    let (tree, normal) = (knobs::tree(settings), knobs::tree(&Settings::default()));
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut found: Vec<(u32, Item)> = Item::all()
        // Nothing edited is nothing to show.
        .filter(|item| !matches!(item, Item::Colors(dark) if settings.overrides(*dark).is_empty()))
        .filter(|item| !only_changed || item.changed(settings, &tree, &normal))
        .filter_map(|item| {
            let rest = format!("{} {}", item.page(), item.value(settings, &tree));
            Some((score(query, item.label(), item.words(), &rest, &mut matcher)?, item))
        })
        .collect();
    if query.trim().is_empty() {
        // The colour rows sit with the rest of their page.
        found.sort_by_key(|(_, item)| KNOBS.iter().position(|knob| knob.page == item.page()).unwrap_or(usize::MAX));
    } else {
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    }
    found.into_iter().map(|(_, item)| item).collect()
}

struct FindSettings {
    state: Entity<AppState>,
    input: Entity<InputState>,
    controls: Controls,
    only_changed: bool,
    found: Vec<Item>,
    selected: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    show(state, false, window, cx);
}

fn open_changed(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    show(state, true, window, cx);
}

fn show(state: &Entity<AppState>, only_changed: bool, window: &mut Window, cx: &mut App) {
    let state = state.clone();
    let view = cx.new(|cx| FindSettings::new(state, only_changed, window, cx));
    let input = view.read(cx).input.clone();
    controls::show("Find a setting", 680., 560., view, window, cx);
    // The dialog takes focus as it opens, so the field asks for it afterwards.
    window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
}

impl FindSettings {
    fn new(state: Entity<AppState>, only_changed: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Try dark, animation or bigger text"));
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.selected = 0;
                    this.scroll.scroll_to_item(0);
                    this.search(cx);
                }
                InputEvent::PressEnter { .. } => this.press(window, cx),
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |this, window, cx| {
                this.controls.sync(window, cx);
                // The list keeps its rows while the user works in it, even when one is reset.
                cx.notify();
            }),
        ];
        let mut this = Self {
            state,
            input,
            controls: Controls::new(window, cx),
            only_changed,
            found: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.search(cx);
        this
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.found = find(self.input.read(cx).value().as_ref(), self.only_changed, Settings::get(cx));
        self.selected = self.selected.min(self.found.len().saturating_sub(1));
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.found.is_empty() {
            return;
        }
        self.selected = (self.selected as isize + by).rem_euclid(self.found.len() as isize) as usize;
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    /// Enter flips a switch, or takes the next choice.
    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.found.get(self.selected) {
            Some(Item::Knob(knob)) => {
                if let Some(value) = controls::next(knob, Settings::get(cx)) {
                    controls::store(knob.path, value, cx);
                }
            }
            Some(Item::Extra(feature)) if super::is_on(Settings::get(cx), feature.key) => {
                if let Some(open) = feature.open {
                    let state = self.state.clone();
                    window.defer(cx, move |window, cx| open(&state, window, cx));
                }
            }
            Some(Item::Extra(feature)) => Settings::change(cx, |settings| super::switch(settings, feature.key, true)),
            Some(Item::Colors(_)) | None => {}
        }
    }

    fn row(&self, ix: usize, item: Item, headed: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = Settings::get(cx);
        let tree = knobs::tree(settings);
        let changed = item.changed(settings, &tree, &knobs::tree(&Settings::default()));
        let note = match item {
            Item::Knob(knob) if !knob.note.is_empty() => Some(knob.note),
            Item::Extra(feature) => Some(feature.line),
            _ if headed => None,
            _ => Some(item.page()),
        };
        let control = match item {
            Item::Knob(knob) => self.controls.control(knob, settings, p),
            Item::Colors(_) => {
                div().text_sm().text_color(p.muted).child(item.value(settings, &tree)).into_any_element()
            }
            Item::Extra(feature) => {
                let on = super::is_on(settings, feature.key);
                let state = self.state.clone();
                h_flex()
                    .gap_2()
                    .children(feature.open.filter(|_| on).map(|open| {
                        Button::new(SharedString::from(format!("find-open-{}", feature.key)))
                            .small()
                            .label("Open")
                            .accessibility_label(SharedString::from(format!("Open {}", feature.name)))
                            .on_click(move |_, window, cx| open(&state, window, cx))
                    }))
                    .child(
                        Switch::new(SharedString::from(format!("find-on-{}", feature.key)))
                            .checked(on)
                            .accessibility_label(feature.name)
                            .on_click(move |&on, _, cx| {
                                Settings::change(cx, |settings| super::switch(settings, feature.key, on));
                            }),
                    )
                    .into_any_element()
            }
        };
        let back = match item {
            Item::Knob(knob) => format!("Back to {}", knob.kind.show(&knobs::default_of(knob.path))),
            Item::Extra(_) => "Turn off".to_owned(),
            Item::Colors(_) => "Back to the scheme's own colours".to_owned(),
        };
        h_flex()
            .id(("find-row", ix))
            .min_h(px(44.))
            .w_full()
            .px_2()
            .py_1()
            .gap_3()
            .rounded(px(7.))
            .when(ix == self.selected, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().min_w_0().truncate().text_sm().child(item.label()))
                            .when(changed, |row| row.child(div().size(px(6.)).flex_none().rounded_full().bg(p.lime))),
                    )
                    .children(note.map(|note| div().truncate().text_xs().text_color(p.faint).child(note))),
            )
            .child(div().flex_none().child(control))
            .child(div().w(px(28.)).flex_none().when(changed, |slot| {
                slot.child(
                    Button::new(("find-reset", ix))
                        .ghost()
                        .small()
                        .icon(IconName::Undo2)
                        .tooltip(back)
                        .accessibility_label(SharedString::from(format!("Reset {}", item.label())))
                        .on_click(move |_, _, cx| Settings::change(cx, |settings| item.reset(settings))),
                )
            }))
            .into_any_element()
    }
}

impl Render for FindSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let changed = find("", true, settings).len();
        let headed = self.input.read(cx).value().trim().is_empty();
        let mut page = "";
        let found = self.found.clone();
        let rows: Vec<AnyElement> = found
            .into_iter()
            .enumerate()
            .map(|(ix, item)| {
                let heading = (headed && item.page() != page).then(|| item.page());
                page = item.page();
                v_flex()
                    .children(heading.map(|heading| {
                        div()
                            .px_2()
                            .pt_3()
                            .pb_1()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.faint)
                            .child(heading)
                    }))
                    .child(self.row(ix, item, headed, p, cx))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let nothing = if self.only_changed && changed == 0 {
            "Everything is as it came."
        } else {
            "No setting fits that. Try another word for it."
        };
        v_flex()
            .size_full()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                    .child(
                        Button::new("find-changed")
                            .label(SharedString::from(format!("Changed ({changed})")))
                            .accessibility_label("Only changed settings")
                            .tooltip("Show only what differs from how the app came")
                            .selected(self.only_changed)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.only_changed = !this.only_changed;
                                this.search(cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("find-rows")
                    .flex_1()
                    .min_h_0()
                    .pr_2()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(empty, |list| list.child(div().p_2().text_sm().text_color(p.muted).child(nothing))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.faint)
                    .child("Up and down pick a setting. Enter flips a switch or takes the next choice."),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(query: &str, only_changed: bool, settings: &Settings) -> Vec<&'static str> {
        find(query, only_changed, settings).into_iter().map(Item::label).collect()
    }

    #[test]
    fn finds_settings_by_what_people_call_them() {
        let settings = Settings::default();
        for (query, first) in [
            ("dark", "Mode"),
            ("animation", "Motion"),
            ("rounded", "Corner roundness"),
            ("bigger", "Interface text size"),
            ("bigger code", "Code text size"),
            ("hide chat", "Show chat"),
            ("transparncy", "Translucency"),
            ("glass", "Backdrop"),
            ("thinking", "Open reasoning by default"),
            ("color", "Colour scheme"),
            ("dnsty", "Density"),
        ] {
            assert_eq!(labels(query, false, &settings).first(), Some(&first), "{query}");
        }
        assert!(labels("zzzz", false, &settings).is_empty());
        assert!(labels("dark zzzz", false, &settings).is_empty());
    }

    #[test]
    fn finds_settings_by_their_value() {
        let settings = Settings { scheme: "blossom".into(), ..Settings::default() };
        assert_eq!(labels("blossom", false, &settings), ["Colour scheme"]);
    }

    #[test]
    fn lists_everything_grouped_by_page() {
        let mut settings = Settings::default();
        settings.dark_colors.insert("bg".into(), "#000000".into());
        let all = find("", false, &settings);
        assert_eq!(all.len(), KNOBS.len() + 1 + FEATURES.len());
        let mut pages: Vec<_> = all.into_iter().map(Item::page).collect();
        pages.dedup();
        let mut once = pages.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(pages.len(), once.len(), "each page once: {pages:?}");
    }

    #[test]
    fn only_changed_settings_and_back_again() {
        let mut settings = Settings { radius: 3.0, ..Settings::default() };
        settings.window.see_chat = false;
        settings.light_colors.insert("bg".into(), "#ffffff".into());
        settings.recent.push("/a".into());
        assert_eq!(labels("", true, &Settings::default()), Vec::<&str>::new());
        let changed = find("", true, &settings);
        assert_eq!(changed.len(), 3);
        assert_eq!(labels("chat", true, &settings), ["See-through chat"]);
        for item in changed {
            item.reset(&mut settings);
        }
        assert_eq!(settings, Settings { recent: vec!["/a".into()], ..Settings::default() });
    }
}
