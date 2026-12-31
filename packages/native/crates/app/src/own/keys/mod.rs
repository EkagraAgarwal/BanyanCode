//! Editable shortcuts. Only what differs from the app's own table is kept, by a stable action name, and the
//! keymap is rebuilt around the bindings of the component kit.

mod clash;
mod file;
mod presets;
mod stroke;
mod view;

use std::collections::BTreeMap;

use gpui_kit::{Action, App, Entity, Global, KeyBinding, KeyBindingMetaIndex, Window};
use serde::{Deserialize, Serialize};

use crate::own::{self, Command, Feature, RunCommand};
use crate::settings::Settings;
use crate::state::AppState;
use crate::views::find::SHORTCUTS;
use crate::views::palette::ACTIONS;

use clash::{Fixed, Row, ordered};
use stroke::{Keys, LONGEST, MAC, Stroke};

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Shortcuts",
    line: "Change any shortcut, see what clashes, or start from the shortcuts of another editor.",
    commands: &[Command { id: "keys.open", label: "Change shortcuts", run: view::open }],
    open: Some(view::open),
    start: Some(start),
    ..Feature::EMPTY
};

const KEY: &str = "keys";

/// Marks the bindings this feature made. The number changes nothing about who wins.
const OURS: KeyBindingMetaIndex = KeyBindingMetaIndex(0);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    /// Action name to its shortcuts, for actions that differ from the app's table.
    changes: BTreeMap<String, Vec<String>>,
}

type Changes = BTreeMap<String, Vec<Keys>>;

struct Keeper {
    /// The app's own bindings as they were when the window opened.
    stock: Vec<KeyBinding>,
    /// How many bindings came before them.
    before: usize,
    defaults: Changes,
    /// What is bound now. Nothing means the app's own table.
    applied: Option<Vec<(Keys, String)>>,
}

impl Global for Keeper {}

/// Every global shortcut the app binds itself: the shell's table and the finding features'.
/// Their bindings stay in the keymap while their feature is off, so they are captured as
/// stock from it and only their listeners are absent.
type Entry = (&'static str, fn() -> Box<dyn Action>);

fn entries() -> Vec<Entry> {
    ACTIONS
        .iter()
        .map(|entry| (entry.label, entry.action))
        .chain(SHORTCUTS.iter().map(|shortcut| (shortcut.label, shortcut.action)))
        .collect()
}

fn is_stock_action(action: &dyn Action) -> bool {
    entries().iter().any(|(_, make)| action.partial_eq((make)().as_ref()))
}

fn start(_: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    if !cx.has_global::<Keeper>() {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let is_stock = |binding: &KeyBinding| binding.predicate().is_none() && is_stock_action(binding.action());
        let stock: Vec<KeyBinding> = keymap.bindings().filter(|binding| is_stock(binding)).cloned().collect();
        let before = keymap.bindings().position(is_stock).unwrap_or_default();
        drop(keymap);
        let mut defaults = Changes::new();
        for binding in &stock {
            if let Some(keys) = keys_of(binding) {
                defaults.entry(name_of(binding.action())).or_default().push(keys);
            }
        }
        cx.set_global(Keeper { stock, before, defaults, applied: None });
        cx.observe_global::<Settings>(sync).detach();
    }
    sync(cx);
}

/// `banyan::OpenPalette` is kept as `OpenPalette`.
fn name_of(action: &dyn Action) -> String {
    action.name().rsplit("::").next().unwrap_or_default().to_owned()
}

fn keys_of(binding: &KeyBinding) -> Option<Keys> {
    let strokes: Option<Vec<Stroke>> =
        binding.keystrokes().iter().map(|typed| Stroke::of(typed.inner(), MAC)).collect();
    strokes.filter(|strokes| (1..=LONGEST).contains(&strokes.len())).map(Keys)
}

/// Every action that can have a shortcut, with the ones it has.
fn rows(cx: &App) -> Vec<Row> {
    let settings = Settings::get(cx);
    let changes = read_changes(&own::options::<Options>(settings, KEY));
    let defaults = &cx.global::<Keeper>().defaults;
    let row = |id: String, label: &'static str, own| {
        let stock = defaults.get(&id).cloned().unwrap_or_default();
        let keys = changes.get(&id).cloned().unwrap_or_else(|| stock.clone());
        Row { changed: keys != stock, id, label: label.into(), keys, own }
    };
    let app = entries().into_iter().map(|(label, make)| row(name_of((make)().as_ref()), label, false));
    app.chain(own::commands(settings).map(|command| row(command.id.to_owned(), command.label, true))).collect()
}

/// A shortcut that cannot be read is dropped, not the ones beside it.
fn read_changes(options: &Options) -> Changes {
    let read = |texts: &Vec<String>| {
        let mut keys: Vec<Keys> = Vec::new();
        for found in texts.iter().filter_map(|text| Keys::parse(text, MAC)).filter(Keys::is_usable) {
            if !keys.contains(&found) {
                keys.push(found);
            }
        }
        (keys, texts.is_empty())
    };
    let changes = options.changes.iter().map(|(id, texts)| (id.clone(), read(texts)));
    changes.filter(|(_, (keys, none))| *none || !keys.is_empty()).map(|(id, (keys, _))| (id, keys)).collect()
}

/// Stores only what differs from the app's own table.
fn write_changes(changes: &Changes, cx: &mut App) {
    let defaults = &cx.global::<Keeper>().defaults;
    let stock = |id: &str| defaults.get(id).map(Vec::as_slice).unwrap_or_default();
    let changes = changes
        .iter()
        .filter(|(id, keys)| stock(id) != keys.as_slice())
        .map(|(id, keys)| (id.clone(), keys.iter().map(Keys::text).collect()))
        .collect();
    Settings::change(cx, |settings| own::set_options(settings, KEY, &Options { changes }));
}

/// The shortcuts of text fields and menus, which this feature leaves alone.
fn fixed(cx: &App) -> Vec<Fixed> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let stock = &cx.global::<Keeper>().stock;
    keymap
        .bindings()
        .filter(|binding| is_foreign(binding, stock))
        .filter_map(|binding| {
            let typing = binding.predicate().is_some_and(|predicate| predicate.to_string().contains("Input"));
            Some(Fixed { keys: keys_of(binding)?, action: binding.action().name().to_owned(), typing })
        })
        .collect()
}

fn is_foreign(binding: &KeyBinding, stock: &[KeyBinding]) -> bool {
    let is_stock = binding.predicate().is_none()
        && stock
            .iter()
            .any(|other| other.keystrokes() == binding.keystrokes() && other.action().partial_eq(binding.action()));
    binding.meta() != Some(OURS) && !is_stock
}

/// Brings the live keymap in line with the settings, and only touches it when something changed.
fn sync(cx: &mut App) {
    let on = own::is_on(Settings::get(cx), KEY);
    let rows = if on { rows(cx) } else { Vec::new() };
    let wanted: Option<Vec<(Keys, String)>> =
        on.then(|| ordered(&rows).into_iter().map(|(keys, row)| (keys.clone(), row.id.clone())).collect());
    if cx.global::<Keeper>().applied == wanted {
        return;
    }
    let ours: Option<Vec<KeyBinding>> = on.then(|| {
        ordered(&rows)
            .into_iter()
            .filter_map(|(keys, row)| {
                KeyBinding::load(&keys.binding(MAC), action_of(row), None, false, None, cx)
                    .ok()
                    .map(|binding| binding.with_meta(OURS))
            })
            .collect()
    });
    let old: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
    let keeper = cx.global_mut::<Keeper>();
    keeper.applied = wanted;
    let next = rebuild(old, &keeper.stock, keeper.before, ours);
    cx.clear_key_bindings();
    cx.bind_keys(next);
}

fn action_of(row: &Row) -> Box<dyn Action> {
    entries()
        .iter()
        .map(|(_, make)| (*make)())
        .find(|action| !row.own && name_of(action.as_ref()) == row.id)
        .unwrap_or_else(|| Box::new(RunCommand(row.id.clone().into())))
}

/// The whole keymap with our bindings replaced. Without any, the app's own go back where they were.
fn rebuild(
    old: Vec<KeyBinding>,
    stock: &[KeyBinding],
    before: usize,
    ours: Option<Vec<KeyBinding>>,
) -> Vec<KeyBinding> {
    let mut all: Vec<KeyBinding> = old.into_iter().filter(|binding| is_foreign(binding, stock)).collect();
    match ours {
        // Last, so the user's choice wins over anything built in.
        Some(ours) => all.extend(ours),
        None => {
            let rest = all.split_off(before.min(all.len()));
            all.extend(stock.iter().cloned());
            all.extend(rest);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use gpui_kit::{KeyContext, Keymap, Keystroke};

    use super::presets::PRESETS;
    use super::*;
    use crate::shell::{NewSession, OpenPalette, StopAgent};

    gpui_kit::actions!(keys_test, [Copy]);

    fn stock() -> Vec<KeyBinding> {
        vec![KeyBinding::new("ctrl-k", OpenPalette, None), KeyBinding::new("ctrl-n", NewSession, None)]
    }

    fn keymap() -> Vec<KeyBinding> {
        let mut all = vec![KeyBinding::new("ctrl-c", Copy, Some("Input"))];
        all.extend(stock());
        all.push(KeyBinding::new("ctrl-n", Copy, Some("Input")));
        all
    }

    fn hit(all: &[KeyBinding], typed: &[&'static str]) -> (Option<String>, bool) {
        let typed: Vec<Keystroke> = typed.iter().map(|text| Keystroke::parse(text).unwrap()).collect();
        let context = [KeyContext::parse("Input").unwrap()];
        let (found, pending) = Keymap::new(all.to_vec()).bindings_for_input(&typed, &context);
        (found.first().map(|binding| name_of(binding.action())), pending)
    }

    #[test]
    fn rebuilding_leaves_the_kit_alone_and_can_be_undone() {
        let ours = || {
            vec![
                KeyBinding::new("ctrl-p", OpenPalette, None).with_meta(OURS),
                KeyBinding::new("ctrl-n", StopAgent, None).with_meta(OURS),
                KeyBinding::new("ctrl-p ctrl-t", NewSession, None).with_meta(OURS),
            ]
        };
        let changed = rebuild(keymap(), &stock(), 1, Some(ours()));
        assert_eq!(hit(&changed, &["ctrl-c"]), (Some("Copy".into()), false));
        assert_eq!(hit(&changed, &["ctrl-k"]), (None, false));
        assert_eq!(hit(&changed, &["ctrl-n"]), (Some("StopAgent".into()), false));
        assert_eq!(hit(&changed, &["ctrl-p"]), (Some("OpenPalette".into()), true));
        assert_eq!(hit(&changed, &["ctrl-p", "ctrl-t"]), (Some("NewSession".into()), false));

        let twice = rebuild(changed, &stock(), 1, Some(ours()));
        assert_eq!(twice.len(), 5);
        let back = rebuild(twice, &stock(), 1, None);
        let print = |all: &[KeyBinding]| format!("{all:?}");
        assert_eq!(print(&back), print(&keymap()));
    }

    #[test]
    fn damaged_changes_cost_only_themselves() {
        let changes = [("Empty", vec![]), ("Mixed", vec!["main-1", "wat", "p", "main-1"]), ("Broken", vec!["wat"])];
        let changes = changes.map(|(id, keys)| (id.to_owned(), keys.into_iter().map(str::to_owned).collect()));
        let read = read_changes(&Options { changes: changes.into() });
        assert_eq!(read["Empty"], []);
        assert_eq!(read["Mixed"].len(), 1);
        assert!(!read.contains_key("Broken"));
    }

    /// The table in shell.rs, which only an open app can read.
    const STOCK: &[(&str, &[&str])] = &[
        ("OpenPalette", &["main-shift-p", "main-k"]),
        ("OpenSettings", &["main-,"]),
        ("NewSession", &["main-n"]),
        ("ToggleSessions", &["main-b"]),
        ("ToggleChat", &["main-j"]),
        ("ToggleTimeline", &["main-shift-t"]),
        ("ShowGrove", &["main-1"]),
        ("ShowPlan", &["main-2"]),
        ("ShowMap", &["main-3"]),
        ("ShowFleet", &["main-4"]),
        ("ShowReview", &["main-5"]),
        ("ShowTerminal", &["main-6"]),
        ("ShowInsight", &["main-7"]),
        ("ShowFollow", &["main-8"]),
        ("ShowForest", &["main-0"]),
        ("StopAgent", &["main-."]),
        ("GoLive", &["main-l"]),
        ("PreviousPrompt", &["alt-up"]),
        ("NextPrompt", &["alt-down"]),
        ("SearchEverything", &["main-shift-f"]),
        ("JumpKeys", &["main-;"]),
        ("JumpToField", &["main-'"]),
        ("FindInView", &["main-f"]),
        ("FindNext", &["f3"]),
        ("FindPrevious", &["shift-f3"]),
        ("CopyLink", &["main-shift-c"]),
        ("OpenLink", &["main-shift-l"]),
        ("FirstNew", &["alt-n"]),
    ];

    #[test]
    fn presets_name_real_actions_and_never_clash_with_themselves() {
        let ids: Vec<String> = entries().iter().map(|(_, make)| name_of((*make)().as_ref())).collect();
        for preset in PRESETS {
            for mac in [false, true] {
                let mut all: Changes = STOCK
                    .iter()
                    .map(|(id, texts)| {
                        ((*id).to_owned(), texts.iter().filter_map(|text| Keys::parse(text, mac)).collect())
                    })
                    .collect();
                assert_eq!(all.len(), ids.len());
                for (id, keys) in preset.changes(mac) {
                    assert!(ids.contains(&id), "{}: {id}", preset.name);
                    assert!(!keys.is_empty() && keys.iter().all(Keys::is_usable), "{}: {id}", preset.name);
                    all.insert(id, keys);
                }
                let flat: Vec<&Keys> = all.values().flatten().collect();
                for (ix, keys) in flat.iter().enumerate() {
                    for other in &flat[ix + 1..] {
                        let meet = keys.starts(&other.0) || other.starts(&keys.0);
                        assert!(!meet, "{} (mac {mac}): {} and {}", preset.name, keys.text(), other.text());
                    }
                }
            }
        }
    }
}
