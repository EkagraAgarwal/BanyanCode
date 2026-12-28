//! Searches kept by name, with how much is new in each since it was last looked at.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use banyan_client::Millis;
use banyan_client::index::Query;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::{Confirm, Dialog};
use gpui_kit::component::input::{Enter, Escape, Input, InputState};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, Global, KeyBinding, KeyDownEvent,
    SharedString, Subscription, Task, WeakEntity, Window, actions, div, px,
};
use serde::{Deserialize, Serialize};

use super::Feature;
use super::reach::Reach;
use super::search::{Filed, Library, Search, clock, hit_row};
use crate::state::now;
use crate::theme::Palette;

actions!(banyan_find, [SavedSearches]);

const FILE: &str = "native-saved-searches.json";
/// Counting again on every burst of streamed text would be wasted work.
const EVERY: Duration = Duration::from_secs(1);

pub const FEATURE: Feature = Feature {
    id: "saved",
    label: "Saved searches",
    line: "Keep searches by name, see what is new in each, and be told about new matches.",
    action: || Box::new(SavedSearches),
    keys: |cx| {
        let key = if cfg!(target_os = "macos") { "cmd-shift-s" } else { "ctrl-shift-s" };
        cx.bind_keys([KeyBinding::new(key, SavedSearches, None)]);
    },
    make: |reach, _, cx| {
        let saved = cx.new(|cx| Saved::new(reach, cx));
        cx.set_global(Current(saved.downgrade()));
        saved.into()
    },
    listen: |root, view| {
        let Ok(view) = view.clone().downcast::<Saved>() else { return root };
        root.on_action(move |_: &SavedSearches, window, cx| Panel::open(view.clone(), None, window, cx))
    },
};

struct Current(WeakEntity<Saved>);

impl Global for Current {}

/// Offers to save a query. Used by the search dialog, which this closes.
pub fn keep(query: String, window: &mut Window, cx: &mut App) {
    let Some(saved) = cx.try_global::<Current>().and_then(|current| current.0.upgrade()) else { return };
    Panel::open(saved, Some(query), window, cx);
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Item {
    name: String,
    query: String,
    /// When its results were last opened.
    looked: Millis,
    /// Say so when a new match arrives.
    watch: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum File {
    Reading,
    Ready,
    Unreadable,
}

#[derive(Debug, PartialEq)]
struct Trouble {
    text: String,
    /// The file is still there and holds something that must not be overwritten.
    in_the_way: bool,
}

pub struct Saved {
    reach: Reach,
    library: Entity<Library>,
    /// Its own search dialog, so saved searches also open while the search feature is off.
    search: Entity<Search>,
    items: Vec<Item>,
    /// New matches of each item, in the same order.
    news: Vec<usize>,
    /// Matches older than this were already told, or were there when the app started.
    told: Vec<Millis>,
    file: File,
    counting: Option<Task<()>>,
    /// Something arrived while counting.
    again: bool,
    writes: Arc<Mutex<u64>>,
    generation: u64,
    _subscription: Subscription,
}

impl Saved {
    fn new(reach: Reach, cx: &mut Context<Self>) -> Self {
        let library = Library::shared(&reach.state, cx);
        let subscription = cx.subscribe(&library, |this, _, _: &Filed, cx| this.count(cx));
        let search = cx.new(|_| Search::new(reach.clone(), library.clone()));
        let read = cx.background_executor().spawn(async { path().map(|path| load(&path)) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.file = File::Ready;
                match read {
                    Some(Ok(items)) => {
                        let early = !this.items.is_empty();
                        this.take_in(items);
                        if early {
                            this.save(cx);
                        }
                    }
                    Some(Err(trouble)) => {
                        if trouble.in_the_way {
                            this.file = File::Unreadable;
                        }
                        this.reach.state.update(cx, |state, cx| state.notice(trouble.text, cx));
                    }
                    None => {}
                }
                this.count(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            reach,
            library,
            search,
            items: Vec::new(),
            news: Vec::new(),
            told: Vec::new(),
            file: File::Reading,
            counting: None,
            again: false,
            writes: Arc::default(),
            generation: 0,
            _subscription: subscription,
        }
    }

    fn take_in(&mut self, items: Vec<Item>) {
        self.told.splice(0..0, items.iter().map(|_| now()));
        self.news.splice(0..0, items.iter().map(|_| 0));
        self.items.splice(0..0, items);
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        if self.counting.is_some() {
            self.again = true;
            return;
        }
        if self.items.is_empty() {
            return;
        }
        self.counting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EVERY).await;
            let Ok((items, index)) = this.update(cx, |this, cx| (this.items.clone(), this.library.read(cx).index()))
            else {
                return;
            };
            let clock = clock();
            let counted = cx.background_executor().spawn(async move {
                let index = index.read().unwrap_or_else(PoisonError::into_inner);
                let count = |item: Item| {
                    let (count, newest) = index.newer(&Query::parse(&item.query, clock), item.looked);
                    (item, count, newest)
                };
                items.into_iter().map(count).collect::<Vec<_>>()
            });
            let counted = counted.await;
            this.update(cx, |this, cx| {
                for (item, count, newest) in counted {
                    // Changed or removed while counting: the next count gets it right.
                    let Some(at) = this.items.iter().position(|known| *known == item) else { continue };
                    this.news[at] = count;
                    let Some(hit) = newest.filter(|hit| hit.at > this.told[at]) else { continue };
                    this.told[at] = hit.at;
                    if item.watch {
                        let row = hit_row(&hit, clock, Palette::of(cx));
                        let text = format!("New in {}: {}", item.name, row.label);
                        this.reach.state.update(cx, |state, cx| state.notice(text, cx));
                    }
                }
                this.counting = None;
                if std::mem::take(&mut this.again) {
                    this.count(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn add(&mut self, name: String, query: String, cx: &mut Context<Self>) {
        let looked = self.library.read(cx).latest();
        self.items.push(Item { name, query, looked, watch: false });
        self.news.push(0);
        self.told.push(looked);
        self.save(cx);
    }

    fn remove(&mut self, at: usize, cx: &mut Context<Self>) -> Option<Item> {
        if at >= self.items.len() {
            return None;
        }
        self.news.remove(at);
        self.told.remove(at);
        let item = self.items.remove(at);
        self.save(cx);
        Some(item)
    }

    fn put_back(&mut self, at: usize, item: Item, cx: &mut Context<Self>) {
        let at = at.min(self.items.len());
        self.items.insert(at, item);
        self.news.insert(at, 0);
        self.told.insert(at, self.library.read(cx).latest());
        self.save(cx);
    }

    fn change(&mut self, at: usize, edit: impl FnOnce(&mut Item), cx: &mut Context<Self>) {
        let Some(item) = self.items.get_mut(at) else { return };
        edit(item);
        self.save(cx);
    }

    fn show(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let latest = self.library.read(cx).latest();
        let Some(item) = self.items.get_mut(at) else { return };
        item.looked = latest;
        let query = item.query.clone();
        self.news[at] = 0;
        self.save(cx);
        self.search.update(cx, |search, cx| search.open(Some(&query), window, cx));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.count(cx);
        cx.notify();
        // Writing now would replace what the file holds.
        if self.file == File::Unreadable {
            let text = "This change to your saved searches lasts until you close the app: their file cannot be read.";
            return self.reach.state.update(cx, |state, cx| state.notice(text, cx));
        }
        if self.file == File::Reading || cfg!(test) {
            return;
        }
        self.generation += 1;
        let (items, writes, generation) = (self.items.clone(), self.writes.clone(), self.generation);
        let written = cx.background_executor().spawn(async move {
            let mut last = writes.lock().unwrap_or_else(PoisonError::into_inner);
            if *last > generation {
                return Ok(());
            }
            *last = generation;
            path().map_or(Ok(()), |path| write(&path, &items))
        });
        let state = self.reach.state.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = written.await {
                cx.update(|cx| {
                    state.update(cx, |state, cx| state.notice(format!("Could not save your searches: {error}"), cx))
                });
            }
        })
        .detach();
    }
}

impl Render for Saved {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn path() -> Option<PathBuf> {
    Some(crate::settings::path()?.with_file_name(FILE))
}

/// Reads the list. A damaged file is set aside, and the answer says where, so nothing is overwritten.
fn load(path: &Path) -> Result<Vec<Item>, Trouble> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Trouble { text: format!("Could not read your saved searches: {error}"), in_the_way: true });
        }
    };
    serde_json::from_str(&text).map_err(|_| {
        let aside = path.with_extension("damaged.json");
        let moved = std::fs::rename(path, &aside);
        let text = match &moved {
            Ok(()) => format!("Your saved searches could not be read. The file was kept as {}.", aside.display()),
            Err(error) => format!("Your saved searches could not be read or set aside: {error}"),
        };
        Trouble { text, in_the_way: moved.is_err() }
    })
}

fn write(path: &Path, items: &[Item]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // A crash halfway leaves the old file whole.
    let half = path.with_extension("json.new");
    std::fs::write(&half, serde_json::to_string_pretty(items)?)?;
    std::fs::rename(half, path)
}

/// The dialog with the list.
struct Panel {
    saved: Entity<Saved>,
    selected: usize,
    /// A query about to be saved, with the field for its name.
    draft: Option<(String, Entity<InputState>)>,
    renaming: Option<(usize, Entity<InputState>)>,
    removed: Option<(usize, Item)>,
    focus: FocusHandle,
    _saved: Subscription,
}

impl Panel {
    fn open(saved: Entity<Saved>, draft: Option<String>, window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) {
            window.close_all_dialogs(cx);
        }
        let view = cx.new(|cx| {
            let mut panel = Self {
                _saved: cx.observe(&saved, |_, _, cx| cx.notify()),
                saved,
                selected: 0,
                draft: None,
                renaming: None,
                removed: None,
                focus: cx.focus_handle(),
            };
            if let Some(query) = draft {
                let input = panel.field("Name this search", "", window, cx);
                panel.draft = Some((query, input));
            }
            panel
        });
        let shown = view.clone();
        window.open_dialog(cx, move |dialog: Dialog, window, _| {
            dialog
                .w((window.viewport_size().width - px(48.)).min(px(560.)))
                .margin_top(window.viewport_size().height * 0.12)
                .close_button(false)
                .child(shown.clone())
        });
        // The dialog takes focus as it opens, so the list asks for it afterwards.
        window.defer(cx, move |window, cx| {
            let panel = view.read(cx);
            match panel.draft.as_ref().map(|(_, input)| input.clone()) {
                Some(input) => input.update(cx, |input, cx| input.focus(window, cx)),
                None => panel.focus.clone().focus(window, cx),
            }
        });
    }

    fn field(
        &self,
        placeholder: &'static str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let text = text.to_owned();
        cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(text))
    }

    /// Enter, which would otherwise close the dialog. On a button it stays the button's own.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on =
            |input: Option<&Entity<InputState>>| input.is_some_and(|input| input.focus_handle(cx).is_focused(window));
        let renaming = on(self.renaming.as_ref().map(|(_, input)| input));
        let naming = on(self.draft.as_ref().map(|(_, input)| input));
        if renaming || naming || self.focus.is_focused(window) {
            cx.stop_propagation();
        }
        if renaming {
            return self.renamed(window, cx);
        }
        if naming {
            return self.keep(window, cx);
        }
        if self.focus.is_focused(window) {
            self.show(self.selected, window, cx);
        }
    }

    /// Saves the draft. Without a name it goes by its query.
    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((query, input)) = self.draft.take() else { return };
        let name = input.read(cx).value().trim().to_owned();
        let name = if name.is_empty() { query.clone() } else { name };
        self.saved.update(cx, |saved, cx| saved.add(name, query, cx));
        self.selected = self.saved.read(cx).items.len().saturating_sub(1);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn rename(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.saved.read(cx).items.get(at).map(|item| item.name.clone()) else { return };
        let input = self.field("Name", &name, window, cx);
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.renaming = Some((at, input));
        cx.notify();
    }

    fn renamed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, input)) = self.renaming.take() else { return };
        let name = input.read(cx).value().trim().to_owned();
        if !name.is_empty() {
            self.saved.update(cx, |saved, cx| saved.change(at, |item| item.name = name, cx));
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn remove(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(item) = self.saved.update(cx, |saved, cx| saved.remove(at, cx)) else { return };
        self.renaming = None;
        self.removed = Some((at, item));
        self.selected = self.selected.min(self.saved.read(cx).items.len().saturating_sub(1));
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some((at, item)) = self.removed.take() else { return };
        self.saved.update(cx, |saved, cx| saved.put_back(at, item, cx));
        self.selected = at;
        cx.notify();
    }

    fn show(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if at >= self.saved.read(cx).items.len() {
            return;
        }
        window.close_dialog(cx);
        self.saved.update(cx, |saved, cx| saved.show(at, window, cx));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The fields handle their own keys.
        if !self.focus.is_focused(window) {
            return;
        }
        let count = self.saved.read(cx).items.len();
        match event.keystroke.key.as_str() {
            "down" if count > 0 => self.selected = (self.selected + 1) % count,
            "up" if count > 0 => self.selected = (self.selected + count - 1) % count,
            "delete" => return self.remove(self.selected, cx),
            "f2" => return self.rename(self.selected, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, at: usize, item: &Item, news: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let icon = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new((id, at)).ghost().xsmall().icon(icon).tooltip(tip)
        };
        let renaming = self.renaming.as_ref().filter(|(ix, _)| *ix == at);
        let name = match renaming {
            Some((_, input)) => div().child(Input::new(input).xsmall()),
            None => div().truncate().text_sm().child(item.name.clone()),
        };
        let bell = if item.watch { IconName::BellRing } else { IconName::Bell };
        let tip = if item.watch { "Stop telling me about new matches" } else { "Tell me about new matches" };
        h_flex()
            .id(("saved", at))
            .h(px(46.))
            .px_2()
            .gap_2()
            .rounded(px(7.))
            .cursor_pointer()
            .when(at == self.selected, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(
                v_flex().flex_1().min_w_0().child(name).child(
                    div()
                        .truncate()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(p.muted)
                        .child(item.query.clone()),
                ),
            )
            .when(news > 0, |row| {
                row.child(div().flex_none().text_xs().text_color(p.lime).child(format!("{news} new")))
            })
            .child(
                h_flex()
                    .id(("saved-actions", at))
                    .flex_none()
                    // A press on a button must not also open the search.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(icon("saved-watch", bell, tip).selected(item.watch).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.saved.update(cx, |saved, cx| saved.change(at, |item| item.watch = !item.watch, cx));
                        },
                    )))
                    .child(
                        icon("saved-rename", IconName::Pencil, "Rename")
                            .on_click(cx.listener(move |this, _, window, cx| this.rename(at, window, cx))),
                    )
                    .child(
                        icon("saved-remove", IconName::Trash, "Remove")
                            .on_click(cx.listener(move |this, _, _, cx| this.remove(at, cx))),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.renaming.is_none() {
                    this.show(at, window, cx);
                }
            }))
            .into_any_element()
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let saved = self.saved.read(cx);
        let items: Vec<(Item, usize)> = saved.items.iter().cloned().zip(saved.news.iter().copied()).collect();
        let empty = items.is_empty() && self.draft.is_none();
        let rows: Vec<AnyElement> =
            items.iter().enumerate().map(|(at, (item, news))| self.row(at, item, *news, cx)).collect();
        v_flex()
            .track_focus(&self.focus)
            .gap_2()
            .on_key_down(cx.listener(Self::key))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| this.accept(window, cx)))
            .capture_action(cx.listener(|this, _: &Confirm, window, cx| this.accept(window, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.renaming.take().is_some() {
                    this.focus.focus(window, cx);
                    cx.stop_propagation();
                    return cx.notify();
                }
                window.close_dialog(cx);
            }))
            .child(div().px_2().font_weight(FontWeight::MEDIUM).child("Saved searches"))
            .children(self.draft.as_ref().map(|(query, input)| {
                v_flex()
                    .p_2()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line)
                    .child(
                        h_flex().gap_2().child(div().flex_1().child(Input::new(input).small())).child(
                            Button::new("saved-keep")
                                .primary()
                                .small()
                                .label("Save")
                                .on_click(cx.listener(|this, _, window, cx| this.keep(window, cx))),
                        ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(p.muted)
                            .child(query.clone()),
                    )
            }))
            .when(empty, |list| {
                let key = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
                list.child(div().px_2().text_sm().text_color(p.muted).child(format!(
                    "Nothing saved yet. Switch on Search everything, search with {key}+Shift+F, then press Save."
                )))
            })
            .child(
                v_flex()
                    .id("saved-rows")
                    .max_h(window.viewport_size().height * 0.55)
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(self.removed.as_ref().map(|(_, item)| {
                h_flex()
                    .px_2()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(SharedString::from(format!("Removed {}.", item.name)))
                    .child(
                        Button::new("saved-undo")
                            .ghost()
                            .xsmall()
                            .label("Undo")
                            .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
                    )
            }))
            .when(!empty, |list| {
                list.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(p.faint)
                        .child("Enter opens it. F2 renames, Delete removes. New is counted since you last opened it."),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_survives_a_round_trip_and_damage() {
        let folder = std::env::temp_dir().join(format!("banyan-saved-{}", std::process::id()));
        let path = folder.join(FILE);
        assert_eq!(load(&path), Ok(Vec::new()));
        let items = vec![Item { name: "Failures".into(), query: "is:failed".into(), looked: 5.0, watch: true }];
        write(&path, &items).unwrap();
        assert_eq!(load(&path), Ok(items));
        std::fs::write(&path, "[{\"name\":\"Old\"}]").unwrap();
        assert_eq!(load(&path).unwrap()[0].name, "Old");
        std::fs::write(&path, "not json").unwrap();
        assert!(!load(&path).unwrap_err().in_the_way);
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(path.with_extension("damaged.json")).unwrap(), "not json");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
