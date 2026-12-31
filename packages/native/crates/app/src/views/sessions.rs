//! The session list: project switcher, search and every top-level session.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::api::SessionQuery;
use banyan_client::store::Change;
use banyan_client::{Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ElementExt, Icon, IconName, Sizable, VirtualListScrollHandle, WindowExt, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight,
    KeyDownEvent, PathPromptOptions, Pixels, ScrollStrategy, SharedString, Size, Subscription, Task, TestSupportExt,
    WeakEntity, Window, anchored, deferred, div, point, px, size,
};
use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, now};
use crate::theme::Palette;
use crate::views::glance::Glance;

const DAY: f64 = 86_400_000.0;
const MINUTE: Duration = Duration::from_secs(60);
/// How long the pointer rests on a row before its session shows beside it, and how long it stays after.
const RESTS: Duration = Duration::from_millis(500);
const LEAVES: Duration = Duration::from_millis(120);
const HEADER: f32 = 28.0;
const ROW: f32 = 34.0;

pub struct Sessions {
    state: Entity<AppState>,
    search: Entity<InputState>,
    rows: Rc<Vec<Row>>,
    sizes: Rc<Vec<Size<gpui_kit::Pixels>>>,
    /// Where the keyboard is.
    selected: Option<Id>,
    /// The header the keyboard is on, when it is not on a session.
    cursor_header: Option<String>,
    /// Server-archived sessions have been asked for, so the Archive group
    /// can hold them too. They are fetched only when that group first opens.
    archive_loaded: bool,
    renaming: Option<Renaming>,
    glance: Entity<Glance>,
    /// The row the pointer rests on, and how high it was there.
    beside: Option<(Id, Pixels)>,
    pointed: Option<Id>,
    resting: Option<Task<()>>,
    /// The right edge of the list in the window.
    edge: Rc<Cell<Pixels>>,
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
    Header(Header),
    Session(Id),
}

/// One group of sessions: its stable key, its heading and what folding shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub key: String,
    pub label: SharedString,
    pub count: usize,
    pub folded: bool,
    pub working: usize,
    pub needs_you: usize,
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
                    this.cursor_header = None;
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
            glance: cx.new(|cx| Glance::new(state.clone(), cx)),
            beside: None,
            pointed: None,
            resting: None,
            edge: Rc::default(),
            state,
            search,
            rows: Rc::default(),
            sizes: Rc::default(),
            selected: None,
            cursor_header: None,
            archive_loaded: false,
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
        // Also at startup, when the group was left open.
        if !Settings::get(cx).group_folded("archive", true) {
            self.load_archived(cx);
        }
        let settings = Settings::get(cx);
        let scale = (settings.font_size / 14.0).max(1.0);
        let (by_project, height) = (settings.group_by_project, settings.density.row(ROW) * scale);
        let archive_days = settings.archive_after.days();
        let folded = settings.folded_groups.clone();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let state = self.state.read(cx);
        let mut sessions: Vec<_> = state.store.roots().into_iter().collect();
        if self.archive_loaded {
            sessions.extend(
                state
                    .store
                    .sessions
                    .values()
                    .filter(|session| session.info.parent.is_none() && session.info.time.archived.is_some()),
            );
        }
        let items: Vec<Item> = sessions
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
                tool: tool_client(&session.info.metadata),
                archived: session.info.time.archived.is_some(),
                working: working(state, &session.info.id),
                needs_you: needs_you(state, &session.info.id),
            })
            .collect();
        let at = now();
        let rows = group(
            &items,
            by_project,
            at,
            crate::words::local_offset(at),
            archive_days,
            &folded,
            state.active.as_ref(),
            searching,
        );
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
        if self.rows.is_empty() {
            return;
        }
        let at_header = self
            .cursor_header
            .as_ref()
            .and_then(|key| self.rows.iter().position(|row| matches!(row, Row::Header(header) if &header.key == key)));
        let current = self.selected.clone().or_else(|| self.state.read(cx).active.clone());
        let at_session = current
            .and_then(|current| self.rows.iter().position(|row| matches!(row, Row::Session(id) if *id == current)));
        let at = at_header.or(at_session);
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(self.rows.len() - 1));
        match &self.rows[next] {
            Row::Header(header) => {
                self.cursor_header = Some(header.key.clone());
            }
            Row::Session(id) => {
                self.cursor_header = None;
                self.selected = Some(id.clone());
            }
        }
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Folds or unfolds the header the keyboard is on (`folded` true folds).
    fn fold_focused(&mut self, folded: bool, cx: &mut Context<Self>) {
        let Some(key) = self.cursor_header.clone() else { return };
        self.set_folded(&key, folded, cx);
    }

    fn set_folded(&mut self, key: &str, folded: bool, cx: &mut Context<Self>) {
        if !self.search.read(cx).value().trim().is_empty() {
            return;
        }
        let default_folded = default_folded(key);
        let key = key.to_owned();
        Settings::change(cx, |s| s.set_group_folded(&key, folded, default_folded));
        cx.notify();
    }

    fn toggle_header(&mut self, key: &str, cx: &mut Context<Self>) {
        let folded = !Settings::get(cx).group_folded(key, default_folded(key));
        self.set_folded(key, folded, cx);
    }

    /// Asks for the server's archived sessions, page by page. Only the
    /// Archive group opening calls this, so nothing is fetched at startup.
    fn load_archived(&mut self, cx: &mut Context<Self>) {
        if self.archive_loaded || self.state.read(cx).api.is_none() {
            return;
        }
        self.archive_loaded = true;
        self.load_archived_page(None, cx);
    }

    fn load_archived_page(&mut self, cursor: Option<String>, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        self.state.update(cx, |state, cx| {
            state.call_then(
                "load the archive",
                cx,
                |api| {
                    api.sessions(SessionQuery {
                        parent: Some(None),
                        archived: true,
                        limit: 200,
                        cursor: cursor.clone(),
                        ..Default::default()
                    })
                },
                move |state, page, cx| {
                    let older = page.older.clone();
                    let change = state.store.set_sessions(page.items);
                    cx.emit(Signal::Store(change));
                    cx.notify();
                    if let Some(cursor) = older {
                        // The next page updates the state again, which has to wait until this update is over.
                        cx.defer(move |cx| {
                            view.update(cx, |this, cx| this.load_archived_page(Some(cursor), cx)).ok();
                        });
                    }
                },
            );
        });
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.cursor_header.clone() {
            self.toggle_header(&key, cx);
            return;
        }
        let first = self.ids().next().map(|(_, id)| id.clone());
        if let Some(id) = self.selected.clone().or(first) {
            self.open(id, cx);
        }
    }

    fn open(&mut self, id: Id, cx: &mut Context<Self>) {
        self.cursor_header = None;
        self.selected = Some(id.clone());
        (self.beside, self.resting) = (None, None);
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
            Row::Header(header) => {
                let header = header.clone();
                let focused = self.cursor_header.as_deref() == Some(header.key.as_str());
                let key = header.key.clone();
                return h_flex()
                    .id(SharedString::from(format!("group-{}", header.key)))
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_label(header.label.clone())
                    .aria_expanded(!header.folded)
                    .size_full()
                    .px_3()
                    .items_center()
                    .gap_1()
                    .rounded(p.corners.large)
                    .cursor_pointer()
                    .border_1()
                    .border_color(if focused { p.line_strong } else { gpui_kit::transparent_black() })
                    .hover(|row| row.bg(p.lifted))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.faint)
                    .child(
                        Icon::new(if header.folded { IconName::ChevronRight } else { IconName::ChevronDown })
                            .size(px(12.)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(header.label.clone()))
                    .when(header.folded && header.working > 0, |row| {
                        row.child(div().flex_none().text_color(p.lime).child(if header.working == 1 {
                            "1 working".to_owned()
                        } else {
                            format!("{} working", header.working)
                        }))
                    })
                    .when(header.folded && header.needs_you > 0, |row| {
                        row.child(div().flex_none().text_color(p.amber).child(if header.needs_you == 1 {
                            "1 needs you".to_owned()
                        } else {
                            format!("{} need you", header.needs_you)
                        }))
                    })
                    .child(div().flex_none().text_color(p.faint).child(header.count.to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.cursor_header = Some(key.clone());
                        this.toggle_header(&key, cx);
                    }))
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
        let age = brief(session.info.time.updated, now());
        let directory = session.info.location.directory.as_str();
        // Its folder is worth a word only where neither the switcher nor a header names it.
        let elsewhere = (!Settings::get(cx).group_by_project && !directory.is_empty() && directory != state.directory)
            .then(|| folder(directory).to_owned())
            .filter(|name| *name != folder(&state.directory));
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
        let on_server_archive = session.info.time.archived.is_some();
        let click_id = id.clone();
        let rest_id = id.clone();
        let _ = window;
        h_flex()
            .id(SharedString::from(format!("session-{id}")))
            .role(gpui_kit::Role::ListItem)
            .aria_selected(selected)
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
            .child(div().flex_1().min_w_0().child(name))
            .children(
                elsewhere
                    .map(|name| div().flex_none().max_w(px(72.)).truncate().text_xs().text_color(p.faint).child(name)),
            )
            .when(needs_you, |row| row.child(div().flex_none().text_xs().text_color(p.amber).child("Needs you")))
            .when(unread && !needs_you, |row| row.child(div().flex_none().size(px(6.)).rounded_full().bg(p.text)))
            .when(!selected, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(if working > 0 { p.lime } else { p.muted })
                        .group_hover(group.clone(), |age| age.invisible())
                        .child(age),
                )
            })
            .child(
                div()
                    .flex_none()
                    // Over the age, which gives way while the pointer is here.
                    .when(!selected, |more| more.absolute().right_2())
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
                            .dropdown_menu(move |menu, _, _| {
                                actions(menu, menu_id.clone(), menu_view.clone(), on_server_archive)
                            }),
                    ),
            )
            .on_hover(cx.listener(move |this, over: &bool, window, cx| {
                this.rest_on(&rest_id, *over, window.mouse_position().y, cx);
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.open(click_id.clone(), cx);
            }))
            .context_menu(move |menu, _, _| actions(menu, context_id.clone(), context_view.clone(), on_server_archive))
            .into_any_element()
    }

    /// Shows a session beside the list once the pointer rests on its row, and the next ones at once.
    fn rest_on(&mut self, row: &Id, over: bool, at: Pixels, cx: &mut Context<Self>) {
        // The next row can say that the pointer came before the last one says that it left.
        if !over && self.pointed.as_ref() != Some(row) {
            return;
        }
        self.pointed = over.then(|| row.clone());
        // The open session is on screen already.
        let id = self.pointed.clone().filter(|id| self.state.read(cx).active.as_ref() != Some(id));
        // Between two rows the pointer is on neither for a moment.
        let wait = match (&id, &self.beside) {
            (Some(_), None) => RESTS,
            (Some(_), Some(_)) => Duration::ZERO,
            (None, _) => LEAVES,
        };
        self.resting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.beside = id.clone().map(|id| (id, at));
                this.glance.update(cx, |glance, cx| glance.show(id, cx));
                cx.notify();
            })
            .ok();
        }));
    }

    /// The session the pointer rests on, to the right of the list.
    fn glance(&self, p: Palette, cx: &App) -> Option<impl IntoElement + use<>> {
        let (_, at) = self.beside.as_ref()?;
        let card = v_flex()
            .w(px(360.))
            .max_h(px(300.))
            .overflow_hidden()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_color(p.text)
            .child(self.glance.clone());
        let card = if Settings::get(cx).effects.motion {
            let fade = Animation::new(Duration::from_millis(110));
            card.with_animation("session-glance", fade, |card, along| card.opacity(along)).into_any_element()
        } else {
            card.into_any_element()
        };
        let corner = point(self.edge.get() + px(6.), *at - px(20.));
        Some(deferred(anchored().position(corner).snap_to_window_with_margin(px(8.)).child(card)).with_priority(1))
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

fn actions(menu: PopupMenu, id: Id, view: WeakEntity<Sessions>, archived: bool) -> PopupMenu {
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
        .item(if archived {
            item("Take out of the archive", |this, id, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.call("take the session out of the archive", cx, |api| api.archive_session(&id, false));
                });
            })
        } else {
            item("Archive", |this, id, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.call("archive the session", cx, |api| api.archive_session(&id, true));
                });
            })
        })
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
        let loading = {
            let state = self.state.read(cx);
            state.listing_sessions || matches!(state.connection, Connection::Starting(_))
        };
        let view = cx.entity().downgrade();
        let edge = self.edge.clone();
        v_flex()
            .id("sessions")
            .on_prepaint(move |bounds, _, _| edge.set(bounds.right()))
            .children(self.glance(p, cx))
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
                    "left" => this.fold_focused(true, cx),
                    "right" => this.fold_focused(false, cx),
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
                        this.cursor_header = None;
                        this.state.update(cx, |state, cx| state.close(cx));
                    }),
                ),
            ))
            .child(div().px_2().child(Input::new(&self.search).small().cleanable(true)))
            .when(loading, |list| list.child(crate::views::progress::bar(p, "sessions-loading", cx)))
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
    /// The tool that started this session, from its metadata: the client
    /// name, or empty when the session names none. `None` when this app
    /// started the session.
    tool: Option<String>,
    /// The server holds it as archived.
    archived: bool,
    working: usize,
    needs_you: bool,
}

/// Day groups open by default; tool and archive groups start folded.
fn default_folded(key: &str) -> bool {
    key == "archive" || key.starts_with("tool:")
}

/// The tool that started a session, read defensively from its metadata:
/// an `origin` of `banyan-mcp`, or a `banyan_task` entry. Anything else
/// (missing or badly typed values) means no tool, or a tool with no name.
pub(crate) fn tool_client(metadata: &indexmap::IndexMap<String, Value>) -> Option<String> {
    let origin = metadata.get("origin").and_then(Value::as_str);
    if origin == Some("banyan-mcp") || metadata.contains_key("banyan_task") {
        let client = metadata.get("mcp_client").and_then(Value::as_str).unwrap_or_default().trim();
        return Some(client.to_owned());
    }
    None
}

fn tool_key(client: &str) -> String {
    let normalized: String =
        client.trim().to_lowercase().chars().map(|c| if c == '_' || c.is_whitespace() { '-' } else { c }).collect();
    if normalized.is_empty() || normalized == "unknown" {
        "tool:unknown".to_owned()
    } else {
        format!("tool:{normalized}")
    }
}

/// "Started by Claude Code" for known clients, the tidied name for others,
/// and "other tools" when the session names no client.
fn tool_title(client: &str) -> String {
    let name = match client.trim().to_lowercase().as_str() {
        "" | "unknown" => return "Started by other tools".to_owned(),
        "claude-code" => "Claude Code".to_owned(),
        "claude-ai" | "claudeai" | "claude.ai" => "Claude AI".to_owned(),
        "vscode" | "vs-code" | "visual-studio-code" => "VS Code".to_owned(),
        "codex" => "Codex".to_owned(),
        "cursor" => "Cursor".to_owned(),
        "windsurf" => "Windsurf".to_owned(),
        "aider" => "Aider".to_owned(),
        "continue" => "Continue".to_owned(),
        "antigravity" => "Antigravity".to_owned(),
        "openclaw" => "OpenClaw".to_owned(),
        other => {
            let words: String = other.chars().map(|c| if c == '-' || c == '_' { ' ' } else { c }).collect();
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut chars = words.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => return "Started by other tools".to_owned(),
            }
        }
    };
    format!("Started by {name}")
}

type Bucket<'a> = (String, SharedString, Vec<&'a Item>);

/// Headers and rows in the order shown. `items` come newest first, though
/// every group is sorted newest first here anyway.
///
/// Order: day groups (or project groups), then one group per tool that
/// started sessions, then Archive. Server-archived sessions and sessions
/// unused for longer than `archive_days` belong to Archive whatever
/// started them; that is only where the list shows them. A folded group
/// keeps just the open session under its header, and searching shows
/// everything a group holds.
#[allow(clippy::too_many_arguments)]
fn group(
    items: &[Item],
    by_project: bool,
    now: Millis,
    offset: Millis,
    archive_days: Option<f64>,
    folded: &BTreeSet<String>,
    open: Option<&Id>,
    searching: bool,
) -> Vec<Row> {
    let mut days: Vec<(u8, Bucket<'_>)> = Vec::new();
    let mut projects: Vec<Bucket<'_>> = Vec::new();
    let mut tools: Vec<Bucket<'_>> = Vec::new();
    let mut archive: Vec<&Item> = Vec::new();
    for item in items {
        let aged_out = archive_days.is_some_and(|days| now - item.updated > days * DAY);
        if item.archived || aged_out {
            archive.push(item);
            continue;
        }
        if let Some(client) = &item.tool {
            let key = tool_key(client);
            match tools.iter_mut().find(|(known, _, _)| *known == key) {
                Some((_, _, members)) => members.push(item),
                None => tools.push((key, SharedString::from(tool_title(client)), vec![item])),
            }
            continue;
        }
        if by_project {
            let key = format!("project:{}", item.project);
            match projects.iter_mut().find(|(known, _, _)| *known == key) {
                Some((_, _, members)) => members.push(item),
                None => projects.push((key, SharedString::from(item.project.clone()), vec![item])),
            }
            continue;
        }
        let (rank, label) = match day_label(item.updated, now, offset) {
            "Today" => (0, "today"),
            "Yesterday" => (1, "yesterday"),
            "This week" => (2, "this-week"),
            _ => (3, "older"),
        };
        match days.iter_mut().find(|(known, _)| *known == rank) {
            Some((_, (_, _, members))) => members.push(item),
            None => days
                .push((rank, (label.to_owned(), SharedString::from(day_label(item.updated, now, offset)), vec![item]))),
        }
    }
    for bucket in days.iter_mut().map(|(_, bucket)| bucket).chain(projects.iter_mut()).chain(tools.iter_mut()) {
        bucket.2.sort_by(|a, b| b.updated.total_cmp(&a.updated));
    }
    archive.sort_by(|a, b| b.updated.total_cmp(&a.updated));
    days.sort_by_key(|(rank, _)| *rank);
    projects.sort_by(|a, b| newest(b).total_cmp(&newest(a)));
    tools.sort_by(|a, b| newest(b).total_cmp(&newest(a)));

    let mut rows = Vec::new();
    let emit = |key: String, label: SharedString, members: Vec<&Item>, rows: &mut Vec<Row>| {
        if members.is_empty() {
            return;
        }
        let is_folded = !searching && (default_folded(&key) ^ folded.contains(&key));
        rows.push(Row::Header(Header {
            count: members.len(),
            working: members.iter().map(|item| item.working).sum(),
            needs_you: members.iter().filter(|item| item.needs_you).count(),
            key: key.clone(),
            label,
            folded: is_folded,
        }));
        for item in members {
            if !is_folded || open == Some(&item.id) {
                rows.push(Row::Session(item.id.clone()));
            }
        }
    };
    if by_project {
        for (key, label, members) in projects {
            emit(key, label, members, &mut rows);
        }
    } else {
        for (_, (key, label, members)) in days {
            emit(key, label, members, &mut rows);
        }
    }
    for (key, label, members) in tools {
        emit(key, label, members, &mut rows);
    }
    emit("archive".to_owned(), "Archive".into(), archive, &mut rows);
    rows
}

fn newest(bucket: &Bucket<'_>) -> Millis {
    bucket.2.iter().map(|item| item.updated).fold(f64::MIN, f64::max)
}

/// `offset` is local time minus UTC, so days turn over at the user's midnight.
fn day_label(updated: Millis, now: Millis, offset: Millis) -> &'static str {
    let day = |at: Millis| ((at + offset) / DAY).floor() as i64;
    match day(now) - day(updated) {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=7 => "This week",
        _ => "Older",
    }
}

/// How long ago, as short as a row wants it: "now", "9m", "3h", "2d".
pub fn brief(then: Millis, now: Millis) -> String {
    let long = relative(then, now);
    long.strip_suffix(" ago").map(str::to_owned).unwrap_or(long)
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

pub fn folder(directory: &str) -> &str {
    directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("No folder")
}

pub fn title_of(title: Option<&str>) -> &str {
    title.filter(|title| !title.is_empty()).unwrap_or("Untitled session")
}

pub fn unread(idle: Option<Millis>, viewed: Option<Millis>, seen: Option<Millis>) -> bool {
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

pub fn needs_you(state: &AppState, root: &Id) -> bool {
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
        Item {
            id: id.into(),
            updated,
            project: project.to_owned(),
            tool: None,
            archived: false,
            working: 0,
            needs_you: false,
        }
    }

    fn tool_item(id: &str, updated: Millis, client: &str) -> Item {
        Item { tool: Some(client.to_owned()), ..item(id, updated, "x") }
    }

    fn header(key: &str, label: &str, count: usize, folded: bool) -> Row {
        Row::Header(Header {
            key: key.to_owned(),
            label: label.to_owned().into(),
            count,
            folded,
            working: 0,
            needs_you: 0,
        })
    }

    fn session(id: &str) -> Row {
        Row::Session(id.into())
    }

    #[test]
    fn days_turn_over_at_local_midnight() {
        let midnight = 100.0 * DAY;
        assert_eq!(day_label(midnight - 1.0, midnight + 1.0, 0.0), "Yesterday");
        // An hour east of UTC, both moments fall on the same local day.
        assert_eq!(day_label(midnight - 1.0, midnight + 1.0, 3_600_000.0), "Today");
        assert_eq!(day_label(midnight - 2.0 * DAY, midnight, 0.0), "This week");
        // Seven days back is still this week; the archive takes over after that.
        assert_eq!(day_label(midnight - 7.0 * DAY, midnight, 0.0), "This week");
        assert_eq!(day_label(midnight - 8.0 * DAY, midnight, 0.0), "Older");
    }

    #[test]
    fn groups_by_day_and_by_project() {
        let now = 100.0 * DAY + 10.0;
        let items = [item("a", now, "x"), item("b", now - DAY, "y"), item("c", now - 30.0 * DAY, "x")];
        let open = BTreeSet::new();
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &open, None, false),
            [
                header("today", "Today", 1, false),
                session("a"),
                header("yesterday", "Yesterday", 1, false),
                session("b"),
                header("archive", "Archive", 1, true)
            ]
        );
        // With no archive age, the oldest sessions keep an Older group.
        assert_eq!(
            group(&items, false, now, 0.0, None, &open, None, false),
            [
                header("today", "Today", 1, false),
                session("a"),
                header("yesterday", "Yesterday", 1, false),
                session("b"),
                header("older", "Older", 1, false),
                session("c"),
            ]
        );
        assert_eq!(
            group(&items, true, now, 0.0, Some(7.0), &open, None, false),
            [
                header("project:x", "x", 1, false),
                session("a"),
                header("project:y", "y", 1, false),
                session("b"),
                header("archive", "Archive", 1, true)
            ]
        );
    }

    #[test]
    fn the_seven_day_edge_decides_the_archive() {
        let now = 100.0 * DAY + 10.0;
        let items = [item("edge", now - 7.0 * DAY, "x"), item("over", now - 7.0 * DAY - 1.0, "x")];
        let open = BTreeSet::new();
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &open, None, false),
            [header("this-week", "This week", 1, false), session("edge"), header("archive", "Archive", 1, true)]
        );
        assert_eq!(
            group(&items, false, now, 0.0, Some(30.0), &open, None, false),
            [header("this-week", "This week", 2, false), session("edge"), session("over")]
        );
    }

    #[test]
    fn tool_sessions_group_by_the_tool_that_started_them() {
        let now = 100.0 * DAY + 10.0;
        let hour = 3_600_000.0;
        let mut claude_new = tool_item("claude-new", now - 2.0 * hour, "claude-code");
        claude_new.working = 2;
        claude_new.needs_you = true;
        let items = [
            tool_item("unknown", now - hour, ""),
            claude_new,
            tool_item("claude-old", now - 3.0 * hour, "claude-code"),
        ];
        let open = BTreeSet::new();
        let busy = Row::Header(Header {
            key: "tool:claude-code".to_owned(),
            label: "Started by Claude Code".into(),
            count: 2,
            folded: true,
            working: 2,
            needs_you: 1,
        });
        // Tool groups start folded, newest tool group first, sessions hidden.
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &open, None, false),
            [header("tool:unknown", "Started by other tools", 1, true), busy]
        );
        // Unfolding one shows its sessions newest first and leaves the rest folded.
        let unfolded = BTreeSet::from(["tool:claude-code".to_owned()]);
        let busy_open = Row::Header(Header {
            key: "tool:claude-code".to_owned(),
            label: "Started by Claude Code".into(),
            count: 2,
            folded: false,
            working: 2,
            needs_you: 1,
        });
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &unfolded, None, false),
            [
                header("tool:unknown", "Started by other tools", 1, true),
                busy_open,
                session("claude-new"),
                session("claude-old"),
            ]
        );
        // Searching ignores folding altogether.
        let searched = group(&items, false, now, 0.0, Some(7.0), &unfolded, None, true);
        assert!(searched.iter().all(|row| !matches!(row, Row::Header(h) if h.folded)));
        assert!(searched.contains(&session("unknown")));
    }

    #[test]
    fn old_tool_sessions_and_server_archived_sessions_rest_in_archive() {
        let now = 100.0 * DAY + 10.0;
        let mut server_old = item("server-old", now - 3_600_000.0, "x");
        server_old.archived = true;
        let items = [tool_item("tool-old", now - 8.0 * DAY, "cursor"), server_old];
        let open = BTreeSet::new();
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &open, None, true),
            [header("archive", "Archive", 2, false), session("server-old"), session("tool-old")]
        );
    }

    #[test]
    fn a_folded_group_keeps_the_open_session_under_its_header() {
        let now = 100.0 * DAY + 10.0;
        let items = [item("a", now, "x"), item("b", now - 5.0, "x")];
        let folded = BTreeSet::from(["today".to_owned()]);
        let open_id: Id = "b".into();
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &folded, Some(&open_id), false),
            [header("today", "Today", 2, true), session("b")]
        );
    }

    #[test]
    fn empty_groups_do_not_show() {
        let now = 100.0 * DAY + 10.0;
        let open = BTreeSet::new();
        assert!(group(&[], false, now, 0.0, Some(7.0), &open, None, false).is_empty());
        let items = [item("a", now, "x")];
        assert_eq!(
            group(&items, false, now, 0.0, Some(7.0), &open, None, false),
            [header("today", "Today", 1, false), session("a")]
        );
    }

    #[test]
    fn tool_metadata_is_read_defensively() {
        let meta = |pairs: &[(&str, Value)]| -> indexmap::IndexMap<String, Value> {
            pairs.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
        };
        assert_eq!(
            tool_client(&meta(&[
                ("origin", Value::String("banyan-mcp".into())),
                ("mcp_client", Value::String("claude-code".into()))
            ])),
            Some("claude-code".to_owned())
        );
        // A task handle alone also marks a tool session, with no client named.
        assert_eq!(tool_client(&meta(&[("banyan_task", Value::String("t1".into()))])), Some(String::new()));
        assert_eq!(tool_client(&meta(&[("origin", Value::String("banyan-mcp".into()))])), Some(String::new()));
        // Other origins, wrong types and missing keys are not tool sessions.
        assert_eq!(tool_client(&meta(&[("origin", Value::String("app".into()))])), None);
        assert_eq!(tool_client(&meta(&[("origin", Value::Number(3.into()))])), None);
        assert_eq!(tool_client(&meta(&[])), None);
        assert_eq!(
            tool_client(&meta(&[
                ("origin", Value::String("banyan-mcp".into())),
                ("mcp_client", Value::Number(7.into()))
            ])),
            Some(String::new())
        );
    }

    #[test]
    fn tool_titles_tidy_client_names() {
        assert_eq!(tool_title("claude-code"), "Started by Claude Code");
        assert_eq!(tool_title("claude-ai"), "Started by Claude AI");
        assert_eq!(tool_title("cursor"), "Started by Cursor");
        assert_eq!(tool_title("my-tool"), "Started by My tool");
        assert_eq!(tool_title("my_tool"), "Started by My tool");
        assert_eq!(tool_title(""), "Started by other tools");
        assert_eq!(tool_title("unknown"), "Started by other tools");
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
        assert_eq!((brief(0.0, 3.0 * DAY), brief(0.0, 1000.0)), ("3d".to_owned(), "now".to_owned()));
    }
}
