//! One draft, several agents: every task is read before any of them starts.

use std::time::Duration;

use banyan_client::api::{CreateSession, Prompt};
use banyan_client::prompts::split::{self, Item, MANY, Mode, Plan};
use banyan_client::prompts::{Size, grouped};
use banyan_client::{Api, Change, Id, ModelRef, RunState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Disableable, IndexPath, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Hsla, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, kit};
use crate::state::{AppState, Signal};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "split",
    name: "Split",
    about: "Turns a list, or a table of values, into one task for each agent.",
    group: super::Group::Send,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Typing pauses this long before the draft is cut again.
const READ_AFTER: Duration = Duration::from_millis(120);

type Choices<T> = Vec<(SharedString, Option<T>)>;
type Picker = Entity<SelectState<SearchableVec<SharedString>>>;

/// What the user chose for one task. An empty one follows the draft and the choices for all.
#[derive(Clone, Default)]
struct Pick {
    off: bool,
    title: Option<String>,
    text: Option<Edited>,
    agent: Option<Option<String>>,
    model: Option<Option<ModelRef>>,
}

#[derive(Clone)]
struct Edited {
    text: String,
    /// What the draft said then, to notice when it says something else.
    from: String,
}

/// The one task that is open for changes.
struct Editor {
    ix: usize,
    title: Entity<InputState>,
    text: Entity<TextareaState>,
    agent: Picker,
    model: Picker,
    _subscriptions: Vec<Subscription>,
}

struct Pickers {
    agent: Picker,
    model: Picker,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, PartialEq)]
enum Step {
    Waiting,
    Folder,
    Session,
    Sending,
    Started,
    Stopped,
    Failed(SharedString),
}

/// One agent being started. What it got so far stays, so trying again goes on from there.
#[derive(Clone)]
struct Run {
    title: String,
    text: String,
    agent: Option<String>,
    model: Option<ModelRef>,
    /// The project a worktree is made in, when it gets one.
    project: Option<String>,
    directory: String,
    ready: bool,
    session: Option<Id>,
    step: Step,
}

pub struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    mode: Mode,
    /// The user said list or table, so the draft no longer decides.
    mode_chosen: bool,
    values: Entity<TextareaState>,
    blanks: Vec<String>,
    lists: Vec<Plan>,
    table: Option<Plan>,
    way: usize,
    way_chosen: bool,
    items: Vec<Item>,
    picks: Vec<Pick>,
    clashes: Vec<split::Overlap>,
    waits: Vec<Option<String>>,
    /// Files the shared part names while more than one task is on.
    common: Vec<String>,
    agents: Choices<String>,
    models: Choices<ModelRef>,
    agent: Option<String>,
    model: Option<ModelRef>,
    models_chosen: bool,
    pickers: Pickers,
    worktrees: bool,
    full: bool,
    editor: Option<Editor>,
    runs: Vec<Run>,
    show_runs: bool,
    starting: Option<Task<()>>,
    stop: bool,
    reading: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn picker(
    names: Vec<SharedString>,
    at: Option<usize>,
    window: &mut Window,
    cx: &mut Context<View>,
    then: impl Fn(&mut View, usize, &mut Context<View>) + 'static,
) -> (Picker, Subscription) {
    let known = names.clone();
    let select = cx.new(|cx| {
        SelectState::new(SearchableVec::new(names), at.map(|at| IndexPath::default().row(at)), window, cx)
            .searchable(true)
    });
    let subscription = cx.subscribe(&select, move |this, _, SelectEvent::Confirm(value), cx| {
        if let Some(at) = value.as_ref().and_then(|value| known.iter().position(|name| name == value)) {
            then(this, at, cx);
        }
    });
    (select, subscription)
}

fn names<T>(choices: &Choices<T>) -> Vec<SharedString> {
    choices.iter().map(|(name, _)| name.clone()).collect()
}

fn place<T: PartialEq>(choices: &Choices<T>, value: &Option<T>) -> Option<usize> {
    choices.iter().position(|(_, known)| known == value)
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let values = cx.new(|cx| TextareaState::new(window, cx).placeholder("One value per line, or rows from a table"));
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Draft => this.read(cx),
                DeskEvent::Session => {
                    this.offer(window, cx);
                    this.read(cx);
                }
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| match signal {
                Signal::Store(Change::Catalog) => {
                    this.offer(window, cx);
                    cx.notify();
                }
                Signal::Store(Change::Session(id)) if this.show_runs => {
                    if this.runs.iter().any(|run| run.session.as_ref() == Some(id)) {
                        cx.notify();
                    }
                }
                Signal::Connection => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&values, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read(cx);
                }
            }),
        ];
        let (agents, models) = choices(state.read(cx));
        let pickers = Self::pickers(&agents, &models, (None, None), window, cx);
        let mut view = Self {
            desk,
            state,
            mode: Mode::List,
            mode_chosen: false,
            values,
            blanks: Vec::new(),
            lists: Vec::new(),
            table: None,
            way: 0,
            way_chosen: false,
            items: Vec::new(),
            picks: Vec::new(),
            clashes: Vec::new(),
            waits: Vec::new(),
            common: Vec::new(),
            agents,
            models,
            agent: None,
            model: None,
            models_chosen: false,
            pickers,
            worktrees: false,
            full: false,
            editor: None,
            runs: Vec::new(),
            show_runs: false,
            starting: None,
            stop: false,
            reading: None,
            _subscriptions: subscriptions,
        };
        view.offer(window, cx);
        view.read(cx);
        view
    }

    fn pickers(
        agents: &Choices<String>,
        models: &Choices<ModelRef>,
        at: (Option<usize>, Option<usize>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pickers {
        let (agent, a) = picker(names(agents), at.0, window, cx, |this, at, cx| {
            this.agent = this.agents.get(at).and_then(|(_, value)| value.clone());
            this.models_chosen = true;
            cx.notify();
        });
        let (model, m) = picker(names(models), at.1, window, cx, |this, at, cx| {
            this.model = this.models.get(at).and_then(|(_, value)| value.clone());
            this.models_chosen = true;
            cx.notify();
        });
        Pickers { agent, model, _subscriptions: vec![a, m] }
    }

    /// Lists the agents and models again, and starts from those of the open session.
    fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        (self.agents, self.models) = choices(state);
        if !self.models_chosen {
            let open = state.active.as_ref().and_then(|id| state.store.session(id));
            let agent = open.map_or_else(|| state.new_agent.clone(), |open| open.info.agent.clone());
            let model = open.map_or_else(|| state.new_model.clone(), |open| open.info.model.clone());
            self.agent = agent.filter(|agent| place(&self.agents, &Some(agent.clone())).is_some());
            self.model = model.filter(|model| place(&self.models, &Some(model.clone())).is_some());
        }
        let at = (place(&self.agents, &self.agent), place(&self.models, &self.model));
        self.pickers = Self::pickers(&self.agents, &self.models, at, window, cx);
        self.close_editor(cx);
    }

    /// Cuts the draft again, away from the UI: a pasted draft can be long.
    fn read(&mut self, cx: &mut Context<Self>) {
        let (draft, values) = (self.desk.read(cx).text(cx), self.values.read(cx).value());
        self.reading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READ_AFTER).await;
            let cut = cx.background_executor().spawn(async move {
                let lists = split::plans(&draft);
                let guess = split::guess(&draft, &lists);
                let blanks = split::blanks(&draft);
                let table = (!blanks.is_empty()).then(|| split::table(&draft, &values));
                (lists, guess, blanks, table)
            });
            let (lists, guess, blanks, table) = cut.await;
            this.update(cx, |this, cx| {
                if !this.mode_chosen {
                    this.mode = if blanks.is_empty() { Mode::List } else { Mode::Table };
                }
                if !this.way_chosen || this.way >= lists.len() {
                    this.way = guess;
                    this.way_chosen = false;
                }
                (this.lists, this.blanks, this.table) = (lists, blanks, table);
                this.adopt(cx);
            })
            .ok();
        }));
    }

    fn plan(&self) -> Option<&Plan> {
        match self.mode {
            Mode::List => self.lists.get(self.way),
            Mode::Table => self.table.as_ref(),
        }
    }

    /// Takes the tasks of the current plan, and keeps what the user chose for those that stay.
    fn adopt(&mut self, cx: &mut Context<Self>) {
        let items = self.plan().map(|plan| plan.items.clone()).unwrap_or_default();
        let from = split::carried(&self.items, &items);
        let picks: Vec<Pick> = items
            .iter()
            .zip(&from)
            .map(|(item, from)| match from.and_then(|ix| self.picks.get(ix)) {
                Some(pick) => pick.clone(),
                None => Pick { off: item.done || item.problem.is_some(), ..Default::default() },
            })
            .collect();
        if let Some(editor) = &mut self.editor {
            match from.iter().position(|ix| *ix == Some(editor.ix)) {
                Some(ix) => editor.ix = ix,
                None => self.editor = None,
            }
        }
        (self.items, self.picks) = (items, picks);
        self.look();
        cx.notify();
    }

    fn text(&self, ix: usize) -> &str {
        match &self.picks[ix].text {
            Some(edited) => &edited.text,
            None => &self.items[ix].text,
        }
    }

    fn title(&self, ix: usize) -> String {
        let title = self.picks[ix].title.clone().unwrap_or_else(|| self.items[ix].title.clone());
        if title.trim().is_empty() { format!("Task {}", ix + 1) } else { title }
    }

    fn on(&self) -> Vec<usize> {
        (0..self.items.len()).filter(|&ix| !self.picks[ix].off && !self.text(ix).trim().is_empty()).collect()
    }

    /// Finds what the ticked tasks have in common.
    fn look(&mut self) {
        let on = self.on();
        let common = self.plan().map(|plan| format!("{}\n{}", plan.shared, plan.ending)).unwrap_or_default();
        let texts: Vec<&str> = on.iter().map(|&ix| self.text(ix)).collect();
        let mut clashes = split::overlaps(&texts, &common);
        for clash in &mut clashes {
            clash.tasks.iter_mut().for_each(|task| *task = on[*task]);
        }
        let mut shared = if on.len() > 1 { split::files(&common) } else { Vec::new() };
        // Notes and rules are there to be read by everyone.
        shared.retain(|file| !file.ends_with(".md"));
        let table = self.mode == Mode::Table;
        self.waits = self
            .items
            .iter()
            .enumerate()
            .map(|(ix, item)| if table { None } else { split::waits(&item.own, ix) })
            .collect();
        (self.clashes, self.common) = (clashes, shared);
    }

    fn change(&mut self, ix: usize, cx: &mut Context<Self>, change: impl FnOnce(&mut Pick, &Item)) {
        let (Some(pick), Some(item)) = (self.picks.get_mut(ix), self.items.get(ix)) else { return };
        change(pick, item);
        self.look();
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        cx.notify();
    }

    fn edit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|editor| editor.ix == ix) {
            return self.close_editor(cx);
        }
        let Some(pick) = self.picks.get(ix).cloned() else { return };
        let (title, text) = (self.title(ix), self.text(ix).to_owned());
        let title = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let text = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(4, 16);
            state.set_value(text, window, cx);
            state
        });
        let follow = |name: &SharedString| SharedString::from(format!("Same as all: {name}"));
        let same = |choices: Vec<SharedString>, all: Option<usize>| {
            let first = all.and_then(|at| choices.get(at)).map_or_else(|| "Same as all".into(), follow);
            std::iter::once(first).chain(choices).collect::<Vec<_>>()
        };
        let agents = same(names(&self.agents), place(&self.agents, &self.agent));
        let models = same(names(&self.models), place(&self.models, &self.model));
        let agent_at = pick.agent.as_ref().and_then(|agent| place(&self.agents, agent)).map_or(0, |at| at + 1);
        let model_at = pick.model.as_ref().and_then(|model| place(&self.models, model)).map_or(0, |at| at + 1);
        let (agent, a) = picker(agents, Some(agent_at), window, cx, |this, at, cx| {
            let Some(ix) = this.editor.as_ref().map(|editor| editor.ix) else { return };
            let agent = at.checked_sub(1).and_then(|at| this.agents.get(at)).map(|(_, value)| value.clone());
            this.change(ix, cx, |pick, _| pick.agent = agent);
        });
        let (model, m) = picker(models, Some(model_at), window, cx, |this, at, cx| {
            let Some(ix) = this.editor.as_ref().map(|editor| editor.ix) else { return };
            let model = at.checked_sub(1).and_then(|at| this.models.get(at)).map(|(_, value)| value.clone());
            this.change(ix, cx, |pick, _| pick.model = model);
        });
        let subscriptions = vec![
            a,
            m,
            cx.subscribe(&title, |this, title, event, cx| {
                let Some(ix) = this.editor.as_ref().map(|editor| editor.ix) else { return };
                if matches!(event, InputEvent::Change) {
                    let title = title.read(cx).value().trim().to_owned();
                    this.change(ix, cx, |pick, item| pick.title = (title != item.title).then_some(title));
                }
            }),
            cx.subscribe(&text, |this, text, event, cx| {
                let Some(ix) = this.editor.as_ref().map(|editor| editor.ix) else { return };
                if matches!(event, InputEvent::Change) {
                    let text = text.read(cx).value().to_string();
                    this.change(ix, cx, |pick, item| {
                        let from = item.text.clone();
                        pick.text = (text != from).then_some(Edited { text, from });
                    });
                }
            }),
        ];
        self.editor = Some(Editor { ix, title, text, agent, model, _subscriptions: subscriptions });
        cx.notify();
    }

    /// Goes back to what the draft says for this task.
    fn undo(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.change(ix, cx, |pick, _| (pick.text, pick.title) = (None, None));
        if self.editor.take().is_some() {
            self.edit(ix, window, cx);
        }
    }

    fn project(&self, cx: &App) -> Result<String, &'static str> {
        let state = self.state.read(cx);
        let open = state.active.as_ref().and_then(|id| state.store.session(id)).map(|open| open.info.project.as_str());
        split::project(&state.store.projects, open, &state.directory).map(|project| project.id.clone())
    }

    /// Why nothing can be started now, if so.
    fn blocked(&self, cx: &App) -> Option<&'static str> {
        let state = self.state.read(cx);
        if state.demo.is_some() {
            return Some("This is the demo. Starting agents needs a live session.");
        }
        if state.api.is_none() {
            return Some("The BanyanCode service is not connected yet.");
        }
        (self.worktrees && self.project(cx).is_err()).then_some("Choose Same folder: no worktree can be made here.")
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.starting.is_some() || self.blocked(cx).is_some() {
            return;
        }
        let project = if self.worktrees { self.project(cx).ok() } else { None };
        let directory = self.state.read(cx).directory.clone();
        let on = self.on();
        self.runs = on
            .iter()
            .map(|&ix| {
                let pick = &self.picks[ix];
                Run {
                    title: self.title(ix),
                    text: self.text(ix).trim().to_owned(),
                    agent: pick.agent.clone().unwrap_or_else(|| self.agent.clone()),
                    model: pick.model.clone().unwrap_or_else(|| self.model.clone()),
                    ready: project.is_none(),
                    project: project.clone(),
                    directory: directory.clone(),
                    session: None,
                    step: Step::Waiting,
                }
            })
            .collect();
        self.editor = None;
        self.show_runs = true;
        self.go(cx);
    }

    /// Starts the waiting ones, one after another: two worktrees made at once get in each other's way.
    fn go(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else { return };
        if self.starting.is_some() {
            return;
        }
        self.stop = false;
        cx.notify();
        self.starting = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this, _| {
                    let stop = std::mem::take(&mut this.stop);
                    let mut waiting = this.runs.iter_mut().enumerate().filter(|(_, run)| run.step == Step::Waiting);
                    if stop {
                        waiting.for_each(|(_, run)| run.step = Step::Stopped);
                        return None;
                    }
                    waiting.next().map(|(ix, _)| ix)
                });
                let Ok(Some(ix)) = next else { break };
                let result = launch(&this, ix, &api, cx).await;
                let gone = this.update(cx, |this, cx| {
                    if let Some(run) = this.runs.get_mut(ix) {
                        run.step = result.map_or_else(Step::Failed, |()| Step::Started);
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.starting = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn again(&mut self, only: Option<usize>, cx: &mut Context<Self>) {
        for (ix, run) in self.runs.iter_mut().enumerate() {
            let unfinished = matches!(run.step, Step::Failed(_) | Step::Stopped);
            if unfinished && only.is_none_or(|only| only == ix) {
                run.step = Step::Waiting;
            }
        }
        self.go(cx);
    }

    /// Back to the tasks. Those that run now are unticked, so they are not started twice.
    fn leave_runs(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.items.len() {
            let text = self.text(ix).trim();
            if self.runs.iter().any(|run| run.step == Step::Started && run.text == text) {
                self.picks[ix].off = true;
            }
        }
        self.show_runs = false;
        self.look();
        cx.notify();
    }

    fn agent_name(&self, agent: &Option<String>) -> SharedString {
        place(&self.agents, agent).map_or_else(|| "Default agent".into(), |at| self.agents[at].0.clone())
    }

    fn model_name(&self, model: &Option<ModelRef>) -> SharedString {
        place(&self.models, model).map_or_else(|| "Default model".into(), |at| self.models[at].0.clone())
    }

    /// What the chosen model asks for, when every ticked task uses the same one.
    fn price(&self, on: &[usize], cx: &App) -> Option<String> {
        let model = self.model.as_ref()?;
        if on.iter().any(|&ix| self.picks[ix].model.is_some()) {
            return None;
        }
        let known = self.state.read(cx).store.model(model)?;
        let cost = known.cost.first().filter(|cost| cost.input > 0. || cost.output > 0.)?;
        Some(format!("${} in and ${} out per million tokens", money(cost.input), money(cost.output)))
    }

    fn top(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let modes = [(Mode::List, "From the list"), (Mode::Table, "Fill a table")];
        let ways = self.mode == Mode::List && self.lists.len() > 1;
        v_flex()
            .gap_2()
            .child(
                kit::bar()
                    .gap_1()
                    .children(modes.map(|(mode, name)| {
                        Button::new(name).outline().xsmall().label(name).selected(self.mode == mode).on_click(cx.listener(
                            move |this, _, _, cx| {
                                (this.mode, this.mode_chosen) = (mode, true);
                                this.adopt(cx);
                            },
                        ))
                    }))
                    .when(ways, |bar| {
                        bar.child(div().w(px(6.))).child(kit::small("Split at", p)).children(
                            self.lists.iter().take(8).enumerate().map(|(ix, plan)| {
                                let first = plan.items.first().map(|item| item.title.clone()).unwrap_or_default();
                                Button::new(("way", ix))
                                    .ghost()
                                    .xsmall()
                                    .label(plan.label.clone())
                                    .tooltip(format!("Starts with: {first}"))
                                    .selected(ix == self.way)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        (this.way, this.way_chosen) = (ix, true);
                                        this.adopt(cx);
                                    }))
                            }),
                        )
                    }),
            )
            .when(self.mode == Mode::Table, |top| {
                let names = self.blanks.iter().map(|name| format!("{{{{{name}}}}}")).collect::<Vec<_>>().join(", ");
                let hint = match self.blanks.len() {
                    0 => "Put a blank such as {{file}} in the draft. Each value you give here fills it and makes a task.".to_owned(),
                    1 => format!("Each line fills {names} and makes one task."),
                    _ => format!("Each row fills {names}, in that order. Separate columns with tabs or commas, or name them in the first row."),
                };
                top.child(kit::small(hint, p)).when(!self.blanks.is_empty(), |top| {
                    top.child(div().h(px(84.)).child(Textarea::new(&self.values).h_full().aria_label("Values")))
                })
            })
            .into_any_element()
    }

    fn setup(&self, on: &[usize], p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let project = self.project(cx);
        let no_git = project.err();
        let place = [(false, "Same folder"), (true, "A worktree each")];
        let clash = match self.clashes.len() {
            0 => None,
            1 => Some("One file is named by more than one task.".to_owned()),
            many => Some(format!("{many} files are named by more than one task.")),
        };
        let shared = (self.common.len() == 1 && !self.worktrees)
            .then(|| format!("Every task is told about {}. If they all change it, give each a worktree.", self.common[0]));
        let around = self.mode == Mode::List
            && self.plan().is_some_and(|plan| !plan.shared.is_empty() || !plan.ending.is_empty());
        let after = if self.worktrees { "Their changes will need merging." } else { "In one folder they can undo each other's work." };
        v_flex()
            .gap_2()
            .child(
                kit::bar()
                    .child(div().w(px(150.)).child(Select::new(&self.pickers.agent).small().menu_width(px(240.)).accessibility_label("Agent for all")))
                    .child(div().w(px(200.)).child(Select::new(&self.pickers.model).small().menu_width(px(320.)).accessibility_label("Model for all")))
                    .child(h_flex().gap_1().children(place.map(|(worktrees, name)| {
                        Button::new(name)
                            .outline()
                            .xsmall()
                            .label(name)
                            .selected(self.worktrees == worktrees)
                            .disabled(worktrees && no_git.is_some())
                            .when_some(no_git.filter(|_| worktrees), |button, reason| button.tooltip(reason))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.worktrees = worktrees;
                                cx.notify();
                            }))
                    }))),
            )
            .when(self.worktrees, |page| {
                page.child(kit::small(
                    "Each agent gets its own copy of the project from the last commit. Changes that are not committed are not in it.",
                    p,
                ))
            })
            .when_some(clash.filter(|_| on.len() > 1), |page, clash| {
                page.child(kit::small(format!("{clash} {after}"), p).text_color(p.amber))
            })
            .when_some(shared, |page, shared| page.child(kit::small(shared, p)))
            .when(around && !self.full, |page| {
                page.child(kit::small("Every task also gets what stands above and below the list.", p))
            })
            .into_any_element()
    }

    fn task(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (item, pick) = (&self.items[ix], &self.picks[ix]);
        let text = self.text(ix);
        let own_choice = pick.agent.is_some() || pick.model.is_some();
        let agent = self.agent_name(pick.agent.as_ref().unwrap_or(&self.agent));
        let model = self.model_name(pick.model.as_ref().unwrap_or(&self.model));
        let stale = pick.text.as_ref().is_some_and(|edited| edited.from != item.text);
        let started = self.runs.iter().any(|run| run.step == Step::Started && run.text == text.trim());
        let mut notes: Vec<(String, Hsla)> = Vec::new();
        if let Some(problem) = &item.problem {
            notes.push((format!("{problem}."), p.amber));
        }
        for clash in self.clashes.iter().filter(|clash| clash.tasks.contains(&ix)) {
            let others: Vec<_> =
                clash.tasks.iter().filter(|&&other| other != ix).map(|other| (other + 1).to_string()).collect();
            let noun = if others.len() == 1 { "task" } else { "tasks" };
            notes.push((format!("{} is also in {noun} {}.", clash.file, others.join(", ")), p.amber));
        }
        if let Some(words) = self.waits.get(ix).and_then(Option::as_ref).filter(|_| !pick.off) {
            notes.push((format!("May have to wait for another task: \"{words}\"."), p.amber));
        }
        if stale {
            notes.push(("The draft changed after you edited this. Your text is kept.".to_owned(), p.muted));
        }
        let editor = self.editor.as_ref().filter(|editor| editor.ix == ix);
        let edited = pick.text.is_some() || pick.title.is_some();
        kit::card(p)
            .when(pick.off, |card| card.bg(p.bg))
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(
                        Checkbox::new(("task", ix))
                            .checked(!pick.off)
                            .accessibility_label(format!("Start task {}", ix + 1))
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                let off = !on;
                                this.change(ix, cx, |pick, _| pick.off = off);
                            })),
                    )
                    .child(kit::small((ix + 1).to_string(), p).flex_none())
                    .child(kit::name(self.title(ix)).flex_1().when(pick.off, |name| name.text_color(p.muted)))
                    .when(item.done, |row| row.child(kit::tag("Done in the draft", p.moss, p)))
                    .when(started, |row| row.child(kit::tag("Started", p.moss, p)))
                    .when(edited, |row| row.child(kit::tag("Edited", p.sky, p)))
                    .child(
                        Button::new(("edit-task", ix))
                            .ghost()
                            .xsmall()
                            .label(if editor.is_some() { "Close" } else { "Edit" })
                            .on_click(cx.listener(move |this, _, window, cx| this.edit(ix, window, cx))),
                    ),
            )
            .map(|card| match editor {
                Some(editor) => card.child(self.fields(editor, edited, p, cx)),
                None if self.full => card.child(kit::quote(text.to_owned(), p, cx)),
                None => {
                    let own = pick.text.as_ref().map_or(item.own.as_str(), |edited| edited.text.as_str());
                    let own: String = own.chars().take(400).collect::<String>().replace('\n', " ");
                    card.child(kit::small(own, p).line_clamp(2))
                }
            })
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .text_xs()
                    .text_color(p.faint)
                    .child(div().flex_none().child(format!("About {} tokens", grouped(Size::of(text).tokens))))
                    .when(own_choice, |row| {
                        row.child(div().min_w_0().truncate().text_color(p.sky).child(format!("{agent}, {model}")))
                    }),
            )
            .children(notes.into_iter().map(|(note, color)| kit::small(note, p).text_color(color)))
            .into_any_element()
    }

    fn fields(&self, editor: &Editor, edited: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ix = editor.ix;
        v_flex()
            .gap_2()
            .py_1()
            .child(Input::new(&editor.title).small().aria_label("Title of the session"))
            .child(kit::small("This is the whole prompt, as the agent gets it.", p))
            .child(Textarea::new(&editor.text).aria_label("The prompt for this agent"))
            .child(
                kit::bar()
                    .child(div().w(px(180.)).child(Select::new(&editor.agent).small().menu_width(px(240.)).accessibility_label("Agent for this task")))
                    .child(div().w(px(220.)).child(Select::new(&editor.model).small().menu_width(px(320.)).accessibility_label("Model for this task")))
                    .when(edited, |bar| {
                        bar.child(
                            Button::new(("undo-task", ix))
                                .ghost()
                                .xsmall()
                                .label("Use the draft's words")
                                .on_click(cx.listener(move |this, _, window, cx| this.undo(ix, window, cx))),
                        )
                    }),
            )
            .into_any_element()
    }

    fn footer(&self, on: &[usize], p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let count = on.len();
        let blocked = self.blocked(cx);
        let noun = if count == 1 { "agent" } else { "agents" };
        let price = self.price(on, cx).map_or_else(String::new, |price| format!(": {price}"));
        let cost = format!("Each agent is a session of its own, and its model is paid for separately{price}.");
        let many = (count > MANY).then(|| format!("{count} agents would start at once. That is a lot to follow and to pay for."));
        v_flex()
            .flex_none()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(p.line)
            .children(many.map(|many| kit::small(many, p).text_color(p.amber)))
            .child(kit::small(cost, p))
            .children(blocked.map(|blocked| kit::small(blocked, p).text_color(p.amber)))
            .child(
                kit::bar()
                    .child(
                        Button::new("start-agents")
                            .primary()
                            .small()
                            .label(format!("Start {count} {noun}"))
                            .disabled(count == 0 || blocked.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    )
                    .child(Checkbox::new("full-text").label("Show the full text").checked(self.full).on_click(
                        cx.listener(|this, on: &bool, _, cx| {
                            this.full = *on;
                            cx.notify();
                        }),
                    ))
                    .when(!self.runs.is_empty(), |bar| {
                        bar.child(Button::new("see-runs").ghost().small().label("See what started").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_runs = true;
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }

    fn tasks(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let on = self.on();
        let over = self.plan().map_or(0, |plan| plan.over);
        let page = kit::page("split-page").flex_1().h_auto().min_h_0().pt_2().child(self.top(p, cx));
        if self.items.is_empty() {
            let text = match self.mode {
                Mode::List => "Write a list in the draft: bullets, numbers, check boxes, headings, or one task per line. What stands above and below it goes to every agent.",
                Mode::Table if self.blanks.is_empty() => "No blank in the draft yet.",
                Mode::Table => "Give at least one value.",
            };
            return v_flex().size_full().min_h_0().child(page.child(kit::empty(text, p))).into_any_element();
        }
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                page.child(self.setup(&on, p, cx))
                    .children((0..self.items.len()).map(|ix| self.task(ix, p, cx)))
                    .when(over > 0, |page| {
                        page.child(kit::small(
                            format!("{over} more are left out. At most {} can be started from one draft.", split::MOST),
                            p,
                        ))
                    }),
            )
            .child(self.footer(&on, p, cx))
            .into_any_element()
    }

    fn run(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let run = &self.runs[ix];
        let live = run.session.as_ref().and_then(|id| self.state.read(cx).store.session(id)).map(|session| session.run);
        let (label, color): (SharedString, Hsla) = match &run.step {
            Step::Waiting => ("Waiting".into(), p.muted),
            Step::Folder => ("Making a worktree".into(), p.lime),
            Step::Session => ("Opening a session".into(), p.lime),
            Step::Sending => ("Sending the task".into(), p.lime),
            Step::Stopped => ("Not started".into(), p.muted),
            Step::Failed(_) => ("Did not start".into(), p.coral),
            Step::Started => match live {
                Some(RunState::Failed) => ("Failed".into(), p.coral),
                Some(RunState::Interrupted) => ("Stopped".into(), p.amber),
                Some(live) if live.is_live() => ("Working".into(), p.lime),
                _ => ("Started".into(), p.moss),
            },
        };
        let error = match &run.step {
            Step::Failed(error) => Some(error.clone()),
            _ => None,
        };
        let who = format!("{}, {}", self.agent_name(&run.agent), self.model_name(&run.model));
        let retry = matches!(run.step, Step::Failed(_) | Step::Stopped) && self.starting.is_none();
        kit::card(p)
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(kit::name(run.title.clone()).flex_1())
                    .child(kit::tag(label, color, p))
                    .when(retry, |row| {
                        row.child(Button::new(("again", ix)).outline().xsmall().label("Try again").on_click(
                            cx.listener(move |this, _, _, cx| this.again(Some(ix), cx)),
                        ))
                    })
                    .when_some(run.session.clone(), |row, id| {
                        row.child(Button::new(("open", ix)).ghost().xsmall().label("Open").on_click(cx.listener(
                            move |this, _, _, cx| this.state.update(cx, |state, cx| state.open(id.clone(), cx)),
                        )))
                    }),
            )
            .child(kit::small(who, p).truncate())
            .when(run.project.is_some() && run.ready, |card| card.child(kit::small(run.directory.clone(), p).truncate()))
            .children(error.map(|error| kit::small(error, p).text_color(p.coral)))
            .into_any_element()
    }

    fn progress(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let started = self.runs.iter().filter(|run| run.step == Step::Started).count();
        let left = self.runs.iter().filter(|run| matches!(run.step, Step::Failed(_) | Step::Stopped)).count();
        let busy = self.starting.is_some();
        let verb = if busy { "started so far" } else { "started" };
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                kit::page("split-runs")
                    .flex_1()
                    .h_auto()
                    .min_h_0()
                    .pt_2()
                    .child(kit::heading(format!("{started} of {} agents {verb}", self.runs.len())))
                    .children((0..self.runs.len()).map(|ix| self.run(ix, p, cx))),
            )
            .child(
                kit::bar()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(p.line)
                    .when(busy, |bar| {
                        bar.child(
                            Button::new("stop-starting")
                                .outline()
                                .small()
                                .label(if self.stop { "Stopping after this one" } else { "Stop after this one" })
                                .disabled(self.stop)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stop = true;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!busy && left > 1, |bar| {
                        bar.child(
                            Button::new("again-all")
                                .outline()
                                .small()
                                .label(format!("Try all {left} again"))
                                .on_click(cx.listener(|this, _, _, cx| this.again(None, cx))),
                        )
                    })
                    .when(!busy, |bar| {
                        bar.child(
                            Button::new("back-to-tasks")
                                .ghost()
                                .small()
                                .label("Back to the tasks")
                                .on_click(cx.listener(|this, _, _, cx| this.leave_runs(cx))),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Makes the folder, the session and the first message of one run, and leaves out what is there already.
async fn launch(
    this: &gpui_kit::WeakEntity<View>,
    ix: usize,
    api: &Api,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<(), SharedString> {
    let gone = || SharedString::from("The window was closed.");
    let mut run = this.update(cx, |this, _| this.runs.get(ix).cloned()).ok().flatten().ok_or_else(gone)?;
    let step = |cx: &mut gpui_kit::AsyncApp, change: &dyn Fn(&mut Run)| {
        this.update(cx, |this, cx| {
            if let Some(run) = this.runs.get_mut(ix) {
                change(run);
            }
            cx.notify();
        })
        .map_err(|_| gone())
    };
    if let Some(project) = run.project.as_ref().filter(|_| !run.ready) {
        step(cx, &|run| run.step = Step::Folder)?;
        let made = api.create_worktree(project, Some(split::folder_name(&run.title)), None).await;
        let directory = made.map_err(|error| SharedString::from(format!("No worktree was made: {error}")))?;
        run.directory.clone_from(&directory);
        step(cx, &|run| (run.directory, run.ready) = (directory.clone(), true))?;
    }
    let id = match run.session {
        Some(id) => id,
        None => {
            step(cx, &|run| run.step = Step::Session)?;
            let create = CreateSession {
                title: Some(run.title),
                agent: run.agent,
                model: run.model,
                directory: Some(run.directory),
                ..Default::default()
            };
            let made = api.create_session(create).await;
            let info = made.map_err(|error| SharedString::from(format!("No session was opened: {error}")))?;
            let id = info.id.clone();
            step(cx, &|run| run.session = Some(id.clone()))?;
            this.update(cx, |this, cx| {
                this.state.update(cx, |state, cx| {
                    let change = state.store.put_session(info);
                    cx.emit(Signal::Store(change));
                    cx.notify();
                });
            })
            .map_err(|_| gone())?;
            id
        }
    };
    step(cx, &|run| run.step = Step::Sending)?;
    match api.prompt(&id, Prompt { text: run.text, ..Default::default() }).await {
        Ok(_) => Ok(()),
        Err(error) if error.kind == "Timeout" => {
            Err("The service did not answer in time. Open the session first: the task may have arrived.".into())
        }
        Err(error) => Err(format!("The session is open, but the task was not sent: {error}").into()),
    }
}

/// The agents and models a new session can use, each list with the server's own choice first.
fn choices(state: &AppState) -> (Choices<String>, Choices<ModelRef>) {
    let mut agents: Choices<String> = vec![("Default agent".into(), None)];
    for agent in state.store.agents.iter().filter(|agent| !agent.hidden && agent.mode != "subagent") {
        let name = if agent.name.is_empty() { &agent.id } else { &agent.name };
        agents.push((name.clone().into(), Some(agent.id.clone())));
    }
    let mut known: Vec<_> = state.store.models.iter().filter(|model| model.enabled).collect();
    known.sort_by(|a, b| a.provider.cmp(&b.provider).then_with(|| a.name.cmp(&b.name)));
    let mut models: Choices<ModelRef> = vec![("Default model".into(), None)];
    for model in known {
        let provider = state.store.providers.iter().find(|provider| provider.id == model.provider);
        let provider = provider.map_or(&model.provider, |provider| &provider.name);
        let name = if model.name.is_empty() { &model.id } else { &model.name };
        let variants = model.variants.iter().map(|variant| &variant.id).filter(|id| *id != "default");
        for variant in std::iter::once(None).chain(variants.map(Some)) {
            let label = match variant {
                Some(variant) => format!("{name} {variant} ({provider})"),
                None => format!("{name} ({provider})"),
            };
            let value = ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: variant.cloned() };
            models.push((label.into(), Some(value)));
        }
    }
    (agents, models)
}

fn money(amount: f64) -> String {
    if amount.fract() == 0. { format!("{amount:.0}") } else { format!("{amount:.2}") }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.show_runs { self.progress(p, cx) } else { self.tasks(p, cx) }
    }
}
