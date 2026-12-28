//! The prompt library: saved prompts with blanks to fill in.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use banyan_client::Change;
use banyan_client::prompts::library::{self as store, Blank, Entry, Facts, Kind, Known, Piece, Place, Saved};
use banyan_client::prompts::{Size, grouped, load, save, slug};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{IndentInline, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, HighlightStyle, SharedString, StyledText, Subscription, Task, Window,
    div, px, uniform_list,
};

use super::{Desk, DeskEvent, Group, Tool, kit};
use crate::state::{AppState, Signal};
use crate::theme::Palette;

pub const TOOL: Option<Tool> = Some(Tool {
    id: "library",
    name: "Library",
    about: "Saved prompts with blanks to fill in, for this project or for all of them.",
    group: Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| Library::new(desk, window, cx)).into()
    },
});

const ROW: f32 = 32.;
/// A preview is for reading. What goes in the draft is always whole.
const PREVIEW: usize = 6000;

struct Field {
    blank: Blank,
    input: Entity<TextareaState>,
    choice: usize,
    /// The user types it, although the app could fill it in.
    typed: bool,
}

struct Open {
    saved: Saved,
    /// Where it is kept. A starter has no file yet.
    entry: Option<Entry>,
    fields: Vec<Field>,
    text: SharedString,
    marks: Vec<(Range<usize>, Piece)>,
    size: Size,
    empty: Vec<SharedString>,
    cut: usize,
    deleting: bool,
}

struct Edit {
    name: Entity<InputState>,
    about: Entity<InputState>,
    body: Entity<TextareaState>,
    place: Place,
    old: Option<Entry>,
    extra: Vec<String>,
}

struct Making {
    name: Entity<InputState>,
    command: store::Command,
    path: PathBuf,
    /// A file is there already.
    taken: bool,
    /// Another command has the name, from the server or the user's own folder.
    known: bool,
}

enum Page {
    List,
    Fill,
    Edit(Edit),
    Command(Making),
}

struct Library {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    search: Entity<InputState>,
    entries: Vec<Entry>,
    problems: Vec<String>,
    shown: Rc<Vec<usize>>,
    ready: bool,
    starters: Vec<Saved>,
    /// Starters the user does not want.
    left: BTreeSet<usize>,
    page: Page,
    open: Option<Open>,
    facts: Facts,
    note: Option<SharedString>,
    reading: Option<Task<()>>,
    learning: Option<Task<()>>,
    busy: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Library {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search prompts"));
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Session => {
                    this.reload(cx);
                    this.learn(window, cx);
                }
                DeskEvent::Draft => cx.notify(),
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe_in(&state, window, |this, state, signal, window, cx| {
                // A run that starts or stops is when there may be a new answer, error or changed file.
                let Signal::Store(Change::Session(id)) = signal else { return };
                let state = state.read(cx);
                let idle = state.store.session(id).is_none_or(|session| !session.run.is_live());
                if idle && state.shown() == Some(id) && this.wants_facts() {
                    this.learn(window, cx);
                }
            }),
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.filter(cx),
                InputEvent::PressEnter { .. } => {
                    if let Some(&ix) = this.shown.first() {
                        this.pick(ix, window, cx);
                    }
                }
                _ => {}
            }),
        ];
        let mut this = Self {
            desk,
            state,
            search,
            entries: Vec::new(),
            problems: Vec::new(),
            shown: Rc::default(),
            ready: false,
            starters: store::starters(),
            left: BTreeSet::new(),
            page: Page::List,
            open: None,
            facts: Facts::default(),
            note: None,
            reading: None,
            learning: None,
            busy: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let folders = self.desk.read(cx).folders(cx);
        let read = cx.background_executor().spawn(async move { store::read_all(&folders) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let (entries, problems) = read.await;
            this.update(cx, |this, cx| {
                (this.entries, this.problems, this.ready) = (entries, problems, true);
                this.filter(cx);
            })
            .ok();
        }));
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value();
        let shown = (0..self.entries.len()).filter(|&ix| self.entries[ix].saved.matches(&query)).collect();
        self.shown = Rc::new(shown);
        cx.notify();
    }

    fn wants_facts(&self) -> bool {
        let known = |field: &Field| matches!(field.blank.kind, Kind::Known(_));
        !matches!(self.page, Page::List) && self.open.as_ref().is_some_and(|open| open.fields.iter().any(known))
    }

    /// Reads what the app can fill in: now from the transcript, and from git once it answers.
    fn learn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wants_facts() {
            return;
        }
        let state = self.state.read(cx);
        let messages = state.shown().and_then(|id| state.store.transcript(id)).map(|found| found.messages.as_slice());
        self.facts.answer = messages.and_then(store::last_answer);
        self.facts.error = messages.and_then(store::last_error);
        self.facts.project = project(state);
        let directory = state.directory.clone();
        if let Some(seed) = &state.demo {
            self.facts.changed = seed.diffs.iter().map(|diff| diff.file.clone()).collect();
        }
        if let Some(api) = state.api.clone() {
            self.learning = Some(cx.spawn_in(window, async move |this, cx| {
                let branch = api.vcs_branch(&directory).await.ok().and_then(|(current, _)| current);
                let changed = api.vcs_status(&directory).await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.facts.branch = branch;
                    this.facts.changed = changed.into_iter().map(|file| file.file).collect();
                    this.refresh(cx);
                })
                .ok();
            }));
        }
        self.refresh(cx);
    }

    fn pick(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(ix).cloned() else { return };
        self.show(entry.saved.clone(), Some(entry), window, cx);
    }

    fn show(&mut self, saved: Saved, entry: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let fields = store::blanks(&saved.body)
            .into_iter()
            .map(|blank| {
                let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5));
                if let Kind::Text(default) = &blank.kind
                    && !default.is_empty()
                {
                    input.update(cx, |input, cx| input.set_value(default.clone(), window, cx));
                }
                cx.subscribe(&input, |this, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.refresh(cx);
                    }
                })
                .detach();
                Field { blank, input, choice: 0, typed: false }
            })
            .collect();
        self.open = Some(Open {
            saved,
            entry,
            fields,
            text: SharedString::default(),
            marks: Vec::new(),
            size: Size::default(),
            empty: Vec::new(),
            cut: 0,
            deleting: false,
        });
        self.note = None;
        self.page = Page::Fill;
        self.refresh(cx);
        self.learn(window, cx);
        if let Some(field) = self.open.iter().flat_map(|open| &open.fields).find(|field| free(field)) {
            field.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn value(&self, field: &Field, cx: &App) -> Option<String> {
        match &field.blank.kind {
            Kind::Choice(choices) => choices.get(field.choice).cloned(),
            Kind::Known(known) if !field.typed && self.facts.get(*known).is_some() => self.facts.get(*known),
            _ => Some(field.input.read(cx).value().to_string()).filter(|text| !text.trim().is_empty()),
        }
    }

    fn pieces(&self, cx: &App) -> Vec<(Piece, String)> {
        let Some(open) = &self.open else { return Vec::new() };
        let values: Vec<(String, Option<String>)> =
            open.fields.iter().map(|field| (store::key(&field.blank.name), self.value(field, cx))).collect();
        store::fill(&open.saved.body, |name| {
            let name = store::key(name);
            values.iter().find(|(known, _)| *known == name).and_then(|(_, value)| value.clone())
        })
    }

    /// Fills the preview again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let pieces = self.pieces(cx);
        let empty: Vec<SharedString> = self
            .open
            .iter()
            .flat_map(|open| &open.fields)
            .filter(|field| self.value(field, cx).is_none())
            .map(|field| field.blank.name.clone().into())
            .collect();
        let Some(open) = &mut self.open else { return };
        open.empty = empty;
        open.size = Size::of(&store::text_of(&pieces));
        let (mut text, mut marks, mut left) = (String::new(), Vec::new(), PREVIEW);
        for (piece, words) in pieces {
            let from = text.len();
            text.extend(words.chars().take(left));
            left = left.saturating_sub(words.chars().count());
            if piece != Piece::Plain && from < text.len() {
                marks.push((from..text.len(), piece));
            }
        }
        open.cut = open.size.characters.saturating_sub(PREVIEW);
        (open.text, open.marks) = (text.into(), marks);
        cx.notify();
    }

    fn use_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = store::text_of(&self.pieces(cx));
        let fresh = self.desk.read(cx).text(cx).trim().is_empty();
        self.desk.update(cx, |desk, cx| desk.add(&text, window, cx));
        self.note = Some(if fresh { "It is the draft now." } else { "Added at the end of the draft." }.into());
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.page = match (&self.page, &self.open) {
            (Page::Edit(_) | Page::Command(_), Some(_)) => Page::Fill,
            _ => {
                self.open = None;
                self.reload(cx);
                Page::List
            }
        };
        self.note = None;
        cx.notify();
    }

    fn edit(&mut self, saved: Saved, old: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let (called, says) = (saved.name.clone(), saved.about.clone());
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(called));
        let about = cx.new(|cx| {
            InputState::new(window, cx).placeholder("What it is for, in a few words (optional)").default_value(says)
        });
        let body = cx.new(|cx| {
            let mut body = TextareaState::new(window, cx).placeholder("The prompt. Write {{name}} for a blank.");
            body.set_value(saved.body, window, cx);
            body
        });
        cx.subscribe(&body, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        name.update(cx, |name, cx| name.focus(window, cx));
        let place = old.as_ref().map_or(Place::Project, |old| old.place);
        self.page = Page::Edit(Edit { name, about, body, place, old, extra: saved.extra });
        self.note = None;
        cx.notify();
    }

    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Edit(edit) = &self.page else { return };
        let saved = Saved {
            name: edit.name.read(cx).value().trim().to_owned(),
            about: edit.about.read(cx).value().trim().to_owned(),
            body: edit.body.read(cx).value().trim().to_owned(),
            extra: edit.extra.clone(),
        };
        if saved.name.is_empty() || saved.body.is_empty() {
            return;
        }
        let (place, old) = (edit.place, edit.old.clone());
        let folders = self.desk.read(cx).folders(cx);
        let entry = saved.clone();
        let write = cx.background_executor().spawn(async move { store::store(&folders, place, &entry, old.as_ref()) });
        self.busy = Some(cx.spawn_in(window, async move |this, cx| {
            let written = write.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match written {
                    Ok(path) => {
                        this.reload(cx);
                        this.show(saved.clone(), Some(Entry { place, path, saved }), window, cx);
                        this.note = Some("Saved.".into());
                    }
                    Err(error) => this.note = Some(format!("It was not saved: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Saves the starters that are ticked.
    fn take(&mut self, place: Place, cx: &mut Context<Self>) {
        let chosen: Vec<Saved> = self
            .starters
            .iter()
            .enumerate()
            .filter(|(ix, _)| !self.left.contains(ix))
            .map(|(_, saved)| saved.clone())
            .collect();
        let folders = self.desk.read(cx).folders(cx);
        let write = cx.background_executor().spawn(async move {
            chosen.iter().try_for_each(|saved| store::store(&folders, place, saved, None).map(|_| ()))
        });
        self.busy = Some(cx.spawn(async move |this, cx| {
            let written = write.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.note = written.err().map(|error| format!("They were not all saved: {error}").into());
                this.reload(cx);
            })
            .ok();
        }));
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.open.as_ref().and_then(|open| open.entry.as_ref()).map(|entry| entry.path.clone()) else {
            return;
        };
        let remove = cx.background_executor().spawn(async move { std::fs::remove_file(path) });
        self.busy = Some(cx.spawn(async move |this, cx| {
            let removed = remove.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match removed {
                    Ok(()) => this.back(cx),
                    Err(error) => this.note = Some(format!("It was not deleted: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let start = slug(&open.saved.name);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Command name").default_value(start));
        cx.subscribe(&name, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.name_command(cx);
            }
        })
        .detach();
        self.page = Page::Command(Making {
            name,
            command: store::Command { text: String::new(), usage: String::new(), notes: Vec::new() },
            path: PathBuf::new(),
            taken: false,
            known: false,
        });
        self.note = None;
        self.name_command(cx);
    }

    fn name_command(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let folder = if state.demo.is_some() {
            self.desk.read(cx).folders(cx).project.join("commands")
        } else {
            Path::new(&state.directory).join(".banyancode").join("commands")
        };
        let (Page::Command(making), Some(open)) = (&mut self.page, &self.open) else { return };
        let name = slug(&making.name.read(cx).value());
        making.known = state.store.commands.iter().any(|command| command.name == name);
        making.command = store::command(&open.saved, &name, project(state).as_deref());
        making.path = folder.join(format!("{name}.md"));
        // One look at one file, when the name changes.
        making.taken = making.path.exists();
        cx.notify();
    }

    fn write_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Command(making) = &self.page else { return };
        let (path, text, usage) = (making.path.clone(), making.command.text.clone(), making.command.usage.clone());
        let write = cx.background_executor().spawn(async move {
            save(&path, &text)?;
            load(&path)
        });
        self.busy = Some(cx.spawn_in(window, async move |this, cx| {
            let written = write.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                let demo = this.state.read(cx).demo.is_some();
                match written {
                    Ok(_) => {
                        this.page = Page::Fill;
                        this.note = Some(if demo {
                            format!("Saved with the demo's files. In a real project you type {usage} in the chat.")
                                .into()
                        } else {
                            format!("Saved. Type {usage} in the chat.").into()
                        });
                    }
                    Err(error) => this.note = Some(format!("The command was not saved: {error}").into()),
                }
                cx.notify();
            })
            .ok();
            // The service watches the folder. Ask again once it has read the file, so the chat knows the name.
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            this.update(cx, |this, cx| this.state.update(cx, list_commands)).ok();
        }));
    }

    fn header(&self, title: SharedString, cx: &mut Context<Self>) -> gpui_kit::Div {
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .px_3()
            .pb_1()
            .child(
                Button::new("library-back")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowLeft)
                    .tooltip("Back")
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(kit::name(title).flex_1().min_w(px(100.)))
    }

    fn footer(&self, status: Option<SharedString>, p: Palette) -> gpui_kit::Div {
        let status = self.note.clone().or(status).unwrap_or_default();
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(p.line)
            .child(div().flex_1().min_w(px(120.)).text_xs().text_color(p.muted).child(status))
    }

    fn list(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let draft = self.desk.read(cx).text(cx);
        let bare = draft.trim().is_empty();
        let empty = self.ready && self.entries.is_empty();
        let bar = kit::bar()
            .when(!empty, |bar| {
                bar.child(
                    div().flex_1().min_w(px(120.)).child(Input::new(&self.search).small().aria_label("Search prompts")),
                )
            })
            .child(
                Button::new("save-draft")
                    .small()
                    .label("Save draft")
                    .disabled(bare)
                    .tooltip(if bare { "The draft is empty" } else { "Keep the draft as a prompt" })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let body = this.desk.read(cx).text(cx).to_string();
                        this.edit(Saved { body, ..Default::default() }, None, window, cx);
                    })),
            )
            .child(
                Button::new("new-prompt")
                    .small()
                    .icon(IconName::Plus)
                    .label("New")
                    .on_click(cx.listener(|this, _, window, cx| this.edit(Saved::default(), None, window, cx))),
            );
        let problems = self.problems.iter().map(|problem| kit::small(problem.clone(), p).text_color(p.coral));
        let note = self.note.clone().map(|note| kit::small(note, p));
        let page = kit::fixed().child(bar).children(note).children(problems);
        if !self.ready {
            return page.into_any_element();
        }
        if empty {
            return page.child(self.offer(p, cx)).into_any_element();
        }
        if self.shown.is_empty() {
            return page.child(kit::empty("No prompt has these words.", p)).into_any_element();
        }
        let shown = self.shown.clone();
        let rows = uniform_list(
            "library-rows",
            shown.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|at| {
                        let ix = *shown.get(at)?;
                        let entry = this.entries.get(ix)?;
                        Some(
                            kit::row(("library-row", ix), false, p)
                                .h(px(ROW))
                                .child(div().flex_none().max_w(px(260.)).truncate().child(entry.saved.name.clone()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(p.muted)
                                        .child(entry.saved.about.clone()),
                                )
                                .child(kit::small(entry.place.label(), p).flex_none())
                                .on_click(cx.listener(move |this, _, window, cx| this.pick(ix, window, cx))),
                        )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();
        page.child(rows).into_any_element()
    }

    /// The starters, while there is nothing else.
    fn offer(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.starters.len() - self.left.len();
        let rows = self.starters.iter().enumerate().map(|(ix, saved)| {
            h_flex()
                .gap_1()
                .child(
                    Checkbox::new(("take-starter", ix))
                        .checked(!self.left.contains(&ix))
                        .accessibility_label(saved.name.clone())
                        .on_change(cx.listener(move |this, &on, _, cx| {
                            if on {
                                this.left.remove(&ix);
                            } else {
                                this.left.insert(ix);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    kit::row(("starter", ix), false, p)
                        .flex_1()
                        .child(div().flex_none().child(saved.name.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(saved.about.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(saved) = this.starters.get(ix).cloned() {
                                this.show(saved, None, window, cx);
                            }
                        })),
                )
        });
        let label = if chosen == 1 { "Keep 1 prompt".to_owned() } else { format!("Keep {chosen} prompts") };
        v_flex()
            .id("library-starters")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .child(kit::hint("No prompts are saved yet. Here are some to start with. Click one to try it.", p))
            .children(rows)
            .child(
                kit::bar()
                    .pt_1()
                    .child(
                        Button::new("keep-project")
                            .small()
                            .primary()
                            .label(format!("{label} in this project"))
                            .disabled(chosen == 0 || self.busy.is_some())
                            .tooltip("Save the ticked ones as files in the project")
                            .on_click(cx.listener(|this, _, _, cx| this.take(Place::Project, cx))),
                    )
                    .child(
                        Button::new("keep-shared")
                            .small()
                            .label("Keep for every project")
                            .disabled(chosen == 0 || self.busy.is_some())
                            .tooltip("Save the ticked ones in your own folder")
                            .on_click(cx.listener(|this, _, _, cx| this.take(Place::Shared, cx))),
                    ),
            )
            .into_any_element()
    }

    fn field(&self, ix: usize, field: &Field, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let known = match field.blank.kind {
            Kind::Known(known) => Some(known),
            _ => None,
        };
        let found = known.and_then(|known| self.facts.get(known));
        let switch = found.is_some().then(|| {
            Button::new(("type-blank", ix))
                .ghost()
                .xsmall()
                .label(if field.typed { "Fill in for me" } else { "Type it" })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(field) = this.open.as_mut().and_then(|open| open.fields.get_mut(ix)) {
                        field.typed = !field.typed;
                        if field.typed {
                            field.input.update(cx, |input, cx| input.focus(window, cx));
                        }
                    }
                    this.refresh(cx);
                }))
        });
        let label = h_flex()
            .gap_2()
            .min_h(px(20.))
            .child(div().flex_1().min_w_0().truncate().text_sm().child(field.blank.name.clone()))
            .children(switch);
        let entry = || {
            div()
                .capture_action(cx.listener(|_, _: &IndentInline, window, cx| {
                    window.focus_next(cx);
                    cx.stop_propagation();
                }))
                .child(Textarea::new(&field.input).aria_label(field.blank.name.clone()))
                .into_any_element()
        };
        let control = match (&field.blank.kind, found) {
            (Kind::Choice(choices), _) => h_flex()
                .flex_wrap()
                .gap_1()
                .children(choices.iter().enumerate().map(|(at, choice)| {
                    Button::new(SharedString::from(format!("choice-{ix}-{at}")))
                        .xsmall()
                        .outline()
                        .label(choice.clone())
                        .selected(at == field.choice)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(field) = this.open.as_mut().and_then(|open| open.fields.get_mut(ix)) {
                                field.choice = at;
                            }
                            this.refresh(cx);
                        }))
                }))
                .into_any_element(),
            (Kind::Known(_), Some(text)) if !field.typed => kit::small(summary(&text), p).into_any_element(),
            (Kind::Known(known), None) => {
                v_flex().gap_1().child(entry()).child(kit::small(known.missing(), p)).into_any_element()
            }
            _ => entry(),
        };
        v_flex().gap_1().child(label).child(control).into_any_element()
    }

    fn form(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = &self.open else { return div().into_any_element() };
        let fields: Vec<_> = open.fields.iter().enumerate().map(|(ix, field)| self.field(ix, field, p, cx)).collect();
        let filled = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let gap = HighlightStyle { color: Some(p.amber), ..Default::default() };
        let marks: Vec<_> = open
            .marks
            .iter()
            .map(|(range, piece)| (range.clone(), if *piece == Piece::Open { gap } else { filled }))
            .collect();
        let preview = v_flex()
            .flex_1()
            .flex_basis(px(260.))
            .min_w(px(200.))
            .gap_1()
            .child(kit::small("What it says", p))
            .child(
                div()
                    .w_full()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .text_sm()
                    .child(StyledText::new(open.text.clone()).with_highlights(marks)),
            )
            .when(open.cut > 0, |preview| {
                let more =
                    format!("{} more characters are not shown here. They go in the draft too.", grouped(open.cut));
                preview.child(kit::small(more, p))
            });
        let deletes = open.entry.is_some();
        let path = open.entry.as_ref().map(|entry| entry.path.clone());
        let (saved, entry) = (open.saved.clone(), open.entry.clone());
        let header = self
            .header(open.saved.name.clone().into(), cx)
            .child(
                Button::new("edit-prompt")
                    .ghost()
                    .xsmall()
                    .label(if deletes { "Edit" } else { "Edit and save" })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit(saved.clone(), entry.clone(), window, cx)),
                    ),
            )
            .child(
                Button::new("make-command")
                    .ghost()
                    .xsmall()
                    .label("Save as a command")
                    .tooltip("Make a slash command of it, for the chat")
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            )
            .children(path.map(|path| {
                Button::new("reveal-prompt")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Folder)
                    .tooltip("Show in folder")
                    .on_click(move |_, _, cx| cx.reveal_path(&path))
            }))
            .when(deletes, |header| {
                header.child(
                    Button::new("delete-prompt").ghost().xsmall().icon(IconName::Delete).tooltip("Delete").on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(open) = &mut this.open {
                                open.deleting = !open.deleting;
                            }
                            cx.notify();
                        }),
                    ),
                )
            });
        let confirm = (deletes && open.deleting).then(|| {
            kit::bar()
                .px_3()
                .pb_2()
                .child(div().text_sm().child("Delete this prompt and its file?"))
                .child(
                    Button::new("delete-yes")
                        .danger()
                        .xsmall()
                        .label("Delete")
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                )
                .child(Button::new("delete-no").ghost().xsmall().label("Keep it").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(open) = &mut this.open {
                            open.deleting = false;
                        }
                        cx.notify();
                    },
                )))
        });
        let status = match open.empty.as_slice() {
            [] => open.size.label(),
            [one] => format!("Still empty: {one}. It goes in as it is written."),
            many => format!("Still empty: {}. They go in as they are written.", many.join(", ")),
        };
        v_flex()
            .size_full()
            .min_h_0()
            .child(header)
            .children(confirm)
            .child(
                div().id("library-form").flex_1().min_h_0().overflow_y_scroll().px_3().pb_2().child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap_4()
                        .when(!fields.is_empty(), |body| {
                            body.child(v_flex().flex_1().flex_basis(px(220.)).min_w(px(200.)).gap_3().children(fields))
                        })
                        .child(preview),
                ),
            )
            .child(
                self.footer(Some(status.into()), p).child(
                    Button::new("use-prompt")
                        .primary()
                        .small()
                        .label("Use this")
                        .tooltip("Add it to the draft below")
                        .on_click(cx.listener(|this, _, window, cx| this.use_it(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn editor(&self, edit: &Edit, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (name, body) = (edit.name.read(cx).value(), edit.body.read(cx).value());
        let found = store::blanks(&body);
        let status = match (name.trim().is_empty(), body.trim().is_empty()) {
            (true, _) => "Give it a name.".to_owned(),
            (_, true) => "Write the prompt.".to_owned(),
            _ if found.is_empty() => "No blanks. It goes in the draft as it is.".to_owned(),
            _ => {
                let names: Vec<_> = found.iter().map(|blank| blank.name.as_str()).collect();
                format!("Blanks: {}", names.join(", "))
            }
        };
        let ready = !name.trim().is_empty() && !body.trim().is_empty() && self.busy.is_none();
        let known: Vec<_> = Known::ALL.iter().map(|(_, name)| format!("{{{{{name}}}}}")).collect();
        let place = |id: &'static str, place: Place, label: &'static str, tip: &'static str| {
            Button::new(id).outline().small().label(label).tooltip(tip).selected(edit.place == place).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Page::Edit(edit) = &mut this.page {
                        edit.place = place;
                    }
                    cx.notify();
                }),
            )
        };
        let title = if edit.old.is_some() { "Edit prompt" } else { "New prompt" };
        let places = kit::bar()
            .child(place(
                "place-project",
                Place::Project,
                "This project",
                "A file in the project, so it can be committed",
            ))
            .child(place("place-shared", Place::Shared, "Every project", "A file in your own folder"));
        v_flex()
            .size_full()
            .min_h_0()
            .child(self.header(title.into(), cx))
            .child(
                kit::page("library-editor")
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div().flex_1().min_w(px(160.)).child(Input::new(&edit.name).small().aria_label("Name")),
                            )
                            .child(places),
                    )
                    .child(div().flex_none().child(Input::new(&edit.about).small().aria_label("What it is for")))
                    .child(div().flex_none().h(px(170.)).child(Textarea::new(&edit.body).h_full().aria_label("Prompt")))
                    .child(kit::small(
                        "A blank can have a default, {{length=short}}, or choices, {{tone|warm|formal}}.",
                        p,
                    ))
                    .child(kit::small(format!("The app fills in {}.", known.join(", ")), p)),
            )
            .child(
                self.footer(Some(status.into()), p).child(
                    Button::new("save-prompt")
                        .primary()
                        .small()
                        .label("Save")
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, window, cx| this.keep(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn maker(&self, making: &Making, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let nameless = making.name.read(cx).value().trim().is_empty();
        let status = if nameless {
            Some("Give the command a name.")
        } else if making.taken {
            Some("A file for this command is there already. Saving replaces it.")
        } else if making.known {
            Some("There is a command with this name already. Another name is safer.")
        } else {
            None
        };
        let status = status.map_or_else(|| format!("Goes in {}", making.path.display()), str::to_owned);
        let notes = making.command.notes.iter().map(|note| kit::small(note.clone(), p));
        v_flex()
            .size_full()
            .min_h_0()
            .child(self.header("Save as a command".into(), cx))
            .child(
                kit::page("library-command")
                    .flex_1()
                    .min_h_0()
                    .child(
                        div().flex_none().max_w(px(280.)).child(
                            Input::new(&making.name)
                                .small()
                                .prefix(div().text_color(p.muted).child("/"))
                                .aria_label("Command name"),
                        ),
                    )
                    .child(kit::hint(format!("In the chat, type {}", making.command.usage), p))
                    .children(notes)
                    .child(kit::quote(cut(&making.command.text), p, cx).flex_none()),
            )
            .child(
                self.footer(Some(status.into()), p).child(
                    Button::new("write-command")
                        .primary()
                        .small()
                        .label(if making.taken { "Replace command" } else { "Save command" })
                        .disabled(nameless || self.busy.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.write_command(window, cx))),
                ),
            )
            .into_any_element()
    }
}

impl Render for Library {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let page = match &self.page {
            Page::List => self.list(p, cx),
            Page::Fill => self.form(p, cx),
            Page::Edit(edit) => self.editor(edit, p, cx),
            Page::Command(making) => self.maker(making, p, cx),
        };
        div().size_full().pt_2().child(page)
    }
}

/// Whether the user has to type this one.
fn free(field: &Field) -> bool {
    matches!(field.blank.kind, Kind::Text(_))
}

fn project(state: &AppState) -> Option<String> {
    let known = state.store.projects.iter().find(|project| project.canonical == state.directory);
    known
        .map(|project| project.label().to_owned())
        .or_else(|| state.directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).map(str::to_owned))
}

/// The first line of a longer text, and how much there is.
fn summary(text: &str) -> String {
    let mut lines = text.lines();
    let first: String = lines.next().unwrap_or_default().chars().take(90).collect();
    let more = lines.count();
    match more {
        0 if first.len() == text.len() => first,
        0 => format!("{first} and more, {}", Size::of(text).label()),
        _ => format!("{first} and {} more {}", grouped(more), if more == 1 { "line" } else { "lines" }),
    }
}

fn cut(text: &str) -> String {
    let shown: String = text.chars().take(PREVIEW).collect();
    if shown.len() == text.len() { shown } else { format!("{shown}\n[The rest is not shown here.]") }
}

fn list_commands(state: &mut AppState, cx: &mut Context<AppState>) {
    if state.demo.is_some() {
        return;
    }
    let directory = state.directory.clone();
    state.call_then(
        "list commands",
        cx,
        |api| api.commands(&directory),
        |state, commands, cx| {
            state.store.commands = commands;
            cx.emit(Signal::Store(Change::Catalog));
        },
    );
}
