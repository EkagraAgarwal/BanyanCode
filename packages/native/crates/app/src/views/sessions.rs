//! The session list: project switcher, search and every top-level session.

use std::rc::Rc;
use std::time::Duration;

use banyan_client::store::Change;
use banyan_client::{Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{IconName, Sizable, VirtualListScrollHandle, WindowExt, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, KeyDownEvent, PathPromptOptions,
    ScrollStrategy, SharedString, Size, Subscription, Task, WeakEntity, Window, div, px, size,
};
use rustc_hash::FxHashMap;

use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;

const DAY: f64 = 86_400_000.0;
const MINUTE: Duration = Duration::from_secs(60);
const HEADER: f32 = 28.0;
const ROW: f32 = 50.0;

pub struct Sessions {
    state: Entity<AppState>,
    search: Entity<InputState>,
    rows: Rc<Vec<Row>>,
    sizes: Rc<Vec<Size<gpui_kit::Pixels>>>,
    /// Where the keyboard is.
    selected: Option<Id>,
    renaming: Option<Renaming>,
    /// Sessions opened here, so their unread mark clears before the server says so.
    seen: FxHashMap<Id, Millis>,
    scroll: VirtualListScrollHandle,
    focus: FocusHandle,
    _clock: Task<()>,
    _subscriptions: Vec<Subscription>,
}

struct Renaming {
    id: Id,
    input: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header(SharedString),
    Session(Id),
}

impl Sessions {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search sessions"));
        let subscriptions = vec![
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| {
                // Streaming text changes nothing here, so it must not rebuild the list.
                if matches!(
                    signal,
                    Signal::Active
                        | Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms)
                ) {
                    if window.is_window_active() {
                        this.mark_seen(cx);
                    }
                    this.rebuild(cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.mark_seen(cx);
                }
            }),
            cx.subscribe(&search, |this, _, event, cx| match event {
                InputEvent::Change => {
                    this.selected = None;
                    this.rebuild(cx);
                }
                InputEvent::PressEnter { .. } => this.open_selected(cx),
                _ => {}
            }),
            cx.observe_global::<Settings>(|this, cx| this.rebuild(cx)),
        ];
        // Ages and day headers grow old even when nothing happens.
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MINUTE).await;
                if this.update(cx, |this: &mut Self, cx| this.rebuild(cx)).is_err() {
                    return;
                }
            }
        });
        let mut this = Self {
            state,
            search,
            rows: Rc::default(),
            sizes: Rc::default(),
            selected: None,
            renaming: None,
            seen: FxHashMap::default(),
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle(),
            _clock: clock,
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let settings = Settings::get(cx);
        let scale = (settings.font_size / 14.0).max(1.0);
        let (by_project, height) = (settings.group_by_project, settings.density.row(ROW) * scale);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let state = self.state.read(cx);
        let items: Vec<Item> = state
            .store
            .roots()
            .into_iter()
            .filter(|session| {
                query.is_empty()
                    || title_of(session.info.title.as_deref()).to_lowercase().contains(&query)
                    || folder(&session.info.location.directory).to_lowercase().contains(&query)
            })
            .map(|session| Item {
                id: session.info.id.clone(),
                updated: session.info.time.updated,
                project: folder(&session.info.location.directory).to_owned(),
            })
            .collect();
        let rows = group(&items, by_project, now(), crate::words::local_offset(now()));
        self.sizes = Rc::new(
            rows.iter()
                .map(|row| size(px(0.), px(if matches!(row, Row::Header(_)) { HEADER * scale } else { height })))
                .collect(),
        );
        self.rows = Rc::new(rows);
        cx.notify();
    }

    fn ids(&self) -> impl Iterator<Item = (usize, &Id)> {
        self.rows.iter().enumerate().filter_map(|(ix, row)| match row {
            Row::Session(id) => Some((ix, id)),
            Row::Header(_) => None,
        })
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let ids: Vec<(usize, Id)> = self.ids().map(|(ix, id)| (ix, id.clone())).collect();
        if ids.is_empty() {
            return;
        }
        let current = self.selected.as_ref().or(self.state.read(cx).active.as_ref());
        let at = current.and_then(|current| ids.iter().position(|(_, id)| id == current));
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(ids.len() - 1));
        let (row, id) = ids[next].clone();
        self.selected = Some(id);
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        let first = self.ids().next().map(|(_, id)| id.clone());
        if let Some(id) = self.selected.clone().or(first) {
            self.open(id, cx);
        }
    }

    fn open(&mut self, id: Id, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        self.state.update(cx, |state, cx| state.open(id, cx));
        self.mark_seen(cx);
        cx.notify();
    }

    /// The open session is read, however it was opened, and stays read when it finishes in front of the user.
    fn mark_seen(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(session) = state.active.as_ref().and_then(|id| state.store.session(id)) else { return };
        let (id, time) = (session.info.id.clone(), &session.info.time);
        let Some(idle) = time.idle.filter(|_| unread(time.idle, time.viewed, self.seen.get(&id).copied())) else {
            return;
        };
        self.seen.insert(id.clone(), idle);
        self.state.update(cx, |state, cx| {
            if state.api.is_some() {
                state.call("mark it read", cx, |api| api.mark_viewed(&id, idle));
            }
        });
    }

    fn rename(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.state.read(cx).store.session(&id).and_then(|session| session.info.title.clone());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title.unwrap_or_default()));
        let subscription = cx.subscribe(&input, |this, input, event, cx| match event {
            InputEvent::PressEnter { .. } => {
                let title = input.read(cx).value().trim().to_owned();
                let Some(renaming) = this.renaming.take() else { return };
                if !title.is_empty() {
                    this.state.update(cx, |state, cx| {
                        state.call("rename the session", cx, |api| api.rename_session(&renaming.id, &title));
                    });
                }
                cx.notify();
            }
            InputEvent::Blur => {
                this.renaming = None;
                cx.notify();
            }
            _ => {}
        });
        // The menu hands focus back as it closes, so the field takes it afterwards.
        let field = input.clone();
        window.defer(cx, move |window, cx| field.update(cx, |input, cx| input.focus(window, cx)));
        self.renaming = Some(Renaming { id, input, _subscription: subscription });
        cx.notify();
    }

    fn row(&self, ix: usize, view: &WeakEntity<Self>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let id = match &self.rows[ix] {
            Row::Header(label) => {
                return h_flex()
                    .size_full()
                    .px_3()
                    .items_end()
                    .pb_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.faint)
                    .child(label.clone())
                    .into_any_element();
            }
            Row::Session(id) => id.clone(),
        };
        let state = self.state.read(cx);
        let Some(session) = state.store.session(&id) else { return div().into_any_element() };
        let open = state.active.as_ref() == Some(&id);
        let selected = self.selected.as_ref() == Some(&id);
        let working = working(state, &id);
        let needs_you = needs_you(state, &id);
        let unread = !open && unread(session.info.time.idle, session.info.time.viewed, self.seen.get(&id).copied());
        let title: SharedString = title_of(session.info.title.as_deref()).to_owned().into();
        let mut detail =
            format!("{} · {}", folder(&session.info.location.directory), relative(session.info.time.updated, now()));
        if working > 0 {
            detail.push_str(&format!(" · {working} working"));
        }
        let dot = p.run(session.run);
        let renaming = self.renaming.as_ref().filter(|renaming| renaming.id == id);
        let name = match renaming {
            Some(renaming) => div()
                // A click in the field must not also open the session.
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Input::new(&renaming.input).xsmall()),
            None => div().truncate().text_sm().when(unread, |title| title.font_weight(FontWeight::MEDIUM)).child(title),
        };
        let group = SharedString::from(format!("session-{ix}"));
        let menu_view = view.clone();
        let context_view = view.clone();
        let menu_id = id.clone();
        let context_id = id.clone();
        let click_id = id.clone();
        let _ = window;
        h_flex()
            .id(SharedString::from(format!("session-{id}")))
            .group(group.clone())
            .size_full()
            .px_2()
            .gap_2()
            .rounded(p.corners.large)
            .cursor_pointer()
            .border_1()
            .border_color(if selected { p.line_strong } else { gpui_kit::transparent_black() })
            .when(open, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .child(div().truncate().text_xs().text_color(p.muted).child(detail)),
            )
            .when(needs_you, |row| row.child(div().flex_none().text_xs().text_color(p.amber).child("Needs you")))
            .when(unread && !needs_you, |row| row.child(div().flex_none().size(px(6.)).rounded_full().bg(p.text)))
            .child(
                div()
                    .flex_none()
                    .invisible()
                    .when(selected, |more| more.visible())
                    .group_hover(group, |more| more.visible())
                    // A click on the button must not also open the session.
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click_stop()
                    .child(
                        Button::new(SharedString::from(format!("more-{id}")))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Ellipsis)
                            .tooltip("Session actions")
                            .dropdown_menu(move |menu, _, _| actions(menu, menu_id.clone(), menu_view.clone())),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.open(click_id.clone(), cx);
            }))
            .context_menu(move |menu, _, _| actions(menu, context_id.clone(), context_view.clone()))
            .into_any_element()
    }

    fn switcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let current = state.directory.clone();
        let mut folders: Vec<(String, String)> = state
            .store
            .projects
            .iter()
            .map(|project| (project.label().to_owned(), project.canonical.clone()))
            .collect();
        for recent in &Settings::get(cx).recent {
            if !folders.iter().any(|(_, known)| known == recent) {
                folders.push((folder(recent).to_owned(), recent.clone()));
            }
        }
        let view = cx.entity().downgrade();
        let label = SharedString::from(folder(&current).to_owned());
        Button::new("project-switcher")
            .ghost()
            .small()
            .label(label)
            .dropdown_caret(true)
            .tooltip(current.clone())
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                for (label, path) in &folders {
                    let (view, path) = (view.clone(), path.clone());
                    menu = menu.item(PopupMenuItem::new(label.clone()).checked(path == current).on_click(
                        move |_, _, cx| {
                            view.update(cx, |this, cx| this.choose(path.clone(), cx)).ok();
                        },
                    ));
                }
                let view = view.clone();
                menu.separator().item(PopupMenuItem::new("Open folder...").on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.pick_folder(cx)).ok();
                }))
            })
    }

    fn choose(&mut self, directory: String, cx: &mut Context<Self>) {
        choose_project(&self.state, directory, cx);
    }

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.choose(path.display().to_string(), cx)).ok();
        })
        .detach();
    }
}

/// Makes a folder the one new sessions start in, and remembers it.
pub fn choose_project(state: &Entity<AppState>, directory: String, cx: &mut App) {
    Settings::change(cx, |s| {
        s.recent.retain(|recent| *recent != directory);
        s.recent.insert(0, directory.clone());
        s.recent.truncate(8);
    });
    state.update(cx, |state, cx| {
        if state.directory == directory {
            return;
        }
        state.enter(directory, cx);
        state.close(cx);
    });
}

/// Stops a click on the menu button from reaching the row underneath.
trait StopClick {
    fn on_click_stop(self) -> gpui_kit::Stateful<Div>;
}

impl StopClick for Div {
    fn on_click_stop(self) -> gpui_kit::Stateful<Div> {
        self.id("row-menu").on_click(|_, _, cx| cx.stop_propagation())
    }
}

fn actions(menu: PopupMenu, id: Id, view: WeakEntity<Sessions>) -> PopupMenu {
    let item = |label: &'static str, run: fn(&mut Sessions, Id, &mut Window, &mut Context<Sessions>)| {
        let (view, id) = (view.clone(), id.clone());
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| run(this, id.clone(), window, cx)).ok();
        })
    };
    menu.item(item("Rename", |this, id, window, cx| this.rename(id, window, cx)))
        .item(item("Fork", |this, id, _, cx| {
            this.state.update(cx, |state, cx| {
                state.call_then(
                    "fork the session",
                    cx,
                    |api| api.fork_session(&id, None),
                    |state, info, cx| {
                        let id = info.id.clone();
                        state.store.put_session(info);
                        cx.emit(Signal::Store(Change::Sessions));
                        state.open(id, cx);
                    },
                );
            });
        }))
        .item(item("Copy ID", |_, id, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()))))
        .separator()
        .item(item("Archive", |this, id, _, cx| {
            this.state.update(cx, |state, cx| {
                state.call("archive the session", cx, |api| api.archive_session(&id, true));
            });
        }))
        .item(item("Delete...", |this, id, window, cx| confirm_delete(this.state.clone(), id, window, cx)).danger())
}

fn confirm_delete(state: Entity<AppState>, id: Id, window: &mut Window, cx: &mut App) {
    let title = title_of(state.read(cx).store.session(&id).and_then(|s| s.info.title.as_deref())).to_owned();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (state, id) = (state.clone(), id.clone());
        dialog
            .title("Delete this session?")
            .shadow(Vec::new())
            .description(format!("\"{title}\" and its messages will be deleted. This cannot be undone."))
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Delete")
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text("Keep")
                    .show_cancel(true),
            )
            .on_ok(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.call("delete the session", cx, |api| api.remove_session(&id));
                });
                true
            })
    });
}

impl Render for Sessions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let by_project = Settings::get(cx).group_by_project;
        let empty = self.rows.is_empty();
        let searching = !self.search.read(cx).value().is_empty();
        let view = cx.entity().downgrade();
        v_flex()
            .id("sessions")
            .track_focus(&self.focus)
            .size_full()
            .pt_2()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.renaming.take().is_some() {
                    cx.notify();
                    return;
                }
                cx.propagate();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.focus.is_focused(window) {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.step(-1, cx),
                    "down" => this.step(1, cx),
                    "enter" => this.open_selected(cx),
                    _ => {}
                }
            }))
            .child(
                h_flex().px_2().gap_1().child(div().flex_1().min_w_0().child(self.switcher(cx))).child(
                    Button::new("group-by")
                        .ghost()
                        .small()
                        .icon(if by_project { IconName::Folder } else { IconName::Calendar })
                        .tooltip(if by_project { "Grouped by project" } else { "Grouped by day" })
                        .on_click(|_, _, cx| Settings::change(cx, |s| s.group_by_project = !s.group_by_project)),
                ),
            )
            .child(div().px_2().child(
                Button::new("new-session").small().w_full().icon(IconName::Plus).label("New session").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.selected = None;
                        this.state.update(cx, |state, cx| state.close(cx));
                    }),
                ),
            ))
            .child(div().px_2().child(Input::new(&self.search).small().cleanable(true)))
            .when(empty, |list| {
                list.child(div().px_3().text_sm().text_color(p.faint).child(if searching {
                    "Nothing matches that search."
                } else {
                    "No sessions yet."
                }))
            })
            .child(
                div().flex_1().min_h_0().px_1().child(
                    v_virtual_list(cx.entity(), "session-rows", self.sizes.clone(), move |this, range, window, cx| {
                        range.map(|ix| this.row(ix, &view, window, cx)).collect()
                    })
                    .track_scroll(&self.scroll),
                ),
            )
    }
}

struct Item {
    id: Id,
    updated: Millis,
    project: String,
}

/// Headers and rows in the order shown. `items` come newest first.
fn group(items: &[Item], by_project: bool, now: Millis, offset: Millis) -> Vec<Row> {
    let label = |item: &Item| -> SharedString {
        if by_project { item.project.clone().into() } else { day_label(item.updated, now, offset).into() }
    };
    // Grouped rather than split on each change, so a project never gets two headers.
    let mut groups: Vec<(SharedString, Vec<Id>)> = Vec::new();
    for item in items {
        let name = label(item);
        match groups.iter_mut().find(|(known, _)| *known == name) {
            Some((_, ids)) => ids.push(item.id.clone()),
            None => groups.push((name, vec![item.id.clone()])),
        }
    }
    groups
        .into_iter()
        .flat_map(|(name, ids)| std::iter::once(Row::Header(name)).chain(ids.into_iter().map(Row::Session)))
        .collect()
}

/// `offset` is local time minus UTC, so days turn over at the user's midnight.
fn day_label(updated: Millis, now: Millis, offset: Millis) -> &'static str {
    let day = |at: Millis| ((at + offset) / DAY).floor() as i64;
    match day(now) - day(updated) {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        _ => "Older",
    }
}

fn relative(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

fn folder(directory: &str) -> &str {
    directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("No folder")
}

fn title_of(title: Option<&str>) -> &str {
    title.filter(|title| !title.is_empty()).unwrap_or("Untitled session")
}

fn unread(idle: Option<Millis>, viewed: Option<Millis>, seen: Option<Millis>) -> bool {
    let Some(idle) = idle else { return false };
    idle > viewed.unwrap_or(0.0).max(seen.unwrap_or(0.0))
}

/// Subagents at any depth that are busy now.
fn working(state: &AppState, root: &Id) -> usize {
    state
        .store
        .sessions
        .values()
        .filter(|session| session.info.parent.is_some() && session.run.is_live())
        .filter(|session| state.store.root_of(&session.info.id).is_some_and(|top| top.info.id == *root))
        .count()
}

fn needs_you(state: &AppState, root: &Id) -> bool {
    let waiting = state
        .store
        .permissions
        .iter()
        .map(|ask| &ask.session)
        .chain(state.store.forms.iter().map(|form| &form.session));
    waiting.into_iter().any(|id| state.store.root_of(id).is_some_and(|top| top.info.id == *root))
}

/// Local time minus UTC in milliseconds. The standard library only knows UTC.
#[cfg(windows)]
pub fn utc_offset() -> Millis {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millisecond: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTime(out: *mut SystemTime);
        fn GetLocalTime(out: *mut SystemTime);
    }
    let (mut utc, mut local) = (SystemTime::default(), SystemTime::default());
    // SAFETY: both calls only fill the struct they are handed, which has the documented layout.
    unsafe {
        GetSystemTime(&mut utc);
        GetLocalTime(&mut local);
    }
    let minutes = |time: &SystemTime| i64::from(time.hour) * 60 + i64::from(time.minute);
    let days = match i64::from(local.day) - i64::from(utc.day) {
        0 => 0,
        1 | ..=-2 => 1,
        _ => -1,
    };
    ((days * 1440 + minutes(&local) - minutes(&utc)) * 60_000) as Millis
}

#[cfg(unix)]
pub fn utc_offset() -> Millis {
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: std::ffi::c_long,
        zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const std::ffi::c_long, out: *mut Tm) -> *mut Tm;
    }
    let time = (now() / 1000.0) as std::ffi::c_long;
    let mut out = Tm { fields: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: `Tm` matches glibc, musl and Darwin, and the call only writes into it.
    let filled = unsafe { localtime_r(&time, &mut out) };
    if filled.is_null() { 0.0 } else { out.offset as Millis * 1000.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, updated: Millis, project: &str) -> Item {
        Item { id: id.into(), updated, project: project.to_owned() }
    }

    #[test]
    fn days_turn_over_at_local_midnight() {
        let midnight = 100.0 * DAY;
        assert_eq!(day_label(midnight - 1.0, midnight + 1.0, 0.0), "Yesterday");
        // An hour east of UTC, both moments fall on the same local day.
        assert_eq!(day_label(midnight - 1.0, midnight + 1.0, 3_600_000.0), "Today");
        assert_eq!(day_label(midnight - 2.0 * DAY, midnight, 0.0), "This week");
        assert_eq!(day_label(midnight - 7.0 * DAY, midnight, 0.0), "Older");
    }

    #[test]
    fn groups_by_day_and_by_project() {
        let now = 100.0 * DAY + 10.0;
        let items = [item("a", now, "x"), item("b", now - DAY, "y"), item("c", now - 30.0 * DAY, "x")];
        let header = |text: &str| Row::Header(text.to_owned().into());
        let session = |id: &str| Row::Session(id.into());
        assert_eq!(
            group(&items, false, now, 0.0),
            [header("Today"), session("a"), header("Yesterday"), session("b"), header("Older"), session("c")]
        );
        assert_eq!(group(&items, true, now, 0.0), [header("x"), session("a"), session("c"), header("y"), session("b")]);
    }

    #[test]
    fn unread_means_it_went_idle_after_it_was_looked_at() {
        assert!(unread(Some(5.0), None, None));
        assert!(unread(Some(5.0), Some(4.0), None));
        assert!(!unread(Some(5.0), Some(5.0), None));
        assert!(!unread(Some(5.0), Some(1.0), Some(5.0)));
        assert!(!unread(None, None, None));
    }

    #[test]
    fn folder_and_age_read_plainly() {
        assert_eq!(folder(r"C:\work\harbor\"), "harbor");
        assert_eq!(folder(""), "No folder");
        assert_eq!(relative(0.0, 30_000.0), "now");
        assert_eq!(relative(0.0, 3.0 * DAY), "3d ago");
    }
}
