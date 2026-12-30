//! Where the user writes: attachments, commands, file search, model and agent.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::api::{Delivery, Prompt, PromptFile};
use banyan_client::todo;
use banyan_client::{Change, Id, ModelRef};
use base64::Engine;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::{IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardEntry, ClipboardItem, Context, Entity, ExternalPaths, FontWeight, Image,
    MouseDownEvent, Pixels, Point, Role, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle,
    Window, div, px, size, uniform_list,
};

use rustc_hash::FxHashMap;

use super::MEASURE;
use super::picture::{self, Preview};
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;
use crate::views::{btw, goal};

const ROW: f32 = 30.;

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Commands,
    Files,
    Models,
    Variants,
    Agents,
}

#[derive(Clone)]
enum Pick {
    /// A provider heading, not selectable.
    Heading,
    Command(String),
    File(String),
    Model(ModelRef),
    Agent(String),
}

#[derive(Clone)]
struct Entry {
    label: SharedString,
    hint: SharedString,
    pick: Pick,
}

#[derive(Clone)]
struct Attached {
    label: SharedString,
    file: PromptFile,
    picture: Option<Arc<Image>>,
}

#[derive(Clone, Default)]
struct Draft {
    text: String,
    attached: Vec<Attached>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.attached.is_empty()
    }

    fn then(mut self, later: Draft) -> Draft {
        if !self.text.is_empty() && !later.text.is_empty() {
            self.text.push_str("\n\n");
        }
        self.text.push_str(&later.text);
        self.attached.extend(later.attached);
        self
    }
}

struct Sent {
    session: Option<Id>,
    command: bool,
    draft: Draft,
}

pub struct Composer {
    state: Entity<AppState>,
    input: Entity<TextareaState>,
    search: Entity<InputState>,
    menu: Option<Menu>,
    /// Where a press outside closed a menu, so the same press on its button does not reopen it.
    dismissed: Option<(Menu, Point<Pixels>)>,
    entries: Rc<Vec<Entry>>,
    selected: usize,
    scroll: UniformListScrollHandle,
    attached: Vec<Attached>,
    shown: Option<Id>,
    drafts: FxHashMap<Option<Id>, Draft>,
    sent: Vec<Sent>,
    queue: bool,
    /// Why the last message did not arrive. Its text is back in the field.
    unsent: Option<String>,
    found: Vec<String>,
    finding: Option<Task<()>>,
    hint: &'static str,
    /// The shown session's to-do list.
    todos: Vec<todo::Todo>,
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).submit_on_enter(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                InputEvent::Change => this.typed(cx),
                _ => {}
            }),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) && this.menu == Some(Menu::Models) {
                    this.fill(cx);
                }
            }),
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| match signal {
                Signal::Active | Signal::Focus => {
                    this.menu = None;
                    this.queue = false;
                    this.switch(window, cx);
                    this.read_todos(cx);
                    this.focus(window, cx);
                    cx.notify();
                }
                Signal::Store(Change::Catalog) => {
                    // A menu opened before the lists arrived fills now, keeping the row already picked.
                    if this.menu.is_some() {
                        let picked = this.selected;
                        this.fill(cx);
                        if picked < this.entries.len() && !matches!(this.entries[picked].pick, Pick::Heading) {
                            this.selected = picked;
                            this.scroll.scroll_to_item(picked, ScrollStrategy::Nearest);
                        }
                    }
                    cx.notify()
                }
                Signal::Store(Change::Transcript(id) | Change::Message { session: id, .. }) => {
                    // An answer streams many of these, so only a changed list draws again.
                    if this.state.read(cx).shown() == Some(id) && this.read_todos(cx) {
                        cx.notify();
                    }
                }
                Signal::Store(Change::Inbox(_) | Change::Session(_) | Change::Sessions) => {
                    this.read_todos(cx);
                    cx.notify()
                }
                Signal::Goal(_) => cx.notify(),
                Signal::Ask(text) => {
                    this.input.update(cx, |input, cx| input.insert(text.clone(), window, cx));
                    this.focus(window, cx);
                }
                _ => {}
            }),
        ];
        input.update(cx, |input, cx| input.focus(window, cx));
        let shown = state.read(cx).shown().cloned();
        Self {
            state,
            input,
            search,
            menu: None,
            dismissed: None,
            entries: Rc::default(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            attached: Vec::new(),
            shown,
            drafts: FxHashMap::default(),
            sent: Vec::new(),
            queue: false,
            unsent: None,
            found: Vec::new(),
            finding: None,
            hint: "",
            todos: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn running(&self, cx: &App) -> Option<Id> {
        let state = self.state.read(cx);
        let id = state.shown()?;
        state.store.session(id)?.run.is_live().then(|| id.clone())
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() && self.attached.is_empty() || self.shown.is_none() && self.starting() {
            return;
        }
        if let Some(question) = btw_question(&text) {
            // A question that could not be asked stays in the box.
            if btw::open(&self.state, question, window, cx) {
                self.menu = None;
                self.unsent = None;
                self.input.update(cx, |input, cx| input.set_value("", window, cx));
                cx.notify();
            }
            return;
        }
        let running = self.running(cx).is_some();
        let session = self.shown.clone();
        let draft = Draft { text: text.clone(), attached: std::mem::take(&mut self.attached) };
        let files = draft.attached.iter().map(|attached| attached.file.clone()).collect();
        let command = {
            let state = self.state.read(cx);
            let name = text.strip_prefix('/').and_then(|text| text.split(char::is_whitespace).next());
            name.is_some_and(|name| state.store.commands.iter().any(|command| command.name == name))
        };
        if command {
            self.sent.retain(|sent| !sent.command);
        }
        let tracked = self.state.read(cx).demo.is_none();
        if tracked {
            self.sent.push(Sent { session: session.clone(), command, draft: draft.clone() });
        }
        let prompt = Prompt {
            text,
            files,
            delivery: running.then_some(if self.queue { Delivery::Queue } else { Delivery::Steer }),
            ..Default::default()
        };
        self.menu = None;
        self.unsent = None;
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        let receipt = self.state.update(cx, |state, cx| state.send(prompt, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = receipt.0.await else { return };
            this.update_in(cx, |this, window, cx| this.resolve(session, draft, tracked, answer, window, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// Settles one send from its receipt. A failed text goes back to the session it was
    /// written for, ahead of anything typed since; a send already settled never returns twice.
    fn resolve(
        &mut self,
        session: Option<Id>,
        draft: Draft,
        tracked: bool,
        answer: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match (tracked, tracked.then(|| match_sent(&self.sent, &session, &draft.text)).flatten()) {
            (true, Some(ix)) => self.sent.remove(ix).session,
            (true, None) => return,
            (false, _) => session,
        };
        let Err(reason) = answer else { return };
        if target != self.shown {
            let later = self.drafts.remove(&target).unwrap_or_default();
            self.drafts.insert(target, draft.then(later));
            return;
        }
        let later =
            Draft { text: self.input.read(cx).value().to_string(), attached: std::mem::take(&mut self.attached) };
        let merged = draft.then(later);
        self.attached = merged.attached;
        self.unsent = Some(reason);
        self.write(merged.text, window, cx);
        cx.notify();
    }

    fn starting(&self) -> bool {
        self.sent.iter().any(|sent| sent.session.is_none())
    }

    fn switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.state.read(cx).shown().cloned();
        if next == self.shown {
            return;
        }
        let last = std::mem::replace(&mut self.shown, next.clone());
        let store = &self.state.read(cx).store;
        let created = next
            .as_ref()
            .and_then(|id| store.transcript(id))
            .is_some_and(|known| known.loaded && known.messages.is_empty());
        if created && self.starting() {
            for sent in self.sent.iter_mut().filter(|sent| sent.session.is_none()) {
                sent.session = next.clone();
            }
            if last.is_none() {
                return;
            }
        }
        let left =
            Draft { text: self.input.read(cx).value().to_string(), attached: std::mem::take(&mut self.attached) };
        if !left.is_empty() {
            self.drafts.insert(last, left);
        }
        let draft = self.drafts.remove(&next).unwrap_or_default();
        self.attached = draft.attached;
        self.write(draft.text, window, cx);
    }

    /// Opens or closes the command and file lists to match what is at the end of the text.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let before = &value[..self.input.read(cx).cursor().min(value.len())];
        if command_query(before).is_some() {
            self.menu = Some(Menu::Commands);
            self.fill(cx);
        } else if let Some(query) = file_query(before) {
            let query = query.to_owned();
            self.menu = Some(Menu::Files);
            self.find(query, cx);
            self.fill(cx);
        } else if matches!(self.menu, Some(Menu::Commands | Menu::Files)) {
            self.menu = None;
        }
        cx.notify();
    }

    fn find(&mut self, query: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if let Some(seed) = &state.demo {
            let needle = query.to_lowercase();
            self.found = seed
                .files
                .iter()
                .filter(|file| file.path.to_lowercase().contains(&needle))
                .take(30)
                .map(|file| file.path.clone())
                .collect();
            return;
        }
        let Some(api) = state.api.clone() else { return };
        let directory = state.directory.clone();
        // Replacing the task drops the previous one, so only the last keystroke asks.
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let answer = api.fs_find(&directory, &query, 30).await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(files) => this.found = files.into_iter().map(|file| file.path).collect(),
                    Err(error) => {
                        this.found.clear();
                        this.state.update(cx, |state, cx| state.notice(format!("Could not search files: {error}"), cx));
                    }
                }
                if this.menu == Some(Menu::Files) {
                    this.fill(cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn open(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu == Some(menu) {
            self.menu = None;
            self.focus(window, cx);
            cx.notify();
            return;
        }
        self.menu = Some(menu);
        if menu == Menu::Models {
            self.search.update(cx, |search, cx| {
                search.set_value("", window, cx);
                search.focus(window, cx);
            });
        } else {
            self.focus(window, cx);
        }
        self.fill(cx);
        cx.notify();
    }

    fn model(&self, cx: &App) -> Option<ModelRef> {
        self.state.read(cx).model_in_use()
    }

    fn agent(&self, cx: &App) -> Option<String> {
        self.state.read(cx).agent_in_use()
    }

    /// Lists what the open menu offers.
    fn fill(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let value = input.value();
        let before = &value[..input.cursor().min(value.len())];
        let state = self.state.read(cx);
        let entry = |label: String, hint: String, pick: Pick| Entry { label: label.into(), hint: hint.into(), pick };
        let entries: Vec<Entry> = match self.menu {
            None => Vec::new(),
            Some(Menu::Commands) => {
                let query = command_query(before).unwrap_or_default().to_lowercase();
                let mut entries: Vec<Entry> = state
                    .store
                    .commands
                    .iter()
                    .filter(|command| command.name.to_lowercase().contains(&query))
                    .map(|command| {
                        entry(
                            format!("/{}", command.name),
                            command.description.clone().unwrap_or_default(),
                            Pick::Command(command.name.clone()),
                        )
                    })
                    .collect();
                if !state.store.commands.iter().any(|command| command.name == "btw") && "btw".contains(&query) {
                    entries.insert(0, entry("/btw".into(), "Ask a side question".into(), Pick::Command("btw".into())));
                }
                entries
            }
            Some(Menu::Files) => {
                self.found.iter().map(|path| entry(path.clone(), String::new(), Pick::File(path.clone()))).collect()
            }
            Some(Menu::Models) => {
                let query = self.search.read(cx).value().to_lowercase();
                crate::views::model_list::rows(state, &query)
                    .into_iter()
                    .map(|row| {
                        let pick = match row.model {
                            Some(model) => Pick::Model(model),
                            None => Pick::Heading,
                        };
                        entry(row.label, row.detail, pick)
                    })
                    .collect()
            }
            Some(Menu::Variants) => match self.model(cx) {
                Some(current) => {
                    let variants =
                        state.store.model(&current).map(|model| model.variants.as_slice()).unwrap_or_default();
                    std::iter::once(None)
                        .chain(variants.iter().map(|variant| Some(variant.id.clone())))
                        .map(|variant| {
                            entry(
                                variant.clone().unwrap_or_else(|| "Default".into()),
                                String::new(),
                                Pick::Model(ModelRef { variant, ..current.clone() }),
                            )
                        })
                        .collect()
                }
                None => Vec::new(),
            },
            Some(Menu::Agents) => state
                .store
                .agents
                .iter()
                .filter(|agent| !agent.hidden && agent.mode != "subagent")
                .map(|agent| {
                    entry(
                        if agent.name.is_empty() { agent.id.clone() } else { agent.name.clone() },
                        agent.description.clone().unwrap_or_default(),
                        Pick::Agent(agent.id.clone()),
                    )
                })
                .collect(),
        };
        self.selected = entries.iter().position(|entry| !matches!(entry.pick, Pick::Heading)).unwrap_or(0);
        self.entries = Rc::new(entries);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.entries.len() as isize;
        if count == 0 {
            return;
        }
        let mut next = self.selected as isize;
        for _ in 0..count {
            next = (next + by).rem_euclid(count);
            if !matches!(self.entries[next as usize].pick, Pick::Heading) {
                break;
            }
        }
        self.selected = next as usize;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(ix).cloned() else { return };
        match entry.pick {
            Pick::Heading => return,
            Pick::Command(name) => {
                let input = self.input.read(cx);
                let text = with_command(&name, &input.value(), input.cursor());
                self.write(text, window, cx);
            }
            Pick::File(path) => {
                let value = self.input.read(cx).value();
                let cursor = self.input.read(cx).cursor().min(value.len());
                let start = cursor - file_query(&value[..cursor]).map_or(0, |query| query.len() + 1);
                let text = format!("{}@{path} {}", &value[..start], &value[cursor..]);
                let directory = self.state.read(cx).directory.clone();
                let full = Path::new(&directory).join(&path);
                self.attached.push(Attached {
                    label: path.clone().into(),
                    file: PromptFile { uri: file_uri(&full), name: Some(path) },
                    picture: None,
                });
                self.look_at(vec![full], cx);
                self.write(text, window, cx);
            }
            Pick::Model(model) => self.state.update(cx, |state, cx| match state.shown().cloned() {
                Some(id) => state.call("change the model", cx, |api| api.switch_model(&id, model)),
                None => {
                    state.new_model = Some(model);
                    cx.notify();
                }
            }),
            Pick::Agent(agent) => self.state.update(cx, |state, cx| match state.shown().cloned() {
                Some(id) => state.call("change the agent", cx, |api| api.switch_agent(&id, &agent)),
                None => {
                    state.new_agent = Some(agent);
                    cx.notify();
                }
            }),
        }
        self.menu = None;
        self.focus(window, cx);
        cx.notify();
    }

    /// Replaces the text and leaves the cursor at its end.
    fn write(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.insert(text, window, cx);
        });
    }

    fn attach_paths(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            self.attached.push(Attached {
                label: name.clone().into(),
                file: PromptFile { uri: file_uri(path), name: Some(name) },
                picture: None,
            });
        }
        self.look_at(paths.to_vec(), cx);
        cx.notify();
    }

    /// Reads attached image files for their previews. The attachment itself does not wait for it.
    fn look_at(&self, mut paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        paths.retain(|path| picture::is_picture(path));
        for path in paths {
            let uri = file_uri(&path);
            let read = cx.background_executor().spawn(async move { picture::read(&path) });
            cx.spawn(async move |this, cx| {
                let Some(image) = read.await else { return };
                this.update(cx, |this, cx| {
                    for attached in this.attached.iter_mut().filter(|attached| attached.file.uri == uri) {
                        attached.picture = Some(image.clone());
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Takes images and copied files. Plain text is left to the input.
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let before = self.attached.len();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let mime = image.format.mime_type();
                    let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
                    let name = format!("image {}", self.attached.len() + 1);
                    self.attached.push(Attached {
                        label: name.clone().into(),
                        file: PromptFile { uri: format!("data:{mime};base64,{data}"), name: Some(name) },
                        picture: Some(Arc::new(image.clone())),
                    });
                }
                ClipboardEntry::ExternalPaths(paths) => self.attach_paths(paths.paths(), cx),
                ClipboardEntry::String(_) => {}
            }
        }
        cx.notify();
        self.attached.len() > before
    }

    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            self.focus(window, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.input.read(cx).value().is_empty() {
            return cx.propagate();
        }
        if let Some(id) = self.running(cx) {
            self.state.update(cx, |state, cx| state.interrupt(&id, cx));
        }
    }

    fn menu_list(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu?;
        let count = self.entries.len();
        // Nothing to offer for a command or file is not worth covering the transcript.
        if count == 0 && matches!(menu, Menu::Commands) {
            return None;
        }
        let entries = self.entries.clone();
        let selected = self.selected;
        let view = cx.entity().downgrade();
        let rows = uniform_list("composer-menu", count, move |range, _, _| {
            range
                .map(|ix| {
                    let entry = &entries[ix];
                    let heading = matches!(entry.pick, Pick::Heading);
                    let view = view.clone();
                    h_flex()
                        .id(("menu-row", ix))
                        .h(px(ROW))
                        .w_full()
                        .px_2()
                        .gap_3()
                        .rounded(p.corners.normal)
                        .text_sm()
                        .when(heading, |row| row.text_xs().text_color(p.faint))
                        .when(!heading, |row| {
                            row.role(Role::ListBoxOption)
                                .aria_selected(ix == selected)
                                .cursor_pointer()
                                .hover(|row| row.bg(p.lifted))
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |this, cx| this.choose(ix, window, cx)).ok();
                                })
                        })
                        .when(ix == selected && !heading, |row| row.bg(p.lifted))
                        .child(div().flex_none().max_w_full().truncate().child(entry.label.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.faint).child(entry.hint.clone()))
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .h(px(ROW * count.clamp(1, 9) as f32))
        .w_full();
        Some(
            v_flex()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb_1()
                .p_1()
                .gap_1()
                .rounded(p.corners.large)
                .border_1()
                .border_color(p.line_strong)
                .bg(p.raised)
                .occlude()
                .when(menu == Menu::Models, |list| list.child(Input::new(&self.search).small()))
                .when(count == 0, |list| {
                    list.child(div().px_2().py_1().text_sm().text_color(p.faint).child(
                        if self.state.read(cx).opening {
                            "The service is still opening this folder"
                        } else {
                            "Nothing matches"
                        },
                    ))
                })
                .when(count > 0, |list| list.child(rows))
                .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, _, cx| {
                    this.dismissed = this.menu.take().map(|menu| (menu, press.position));
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// Works the to-do list out again. True when it changed.
    fn read_todos(&mut self, cx: &App) -> bool {
        let state = self.state.read(cx);
        let todos = state.shown().map(|session| goal::todos_for(state, session)).unwrap_or_default();
        let changed = todos != self.todos;
        self.todos = todos;
        changed
    }

    fn status_strip(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let goal = state.goal(state.shown()?).cloned();
        let todos = &self.todos;
        let summary = todo::progress(todos);
        let current = summary.current.and_then(|ix| todos.get(ix)).map(|todo| todo.content.clone());
        if goal.is_none() && todos.is_empty() {
            return None;
        }
        let mut row = h_flex()
            .id("status-strip")
            .role(Role::Button)
            .aria_label("Goal and to-do")
            .tab_index(0)
            .focus_visible(|row| row.bg(p.lifted))
            .cursor_pointer()
            .w_full()
            .h(px(22.))
            .items_center()
            .gap_3()
            .px_1()
            .rounded(p.corners.normal)
            .hover(|row| row.bg(p.lifted))
            .on_click(cx.listener(|this, _, window, cx| {
                // Without a goal there is only the to-do list, which the plan shows better than a dialog.
                let state = this.state.read(cx);
                if state.focus.is_none() && state.shown().is_some_and(|id| state.goal(id).is_none()) {
                    return this.state.update(cx, |state, cx| state.show(Stage::Plan, cx));
                }
                goal::open(&this.state, window, cx)
            }));
        if let Some(goal) = goal {
            let colour = match goal.status {
                banyan_client::goal::GoalStatus::Active => p.accent,
                banyan_client::goal::GoalStatus::Paused => p.amber,
                banyan_client::goal::GoalStatus::Complete => p.leaf,
            };
            row = row.child(
                div().flex_none().text_xs().font_weight(FontWeight::MEDIUM).text_color(colour).child(goal.label()),
            );
        }
        if !todos.is_empty() {
            row = row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(p.muted)
                    .child(format!("To-do {} of {}", summary.done, summary.total)),
            );
            if let Some(current) = current {
                row = row.child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.text).child(current));
            }
        }
        Some(row.into_any_element())
    }

    fn queued(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let Some(session) = state.shown().cloned() else { return Vec::new() };
        let items = state.store.inbox.get(&session).map(Vec::as_slice).unwrap_or_default();
        items
            .iter()
            .filter(|item| item.kind == "user")
            .map(|item| {
                let (session, id) = (session.clone(), item.id.clone());
                h_flex()
                    .gap_2()
                    .px_2()
                    .text_sm()
                    .child(div().flex_none().text_color(p.faint).child(if item.delivery == "queue" {
                        "Queued"
                    } else {
                        "Steering"
                    }))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(item.text().to_owned()))
                    .child(
                        Button::new(SharedString::from(format!("cancel-{id}")))
                            .ghost()
                            .xsmall()
                            .label("Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let (session, id) = (session.clone(), id.clone());
                                this.state.update(cx, |state, cx| {
                                    state.call("cancel the message", cx, |api| api.cancel_inbox(&session, &id))
                                });
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let running = self.running(cx).is_some();
        let hint =
            if running { "Add to what the agent is doing" } else { "Ask anything. @ for a file, / for a command" };
        if self.hint != hint {
            self.hint = hint;
            self.input.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        let state = self.state.read(cx);
        let model = self.model(cx);
        let known = model.as_ref().and_then(|model| state.store.model(model));
        let model_name = match (&model, known) {
            (_, Some(known)) => known.name.clone(),
            (Some(model), None) => model.id.clone(),
            (None, None) if state.opening => "Loading models".to_owned(),
            (None, None) => "Default model".to_owned(),
        };
        let variant = known
            .filter(|known| !known.variants.is_empty())
            .map(|_| model.as_ref().and_then(|model| model.variant.clone()).unwrap_or_else(|| "Default".into()));
        let agent = self.agent(cx);
        let agent_name = agent
            .as_ref()
            .map(|id| {
                state
                    .store
                    .agents
                    .iter()
                    .find(|known| &known.id == id && !known.name.is_empty())
                    .map_or_else(|| id.clone(), |known| known.name.clone())
            })
            .unwrap_or_else(|| "Default agent".to_owned());
        let empty = self.input.read(cx).value().trim().is_empty() && self.attached.is_empty();
        let paste = cx.entity().downgrade();
        let picker = |id: &'static str, label: String, menu: Menu, cx: &mut Context<Self>| {
            Button::new(id).ghost().xsmall().label(label).selected(self.menu == Some(menu)).on_click(cx.listener(
                move |this, click: &ClickEvent, window, cx| {
                    if this.dismissed.take() != Some((menu, click.position())) {
                        this.open(menu, window, cx)
                    }
                },
            ))
        };
        let controls = h_flex()
            .flex_wrap()
            .gap_1()
            .child(picker("pick-model", model_name, Menu::Models, cx).tooltip("Model"))
            .when_some(variant, |row, variant| {
                row.child(picker("pick-variant", variant, Menu::Variants, cx).tooltip("Model variant"))
            })
            .child(picker("pick-agent", agent_name, Menu::Agents, cx).tooltip("Agent"))
            .child(
                h_flex()
                    .flex_none()
                    .ml_auto()
                    .gap_1()
                    .when(running, |row| {
                        row.child(
                            Button::new("queue")
                                .ghost()
                                .xsmall()
                                .label("Queue for after")
                                .selected(self.queue)
                                .tooltip("Send after the agent finishes, instead of steering it now")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.queue = !this.queue;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(if running && empty {
                        Button::new("stop")
                            .small()
                            .label("Stop")
                            .tooltip("Stop the agent (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.running(cx) {
                                    this.state.update(cx, |state, cx| state.interrupt(&id, cx));
                                }
                            }))
                            .into_any_element()
                    } else {
                        Button::new("send")
                            .primary()
                            .small()
                            .icon(IconName::ArrowUp)
                            .tooltip("Send (Enter)")
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                            .into_any_element()
                    }),
            );
        let strip = self.status_strip(p, cx);
        let queued = self.queued(p, cx);
        let attached = h_flex().flex_wrap().gap_1().children(self.attached.iter().enumerate().map(|(ix, attached)| {
            let remove = Button::new(("detach", ix)).ghost().xsmall().icon(IconName::Close).tooltip("Remove").on_click(
                cx.listener(move |this, _, _, cx| {
                    this.attached.remove(ix);
                    cx.notify();
                }),
            );
            let Some(image) = attached.picture.clone() else {
                return h_flex()
                    .gap_1()
                    .pl_2()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line_strong)
                    .text_xs()
                    .child(div().max_w(px(220.)).truncate().child(attached.label.clone()))
                    .child(remove);
            };
            div()
                .relative()
                .child(Preview::new(("preview", ix), image, attached.label.clone(), size(px(96.), px(64.))))
                .child(div().absolute().top_1().right_1().rounded(p.corners.normal).bg(p.raised).child(remove))
        }));
        let menu = self.menu_list(p, cx);
        div().flex_none().w_full().flex().justify_center().px_3().pb_3().child(
            v_flex()
                .w_full()
                .max_w(px(MEASURE))
                .gap_1()
                .children(strip)
                .children(queued)
                .when_some(self.unsent.clone(), |column, reason| {
                    column.child(div().px_2().text_sm().text_color(p.coral).child(reason))
                })
                .child(
                    v_flex()
                        .id("composer")
                        .relative()
                        .px_1()
                        .pt_1()
                        .pb_2()
                        .gap_1()
                        .rounded(p.corners.large)
                        .border_1()
                        .border_color(p.line_strong)
                        .bg(p.raised)
                        .drag_over::<ExternalPaths>(move |composer, _, _, _| composer.border_color(p.lime))
                        .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths(), cx)))
                        .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                            if this.menu.is_some() {
                                this.step(-1, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                            if this.menu.is_some() {
                                this.step(1, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                            if this.menu.is_some() && !enter.shift && !this.entries.is_empty() {
                                this.choose(this.selected, window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .on_action(cx.listener(Self::escape))
                        .children(menu)
                        .when(!self.attached.is_empty(), |composer| composer.child(attached.px_2().pt_1()))
                        .child(Textarea::new(&self.input).appearance(false).on_paste(move |item, _, cx| {
                            paste.update(cx, |this, cx| this.paste(item, cx)).unwrap_or(false)
                        }))
                        .child(controls.px_2()),
                ),
        )
    }
}

/// The command being typed: the whole text is `/word` so far.
fn command_query(before: &str) -> Option<&str> {
    before.strip_prefix('/').filter(|query| !query.contains(char::is_whitespace))
}

/// `/btw` alone gives an empty dialog, `/btw text` asks at once, and `/btwx` is not this.
fn btw_question(text: &str) -> Option<Option<String>> {
    let rest = text.trim_start().strip_prefix("/btw")?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let question = rest.trim();
    Some((!question.is_empty()).then(|| question.to_owned()))
}

fn with_command(name: &str, value: &str, cursor: usize) -> String {
    format!("/{name} {}", value.get(cursor..).unwrap_or_default().trim_start())
}

/// The tracked send a receipt settles. Session and text first; text alone catches a
/// send whose session was only made after it was written.
fn match_sent(sent: &[Sent], session: &Option<Id>, text: &str) -> Option<usize> {
    sent.iter()
        .position(|known| &known.session == session && known.draft.text == text)
        .or_else(|| sent.iter().position(|known| known.draft.text == text))
}

/// The file being named: an `@word` that ends the text before the cursor.
fn file_query(before: &str) -> Option<&str> {
    let word = before.rsplit(char::is_whitespace).next()?;
    word.strip_prefix('@')
}

fn file_uri(path: &Path) -> String {
    let path = path.to_string_lossy();
    let shared = path.starts_with(r"\\");
    let path = path.replace('\\', "/");
    let escaped = path.replace('%', "%25").replace(' ', "%20").replace('#', "%23").replace('?', "%3F");
    if shared {
        return format!("file:{escaped}");
    }
    let slash = if escaped.starts_with('/') { "" } else { "/" };
    format!("file://{slash}{escaped}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_files_are_recognised_at_the_cursor() {
        assert_eq!(command_query("/com"), Some("com"));
        assert_eq!(command_query("/commit now"), None);
        assert_eq!(command_query("see /tmp"), None);
        assert_eq!(file_query("look at @src/au"), Some("src/au"));
        assert_eq!(file_query("mail a@b.com"), None);
        assert_eq!(file_query("@a done"), None);
    }

    #[test]
    fn btw_takes_the_rest_of_the_line_as_the_question() {
        assert_eq!(btw_question("/btw"), Some(None));
        assert_eq!(btw_question("/btw   "), Some(None));
        assert_eq!(btw_question("/btw what is this"), Some(Some("what is this".into())));
        assert_eq!(btw_question("/btw   why  "), Some(Some("why".into())));
        assert_eq!(btw_question("/btwx hi"), None);
        assert_eq!(btw_question("ask /btw hi"), None);
    }

    #[test]
    fn picking_a_command_keeps_what_follows_it() {
        assert_eq!(with_command("review", "/rev", 4), "/review ");
        assert_eq!(with_command("review", "/rev the login page", 4), "/review the login page");
        assert_eq!(with_command("review", "/revthe login page", 4), "/review the login page");
    }

    #[test]
    fn unsent_text_goes_in_front_of_what_was_typed_since() {
        let draft = |text: &str| Draft { text: text.into(), attached: Vec::new() };
        assert_eq!(draft("one").then(draft("")).text, "one");
        assert_eq!(draft("").then(draft("two")).text, "two");
        assert_eq!(draft("one").then(draft("two")).text, "one\n\ntwo");
    }

    #[test]
    fn a_receipt_settles_the_message_it_was_sent_for() {
        let sent = |session: Option<&str>, command, text: &str| Sent {
            session: session.map(Id::from),
            command,
            draft: Draft { text: text.into(), attached: Vec::new() },
        };
        let mut all = vec![sent(None, false, "hi"), sent(Some("a"), false, "hi"), sent(Some("a"), true, "/go")];
        // Exact session and text first, whatever the send was filed under.
        assert_eq!(match_sent(&all, &None, "hi"), Some(0));
        assert_eq!(match_sent(&all, &Some(Id::from("a")), "hi"), Some(1));
        assert_eq!(match_sent(&all, &Some(Id::from("a")), "/go"), Some(2));
        // A session made after the send was written is found by its text alone.
        assert_eq!(match_sent(&all, &Some(Id::from("new")), "hi"), Some(0));
        // Nothing for a text that was never sent, and nothing a second time.
        assert_eq!(match_sent(&all, &Some(Id::from("a")), "never sent"), None);
        all.remove(match_sent(&all, &Some(Id::from("a")), "hi").unwrap());
        assert_eq!(match_sent(&all, &Some(Id::from("a")), "hi"), Some(0));
        all.remove(0);
        assert_eq!(match_sent(&all, &Some(Id::from("a")), "hi"), None);
    }

    #[test]
    fn paths_become_file_links() {
        assert_eq!(file_uri(Path::new("C:\\my code\\a#1.rs")), "file:///C:/my%20code/a%231.rs");
        assert_eq!(file_uri(Path::new("/srv/a.rs")), "file:///srv/a.rs");
        assert_eq!(file_uri(Path::new(r"\\wsl$\Ubuntu\home\a b.rs")), "file://wsl$/Ubuntu/home/a%20b.rs");
    }
}
