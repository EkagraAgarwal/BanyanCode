//! The screen where shortcuts are searched, recorded and swapped.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight, Keystroke, PathPromptOptions, Role,
    SharedString, Subscription, Task, Window, div, px,
};

use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;

use super::clash::{Fixed, Problem, Row, problems};
use super::presets::PRESETS;
use super::stroke::{Keys, LONGEST, MAC, Stroke, label};
use super::{Changes, KEY, Options, file, fixed, read_changes, rows, write_changes};

/// How long to wait for the second key of a chord before keeping one.
const SECOND_KEY: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    All,
    Changed,
    Clashes,
}

struct Recording {
    id: String,
    /// The shortcut being changed. Nothing means one is added.
    instead_of: Option<Keys>,
    strokes: Vec<Stroke>,
    refused: Option<&'static str>,
    timeout: Option<Task<()>>,
}

struct Undo {
    text: SharedString,
    before: Option<Changes>,
}

pub struct ShortcutsView {
    search: Entity<InputState>,
    filter: Filter,
    /// Set while the screen is searched by pressing keys.
    pressed: Option<Vec<Stroke>>,
    recording: Option<Recording>,
    note: Option<Undo>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| ShortcutsView::new(window, cx));
    let search = view.read(cx).search.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(130.)).clamp(px(300.), px(680.));
        dialog
            .title("Shortcuts")
            // Enter in the search field would otherwise close the screen.
            .on_ok(|_, _, _| false)
            .w((size.width - px(48.)).min(px(820.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
    window.defer(cx, move |window, cx| search.update(cx, |search, cx| search.focus(window, cx)));
}

impl ShortcutsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search by name or keys"));
        let weak = cx.weak_entity();
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            // Before anything else sees the key, or recording ctrl-k would open the palette.
            cx.intercept_keystrokes(move |event, _, cx| {
                let taken = weak.update(cx, |this, cx| this.typed(&event.keystroke, cx)).unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            }),
        ];
        Self { search, filter: Filter::All, pressed: None, recording: None, note: None, _subscriptions: subscriptions }
    }

    /// Takes a key while recording or searching by keys. True when it was meant for this screen.
    fn typed(&mut self, typed: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.recording.is_none() && self.pressed.is_none() {
            return false;
        }
        // A held key on its own says nothing yet.
        if typed.is_modifier_key() {
            return true;
        }
        cx.notify();
        let bare = !typed.modifiers.modified();
        if bare && typed.key == "escape" {
            self.recording = None;
            self.pressed = None;
            return true;
        }
        let stroke = Stroke::of(typed, MAC);
        if let Some(pressed) = &mut self.pressed {
            let Some(stroke) = stroke else { return true };
            if pressed.len() >= LONGEST {
                pressed.clear();
            }
            pressed.push(stroke);
            let nothing = !rows(cx).iter().any(|row| row.keys.iter().any(|keys| keys.starts(pressed)));
            // The second key starts over unless it goes on with a chord.
            if nothing && pressed.len() > 1 {
                pressed.drain(..1);
            }
            return true;
        }
        let Some(recording) = &mut self.recording else { return true };
        if bare && typed.key == "enter" && !recording.strokes.is_empty() {
            self.keep(cx);
            return true;
        }
        let Some(stroke) = stroke else {
            recording.refused = Some("That key cannot be used in a shortcut.");
            return true;
        };
        let mut keys = Keys(recording.strokes.clone());
        keys.0.push(stroke);
        if !keys.is_usable() {
            recording.refused = Some(if MAC {
                "Start with cmd, ctrl, option or a function key, so typing still works."
            } else {
                "Start with Ctrl, Alt or a function key, so typing still works."
            });
            return true;
        }
        recording.refused = None;
        recording.strokes = keys.0;
        if recording.strokes.len() >= LONGEST {
            self.keep(cx);
            return true;
        }
        recording.timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SECOND_KEY).await;
            this.update(cx, |this, cx| this.keep(cx)).ok();
        }));
        true
    }

    fn record(&mut self, id: String, instead_of: Option<Keys>, cx: &mut Context<Self>) {
        self.pressed = None;
        self.note = None;
        self.recording = Some(Recording { id, instead_of, strokes: Vec::new(), refused: None, timeout: None });
        cx.notify();
    }

    /// Stores what was recorded.
    fn keep(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(recording) = self.recording.take() else { return };
        if recording.strokes.is_empty() {
            return;
        }
        let new = Keys(recording.strokes);
        let Some(row) = rows(cx).into_iter().find(|row| row.id == recording.id) else { return };
        let text = format!("{} now runs \"{}\".", new.label(), row.label);
        self.edit(row, text, cx, |keys| {
            let at = recording.instead_of.and_then(|old| keys.iter().position(|other| *other == old));
            if let Some(at) = at {
                keys[at] = new.clone();
            }
            // Recording one it already has leaves a single copy.
            let first = keys.iter().position(|other| *other == new);
            let mut ix = 0;
            keys.retain(|other| {
                ix += 1;
                *other != new || first == Some(ix - 1)
            });
            if first.is_none() {
                keys.push(new);
            }
        });
    }

    fn edit(&mut self, row: Row, text: String, cx: &mut Context<Self>, change: impl FnOnce(&mut Vec<Keys>)) {
        let before = changes(cx);
        let mut after = before.clone();
        let mut keys = row.keys;
        change(&mut keys);
        after.insert(row.id, keys);
        self.store(before, &after, text, cx);
    }

    /// Settles a clash by removing the keys where they do nothing anyway.
    fn take_from(&mut self, losers: &[String], keys: &Keys, cx: &mut Context<Self>) {
        let before = changes(cx);
        let mut after = before.clone();
        for row in rows(cx).into_iter().filter(|row| losers.contains(&row.id)) {
            after.insert(row.id, row.keys.into_iter().filter(|other| other != keys).collect());
        }
        self.store(before, &after, format!("{} now does one thing.", keys.label()), cx);
    }

    fn store(&mut self, before: Changes, after: &Changes, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        write_changes(after, cx);
        self.note = Some(Undo { text: text.into(), before: Some(before) });
        cx.notify();
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(Undo { text: text.into(), before: None });
        cx.notify();
    }

    fn reset(&mut self, row: &Row, cx: &mut Context<Self>) {
        let before = changes(cx);
        let mut after = before.clone();
        after.remove(&row.id);
        self.store(before, &after, format!("\"{}\" is back to its usual shortcut.", row.label), cx);
    }

    fn reset_all(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        self.store(changes(cx), &Changes::new(), "All shortcuts are back to the usual ones.", cx);
    }

    fn preset(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(preset) = PRESETS.get(ix) else { return };
        self.recording = None;
        let before = changes(cx);
        let mut after = preset.changes(MAC);
        // Presets only know the app's own actions, so shortcuts of extras stay.
        let extras: Vec<Row> = rows(cx).into_iter().filter(|row| row.own).collect();
        after.extend(
            before
                .iter()
                .filter(|(id, _)| extras.iter().any(|row| row.id == **id))
                .map(|(a, b)| (a.clone(), b.clone())),
        );
        self.store(before, &after, format!("Using the {} shortcuts.", preset.name), cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(file::write(&rows(cx))));
        self.say("Copied every shortcut as text.", cx);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        self.import(&text, "The clipboard holds no shortcuts.", cx);
    }

    fn import(&mut self, text: &str, empty: &'static str, cx: &mut Context<Self>) {
        self.recording = None;
        if text.len() > 512 * 1024 {
            return self.say("That text is too long for a shortcuts file.", cx);
        }
        let read = file::read(text, &rows(cx), MAC);
        if read.keys.is_empty() {
            return self.say(empty, cx);
        }
        let before = changes(cx);
        let mut after = before.clone();
        let count = read.keys.len();
        after.extend(read.keys);
        let mut said = format!("Read shortcuts for {count} {}.", if count == 1 { "action" } else { "actions" });
        match read.skipped {
            0 => {}
            1 => said.push_str(" Skipped 1 entry that made no sense here."),
            skipped => said.push_str(&format!(" Skipped {skipped} entries that made no sense here.")),
        }
        self.store(before, &after, said, cx);
    }

    fn open_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                _ => {
                    return this.update(cx, |this, cx| {
                        this.say("No file window could be opened. Paste the text instead.", cx)
                    });
                }
            };
            let Some(path) = path else { return Ok(()) };
            let text = cx
                .background_executor()
                .spawn(async move {
                    use std::io::Read as _;
                    let mut bytes = Vec::new();
                    let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                    if size > 512 * 1024 {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "that file is too large for shortcuts",
                        ))
                    } else {
                        std::fs::File::open(&path)
                            .and_then(|mut file| file.read_to_end(&mut bytes).map(|_| bytes.clone()))
                    }
                })
                .await;
            this.update(cx, |this, cx| match text {
                Ok(bytes) => this.import(&String::from_utf8_lossy(&bytes), "That file holds no shortcuts.", cx),
                Err(error) => this.say(format!("The file could not be read: {error}"), cx),
            })
        })
        .detach();
    }

    fn save_file(&mut self, cx: &mut Context<Self>) {
        let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&folder, Some("banyancode-shortcuts.txt"));
        let text = file::write(&rows(cx));
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(path)) => path,
                _ => {
                    return this
                        .update(cx, |this, cx| this.say("No file window could be opened. Copy the text instead.", cx));
                }
            };
            let Some(path) = path else { return Ok(()) };
            let done = cx.background_executor().spawn(async move { std::fs::write(path, text) }).await;
            this.update(cx, |this, cx| match done {
                Ok(()) => this.say("Saved your shortcuts.", cx),
                Err(error) => this.say(format!("The file could not be saved: {error}"), cx),
            })
        })
        .detach();
    }

    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let field = match &self.pressed {
            None => div().flex_1().min_w_0().child(
                Input::new(&self.search)
                    .cleanable(true)
                    .prefix(Icon::new(IconName::Search).small().text_color(p.faint)),
            ),
            Some(pressed) => h_flex()
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .px_2()
                .gap_2()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(p.lime)
                .child(if pressed.is_empty() {
                    div().text_sm().text_color(p.muted).child("Press the keys to look for")
                } else {
                    caps(pressed, p)
                })
                .child(div().flex_1())
                .child(div().text_xs().text_color(p.faint).child("Escape goes back")),
        };
        let current = changes(cx);
        let stock = current.is_empty();
        let using = PRESETS.iter().position(|preset| {
            let wanted = preset.changes(MAC);
            rows(cx).iter().filter(|row| !row.own && row.changed).all(|row| wanted.get(&row.id) == Some(&row.keys))
                && wanted.iter().all(|(id, keys)| rows(cx).iter().any(|row| row.id == *id && row.keys == *keys))
        });
        let view = cx.entity();
        let menu_view = view.clone();
        h_flex()
            .gap_2()
            .child(field)
            .child(
                Button::new("press-to-find")
                    .label("Find by keys")
                    .selected(self.pressed.is_some())
                    .tooltip("Press a shortcut to see what it does")
                    .accessibility_label("Find by keys")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.recording = None;
                        this.pressed = if this.pressed.is_some() { None } else { Some(Vec::new()) };
                        cx.notify();
                    })),
            )
            .child(
                Button::new("presets")
                    .label(using.map_or("Presets", |ix| PRESETS[ix].name))
                    .accessibility_label("Presets")
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let usual = view.clone();
                        let menu = menu.item(
                            PopupMenuItem::new("The usual ones")
                                .checked(stock)
                                .on_click(move |_, _, cx| usual.update(cx, |this, cx| this.reset_all(cx))),
                        );
                        PRESETS.iter().enumerate().fold(menu.separator(), |menu, (ix, preset)| {
                            let view = view.clone();
                            menu.item(
                                PopupMenuItem::element(move |_, cx| {
                                    let p = Palette::of(cx);
                                    v_flex()
                                        .py_1()
                                        .child(preset.name)
                                        .child(div().text_xs().text_color(p.muted).child(preset.line))
                                })
                                .checked(using == Some(ix))
                                .on_click(move |_, _, cx| view.update(cx, |this, cx| this.preset(ix, cx))),
                            )
                        })
                    }),
            )
            .child(
                Button::new("shortcut-files")
                    .icon(IconName::Ellipsis)
                    .tooltip("Share, import or reset")
                    .accessibility_label("Share, import or reset")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let item = |name: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
                            let view = menu_view.clone();
                            PopupMenuItem::new(name).on_click(move |_, _, cx| view.update(cx, run))
                        };
                        menu.item(item("Copy as text", Self::copy))
                            .item(item("Paste from the clipboard", Self::paste))
                            .separator()
                            .item(item("Save to a file", Self::save_file))
                            .item(item("Open a file", Self::open_file))
                            .separator()
                            .item(item("Reset all", Self::reset_all))
                    }),
            )
    }

    fn summary(&self, rows: &[Told], p: Palette, cx: &mut Context<Self>) -> Div {
        let count = |filter: Filter| rows.iter().filter(|told| told.passes(filter)).count();
        let tabs = [(Filter::All, "All"), (Filter::Changed, "Changed"), (Filter::Clashes, "Clashes")];
        let tabs = tabs.map(|(filter, name)| {
            let active = self.filter == filter;
            let tab = Button::new(name)
                .xsmall()
                .label(format!("{name} {}", count(filter)))
                .accessibility_label(name)
                .selected(active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    cx.notify();
                }));
            if active { tab } else { tab.ghost() }
        });
        h_flex().h(px(28.)).gap_1().children(tabs).child(div().flex_1()).when_some(self.note.as_ref(), |bar, note| {
            bar.child(div().min_w_0().truncate().text_sm().text_color(p.muted).child(note.text.clone())).when(
                note.before.is_some(),
                |bar| {
                    bar.child(Button::new("undo-shortcuts").xsmall().label("Undo").on_click(cx.listener(
                        |this, _, _, cx| {
                            let Some(before) = this.note.take().and_then(|note| note.before) else { return };
                            write_changes(&before, cx);
                            cx.notify();
                        },
                    )))
                },
            )
        })
    }

    fn row(&self, told: &Told, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = &told.row;
        let recording = self.recording.as_ref().filter(|recording| recording.id == row.id);
        let id = |part: &str| SharedString::from(format!("{part}-{}", row.id));
        let chips = row.keys.iter().enumerate().map(|(ix, keys)| {
            if let Some(recording) = recording.filter(|recording| recording.instead_of.as_ref() == Some(keys)) {
                return recorder(recording, p).into_any_element();
            }
            let spoken = keys.label();
            let warned = told.problems.iter().any(|(owner, problem)| *owner == ix && problem.warn);
            let (change, remove) = (row.clone(), row.clone());
            let (old, gone) = (keys.clone(), keys.clone());
            let group = id(&format!("group-{ix}"));
            h_flex()
                .group(group.clone())
                .h(px(26.))
                .rounded(p.corners.normal)
                .border_1()
                .border_color(if warned { p.amber } else { p.line_strong })
                .bg(p.bg)
                .child(
                    div()
                        .id(id(&format!("keys-{ix}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("Change {spoken} for {}", row.label)))
                        .tab_index(0)
                        .px_2()
                        .h_full()
                        .flex()
                        .items_center()
                        .rounded(p.corners.normal)
                        .cursor_pointer()
                        .hover(|chip| chip.bg(p.lifted))
                        .focus_visible(|chip| chip.bg(p.lifted))
                        .child(caps(&keys.0, p))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.record(change.id.clone(), Some(old.clone()), cx);
                        })),
                )
                .child(
                    div()
                        .id(id(&format!("remove-{ix}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("Remove {spoken} from {}", row.label)))
                        .tab_index(0)
                        .w(px(20.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(p.corners.normal)
                        .cursor_pointer()
                        .text_color(p.faint)
                        .hover(|button| button.bg(p.lifted).text_color(p.text))
                        .focus_visible(|button| button.bg(p.lifted).text_color(p.text))
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let text = format!("{} no longer runs \"{}\".", gone.label(), remove.label);
                            let gone = gone.clone();
                            this.edit(remove.clone(), text, cx, |keys| keys.retain(|keys| *keys != gone));
                        })),
                )
                .into_any_element()
        });
        let adding = recording.filter(|recording| recording.instead_of.is_none());
        let (add, reset) = (row.id.clone(), row.clone());
        let none = row.keys.is_empty() && adding.is_none();
        let warnings: Vec<Div> = match recording {
            Some(recording) => {
                let hint = match (recording.refused, recording.strokes.len()) {
                    (Some(refused), _) => (p.amber, refused),
                    (None, 0) => (p.muted, "Press the new shortcut. Escape cancels."),
                    (None, _) => (p.muted, "Press a second key for a chord, or enter to keep this one."),
                };
                vec![div().text_xs().text_color(hint.0).child(hint.1)]
            }
            None => told
                .problems
                .iter()
                .map(|(ix, problem)| {
                    let tone = if problem.warn { p.amber } else { p.faint };
                    let line = h_flex().gap_1().text_xs().text_color(tone).child(problem.text.clone());
                    if problem.losers.is_empty() {
                        return line;
                    }
                    let (losers, keys) = (problem.losers.clone(), row.keys.get(*ix).cloned());
                    line.child(
                        Button::new(id(&format!("only-{ix}")))
                            .ghost()
                            .xsmall()
                            .label("Remove there")
                            .accessibility_label(SharedString::from(format!("Use only for {}", row.label)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(keys) = &keys else { return };
                                this.take_from(&losers, keys, cx);
                            })),
                    )
                })
                .collect(),
        };
        h_flex()
            .id(id("shortcut"))
            .w_full()
            .flex_none()
            .min_h(px(44.))
            .py(px(7.))
            .px_2()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .when(recording.is_some(), |line| line.bg(p.lifted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().truncate().text_sm().child(row.label.clone()))
                            .when(row.changed, |line| {
                                line.child(div().flex_none().text_xs().text_color(p.faint).child("Changed"))
                            }),
                    )
                    .children(warnings),
            )
            .child(
                h_flex()
                    .flex_none()
                    .max_w(px(420.))
                    .flex_wrap()
                    .justify_end()
                    .gap_1()
                    .when(none, |line| line.child(div().px_1().text_sm().text_color(p.faint).child("None")))
                    .children(chips)
                    .children(adding.map(|recording| recorder(recording, p))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(52.))
                    .justify_end()
                    .gap_1()
                    .when(row.changed, |line| {
                        line.child(
                            Button::new(id("reset"))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Undo2)
                                .tooltip("Back to the usual shortcut")
                                .accessibility_label(SharedString::from(format!("Reset {}", row.label)))
                                .on_click(cx.listener(move |this, _, _, cx| this.reset(&reset, cx))),
                        )
                    })
                    .child(
                        Button::new(id("add"))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip("Record a shortcut")
                            .accessibility_label(SharedString::from(format!("Record a shortcut for {}", row.label)))
                            .on_click(cx.listener(move |this, _, _, cx| this.record(add.clone(), None, cx))),
                    ),
            )
            .into_any_element()
    }

    /// What the pressed keys do outside this list.
    fn elsewhere(&self, fixed: &[Fixed], shown: usize, p: Palette) -> Option<Div> {
        let pressed = self.pressed.as_ref().filter(|pressed| !pressed.is_empty())?;
        let used = fixed.iter().find(|other| other.typing && other.keys.0 == *pressed);
        let text = match used {
            Some(used) => format!("While you type, {} is \"{}\".", label(pressed), spoken(&used.action)),
            None if shown == 0 => format!("{} is free.", label(pressed)),
            None => return None,
        };
        Some(div().px_2().py_2().text_sm().text_color(p.muted).child(text))
    }
}

/// A row with what is wrong with each of its shortcuts.
struct Told {
    row: Row,
    problems: Vec<(usize, Problem)>,
}

impl Told {
    fn passes(&self, filter: Filter) -> bool {
        match filter {
            Filter::All => true,
            Filter::Changed => self.row.changed,
            Filter::Clashes => self.problems.iter().any(|(_, problem)| problem.warn),
        }
    }
}

fn tell(rows: &[Row], fixed: &[Fixed]) -> Vec<Told> {
    rows.iter()
        .map(|row| {
            let found = row.keys.iter().enumerate().flat_map(|(ix, keys)| {
                // The app's own table needs no footnotes, only real clashes.
                problems(row, keys, rows, fixed)
                    .into_iter()
                    .filter(|problem| problem.warn || row.changed)
                    .map(move |problem| (ix, problem))
            });
            Told { problems: found.collect(), row: row.clone() }
        })
        .collect()
}

/// Every word of the query must be in the name or in the shortcuts.
fn matches(row: &Row, query: &str) -> bool {
    let mut text = row.label.to_lowercase();
    for keys in &row.keys {
        text.push(' ');
        text.push_str(&keys.label().to_lowercase());
        text.push(' ');
        text.push_str(&keys.binding(MAC));
    }
    query.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

fn changes(cx: &App) -> Changes {
    read_changes(&crate::own::options::<Options>(Settings::get(cx), KEY))
}

/// `input::SelectAll` as "select all".
fn spoken(action: &str) -> String {
    let mut text = String::new();
    for c in action.rsplit("::").next().unwrap_or_default().chars() {
        if c.is_uppercase() && !text.is_empty() {
            text.push(' ');
        }
        text.extend(c.to_lowercase());
    }
    text
}

fn caps(strokes: &[Stroke], p: Palette) -> Div {
    let mut line = h_flex().gap_1().text_xs().whitespace_nowrap();
    for (ix, stroke) in strokes.iter().enumerate() {
        if ix > 0 {
            line = line.child(div().text_color(p.faint).child("then"));
        }
        line = line.child(div().text_color(p.text).child(label(std::slice::from_ref(stroke))));
    }
    line
}

fn recorder(recording: &Recording, p: Palette) -> Div {
    h_flex()
        .h(px(26.))
        .min_w(px(110.))
        .px_2()
        .gap_1()
        .justify_center()
        .rounded(p.corners.normal)
        .border_1()
        .border_color(p.lime)
        .bg(p.bg)
        .child(if recording.strokes.is_empty() {
            div().text_xs().text_color(p.muted).child("Press keys")
        } else {
            caps(&recording.strokes, p).child(div().text_color(p.faint).child("then?"))
        })
}

impl Render for ShortcutsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let fixed = fixed(cx);
        let all = tell(&rows(cx), &fixed);
        let query = self.search.read(cx).value().trim().to_owned();
        let shown: Vec<&Told> = all
            .iter()
            .filter(|told| told.passes(self.filter))
            .filter(|told| match &self.pressed {
                Some(pressed) => pressed.is_empty() || told.row.keys.iter().any(|keys| keys.starts(pressed)),
                None => matches(&told.row, &query),
            })
            .collect();
        let mut count = shown.len();
        let mut lines: Vec<AnyElement> = Vec::new();
        for (own, title) in [(false, "The app"), (true, "Your extras")] {
            let section: Vec<AnyElement> =
                shown.iter().filter(|told| told.row.own == own).map(|told| self.row(told, p, cx)).collect();
            if section.is_empty() {
                continue;
            }
            lines.push(
                div()
                    .flex_none()
                    .px_2()
                    .pt_3()
                    .pb_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.faint)
                    .child(title)
                    .into_any_element(),
            );
            lines.extend(section);
        }
        // These are held while the pointer does the work, so there is nothing to change.
        let held = [
            ("Look inside a file", if MAC { "Hold option and point at it" } else { "Hold alt and point at it" }),
            ("Turn the code map", "Hold shift and drag"),
        ];
        if matches!(self.filter, Filter::All) && self.pressed.is_none() {
            let found = held.iter().filter(|(label, keys)| {
                let query = query.to_lowercase();
                label.to_lowercase().contains(&query) || keys.to_lowercase().contains(&query)
            });
            for (label, keys) in found {
                count += 1;
                let row = h_flex().flex_none().px_2().h(px(30.)).gap_2().text_sm().child(div().flex_1().child(*label));
                lines.push(row.child(div().text_xs().text_color(p.muted).child(*keys)).into_any_element());
            }
        }
        let elsewhere = self.elsewhere(&fixed, count, p);
        let empty = (count == 0 && elsewhere.is_none()).then(|| {
            let text = match self.filter {
                Filter::Clashes if query.is_empty() => "Nothing clashes.",
                Filter::Changed if query.is_empty() => "You have not changed any shortcut.",
                _ => "Nothing matches.",
            };
            div().px_2().py_3().text_sm().text_color(p.muted).child(text)
        });
        v_flex().size_full().gap_2().child(self.toolbar(p, cx)).child(self.summary(&all, p, cx)).child(
            v_flex()
                .id("shortcut-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pr_2()
                .children(elsewhere)
                .children(empty)
                .children(lines),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_reads_names_and_keys() {
        let keys = Keys::parse("main-shift-p", MAC).into_iter().collect();
        let row = Row { id: "A".into(), label: "Command palette".into(), keys, changed: false, own: false };
        assert!(matches(&row, ""));
        assert!(matches(&row, "pal"));
        assert!(matches(&row, "shift-p"));
        assert!(matches(&row, "command shift"));
        assert!(!matches(&row, "terminal"));
    }

    #[test]
    fn built_in_actions_read_as_words() {
        assert_eq!(spoken("input::SelectAll"), "select all");
        assert_eq!(spoken("Copy"), "copy");
    }
}
