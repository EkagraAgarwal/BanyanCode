//! Playbooks: a list of prompts that go to the open session one after another.

use std::collections::BTreeSet;
use std::ops::Range;

use banyan_client::api::{Delivery, Prompt};
use banyan_client::prompts::playbook::{self as store, Blank, Entry, Facts, Place, Playbook};
use banyan_client::prompts::{Size, grouped};
use banyan_client::{Change, Id, InboxItem};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{IndentInline, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, SharedString, Stateful, Subscription, Task, Window, div, px, uniform_list,
};

use super::{Desk, DeskEvent, Group, Tool, kit};
use crate::state::{AppState, Connection, Signal};
use crate::theme::Palette;

pub const TOOL: Option<Tool> = Some(Tool {
    id: "playbook",
    name: "Playbook",
    about: "A saved list of prompts that run one after another in the open session.",
    group: Group::Send,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const ROW: f32 = 32.;
/// Characters of a step shown before the user asks for all of it.
const SHORT: usize = 220;
const LONG: usize = 6000;

struct Field {
    blank: Blank,
    input: Entity<TextareaState>,
    choice: usize,
}

/// One step of this run.
struct Turn {
    step: usize,
    on: bool,
    whole: bool,
    text: String,
    empty: Vec<String>,
}

struct Run {
    book: Playbook,
    /// Where it is kept. A starter has no file yet.
    entry: Option<Entry>,
    fields: Vec<Field>,
    turns: Vec<Turn>,
    deleting: bool,
}

impl Run {
    fn moved(&self) -> bool {
        self.turns.iter().enumerate().any(|(at, turn)| at != turn.step)
    }

    fn chosen(&self) -> impl Iterator<Item = &Turn> {
        self.turns.iter().filter(|turn| turn.on)
    }
}

struct Edit {
    name: Entity<InputState>,
    body: Entity<TextareaState>,
    place: Place,
    old: Option<Entry>,
    extra: Vec<String>,
}

enum Page {
    List,
    Run,
    Edit(Edit),
}

struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    search: Entity<InputState>,
    entries: Vec<Entry>,
    problems: Vec<String>,
    shown: Vec<usize>,
    ready: bool,
    starters: Vec<Playbook>,
    page: Page,
    run: Option<Run>,
    facts: Facts,
    /// What the service holds for the open session. It may be from before the app started.
    held: Option<(Id, Vec<InboxItem>)>,
    /// How many steps are in the queue so far, while they are being sent.
    sending: Option<(usize, usize)>,
    note: Option<SharedString>,
    reading: Option<Task<()>>,
    learning: Option<Task<()>>,
    asking: Option<Task<()>>,
    busy: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search playbooks"));
        let subscriptions = vec![
            cx.subscribe(&desk, |this, _, event, cx| {
                if matches!(event, DeskEvent::Session) {
                    this.held = None;
                    this.reload(cx);
                    this.learn(cx);
                    this.ask_queue(cx);
                }
            }),
            cx.subscribe(&state, |this, state, signal, cx| match signal {
                Signal::Store(Change::Session(id)) => {
                    let state = state.read(cx);
                    if state.shown() != Some(id) {
                        return;
                    }
                    if state.store.session(id).is_none_or(|session| !session.run.is_live()) {
                        this.learn(cx);
                    }
                    cx.notify();
                }
                Signal::Store(Change::Inbox(id)) if state.read(cx).shown() == Some(id) => {
                    this.ask_queue(cx);
                    cx.notify();
                }
                Signal::Connection => {
                    this.ask_queue(cx);
                    cx.notify();
                }
                _ => {}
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
            shown: Vec::new(),
            ready: false,
            starters: store::starters(),
            page: Page::List,
            run: None,
            facts: Facts::default(),
            held: None,
            sending: None,
            note: None,
            reading: None,
            learning: None,
            asking: None,
            busy: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this.ask_queue(cx);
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
        self.shown = (0..self.entries.len()).filter(|&ix| self.entries[ix].book.matches(&query)).collect();
        cx.notify();
    }

    /// Reads the service's queue of the open session. Events only tell what changed since the app started.
    fn ask_queue(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(api), Some(id)) = (state.api.clone(), state.shown().cloned()) else { return };
        self.asking = Some(cx.spawn(async move |this, cx| {
            let Ok(items) = api.inbox(&id).await else { return };
            this.update(cx, |this, cx| {
                this.held = Some((id, items));
                cx.notify();
            })
            .ok();
        }));
    }

    fn waiting(&self, cx: &App) -> Vec<InboxItem> {
        let state = self.state.read(cx);
        let Some(id) = state.shown() else { return Vec::new() };
        let known = match &self.held {
            Some((held, items)) if held == id => Some(items),
            _ => state.store.inbox.get(id),
        };
        known.map(|items| store::waiting(items).cloned().collect()).unwrap_or_default()
    }

    fn learn(&mut self, cx: &mut Context<Self>) {
        let known = |field: &Field| Facts::NAMES.contains(&store::key(&field.blank.name).as_str());
        if !self.run.as_ref().is_some_and(|run| run.fields.iter().any(known)) {
            return;
        }
        let state = self.state.read(cx);
        let messages = state.shown().and_then(|id| state.store.transcript(id)).map(|found| found.messages.as_slice());
        self.facts.read(messages.unwrap_or_default());
        let known = state.store.projects.iter().find(|project| project.canonical == state.directory);
        self.facts.project = known
            .map(|project| project.label().to_owned())
            .or_else(|| state.directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).map(str::to_owned));
        if let Some(seed) = &state.demo {
            self.facts.changed = seed.diffs.iter().map(|diff| diff.file.clone()).collect();
        }
        if let Some(api) = state.api.clone() {
            let directory = state.directory.clone();
            self.learning = Some(cx.spawn(async move |this, cx| {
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
        self.show(entry.book.clone(), Some(entry), window, cx);
    }

    fn show(&mut self, book: Playbook, entry: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let fields = store::blanks(book.steps.iter().map(|step| step.prompt()))
            .into_iter()
            .map(|blank| {
                let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 4));
                if blank.choices.is_empty() && !blank.default.is_empty() {
                    input.update(cx, |input, cx| input.set_value(blank.default.clone(), window, cx));
                }
                cx.subscribe(&input, |this, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.refresh(cx);
                    }
                })
                .detach();
                Field { blank, input, choice: 0 }
            })
            .collect();
        let turns = (0..book.steps.len())
            .map(|step| Turn { step, on: true, whole: false, text: String::new(), empty: Vec::new() })
            .collect();
        self.run = Some(Run { book, entry, fields, turns, deleting: false });
        self.page = Page::Run;
        self.note = None;
        self.refresh(cx);
        self.learn(cx);
    }

    /// What the user typed or picked, then what the app knows.
    fn value(&self, field: &Field, cx: &App) -> Option<String> {
        if let Some(choice) = field.blank.choices.get(field.choice) {
            return Some(choice.clone());
        }
        let typed = field.input.read(cx).value();
        if typed.trim().is_empty() { self.facts.get(&field.blank.name) } else { Some(typed.to_string()) }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &self.run else { return };
        let values: Vec<(String, Option<String>)> =
            run.fields.iter().map(|field| (store::key(&field.blank.name), self.value(field, cx))).collect();
        let Some(run) = &mut self.run else { return };
        for turn in &mut run.turns {
            let Some(step) = run.book.steps.get(turn.step) else { continue };
            (turn.text, turn.empty) = store::fill(step.prompt(), |name| {
                values.iter().find(|(known, _)| known == name).and_then(|(_, value)| value.clone())
            });
        }
        cx.notify();
    }

    fn turn(&mut self, at: usize, change: impl FnOnce(&mut Turn), cx: &mut Context<Self>) {
        if let Some(turn) = self.run.as_mut().and_then(|run| run.turns.get_mut(at)) {
            change(turn);
        }
        cx.notify();
    }

    /// Queues the chosen steps in order. The next one goes only after the service took the last.
    fn queue(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(api), Some(id), Some(run)) = (state.api.clone(), state.shown().cloned(), &self.run) else { return };
        let steps: Vec<(usize, String)> = run.chosen().map(|turn| (turn.step, turn.text.clone())).collect();
        let total = steps.len();
        if total == 0 || self.sending.is_some() || run.chosen().any(|turn| !turn.empty.is_empty()) {
            return;
        }
        self.sending = Some((0, total));
        self.note = None;
        self.busy = Some(cx.spawn(async move |this, cx| {
            let mut sent: BTreeSet<usize> = BTreeSet::new();
            let mut failed = None;
            for (step, text) in steps {
                let prompt = Prompt { text, delivery: Some(Delivery::Queue), ..Default::default() };
                match api.prompt(&id, prompt).await {
                    Ok(_) => sent.insert(step),
                    Err(error) => {
                        failed = Some(error.to_string());
                        break;
                    }
                };
                let count = sent.len();
                let shown = this.update(cx, |this, cx| {
                    this.sending = Some((count, total));
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                (this.sending, this.busy) = (None, None);
                this.note = Some(match failed {
                    None if total == 1 => "The step is in the queue.".into(),
                    None => format!("All {total} steps are in the queue.").into(),
                    Some(error) => format!(
                        "{} of {total} steps are in the queue. The next one was not taken: {error} The rest stay ticked, so you can try again.",
                        sent.len()
                    )
                    .into(),
                });
                // What is queued already must not go twice on a second press.
                if let Some(run) = &mut this.run {
                    for turn in run.turns.iter_mut().filter(|turn| sent.contains(&turn.step)) {
                        turn.on = false;
                    }
                }
                this.ask_queue(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn cancel(&mut self, item: &InboxItem, cx: &mut Context<Self>) {
        let (session, id) = (item.session.clone(), item.id.clone());
        self.state.update(cx, |state, cx| {
            state.call("take the prompt out of the queue", cx, |api| api.cancel_inbox(&session, &id));
        });
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.page = match (&self.page, &self.run) {
            (Page::Edit(_), Some(_)) => Page::Run,
            _ => {
                self.run = None;
                self.reload(cx);
                Page::List
            }
        };
        self.note = None;
        cx.notify();
    }

    fn edit(&mut self, book: Playbook, old: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let (called, text) = (book.name.clone(), book.steps_text());
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(called));
        let body = cx.new(|cx| {
            let hint = "## Plan\nWhat the first prompt says.\n\n## Build\nWhat the second prompt says.";
            let mut body = TextareaState::new(window, cx).placeholder(hint);
            body.set_value(text, window, cx);
            body
        });
        cx.subscribe(&body, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        name.update(cx, |name, cx| name.focus(window, cx));
        let place = old.as_ref().map_or(Place::Project, |old| old.place);
        self.page = Page::Edit(Edit { name, body, place, old, extra: book.extra });
        self.note = None;
        cx.notify();
    }

    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Edit(edit) = &self.page else { return };
        let mut book = Playbook {
            name: edit.name.read(cx).value().trim().to_owned(),
            extra: edit.extra.clone(),
            ..Default::default()
        };
        book.read_steps(&edit.body.read(cx).value());
        if book.name.is_empty() || book.steps.is_empty() {
            return;
        }
        self.write(book, edit.place, edit.old.clone(), window, cx);
    }

    /// Makes the order of this run the one in the file.
    fn keep_order(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &self.run else { return };
        let Some(entry) = run.entry.clone() else { return };
        let mut book = run.book.clone();
        book.steps = run.turns.iter().filter_map(|turn| run.book.steps.get(turn.step).cloned()).collect();
        self.write(book, entry.place, Some(entry), window, cx);
    }

    fn write(&mut self, book: Playbook, place: Place, old: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let folders = self.desk.read(cx).folders(cx);
        let kept = book.clone();
        let write = cx.background_executor().spawn(async move { store::store(&folders, place, &kept, old.as_ref()) });
        self.busy = Some(cx.spawn_in(window, async move |this, cx| {
            let written = write.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match written {
                    Ok(path) => {
                        this.reload(cx);
                        this.show(book.clone(), Some(Entry { place, path, book }), window, cx);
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

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.run.as_ref().and_then(|run| run.entry.as_ref()).map(|entry| entry.path.clone()) else {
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

    fn header(&self, title: SharedString, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .px_3()
            .pb_1()
            .child(
                Button::new("playbook-back")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowLeft)
                    .tooltip("Back")
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(kit::name(title).flex_1().min_w(px(100.)))
    }

    fn footer(status: SharedString, p: Palette) -> Div {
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

    /// The prompts the service still holds for this session.
    fn queued(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = self.waiting(cx);
        if items.is_empty() {
            return None;
        }
        let state = self.state.read(cx);
        let live = state.shown().and_then(|id| state.store.session(id)).is_some_and(|session| session.run.is_live());
        let (offline, count) = (state.api.is_none(), items.len());
        let title = if count == 1 { "1 prompt is waiting".to_owned() } else { format!("{count} prompts are waiting") };
        let hint = if live {
            "The next one starts when the agent has finished."
        } else {
            "The agent is not running. The next message you send starts it, and then these follow."
        };
        let rows = items.into_iter().take(50).enumerate().map(|(at, item)| {
            let line: String = item.text().trim().lines().next().unwrap_or_default().chars().take(200).collect();
            h_flex()
                .gap_2()
                .child(kit::small(grouped(at + 1), p).flex_none())
                .child(div().flex_1().min_w_0().truncate().text_sm().child(line))
                .child(
                    Button::new(("unqueue", at))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Take it out of the queue")
                        .disabled(offline)
                        .on_click(cx.listener(move |this, _, _, cx| this.cancel(&item, cx))),
                )
        });
        Some(
            kit::card(p)
                .flex_none()
                .child(kit::name(title))
                .child(kit::small(hint, p))
                .children(rows)
                .into_any_element(),
        )
    }

    fn list(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.ready && self.entries.is_empty();
        let bar = kit::bar()
            .child(if empty {
                kit::hint("A playbook is a list of prompts. Start from one of these, or write your own.", p)
                    .flex_1()
                    .min_w(px(160.))
            } else {
                div().flex_1().min_w(px(120.)).child(Input::new(&self.search).small().aria_label("Search playbooks"))
            })
            .child(
                Button::new("new-playbook")
                    .small()
                    .icon(IconName::Plus)
                    .label("New")
                    .on_click(cx.listener(|this, _, window, cx| this.edit(Playbook::default(), None, window, cx))),
            );
        let problems = self.problems.iter().map(|problem| kit::small(problem.clone(), p).text_color(p.coral));
        let queued = self.queued(p, cx);
        if empty {
            let rows = self.starters.iter().enumerate().map(|(ix, book)| {
                line(kit::row(("starter-book", ix), false, p), book, None, p).flex_none().on_click(cx.listener(
                    move |this, _, window, cx| {
                        if let Some(book) = this.starters.get(ix).cloned() {
                            this.show(book, None, window, cx);
                        }
                    },
                ))
            });
            return kit::page("playbook-starters")
                .child(bar)
                .children(problems)
                .children(rows)
                .children(queued)
                .into_any_element();
        }
        let page = kit::fixed().child(bar).children(problems);
        if self.ready && self.shown.is_empty() {
            return page.child(kit::empty("No playbook has these words.", p)).into_any_element();
        }
        let rows = uniform_list(
            "playbook-rows",
            self.shown.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|at| {
                        let ix = *this.shown.get(at)?;
                        let entry = this.entries.get(ix)?;
                        let row = line(kit::row(("playbook-row", ix), false, p), &entry.book, Some(entry.place), p);
                        Some(row.on_click(cx.listener(move |this, _, window, cx| this.pick(ix, window, cx))))
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h(px(ROW));
        let queued = queued.map(|queued| div().id("playbook-queue").max_h(px(180.)).overflow_y_scroll().child(queued));
        page.child(rows).children(queued).into_any_element()
    }

    fn field(&self, ix: usize, field: &Field, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let label = div().truncate().text_sm().child(field.blank.name.clone());
        let block = v_flex().flex_1().flex_basis(px(230.)).min_w(px(180.)).gap_1().child(label);
        if !field.blank.choices.is_empty() {
            let choices = field.blank.choices.iter().enumerate().map(|(at, choice)| {
                Button::new(SharedString::from(format!("step-choice-{ix}-{at}")))
                    .xsmall()
                    .outline()
                    .label(choice.clone())
                    .selected(at == field.choice)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(field) = this.run.as_mut().and_then(|run| run.fields.get_mut(ix)) {
                            field.choice = at;
                        }
                        this.refresh(cx);
                    }))
            });
            return block.child(h_flex().flex_wrap().gap_1().children(choices)).into_any_element();
        }
        let known = Facts::NAMES.contains(&store::key(&field.blank.name).as_str());
        let typed = !field.input.read(cx).value().trim().is_empty();
        let hint = known.then(|| match self.facts.get(&field.blank.name) {
            Some(_) if typed => "Yours is used. Empty it to let the app fill it in.".to_owned(),
            Some(text) => {
                let line: String = text.lines().next().unwrap_or_default().chars().take(70).collect();
                let more = if line.len() < text.len() { " and more" } else { "" };
                format!("Filled in now: {line}{more}")
            }
            None => "The app does not know this here. Type it in.".to_owned(),
        });
        block
            .child(
                div()
                    .capture_action(cx.listener(|_, _: &IndentInline, window, cx| {
                        window.focus_next(cx);
                        cx.stop_propagation();
                    }))
                    .child(Textarea::new(&field.input).aria_label(field.blank.name.clone())),
            )
            .children(hint.map(|hint| kit::small(hint, p)))
            .into_any_element()
    }

    fn step(&self, at: usize, run: &Run, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let turn = run.turns.get(at)?;
        let step = run.book.steps.get(turn.step)?;
        let place = run.turns[..at].iter().filter(|turn| turn.on).count() + 1;
        let limit = if turn.whole { LONG } else { SHORT };
        let mut text: String = turn.text.chars().take(limit).collect();
        let cut = text.len() < turn.text.len();
        if cut {
            text = format!("{}...", text.trim_end());
        }
        let command = turn.text.trim_start().strip_prefix('/').and_then(|rest| rest.split_whitespace().next());
        let command =
            command.filter(|name| self.state.read(cx).store.commands.iter().any(|command| command.name == *name));
        let swap = |id: &'static str, icon: IconName, tip: &'static str, to: Option<usize>, cx: &mut Context<Self>| {
            Button::new((id, at)).ghost().xsmall().icon(icon).tooltip(tip).disabled(to.is_none()).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let (Some(run), Some(to)) = (&mut this.run, to)
                        && to < run.turns.len()
                    {
                        run.turns.swap(at, to);
                    }
                    cx.notify();
                },
            ))
        };
        let last = at + 1 == run.turns.len();
        let title = if turn.on { format!("{place}. {}", step.title) } else { format!("{}, skipped", step.title) };
        Some(
            kit::card(p)
                .flex_none()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Checkbox::new(("step-on", at))
                                .checked(turn.on)
                                .accessibility_label(step.title.clone())
                                .tooltip("Send this step")
                                .on_change(cx.listener(move |this, &on, _, cx| this.turn(at, |turn| turn.on = on, cx))),
                        )
                        .child(kit::name(title).flex_1().when(!turn.on, |name| name.text_color(p.muted)))
                        .child(swap("step-up", IconName::ArrowUp, "Move up", at.checked_sub(1), cx))
                        .child(swap("step-down", IconName::ArrowDown, "Move down", (!last).then_some(at + 1), cx)),
                )
                .when(turn.on, |card| {
                    card.child(div().w_full().text_sm().text_color(p.muted).child(text))
                        .when(cut || turn.whole, |card| {
                            card.child(
                                h_flex().child(
                                    Button::new(("step-whole", at))
                                        .ghost()
                                        .xsmall()
                                        .label(if turn.whole { "Show less" } else { "Show all" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.turn(at, |turn| turn.whole = !turn.whole, cx)
                                        })),
                                ),
                            )
                        })
                        .when(!turn.empty.is_empty(), |card| {
                            let names = turn.empty.join(", ");
                            card.child(kit::small(format!("Still empty: {names}"), p).text_color(p.amber))
                        })
                        .children(command.map(|name| {
                            kit::small(format!("Queued steps are plain text, so /{name} does not run as a command."), p)
                                .text_color(p.amber)
                        }))
                })
                .into_any_element(),
        )
    }

    /// Why the steps cannot be queued now, in words that say what to do.
    fn blocked(&self, run: &Run, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        if state.demo.is_some() {
            return Some("This is the demo. Queueing needs a live session.".into());
        }
        if run.turns.is_empty() {
            return Some("This playbook has no steps. Edit it and add a line that starts with ##.".into());
        }
        if run.chosen().next().is_none() {
            return Some("Tick at least one step.".into());
        }
        let mut empty: Vec<&str> = Vec::new();
        for name in run.chosen().flat_map(|turn| &turn.empty) {
            if !empty.contains(&name.as_str()) {
                empty.push(name);
            }
        }
        if !empty.is_empty() {
            return Some(format!("Fill in first: {}", empty.join(", ")));
        }
        if state.shown().is_none() {
            return Some("Open a session first. The steps go to the open one.".into());
        }
        if state.api.is_none() || !matches!(state.connection, Connection::Live) {
            return Some("The service is not connected. Try again when it is.".into());
        }
        None
    }

    fn runner(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(run) = &self.run else { return div().into_any_element() };
        let fields: Vec<_> = run.fields.iter().enumerate().map(|(ix, field)| self.field(ix, field, p, cx)).collect();
        let steps: Vec<_> = (0..run.turns.len()).filter_map(|at| self.step(at, run, p, cx)).collect();
        let saved = run.entry.is_some();
        let path = run.entry.as_ref().map(|entry| entry.path.clone());
        let (book, entry) = (run.book.clone(), run.entry.clone());
        let header = self
            .header(run.book.name.clone().into(), cx)
            .when(saved && run.moved(), |header| {
                header.child(
                    Button::new("keep-order")
                        .ghost()
                        .xsmall()
                        .label("Keep this order")
                        .tooltip("Write the new order to the file. Otherwise it is for this run only.")
                        .on_click(cx.listener(|this, _, window, cx| this.keep_order(window, cx))),
                )
            })
            .child(
                Button::new("edit-playbook")
                    .ghost()
                    .xsmall()
                    .label(if saved { "Edit" } else { "Edit and save" })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit(book.clone(), entry.clone(), window, cx)),
                    ),
            )
            .children(path.map(|path| {
                Button::new("reveal-playbook")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Folder)
                    .tooltip("Show in folder")
                    .on_click(move |_, _, cx| cx.reveal_path(&path))
            }))
            .when(saved, |header| {
                header.child(
                    Button::new("delete-playbook").ghost().xsmall().icon(IconName::Delete).tooltip("Delete").on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(run) = &mut this.run {
                                run.deleting = !run.deleting;
                            }
                            cx.notify();
                        }),
                    ),
                )
            });
        let confirm = (saved && run.deleting).then(|| {
            kit::bar()
                .px_3()
                .pb_2()
                .child(div().text_sm().child("Delete this playbook and its file?"))
                .child(
                    Button::new("delete-playbook-yes")
                        .danger()
                        .xsmall()
                        .label("Delete")
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                )
                .child(Button::new("delete-playbook-no").ghost().xsmall().label("Keep it").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(run) = &mut this.run {
                            run.deleting = false;
                        }
                        cx.notify();
                    },
                )))
        });
        let blocked = self.blocked(run, cx);
        let count = run.chosen().count();
        let state = self.state.read(cx);
        let session = state.shown().and_then(|id| state.store.session(id));
        let live = session.is_some_and(|session| session.run.is_live());
        let target =
            session.and_then(|session| session.info.title.clone()).unwrap_or_else(|| "the open session".into());
        let characters: usize = run.chosen().map(|turn| Size::of(&turn.text).characters).sum();
        let size = Size { characters, lines: 0, tokens: characters.div_ceil(4) }.label();
        let status = match (&self.sending, &self.note, &blocked) {
            (Some((sent, total)), ..) => format!("Queued {sent} of {total}"),
            (_, Some(note), _) => note.to_string(),
            (.., Some(blocked)) => blocked.clone(),
            _ => format!("To one agent, in {target}. {size}."),
        };
        let start = match (live, count) {
            (true, _) => "The first step starts when the agent has finished what it is doing now.",
            (false, 1) => "It starts right away.",
            (false, _) => "The first step starts right away.",
        };
        let how = format!(
            "{start} Each next step starts when the one before it is done, even if the agent ends with a question or the \
             step fails. If you stop the agent, the rest wait until you send another message. Blanks are filled in when \
             you queue, not when a step starts."
        );
        let label = if count == 1 { "Queue 1 step".to_owned() } else { format!("Queue {count} steps") };
        v_flex()
            .size_full()
            .min_h_0()
            .child(header)
            .children(confirm)
            .child(
                kit::page("playbook-run")
                    .flex_1()
                    .min_h_0()
                    .when(!run.book.intro.is_empty(), |page| {
                        let intro: String = run.book.intro.chars().take(1000).collect();
                        page.child(kit::hint(intro, p).flex_none())
                    })
                    .when(!fields.is_empty(), |page| {
                        page.child(div().flex().flex_none().flex_wrap().items_start().gap_3().children(fields))
                    })
                    .children(self.queued(p, cx))
                    .children(steps)
                    .when(count > 0, |page| page.child(kit::small(how, p).flex_none())),
            )
            .child(
                Self::footer(status.into(), p).child(
                    Button::new("queue-steps")
                        .primary()
                        .small()
                        .label(label)
                        .loading(self.sending.is_some())
                        .disabled(blocked.is_some() || self.sending.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.queue(cx))),
                ),
            )
            .into_any_element()
    }

    fn editor(&self, edit: &Edit, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut book = Playbook { name: edit.name.read(cx).value().trim().to_owned(), ..Default::default() };
        book.read_steps(&edit.body.read(cx).value());
        let status = match (book.name.is_empty(), book.steps.len()) {
            (true, _) => "Give it a name.".to_owned(),
            (_, 0) => "Add a line that starts with ## for each step.".to_owned(),
            (_, 1) => format!("1 step: {}", book.outline()),
            (_, many) => format!("{many} steps: {}", book.outline()),
        };
        let ready = !book.name.is_empty() && !book.steps.is_empty() && self.busy.is_none();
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
        let title = if edit.old.is_some() { "Edit playbook" } else { "New playbook" };
        let places = kit::bar()
            .child(place(
                "book-project",
                Place::Project,
                "This project",
                "A file in the project, so it can be committed",
            ))
            .child(place("book-shared", Place::Shared, "Every project", "A file in your own folder"));
        let known: Vec<_> = Facts::NAMES.iter().map(|name| format!("{{{{{name}}}}}")).collect();
        v_flex()
            .size_full()
            .min_h_0()
            .child(self.header(title.into(), cx))
            .child(
                kit::page("playbook-editor")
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
                    .child(div().flex_none().h(px(230.)).child(Textarea::new(&edit.body).h_full().aria_label("Steps")))
                    .child(kit::small(
                        "Every ## heading starts a step. Text above the first one is a note and is not sent. \
                         Write {{name}}, {{name=default}} or {{name|one|two}} for a blank.",
                        p,
                    ))
                    .child(kit::small(format!("The app fills in {}.", known.join(", ")), p)),
            )
            .child(
                Self::footer(self.note.clone().unwrap_or_else(|| status.into()), p).child(
                    Button::new("save-playbook")
                        .primary()
                        .small()
                        .label("Save")
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, window, cx| this.keep(window, cx))),
                ),
            )
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let page = match &self.page {
            Page::List => self.list(p, cx),
            Page::Run => self.runner(p, cx),
            Page::Edit(edit) => self.editor(edit, p, cx),
        };
        div().size_full().pt_2().child(page)
    }
}

fn line(row: Stateful<Div>, book: &Playbook, place: Option<Place>, p: Palette) -> Stateful<Div> {
    let count = match book.steps.len() {
        1 => "1 step".to_owned(),
        many => format!("{many} steps"),
    };
    let tail = match place {
        Some(place) => format!("{count}, {}", place.label().to_lowercase()),
        None => count,
    };
    row.h(px(ROW))
        .child(div().flex_none().max_w(px(260.)).truncate().child(book.name.clone()))
        .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(book.outline()))
        .child(kit::small(tail, p).flex_none())
}
