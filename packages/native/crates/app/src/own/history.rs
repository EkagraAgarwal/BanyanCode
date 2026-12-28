//! Undo for settings: every change in words, each of which can be put back.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Global, Hsla, KeyBinding, SharedString, Subscription, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::knobs::{self, Change};
use super::{Command, Feature, RunCommand, controls};
use crate::settings::{self, Settings};
use crate::state::{AppState, now};
use crate::theme::{self, Palette};

pub const FEATURE: Feature = Feature {
    key: "history",
    name: "Settings history",
    line: "Undo and redo for settings, with a list of what changed.",
    commands: &[
        Command { id: "history.open", label: "Settings history", run: open },
        Command { id: UNDO, label: "Undo the last settings change", run: |_, window, cx| step(true, window, cx) },
        Command { id: REDO, label: "Redo the settings change", run: |_, window, cx| step(false, window, cx) },
    ],
    open: Some(open),
    start: Some(start),
    ..Feature::EMPTY
};

const UNDO: &str = "history.undo";
const REDO: &str = "history.redo";
const UNDO_KEYS: &str = if cfg!(target_os = "macos") { "cmd-alt-z" } else { "ctrl-alt-z" };
const REDO_KEYS: &str = if cfg!(target_os = "macos") { "cmd-alt-shift-z" } else { "ctrl-alt-shift-z" };

/// Changes to the same settings closer together than this are one, so dragging a slider is one step.
const TOGETHER: f64 = 1500.0;
const MOST: usize = 200;
const MOST_BYTES: usize = 256 * 1024;
const SAVE_AFTER: Duration = Duration::from_millis(600);

/// What changed in one go.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    at: f64,
    changes: Vec<Change>,
}

impl Entry {
    fn words(&self) -> String {
        let first = self.changes.first().map(Change::words).unwrap_or_default();
        match self.changes.len() {
            0 | 1 => first,
            count => format!("{first}, and {} more", count - 1),
        }
    }

    fn all_words(&self) -> String {
        let mut lines: Vec<String> = self.changes.iter().take(12).map(Change::words).collect();
        if self.changes.len() > lines.len() {
            lines.push(format!("and {} more", self.changes.len() - lines.len()));
        }
        lines.join("\n")
    }

    /// The settings with this change taken back, or made again.
    fn applied(&self, settings: &Settings, back: bool) -> Settings {
        let mut next = settings.clone();
        for change in &self.changes {
            let value = if back { &change.before } else { &change.after };
            knobs::set(&mut next, &change.path, value.as_ref());
        }
        next
    }

    fn is_back(&self, settings: &Settings) -> bool {
        self.applied(settings, true) == *settings
    }
}

/// Oldest first. `undone` holds what redo would make again, the next one last.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Log {
    entries: Vec<Entry>,
    undone: Vec<Entry>,
}

impl Log {
    /// Entries this version cannot read are left out.
    fn parse(bytes: &[u8]) -> Self {
        let value: Value = serde_json::from_slice(bytes).unwrap_or_default();
        let list = |key: &str| {
            let items = value.get(key).and_then(Value::as_array).into_iter().flatten();
            items
                .filter_map(|item| Entry::deserialize(item).ok())
                .filter(|entry| entry.at.is_finite() && entry.changes.iter().any(|change| !change.path.is_empty()))
                .collect()
        };
        let mut log = Self { entries: list("entries"), undone: list("undone") };
        log.trim();
        log
    }

    fn text(&mut self) -> Vec<u8> {
        loop {
            let text = serde_json::to_vec(self).unwrap_or_default();
            if text.len() <= MOST_BYTES || (self.entries.is_empty() && self.undone.is_empty()) {
                return text;
            }
            let half = self.entries.len().div_ceil(2);
            self.entries.drain(..half);
            if half == 0 {
                self.undone.clear();
            }
        }
    }

    fn trim(&mut self) {
        for list in [&mut self.entries, &mut self.undone] {
            let extra = list.len().saturating_sub(MOST);
            list.drain(..extra);
        }
    }

    fn record(&mut self, changes: Vec<Change>, at: f64) {
        if changes.is_empty() {
            return;
        }
        let fresh = self.undone.is_empty();
        self.undone.clear();
        let same = |entry: &Entry| {
            entry.changes.len() == changes.len()
                && entry.changes.iter().zip(&changes).all(|(old, new)| old.path == new.path)
        };
        match self.entries.last_mut() {
            Some(last) if fresh && (0.0..TOGETHER).contains(&(at - last.at)) && same(last) => {
                for (old, new) in last.changes.iter_mut().zip(changes) {
                    old.after = new.after;
                }
                last.at = at;
                if last.changes.iter().all(|change| change.before == change.after) {
                    self.entries.pop();
                }
            }
            _ => self.entries.push(Entry { at, changes }),
        }
        self.trim();
    }

    /// Goes one step back or forward. Gives the settings to show and what happened.
    fn step(&mut self, back: bool, settings: &Settings) -> Option<(Settings, Entry)> {
        let (from, to) =
            if back { (&mut self.entries, &mut self.undone) } else { (&mut self.undone, &mut self.entries) };
        let entry = from.pop()?;
        to.push(entry.clone());
        Some((entry.applied(settings, back), entry))
    }
}

/// What the running app knows about the history.
#[derive(Default)]
struct History {
    log: Log,
    /// The settings as last seen, while the feature is on.
    seen: Option<Settings>,
    loaded: bool,
    bound: bool,
    generation: u64,
    waiting: bool,
}

impl Global for History {}

/// Marks the undo notifications, so a new one replaces the last.
struct Said;

fn file() -> Option<PathBuf> {
    let path = settings::path()?;
    Some(path.with_extension("history.json"))
}

fn start(_: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    cx.set_global(History::default());
    follow(cx);
    cx.observe_global::<Settings>(follow).detach();
    cx.on_app_quit(|cx| {
        let history = cx.global_mut::<History>();
        if history.waiting
            && let Some(path) = file()
        {
            write(&path, &history.log.text());
        }
        async {}
    })
    .detach();
}

/// Compares the settings with what was seen last and writes down the difference.
fn follow(cx: &mut App) {
    let settings = Settings::get(cx).clone();
    if !super::is_on(&settings, FEATURE.key) {
        cx.global_mut::<History>().seen = None;
        return;
    }
    let history = cx.global_mut::<History>();
    if !history.loaded {
        history.loaded = true;
        history.log = file().and_then(|path| std::fs::read(path).ok()).map(|text| Log::parse(&text)).unwrap_or_default();
    }
    if !history.bound {
        history.bound = true;
        cx.bind_keys([
            KeyBinding::new(UNDO_KEYS, RunCommand(UNDO.into()), None),
            KeyBinding::new(REDO_KEYS, RunCommand(REDO.into()), None),
        ]);
    }
    let history = cx.global_mut::<History>();
    let Some(seen) = history.seen.replace(settings.clone()) else { return };
    let changes = noticed(&seen, &settings);
    if changes.is_empty() {
        return;
    }
    history.log.record(changes, now());
    save(cx);
}

/// What the user changed. Going into a project with settings of its own swaps many values at once,
/// which is no change of theirs.
fn noticed(seen: &Settings, settings: &Settings) -> Vec<Change> {
    let mut changes = knobs::changes(seen, settings);
    let project = |settings: &Settings| settings.extras.get("projects").and_then(|own| own.get("_folder")).cloned();
    if project(seen) != project(settings) {
        changes.retain(|change| change.path.first().is_some_and(|first| first == "extras"));
    }
    changes
}

fn save(cx: &mut App) {
    if cfg!(test) {
        return;
    }
    let history = cx.global_mut::<History>();
    history.generation += 1;
    history.waiting = true;
    let generation = history.generation;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_AFTER).await;
        cx.update(|cx| {
            let history = cx.global_mut::<History>();
            if history.generation != generation {
                return;
            }
            history.waiting = false;
            let mut log = history.log.clone();
            cx.background_executor()
                .spawn(async move {
                    if let Some(path) = file() {
                        write(&path, &log.text());
                    }
                })
                .detach();
        });
    })
    .detach();
}

fn write(path: &Path, text: &[u8]) {
    let fresh = path.with_extension("json.tmp");
    let saved = std::fs::write(&fresh, text).and_then(|()| std::fs::rename(&fresh, path));
    if let Err(error) = saved {
        tracing::warn!(%error, "the settings history was not saved");
    }
}

fn step(back: bool, window: &mut Window, cx: &mut App) {
    let settings = Settings::get(cx).clone();
    let Some((next, entry)) = cx.global_mut::<History>().log.step(back, &settings) else {
        let text = if back { "No settings change to undo." } else { "No settings change to redo." };
        return window.push_notification(Notification::info(text).id::<Said>(), cx);
    };
    // Seen already, so the step itself is not written down as a new change.
    cx.global_mut::<History>().seen = Some(next.clone());
    Settings::change(cx, |settings| *settings = next);
    save(cx);
    let what = if back { "Undone" } else { "Done again" };
    window.push_notification(Notification::info(format!("{what}: {}", entry.words())).id::<Said>(), cx);
}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| HistoryView {
        scroll: UniformListScrollHandle::new(),
        sure: false,
        _subscriptions: vec![
            cx.observe_global::<History>(|_, cx| cx.notify()),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ],
    });
    controls::show("Settings history", 640., 560., view, window, cx);
}

struct HistoryView {
    scroll: UniformListScrollHandle,
    /// Clear was pressed once.
    sure: bool,
    _subscriptions: Vec<Subscription>,
}

const ROW: f32 = 52.;

impl HistoryView {
    /// Newest first, with what was undone on top.
    fn row(&self, ix: usize, p: Palette, cx: &App) -> AnyElement {
        let log = &cx.global::<History>().log;
        let undone = ix < log.undone.len();
        let entry =
            if undone { log.undone.get(ix) } else { log.entries.iter().rev().nth(ix - log.undone.len()) };
        let Some(entry) = entry.cloned() else { return div().into_any_element() };
        let words = SharedString::from(entry.words());
        let all = SharedString::from(entry.all_words());
        let time = ago(entry.at, now());
        let back = entry.is_back(Settings::get(cx));
        let swatches = entry.changes.iter().take(1).filter(|_| entry.changes.len() == 1).flat_map(|change| {
            let color = |value: &Option<Value>| value.as_ref().and_then(Value::as_str).and_then(theme::parse_hex);
            [color(&change.before), color(&change.after)].into_iter().flatten().collect::<Vec<Hsla>>()
        });
        h_flex()
            .h(px(ROW))
            .w_full()
            .pl_2()
            .pr_3()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                v_flex()
                    .id(("history-row", ix))
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(if undone { p.faint } else { p.text })
                                    .child(words.clone()),
                            )
                            .children(swatches.map(|color| {
                                div()
                                    .size(px(12.))
                                    .flex_none()
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(p.line_strong)
                                    .bg(color)
                            })),
                    )
                    .child(div().text_xs().text_color(p.faint).child(if undone {
                        format!("Undone, {}", time.to_lowercase())
                    } else {
                        time
                    }))
                    .when(entry.changes.len() > 1, |row| {
                        row.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(all.clone()).build(window, cx)
                        })
                    }),
            )
            .when(!undone, |row| {
                row.child(
                    Button::new(("history-back", ix))
                        .small()
                        .ghost()
                        .label("Put back")
                        .accessibility_label(SharedString::from(format!("Put back: {words}")))
                        .disabled(back)
                        .on_click(move |_, _, cx| {
                            Settings::change(cx, |settings| *settings = entry.applied(settings, true));
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let on = super::is_on(Settings::get(cx), FEATURE.key);
        let log = &cx.global::<History>().log;
        let (done, undone) = (log.entries.len(), log.undone.len());
        let count = done + undone;
        let keys = |id: &'static str, window: &Window| {
            Kbd::global_binding_for_action(&RunCommand(id.into()), window)
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("history-undo")
                            .small()
                            .icon(IconName::Undo2)
                            .label("Undo")
                            .disabled(done == 0 || !on)
                            .on_click(|_, window, cx| step(true, window, cx)),
                    )
                    .children(keys(UNDO, window))
                    .child(
                        Button::new("history-redo")
                            .small()
                            .ml_3()
                            .label("Redo")
                            .disabled(undone == 0 || !on)
                            .on_click(|_, window, cx| step(false, window, cx)),
                    )
                    .children(keys(REDO, window))
                    .child(div().flex_1())
                    .child(
                        Button::new("history-clear")
                            .small()
                            .ghost()
                            .label(if self.sure { "Really clear?" } else { "Clear" })
                            .tooltip("Forget this list. Your settings stay as they are")
                            .disabled(count == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sure = !this.sure;
                                if !this.sure {
                                    cx.global_mut::<History>().log = Log::default();
                                    save(cx);
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(if count == 0 {
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(div().text_sm().child("Nothing changed yet"))
                    .child(div().text_sm().text_color(p.muted).child(
                        "Change a setting anywhere in the app and it shows up here.",
                    ))
                    .into_any_element()
            } else {
                uniform_list(
                    "history-rows",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|ix| this.row(ix, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .border_t_1()
                .border_color(p.line)
                .track_scroll(&self.scroll)
                .into_any_element()
            })
            .child(div().text_xs().text_color(p.faint).child(format!(
                "The last {MOST} changes are kept on this computer. Sizes dragged in one go count as one change."
            )))
    }
}

fn ago(then: f64, now: f64) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    let some = |count: u64, unit: &str| format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
    match minutes {
        0 => "Just now".to_owned(),
        1..60 => some(minutes, "minute"),
        60..1440 => some(minutes / 60, "hour"),
        _ => some(minutes / 1440, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Does what the app does: compare, then write down.
    fn change(log: &mut Log, settings: &mut Settings, at: f64, edit: impl FnOnce(&mut Settings)) {
        let before = settings.clone();
        edit(settings);
        log.record(noticed(&before, settings), at);
    }

    fn undo(log: &mut Log, settings: &mut Settings, back: bool) -> Option<String> {
        let (next, entry) = log.step(back, settings)?;
        *settings = next;
        Some(entry.words())
    }

    #[test]
    fn a_dragged_slider_is_one_change() {
        let (mut log, mut settings) = (Log::default(), Settings::default());
        for step in 1..=40 {
            change(&mut log, &mut settings, f64::from(step) * 100.0, |s| s.radius = 8.0 + step as f32 * 0.1);
        }
        assert_eq!(log.entries.len(), 1);
        assert_eq!(log.entries[0].words(), "Corner roundness from 8 px to 12 px");
        change(&mut log, &mut settings, 4000.0 + TOGETHER, |s| s.radius = 2.0);
        change(&mut log, &mut settings, 4010.0 + TOGETHER, |s| s.scheme = "tide".into());
        assert_eq!(log.entries.len(), 3);
    }

    #[test]
    fn there_and_back_leaves_nothing() {
        let (mut log, mut settings) = (Log::default(), Settings::default());
        change(&mut log, &mut settings, 0.0, |s| s.show_chat = false);
        change(&mut log, &mut settings, 500.0, |s| s.show_chat = true);
        assert!(log.entries.is_empty());
    }

    #[test]
    fn undo_and_redo_walk_the_same_path() {
        let (mut log, mut settings) = (Log::default(), Settings::default());
        let start = settings.clone();
        change(&mut log, &mut settings, 0.0, |s| s.radius = 12.0);
        change(&mut log, &mut settings, 9000.0, |s| {
            s.scheme = "tide".into();
            s.dark_colors.insert("bg".into(), "#000000".into());
        });
        let end = settings.clone();
        assert_eq!(
            undo(&mut log, &mut settings, true).as_deref(),
            Some("Colour scheme from Neutral to Tide, and 1 more")
        );
        assert_eq!((settings.scheme.as_str(), settings.radius), ("neutral", 12.0));
        undo(&mut log, &mut settings, true);
        assert_eq!(settings, start);
        assert_eq!(undo(&mut log, &mut settings, true), None);
        undo(&mut log, &mut settings, false);
        undo(&mut log, &mut settings, false);
        assert_eq!(settings, end);
        undo(&mut log, &mut settings, true);
        change(&mut log, &mut settings, 9001.0, |s| s.radius = 1.0);
        assert!(log.undone.is_empty(), "a new change ends redo");
        assert_eq!(log.entries.len(), 2, "and is not merged into an older one");
    }

    #[test]
    fn one_change_can_be_put_back_alone() {
        let (mut log, mut settings) = (Log::default(), Settings::default());
        change(&mut log, &mut settings, 0.0, |s| s.radius = 12.0);
        change(&mut log, &mut settings, 9000.0, |s| s.scheme = "tide".into());
        let first = log.entries[0].clone();
        assert!(!first.is_back(&settings));
        change(&mut log, &mut settings, 18000.0, |s| *s = first.applied(s, true));
        assert_eq!((settings.radius, settings.scheme.as_str()), (8.0, "tide"));
        assert!(first.is_back(&settings));
        assert_eq!(log.entries.last().unwrap().words(), "Corner roundness from 12 px to 8 px");
    }

    #[test]
    fn recent_things_and_projects_are_not_changes() {
        let (mut log, mut settings) = (Log::default(), Settings::default());
        change(&mut log, &mut settings, 0.0, |s| s.recent.push("/a".into()));
        change(&mut log, &mut settings, 0.0, |s| s.palette_recent.push("Actions:Settings".into()));
        change(&mut log, &mut settings, 0.0, |s| {
            s.scheme = "tide".into();
            s.extras.insert("projects".into(), json!({ "on": true, "_folder": "/a" }));
        });
        assert_eq!(log.entries.len(), 1);
        assert_eq!(log.entries[0].changes[0].path, ["extras", "projects", "on"]);
    }

    #[test]
    fn the_file_is_read_leniently_and_stays_small() {
        let (mut log, mut settings) = (Log::default(), Settings::default());
        for step in 0..500 {
            change(&mut log, &mut settings, f64::from(step) * 5000.0, |s| s.radius = (step % 9) as f32 + 0.5);
        }
        assert_eq!(log.entries.len(), MOST);
        assert_eq!(Log::parse(&log.text()), log);

        let big = "x".repeat(4000);
        let path = vec!["extras".to_owned(), "a".to_owned(), "b".to_owned()];
        for step in 0..MOST {
            let change = Change { path: path.clone(), before: None, after: Some(json!(format!("{big}{step}"))) };
            log.record(vec![change], 1e9 + step as f64 * 5000.0);
        }
        assert!(log.text().len() <= MOST_BYTES);
        assert!(log.entries.last().unwrap().words().ends_with("199"), "the newest stay");

        for text in ["", "junk", "[]", "null", r#"{"entries":7,"undone":[{}]}"#, r#"{"entries":[{"at":1,"changes":[]}]}"#] {
            assert_eq!(Log::parse(text.as_bytes()), Log::default(), "{text}");
        }
        let half = r#"{"entries":[{"at":1,"changes":[{"path":["radius"],"before":1,"after":2}]},{"at":"x"}]}"#;
        assert_eq!(Log::parse(half.as_bytes()).entries.len(), 1);
    }
}
