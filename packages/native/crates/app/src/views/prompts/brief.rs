//! The brief builder: a form that becomes one clear prompt, and its checks once the agent is done.

mod follow;
mod form;
mod places;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use banyan_client::prompts::brief::{self as logic, Brief, Check, Ran, Section};
use banyan_client::prompts::{self as store};
use banyan_client::{Change, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, canvas, div};

use super::{Desk, DeskEvent, kit};
use crate::state::{Signal, now};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "brief",
    name: "Brief",
    about: "A form for goal, limits and checks that becomes one clear prompt.",
    group: super::Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const SAVE_AFTER: Duration = Duration::from_millis(500);
/// Below this width the preview moves under the form.
const STACK_BELOW: f32 = 520.;
const PREVIEW: f32 = 0.42;
/// A longer prompt is cut here on screen only.
const SHOWN: usize = 6_000;
/// The server's clock and ours may differ a little.
const CLOCK_SLACK: Millis = 5_000.;

/// One line of a list.
struct Row {
    id: usize,
    section: Section,
    input: Entity<InputState>,
    /// What the user saw instead of what the check asks for.
    saw: Option<Entity<InputState>>,
    run: bool,
    /// The user chose between a command and a look, so typing no longer decides.
    chosen: bool,
    met: bool,
    _events: Vec<Subscription>,
}

enum Asking {
    StartOver,
    Read(Box<Brief>, SharedString),
}

/// How the draft stands to the finished prompt.
#[derive(Clone, Copy, PartialEq)]
enum Fit {
    Absent,
    /// The draft holds an earlier version, which can be swapped for this one.
    Older,
    Same,
}

struct View {
    desk: Entity<Desk>,
    /// The session this brief belongs to, named like its draft.
    key: String,
    goal: Entity<TextareaState>,
    why: Entity<TextareaState>,
    /// The lines of every list, in order within each part. A part always has one to type in.
    rows: Vec<Row>,
    next: usize,
    brief: Brief,
    prompt: SharedString,
    /// The checks show in place of the form.
    follow: bool,
    asking: Option<Asking>,
    note: Option<SharedString>,
    /// The text last put in the draft or read from it.
    placed: Option<SharedString>,
    fit: Fit,
    /// When the brief went to the chat before its session existed.
    handed: Option<Millis>,
    working: bool,
    /// The agent stopped after working on this session.
    stopped: bool,
    ran: HashMap<usize, Ran>,
    looking: Option<Task<()>>,
    places: places::Places,
    narrow: bool,
    unsaved: bool,
    /// Where the waiting change belongs, kept because the open session may already be another.
    file: Option<PathBuf>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let goal = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(2, 8).placeholder("What should be true when this is done?")
        });
        let why = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(1, 5).placeholder("Who needs it, or what goes wrong without it")
        });
        let mut subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Draft => {
                    this.compare(cx);
                    cx.notify();
                }
                DeskEvent::Session => this.follow_session(window, cx),
                DeskEvent::Handed(text) => {
                    if !this.prompt.is_empty() && text.contains(this.prompt.as_ref()) {
                        this.handed = Some(now());
                        this.stopped = false;
                    }
                    this.placed = None;
                    this.compare(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Session(_) | Change::Sessions) => this.watch(cx),
                Signal::Store(Change::Transcript(_) | Change::Message { .. }) if this.follow => this.look_later(cx),
                _ => {}
            }),
            cx.on_app_quit(|this, _| {
                this.flush();
                async {}
            }),
        ];
        for text in [&goal, &why] {
            subscriptions.push(cx.subscribe(text, |this, _, event, cx| match event {
                InputEvent::Change => this.changed(cx),
                InputEvent::Focus => this.places.close(cx),
                _ => {}
            }));
        }
        let mut view = Self {
            desk,
            key: String::new(),
            goal,
            why,
            rows: Vec::new(),
            next: 0,
            brief: Brief::default(),
            prompt: SharedString::default(),
            follow: false,
            asking: None,
            note: None,
            placed: None,
            fit: Fit::Absent,
            handed: None,
            working: false,
            stopped: false,
            ran: HashMap::new(),
            looking: None,
            places: places::Places::default(),
            narrow: false,
            unsaved: false,
            file: None,
            saving: None,
            _subscriptions: subscriptions,
        };
        view.follow_session(window, cx);
        view
    }

    fn session_key(&self, cx: &App) -> String {
        let state = self.desk.read(cx).state.read(cx);
        state.shown().map_or_else(|| format!("new in {}", state.directory), ToString::to_string)
    }

    fn path(&self, key: &str, cx: &App) -> PathBuf {
        self.desk.read(cx).folders(cx).shared.join("briefs").join(format!("{}.md", store::slug(key)))
    }

    /// Changes to the brief of the session that is open now.
    fn follow_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.session_key(cx);
        if key == self.key {
            return;
        }
        let path = self.path(&key, cx);
        // Sending the first message made this session, so the brief that led to it moves along.
        let made = self.handed.take().is_some_and(|handed| {
            let state = self.desk.read(cx).state.read(cx);
            let created = state.shown().and_then(|id| state.store.session(id)).map(|session| session.info.time.created);
            self.key.starts_with("new in ") && created.is_some_and(|created| created >= handed - CLOCK_SLACK)
        });
        if made && !path.exists() {
            let old = self.path(&self.key, cx);
            self.key = key;
            self.saving = None;
            self.unsaved = false;
            let text = self.brief.to_file();
            let moved = cx.background_executor().spawn(async move {
                store::keep(&path, &text)?;
                store::keep(&old, "")
            });
            self.report(moved, cx);
            self.working = self.is_working(cx);
            return cx.notify();
        }
        self.flush();
        self.key = key.clone();
        self.follow = false;
        self.stopped = false;
        self.asking = None;
        self.note = None;
        self.placed = None;
        self.fill(Brief::default(), window, cx);
        self.working = self.is_working(cx);
        let read = cx.background_executor().spawn(async move { store::load(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let file = read.await;
            this.update_in(cx, |this, window, cx| {
                if this.key != key || !this.brief.is_empty() {
                    return;
                }
                match file {
                    Ok(Some(file)) => this.fill(Brief::from_file(&file), window, cx),
                    Ok(None) => {}
                    Err(error) => this.note = Some(format!("The brief could not be read: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows a brief in the form.
    fn fill(&mut self, brief: Brief, window: &mut Window, cx: &mut Context<Self>) {
        self.goal.update(cx, |goal, cx| goal.set_value(brief.goal.clone(), window, cx));
        self.why.update(cx, |why, cx| why.set_value(brief.why.clone(), window, cx));
        self.rows.clear();
        self.ran.clear();
        self.places.close(cx);
        for section in Section::ALL {
            for item in brief.list(section) {
                self.insert_row(self.rows.len(), section, Check::look(item.clone()), window, cx);
            }
        }
        for check in brief.checks {
            self.insert_row(self.rows.len(), Section::Checks, check, window, cx);
        }
        for section in LISTS {
            if !self.rows.iter().any(|row| row.section == section) {
                self.insert_row(self.rows.len(), section, Check::default(), window, cx);
            }
        }
        self.gather(cx);
    }

    fn insert_row(
        &mut self,
        at: usize,
        section: Section,
        check: Check,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let id = self.next;
        self.next += 1;
        let hint = form::placeholder(section);
        let chosen =
            section == Section::Checks && !check.text.is_empty() && logic::is_command(&check.text) != check.run;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(check.text));
        let mut events = vec![cx.subscribe_in(&input, window, move |this, _, event, window, cx| match event {
            InputEvent::Change => this.typed(id, cx),
            InputEvent::PressEnter { .. } => this.entered(id, window, cx),
            InputEvent::Focus => this.places.focus(id, cx),
            InputEvent::Blur => {}
        })];
        let saw = (section == Section::Checks).then(|| {
            let saw = cx.new(|cx| {
                InputState::new(window, cx).placeholder("What you saw instead, if it helps").default_value(check.saw)
            });
            events.push(cx.subscribe(&saw, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            }));
            saw
        });
        let row = Row { id, section, input, saw, run: check.run, chosen, met: check.met, _events: events };
        self.rows.insert(at.min(self.rows.len()), row);
        id
    }

    fn at(&self, id: usize) -> Option<usize> {
        self.rows.iter().position(|row| row.id == id)
    }

    fn typed(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(at) = self.at(id) else { return };
        let text = self.rows[at].input.read(cx).value();
        match self.rows[at].section {
            Section::Checks if !self.rows[at].chosen => self.rows[at].run = logic::is_command(&text),
            Section::Where => self.find(id, text.to_string(), cx),
            _ => {}
        }
        self.changed(cx);
    }

    /// Reads the form into the brief and its prompt.
    fn gather(&mut self, cx: &mut Context<Self>) {
        let mut brief = Brief {
            goal: self.goal.read(cx).value().to_string(),
            why: self.why.read(cx).value().to_string(),
            ..Brief::default()
        };
        for row in &self.rows {
            let text = row.input.read(cx).value().trim().to_owned();
            if text.is_empty() {
                continue;
            }
            if row.section == Section::Checks {
                let saw = row.saw.as_ref().map(|saw| saw.read(cx).value().trim().to_owned()).unwrap_or_default();
                brief.checks.push(Check { run: row.run, text, met: row.met, saw });
            } else if let Some(list) = brief.list_mut(row.section) {
                list.push(text);
            }
        }
        self.prompt = brief.prompt().into();
        self.brief = brief;
        self.compare(cx);
        cx.notify();
    }

    fn compare(&mut self, cx: &App) {
        let draft = self.desk.read(cx).text(cx);
        self.fit = if self.prompt.is_empty() {
            Fit::Absent
        } else if draft.contains(self.prompt.as_ref()) {
            Fit::Same
        } else if self.placed.as_ref().is_some_and(|placed| !placed.is_empty() && draft.contains(placed.as_ref())) {
            Fit::Older
        } else {
            Fit::Absent
        };
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.gather(cx);
        self.note = None;
        self.asking = None;
        self.unsaved = true;
        self.file = Some(self.path(&self.key, cx));
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update(cx, |this, cx| {
                this.unsaved = false;
                let (path, text) = (this.path(&this.key, cx), this.brief.to_file());
                let written = cx.background_executor().spawn(async move { store::keep(&path, &text) });
                this.report(written, cx);
            })
            .ok();
        }));
    }

    fn report(&self, written: Task<std::io::Result<()>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let Err(error) = written.await else { return };
            this.update(cx, |this, cx| {
                this.unsaved = true;
                this.note = Some(format!("The brief was not saved: {error}").into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes a waiting change at once: the brief is about to leave the screen.
    fn flush(&mut self) {
        self.saving = None;
        if std::mem::take(&mut self.unsaved)
            && let Some(path) = &self.file
            && let Err(error) = store::keep(path, &self.brief.to_file())
        {
            tracing::warn!(%error, "the brief was not saved");
        }
    }

    fn use_prompt(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.desk.read(cx).text(cx);
        let placed = self.placed.replace(text.clone()).filter(|placed| !placed.is_empty());
        self.desk.update(cx, |desk, cx| match placed {
            Some(placed) if draft.contains(placed.as_ref()) => {
                desk.set_text(draft.replacen(placed.as_ref(), &text, 1), window, cx);
            }
            _ => desk.add(&text, window, cx),
        });
        self.compare(cx);
        cx.notify();
    }

    fn read_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.desk.read(cx).text(cx);
        let brief = logic::read(&draft);
        if brief.is_empty() {
            self.note = Some("The draft is empty. Write something there first, or fill in the form.".into());
            return cx.notify();
        }
        if self.brief.is_empty() {
            return self.take(brief, draft, window, cx);
        }
        self.asking = Some(Asking::Read(Box::new(brief), draft));
        cx.notify();
    }

    fn take(&mut self, brief: Brief, draft: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.fill(brief, window, cx);
        self.changed(cx);
        self.placed = Some(draft);
        self.compare(cx);
        self.note = Some("Read from the draft. What fit no other part is in the goal.".into());
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.asking.take() {
            Some(Asking::Read(brief, draft)) => self.take(*brief, draft, window, cx),
            Some(Asking::StartOver) => {
                self.fill(Brief::default(), window, cx);
                self.changed(cx);
                self.placed = None;
                self.stopped = false;
                self.follow = false;
                self.compare(cx);
                self.goal.update(cx, |goal, cx| goal.focus(window, cx));
            }
            None => {}
        }
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = self.brief.is_empty();
        let checks = self.brief.count(Section::Checks);
        kit::bar()
            .pt_1()
            .child(Button::new("brief-form").ghost().small().label("Form").selected(!self.follow).on_click(
                cx.listener(|this, _, _, cx| {
                    this.follow = false;
                    cx.notify();
                }),
            ))
            .child(
                Button::new("brief-follow")
                    .ghost()
                    .small()
                    .label("Follow up on the checks")
                    .selected(self.follow)
                    .disabled(checks == 0 && !self.follow)
                    .tooltip("Tick what is met and ask for the rest")
                    .on_click(cx.listener(|this, _, _, cx| this.go_through(cx))),
            )
            .child(div().flex_1())
            .child(
                Button::new("brief-read")
                    .ghost()
                    .small()
                    .label("Read from draft")
                    .tooltip("Sort the text of the draft into this form")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.follow = false;
                        this.read_draft(window, cx);
                    })),
            )
            .child(Button::new("brief-clear").ghost().small().label("Start over").disabled(empty).on_click(
                cx.listener(|this, _, _, cx| {
                    this.asking = Some(Asking::StartOver);
                    cx.notify();
                }),
            ))
    }

    /// The question before something would be lost, and short news.
    fn notices(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let question = |text: &'static str, yes: &'static str, cx: &mut Context<Self>| {
            kit::card(p)
                .flex_none()
                .border_color(p.line_strong)
                .child(div().text_sm().child(text))
                .child(
                    kit::bar()
                        .child(
                            Button::new("brief-yes")
                                .danger()
                                .small()
                                .label(yes)
                                .on_click(cx.listener(|this, _, window, cx| this.answer(window, cx))),
                        )
                        .child(Button::new("brief-no").ghost().small().label("Keep the form").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.asking = None;
                                cx.notify();
                            },
                        ))),
                )
                .into_any_element()
        };
        match (&self.asking, &self.note) {
            (Some(Asking::StartOver), _) => {
                Some(question("Empty the whole form? This cannot be undone. The draft stays.", "Start over", cx))
            }
            (Some(Asking::Read(..)), _) => {
                Some(question("Replace what is in the form with the text of the draft?", "Replace", cx))
            }
            (None, Some(note)) => Some(kit::small(note.clone(), p).into_any_element()),
            (None, None) if self.stopped && !self.follow && self.brief.count(Section::Checks) > 0 => Some(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_2()
                    .child(kit::hint("The agent has stopped.", p))
                    .child(
                        Button::new("brief-go-through")
                            .outline()
                            .xsmall()
                            .label("Go through the checks")
                            .on_click(cx.listener(|this, _, _, cx| this.go_through(cx))),
                    )
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    fn preview(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (label, tip) = match self.fit {
            Fit::Absent => ("Use this", "Put this text in the draft below"),
            Fit::Older => ("Update the draft", "Swap the earlier version in the draft for this one"),
            Fit::Same => ("In the draft", "The draft below holds this text"),
        };
        let empty = self.prompt.is_empty();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex().flex_wrap().gap_2().child(kit::heading("Prompt")).child(div().flex_1()).child(
                    Button::new("brief-use")
                        .primary()
                        .small()
                        .label(label)
                        .tooltip(tip)
                        .disabled(empty || self.fit == Fit::Same)
                        .on_click(cx.listener(|this, _, window, cx| this.use_prompt(this.prompt.clone(), window, cx))),
                ),
            )
            .child(match empty {
                true => kit::hint("The prompt builds up here as you fill in the form.", p),
                false => kit::quote(shown(&self.prompt), p, cx),
            })
            .when(!empty, |page| {
                page.child(kit::small(logic::size_label(&self.prompt, self.brief.count(Section::Checks)), p))
            })
    }
}

const LISTS: [Section; 5] = [Section::Where, Section::Keep, Section::Limits, Section::Ask, Section::Checks];

/// As much of a text as is worth drawing.
fn shown(text: &SharedString) -> SharedString {
    match text.char_indices().nth(SHOWN) {
        Some((cut, _)) => {
            format!("{}\n\nThe rest is not shown here, but it is part of the prompt.", &text[..cut]).into()
        }
        None => text.clone(),
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let bar = self.bar(cx).into_any_element();
        let notices = self.notices(p, cx);
        let body = match (self.follow, self.narrow) {
            (true, _) => kit::page("brief-follow-page").child(bar).children(notices).child(self.checks(p, cx)),
            (_, true) => kit::page("brief-page")
                .child(bar)
                .children(notices)
                .child(self.form(p, cx))
                .child(self.preview(p, cx).into_any_element()),
            _ => v_flex().id("brief-wide").size_full().min_h_0().px_3().gap_2().child(bar).children(notices).child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        div()
                            .id("brief-form-side")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .pr_3()
                            .pb_3()
                            .child(self.form(p, cx)),
                    )
                    .child(
                        div()
                            .id("brief-preview-side")
                            .w(gpui_kit::relative(PREVIEW))
                            .flex_none()
                            .h_full()
                            .overflow_y_scroll()
                            .pl_3()
                            .pb_3()
                            .border_l_1()
                            .border_color(p.line)
                            .child(self.preview(p, cx)),
                    ),
            ),
        };
        let (measure, narrow) = (cx.entity().downgrade(), self.narrow);
        div().relative().size_full().child(body).child(
            canvas(
                move |bounds, _, cx| {
                    let next = f32::from(bounds.size.width) < STACK_BELOW;
                    if next == narrow {
                        return;
                    }
                    let measure = measure.clone();
                    cx.defer(move |cx| {
                        measure
                            .update(cx, |this, cx| {
                                this.narrow = next;
                                cx.notify();
                            })
                            .ok();
                    });
                },
                |_, (), _, _| {},
            )
            .absolute()
            .size_full(),
        )
    }
}
