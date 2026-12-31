//! The command palette: one field over actions, sessions, projects, files, models, agents and schemes.

use std::time::Duration;

use banyan_client::{Id, ModelRef};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, App, ClipboardItem, Context, Entity, FontWeight, ScrollStrategy, SharedString, Subscription, Task,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::own;
use crate::settings::Settings;
use crate::shell::{
    GoLive, NewSession, OpenPalette, OpenSettings, ShowFleet, ShowFollow, ShowForest, ShowGrove, ShowInsight, ShowMap,
    ShowPlan, ShowReview, ShowTerminal, StopAgent, ToggleChat, ToggleSessions, ToggleTimeline,
};
use crate::state::{AppState, PointedFile};
use crate::theme::{self, Palette, SCHEMES};
use crate::views::chat::prompts::{NextPrompt, PreviousPrompt};
use crate::views::glance::Glance;
use crate::views::look::Peek;
use crate::views::session_tools::{self, Tool};
use crate::views::sessions::choose_project;
use crate::views::settings::Page;
use crate::views::settings_connections;

pub struct Entry {
    pub label: &'static str,
    pub action: fn() -> Box<dyn Action>,
}

/// Everything shell.rs binds. Settings lists the same table as the shortcuts.
pub const ACTIONS: &[Entry] = &[
    Entry { label: "Command palette", action: || Box::new(OpenPalette) },
    Entry { label: "Settings", action: || Box::new(OpenSettings) },
    Entry { label: "New session", action: || Box::new(NewSession) },
    Entry { label: "Show or hide sessions", action: || Box::new(ToggleSessions) },
    Entry { label: "Show or hide chat", action: || Box::new(ToggleChat) },
    Entry { label: "Show or hide timeline", action: || Box::new(ToggleTimeline) },
    Entry { label: "Go to the grove", action: || Box::new(ShowGrove) },
    Entry { label: "Go to the plan", action: || Box::new(ShowPlan) },
    Entry { label: "Go to the code map", action: || Box::new(ShowMap) },
    Entry { label: "Go to agents", action: || Box::new(ShowFleet) },
    Entry { label: "Go to review", action: || Box::new(ShowReview) },
    Entry { label: "Go to the terminal", action: || Box::new(ShowTerminal) },
    Entry { label: "Go to insight", action: || Box::new(ShowInsight) },
    Entry { label: "Follow the agents", action: || Box::new(ShowFollow) },
    Entry { label: "All sessions", action: || Box::new(ShowForest) },
    Entry { label: "Stop the agent", action: || Box::new(StopAgent) },
    Entry { label: "Back to live", action: || Box::new(GoLive) },
    Entry { label: "Previous prompt", action: || Box::new(PreviousPrompt) },
    Entry { label: "Next prompt", action: || Box::new(NextPrompt) },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Action,
    Tool,
    Session,
    Project,
    File,
    Model,
    Agent,
    Scheme,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Action => "Actions",
            Self::Tool => "Session and service tools",
            Self::Session => "Sessions",
            Self::Project => "Projects",
            Self::File => "Files",
            Self::Model => "Switch model",
            Self::Agent => "Switch agent",
            Self::Scheme => "Colour schemes",
        }
    }

    /// How many to show before anything is typed.
    fn preview(self) -> usize {
        match self {
            Self::Action => ACTIONS.len() + 12,
            Self::Tool => 20,
            Self::Scheme => SCHEMES.len(),
            _ => 5,
        }
    }
}

#[derive(Clone)]
enum Command {
    Action(usize),
    Tool(Tool),
    Settings(Page),
    Session(Id),
    Project(String),
    File(String),
    Model(ModelRef),
    Agent(String),
    Scheme(String),
    Own(own::Run),
}

#[derive(Clone)]
struct Choice {
    kind: Kind,
    label: SharedString,
    detail: SharedString,
    command: Command,
}

impl Choice {
    /// What the recent list remembers.
    fn key(&self) -> String {
        let name = match &self.command {
            Command::Action(ix) => ACTIONS[*ix].label.to_owned(),
            Command::Settings(page) => match page {
                Page::Agents => "Agents and their models".to_owned(),
                Page::Engine => "Engine settings".to_owned(),
                Page::Connections(part) => format!("connections-{part:?}"),
            },
            Command::Session(id) => id.to_string(),
            Command::Model(model) => format!("{}/{}", model.provider, model.id),
            Command::Project(name) | Command::File(name) | Command::Agent(name) | Command::Scheme(name) => name.clone(),
            Command::Tool(_) => self.label.to_string(),
            Command::Own(_) => self.label.to_string(),
        };
        format!("{}:{name}", self.kind.title())
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Header(&'static str),
    /// Index into the choices.
    Choice(usize),
}

struct CommandPalette {
    state: Entity<AppState>,
    input: Entity<InputState>,
    /// Everything but files, gathered once when the palette opens.
    fixed: Vec<Choice>,
    choices: Vec<Choice>,
    files: Vec<String>,
    lines: Vec<Line>,
    /// Line of the highlighted choice.
    selected: usize,
    matcher: Matcher,
    scroll: UniformListScrollHandle,
    search: Option<Task<()>>,
    /// The highlighted file.
    peek: Entity<Peek>,
    /// The highlighted session.
    glance: Entity<Glance>,
    _subscription: Subscription,
}

pub fn open(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| CommandPalette::new(state, window, cx));
    let input = view.read(cx).input.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let width = (window.viewport_size().width - px(48.)).min(px(620.));
        dialog
            .w(width)
            .shadow(Vec::new())
            .on_ok(|_, _, _| false)
            .margin_top(window.viewport_size().height * 0.12)
            .close_button(false)
            .on_close(|_, window, cx| theme::preview(None, window, cx))
            .child(view.clone())
    });
    // The dialog takes focus as it opens, so the field asks for it afterwards.
    window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
}

impl CommandPalette {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search commands, sessions and files"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.typed(window, cx),
            InputEvent::PressEnter { .. } => this.run(this.selected, window, cx),
            _ => {}
        });
        let mut this = Self {
            fixed: gather(&state, cx),
            glance: cx.new(|cx| Glance::new(state.clone(), cx)),
            state,
            input,
            choices: Vec::new(),
            files: Vec::new(),
            lines: Vec::new(),
            selected: 0,
            matcher: Matcher::new(Config::DEFAULT),
            scroll: UniformListScrollHandle::new(),
            search: None,
            peek: cx.new(|_| Peek::default()),
            _subscription: subscription,
        };
        this.filter(cx);
        this
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        theme::preview(None, window, cx);
        self.find_files(window, cx);
        self.filter(cx);
    }

    fn find_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        self.files.clear();
        self.search = None;
        if query.is_empty() {
            return;
        }
        let state = self.state.read(cx);
        if let Some(demo) = &state.demo {
            self.files = demo.files.iter().map(|file| file.path.clone()).collect();
            return;
        }
        let directory = state.directory.clone();
        self.search = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let request = this
                .update(cx, |this, cx| this.state.read(cx).api.as_ref().map(|api| api.fs_find(&directory, &query, 20)));
            let Ok(Some(request)) = request else { return };
            // A failed file search leaves the other results, which is all the user needs to know.
            let Ok(found) = request.await else { return };
            this.update(cx, |this, cx| {
                this.files = found.into_iter().filter(|entry| entry.kind != "directory").map(|e| e.path).collect();
                this.filter(cx);
            })
            .ok();
        }));
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        self.choices = self.fixed.clone();
        self.choices.extend(self.files.iter().map(|path| Choice {
            kind: Kind::File,
            label: path.clone().into(),
            detail: "Show in folder".into(),
            command: Command::File(path.clone()),
        }));
        let entries: Vec<(Kind, &str, String)> =
            self.choices.iter().map(|choice| (choice.kind, choice.label.as_ref(), choice.key())).collect();
        self.lines = rank(&entries, &query, &Settings::get(cx).palette_recent, &mut self.matcher);
        self.selected = self.lines.iter().position(|line| matches!(line, Line::Choice(_))).unwrap_or(0);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.look(cx);
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<usize> = (0..self.lines.len()).filter(|&ix| matches!(self.lines[ix], Line::Choice(_))).collect();
        if rows.is_empty() {
            return;
        }
        let at = rows.iter().position(|&ix| ix == self.selected).unwrap_or(0);
        let next = (at as isize + by).rem_euclid(rows.len() as isize) as usize;
        self.selected = rows[next];
        // Keep the section header in sight above its first row.
        let show = if next == 0 { 0 } else { self.selected };
        self.scroll.scroll_to_item(show, ScrollStrategy::Nearest);
        self.try_out(window, cx);
        self.look(cx);
        cx.notify();
    }

    fn look(&self, cx: &mut Context<Self>) {
        let file = match self.choice(self.selected).map(|choice| &choice.command) {
            Some(Command::File(path)) => {
                let folder = self.state.read(cx).directory.clone();
                Some(PointedFile { folder, path: path.clone(), lines: None })
            }
            _ => None,
        };
        self.peek.update(cx, |peek, cx| peek.show(file, &self.state, cx));
        let session = match self.choice(self.selected).map(|choice| &choice.command) {
            Some(Command::Session(id)) => Some(id.clone()),
            _ => None,
        };
        self.glance.update(cx, |glance, cx| glance.show(session, cx));
    }

    fn choice(&self, line: usize) -> Option<&Choice> {
        match self.lines.get(line)? {
            Line::Choice(ix) => self.choices.get(*ix),
            Line::Header(_) => None,
        }
    }

    /// A scheme shows while it is highlighted and is only kept when chosen.
    fn try_out(&self, window: &mut Window, cx: &mut App) {
        let scheme = match self.choice(self.selected).map(|choice| &choice.command) {
            Some(Command::Scheme(id)) => Some(id.clone()),
            _ => None,
        };
        theme::preview(scheme, window, cx);
    }

    fn run(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.choice(line).cloned() else { return };
        let key = choice.key();
        Settings::change(cx, |s| {
            s.palette_recent.retain(|recent| *recent != key);
            s.palette_recent.insert(0, key);
            s.palette_recent.truncate(8);
        });
        if let Command::Scheme(id) = &choice.command {
            Settings::change(cx, |s| s.scheme = id.clone());
        }
        theme::preview(None, window, cx);
        window.close_dialog(cx);
        let state = self.state.clone();
        // Actions dispatch from the focused element, which the closing dialog restores first.
        window.defer(cx, move |window, cx| perform(&state, choice.command, window, cx));
    }
}

fn perform(state: &Entity<AppState>, command: Command, window: &mut Window, cx: &mut App) {
    match command {
        Command::Action(ix) => window.dispatch_action((ACTIONS[ix].action)(), cx),
        Command::Tool(tool) => session_tools::run(state, tool, window, cx),
        Command::Settings(page) => crate::views::settings::open_page(state.clone(), page, window, cx),
        Command::Session(id) => state.update(cx, |state, cx| state.open(id, cx)),
        Command::Project(directory) => choose_project(state, directory, cx),
        Command::File(path) => {
            let full = std::path::Path::new(&state.read(cx).directory).join(&path);
            // Opening could run a script, so the file is only shown.
            if full.exists() {
                return cx.reveal_path(&full);
            }
            cx.write_to_clipboard(ClipboardItem::new_string(path));
            state.update(cx, |state, cx| state.notice("That file is not on this computer. Copied its path.", cx));
        }
        Command::Model(model) => state.update(cx, |state, cx| {
            let Some(id) = state.shown().cloned() else { return };
            state.call("switch the model", cx, |api| api.switch_model(&id, model));
        }),
        Command::Agent(agent) => state.update(cx, |state, cx| {
            let Some(id) = state.shown().cloned() else { return };
            state.call("switch the agent", cx, |api| api.switch_agent(&id, &agent));
        }),
        Command::Scheme(_) => {}
        Command::Own(run) => run(state, window, cx),
    }
}

fn gather(state: &Entity<AppState>, cx: &App) -> Vec<Choice> {
    let settings = Settings::get(cx);
    let state = state.read(cx);
    let choice = |kind, label: &str, detail: &str, command| Choice {
        kind,
        label: label.to_owned().into(),
        detail: detail.to_owned().into(),
        command,
    };
    let mut all: Vec<Choice> = ACTIONS
        .iter()
        .enumerate()
        // Opening the palette from the palette does nothing.
        .skip(1)
        .map(|(ix, entry)| choice(Kind::Action, entry.label, "", Command::Action(ix)))
        .collect();
    all.extend(
        own::commands(settings).map(|command| choice(Kind::Action, command.label, "", Command::Own(command.run))),
    );
    all.push(choice(Kind::Action, "Agents and their models", "Settings", Command::Settings(Page::Agents)));
    all.push(choice(Kind::Action, "Engine settings", "Settings", Command::Settings(Page::Engine)));
    for (label, part) in [
        ("Connect a provider", settings_connections::Part::Providers),
        ("MCP servers", settings_connections::Part::Mcp),
        ("Skills", settings_connections::Part::Skills),
        ("Plugins", settings_connections::Part::Plugins),
    ] {
        all.push(choice(Kind::Action, label, "Connections", Command::Settings(Page::Connections(part))));
    }
    all.extend(
        session_tools::choices(state)
            .into_iter()
            .map(|tool| choice(Kind::Tool, tool.label, tool.detail, Command::Tool(tool.tool))),
    );
    all.extend(state.store.roots().into_iter().map(|session| {
        let title = session.info.title.as_deref().unwrap_or("Untitled session");
        let folder = session.info.location.directory.rsplit(['/', '\\']).next().unwrap_or_default();
        choice(Kind::Session, title, folder, Command::Session(session.info.id.clone()))
    }));
    all.extend(state.store.projects.iter().map(|project| {
        choice(Kind::Project, project.label(), &project.canonical, Command::Project(project.canonical.clone()))
    }));
    if state.shown().is_some() {
        all.extend(state.store.models.iter().filter(|model| model.enabled).map(|model| {
            let reference = ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: None };
            choice(Kind::Model, &model.name, &model.provider, Command::Model(reference))
        }));
        all.extend(state.store.agents.iter().filter(|agent| !agent.hidden && agent.mode != "subagent").map(|agent| {
            let detail = agent.description.as_deref().unwrap_or_default();
            choice(Kind::Agent, &agent.name, detail, Command::Agent(agent.id.clone()))
        }));
    }
    all.extend(SCHEMES.iter().map(|scheme| choice(Kind::Scheme, scheme.name, "", Command::Scheme(scheme.id.into()))));
    all.extend(
        settings.custom_schemes.iter().map(|own| choice(Kind::Scheme, &own.name, "Yours", Command::Scheme(own.id()))),
    );
    all
}

/// Score, place in the recent list, and index of one entry.
type Ranked = (u32, usize, usize);

/// One kind's matches: its kind, best score, then each row's score, recency and index.
type Section = (Kind, u32, Vec<Ranked>);

/// Orders choices into headed sections. Without a query: recent ones, then the first few of each
/// kind. With one: fuzzy matches, the section holding the best match first.
fn rank(entries: &[(Kind, &str, String)], query: &str, recent: &[String], matcher: &mut Matcher) -> Vec<Line> {
    const PER_SECTION: usize = 8;
    let age = |key: &str| recent.iter().position(|known| known == key);
    let mut sections: Vec<Section> = Vec::new();
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut buffer = Vec::new();
    for (ix, (kind, label, key)) in entries.iter().enumerate() {
        let score = if query.is_empty() {
            0
        } else {
            let Some(score) = pattern.score(Utf32Str::new(label, &mut buffer), matcher) else { continue };
            // A recent choice wins a near tie, never a clearly better match.
            score + age(key).map_or(0, |age| 12u32.saturating_sub(age as u32))
        };
        let row = (score, age(key).unwrap_or(usize::MAX), ix);
        match sections.iter_mut().find(|section| section.0 == *kind) {
            Some(section) => {
                section.1 = section.1.max(score);
                section.2.push(row);
            }
            None => sections.push((*kind, score, vec![row])),
        }
    }
    let mut lines = Vec::new();
    let mut taken = Vec::new();
    if query.is_empty() {
        let mut chosen: Vec<(usize, usize)> =
            entries.iter().enumerate().filter_map(|(ix, entry)| Some((age(&entry.2)?, ix))).collect();
        chosen.sort_unstable();
        taken = chosen.into_iter().take(5).map(|(_, ix)| ix).collect();
        if !taken.is_empty() {
            lines.push(Line::Header("Recent"));
            lines.extend(taken.iter().copied().map(Line::Choice));
        }
    } else {
        sections.sort_by_key(|section| std::cmp::Reverse(section.1));
    }
    for (kind, _, mut rows) in sections {
        rows.retain(|row| !taken.contains(&row.2));
        // Stable, so equal matches keep the order they were gathered in.
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        if rows.is_empty() {
            continue;
        }
        lines.push(Line::Header(kind.title()));
        let limit = if query.is_empty() { kind.preview() } else { PER_SECTION };
        lines.extend(rows.into_iter().take(limit).map(|row| Line::Choice(row.2)));
    }
    lines
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let height = (window.viewport_size().height * 0.55).min(px(420.));
        let empty = self.lines.is_empty();
        let preview = match self.choice(self.selected).map(|choice| &choice.command) {
            Some(Command::File(_)) => Some(self.peek.clone().into_any_element()),
            Some(Command::Session(_)) => Some(self.glance.clone().into_any_element()),
            _ => None,
        };
        v_flex()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| this.step(-1, window, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| this.step(1, window, cx)))
            .capture_action(cx.listener(|_, _: &Escape, window, cx| {
                theme::preview(None, window, cx);
                window.close_dialog(cx);
            }))
            .child(Input::new(&self.input))
            .child(div().h(if preview.is_some() { height * 0.4 } else { height }).child(if empty {
                div().px_2().text_sm().text_color(p.faint).child("Nothing matches.").into_any_element()
            } else {
                uniform_list(
                    "palette-lines",
                    self.lines.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                        range.map(|ix| this.line(ix, window, cx)).collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll)
                .into_any_element()
            }))
            .children(preview.map(|preview| {
                // The dialog keeps its height, so nothing jumps while walking from a command to a file.
                let place = div().h(height * 0.6 - px(8.)).w_full().border_1().border_color(p.line);
                place.rounded(p.corners.normal).bg(p.bg).overflow_hidden().child(preview)
            }))
    }
}

impl CommandPalette {
    fn line(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let p = Palette::of(cx);
        let choice = match &self.lines[ix] {
            Line::Header(title) => {
                return h_flex()
                    .h(px(32.))
                    .w_full()
                    .px_2()
                    .items_end()
                    .pb_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.faint)
                    .child(*title)
                    .into_any_element();
            }
            Line::Choice(choice) => &self.choices[*choice],
        };
        let shortcut = match choice.command {
            Command::Action(ix) => Kbd::global_binding_for_action((ACTIONS[ix].action)().as_ref(), window),
            _ => None,
        };
        h_flex()
            .id(("palette-line", ix))
            .role(gpui_kit::Role::ListBoxOption)
            .aria_selected(ix == self.selected)
            .h(px(32.))
            .w_full()
            .px_2()
            .gap_3()
            .rounded(p.corners.large)
            .cursor_pointer()
            .when(ix == self.selected, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(div().flex_none().max_w(px(380.)).truncate().text_sm().child(choice.label.clone()))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.faint).child(choice.detail.clone()))
            .children(shortcut)
            .on_click(cx.listener(move |this, _, window, cx| this.run(ix, window, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(Kind, &'static str, String)> {
        [
            (Kind::Action, "New session"),
            (Kind::Action, "Show or hide chat"),
            (Kind::Session, "Fix berth availability race"),
            (Kind::Session, "Add CSV export"),
            (Kind::Scheme, "Tide"),
        ]
        .into_iter()
        .map(|(kind, label)| (kind, label, format!("{}:{label}", kind.title())))
        .collect()
    }

    fn shown(query: &str, recent: &[String]) -> Vec<String> {
        let entries = entries();
        rank(&entries, query, recent, &mut Matcher::new(Config::DEFAULT))
            .into_iter()
            .map(|line| match line {
                Line::Header(title) => format!("# {title}"),
                Line::Choice(ix) => entries[ix].1.to_owned(),
            })
            .collect()
    }

    #[test]
    fn matches_fuzzily_with_the_best_section_first() {
        assert_eq!(shown("csvexp", &[]), ["# Sessions", "Add CSV export"]);
        assert_eq!(shown("tide", &[])[..2], ["# Colour schemes", "Tide"]);
        assert!(shown("zzzz", &[]).is_empty());
    }

    #[test]
    fn recent_choices_come_first_and_once() {
        let lines = shown("", &["Sessions:Add CSV export".to_owned()]);
        assert_eq!(lines[..3], ["# Recent", "Add CSV export", "# Actions"]);
        assert_eq!(lines.iter().filter(|line| *line == "Add CSV export").count(), 1);
    }
}
