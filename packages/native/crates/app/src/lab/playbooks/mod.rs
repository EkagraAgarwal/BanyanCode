//! Playbooks: prompts in steps with checks between them, run on one session while the user watches.

mod edit;
mod live;
mod track;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::Change;
use banyan_client::lab::playbooks::{self as book, Playbook, Record, Shelf, run::Run};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, KeyDownEvent, Pixels, SharedString,
    Subscription, WeakEntity, Window, canvas, div, px,
};

use self::edit::{Editing, Place};
use self::track::Marks;
use super::{Badge, Feature, Lab, Running, Tone};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;

const ID: &str = "playbooks";
/// Below this the list folds into a menu beside the title.
const ROOMY: f32 = 720.0;
const SAVE_AFTER: Duration = Duration::from_millis(500);

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Playbooks",
    about: "Saved prompts in steps, with checks between them, retries and limits. You press Run and watch.",
    icon: "list-checks",
    key: "alt-p",
    start,
};

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Playbooks::new(state, lab, window, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |this, _| this.badge())
}

/// The summary the user reads before anything is sent.
struct Armed {
    fresh: bool,
    values: Vec<(String, String, Entity<InputState>)>,
}

pub struct Playbooks {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    shelf: Shelf,
    /// Why the file could not be read. Nothing is written over it until the user says so.
    broken: Option<String>,
    picked: usize,
    editing: Option<Editing>,
    armed: Option<Armed>,
    run: Option<Run>,
    answer: Entity<InputState>,
    /// Told the lab about, so it can be taken back.
    nudge: Option<String>,
    nudges: usize,
    ticking: bool,
    saves: u64,
    note: Option<SharedString>,
    width: Rc<Cell<Pixels>>,
    marks: Marks,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn clock(millis: f64) -> String {
    let seconds = (millis / 1_000.0).max(0.0) as u64;
    if seconds < 60 { format!("{seconds}s") } else { format!("{}m {:02}s", seconds / 60, seconds % 60) }
}

fn ago(millis: f64) -> String {
    match (millis / 60_000.0).max(0.0) as u64 {
        0 => "just now".into(),
        minutes @ 1..60 => format!("{minutes} min ago"),
        minutes @ 60..1440 => format!("{} h ago", minutes / 60),
        minutes => format!("{} d ago", minutes / 1440),
    }
}

impl Playbooks {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&state, |this, _, signal, cx| match signal {
            Signal::Store(
                Change::Session(_)
                | Change::Sessions
                | Change::Transcript(_)
                | Change::Message { .. }
                | Change::Inbox(_)
                | Change::Permissions
                | Change::Forms,
            ) => this.look(cx),
            Signal::Active | Signal::Focus | Signal::Connection => cx.notify(),
            _ => {}
        })];
        if let Some(path) = super::file(ID) {
            let read = cx.background_executor().spawn(async move {
                match std::fs::read_to_string(&path) {
                    Ok(text) => book::load(&text),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Shelf::stock()),
                    Err(error) => Err(format!("The file could not be read: {error}.")),
                }
            });
            cx.spawn(async move |this, cx| {
                let shelf = read.await;
                this.update(cx, |this, cx| {
                    match shelf {
                        Ok(shelf) => this.shelf = shelf,
                        Err(why) => this.broken = Some(why),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        Self {
            state,
            lab,
            shelf: Shelf::stock(),
            broken: None,
            picked: 0,
            editing: None,
            armed: None,
            run: None,
            answer: cx.new(|cx| InputState::new(window, cx).placeholder("What should change? Optional")),
            nudge: None,
            nudges: 0,
            ticking: false,
            saves: 0,
            note: None,
            width: Rc::new(Cell::new(px(1000.))),
            marks: Marks::default(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn badge(&self) -> Option<Badge> {
        let run = self.run.as_ref().filter(|run| run.over().is_none())?;
        Some(Badge { count: run.step + 1, tone: if run.needs_user() { Tone::Warn } else { Tone::Info } })
    }

    fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.over().is_none())
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.broken.is_some() {
            return;
        }
        self.saves += 1;
        let save = self.saves;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let text = this.update(cx, |this, _| {
                (this.saves == save).then(|| serde_json::to_string_pretty(&this.shelf).unwrap_or_default())
            });
            let (Ok(Some(text)), Some(path)) = (text, super::file(ID)) else { return };
            let saved = cx.background_executor().spawn(async move { std::fs::write(&path, text) }).await;
            if let Err(error) = saved {
                this.update(cx, |this, cx| this.say(format!("The playbooks were not saved: {error}."), cx)).ok();
            }
        })
        .detach();
    }

    /// Keeps the unreadable file beside the new one, so nothing the user wrote is lost.
    fn start_over(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = super::file(ID)
            && let Err(error) = std::fs::rename(&path, path.with_extension("broken.json"))
        {
            return self.say(format!("The old file could not be moved: {error}."), cx);
        }
        self.broken = None;
        self.shelf = Shelf::stock();
        self.picked = 0;
        self.save(cx);
        cx.notify();
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        cx.notify();
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.picked = ix;
        self.editing = None;
        self.armed = None;
        self.note = None;
        if !self.is_running() {
            self.run = None;
        }
        cx.notify();
    }

    fn add(&mut self, books: Vec<Playbook>, cx: &mut Context<Self>) {
        let first = self.shelf.add(books);
        self.pick(first, cx);
        self.save(cx);
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = book::Step { title: "First step".into(), ..Default::default() };
        self.add(vec![Playbook { name: "New playbook".into(), steps: vec![step], ..Default::default() }], cx);
        self.edit(Place::Head, window, cx);
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        match book::import(&text) {
            Ok(books) => {
                let count = books.len();
                self.add(books, cx);
                self.say(
                    if count == 1 { "Added 1 playbook.".to_owned() } else { format!("Added {count} playbooks.") },
                    cx,
                );
            }
            Err(why) => self.say(format!("Nothing was imported. {why}"), cx),
        }
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        let Some(playbook) = self.shelf.playbooks.get(self.picked) else { return };
        let text = serde_json::to_string_pretty(playbook).unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.say("Copied as text. Anyone can add it with Import.", cx);
    }

    fn record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let draft = state.active.as_ref().and_then(|id| book::record(&state.store, id));
        match draft {
            Some(draft) => {
                let count = draft.steps.len();
                self.add(vec![draft], cx);
                self.edit(Place::Step(0), window, cx);
                self.say(
                    format!(
                        "Drafted {count} steps from your messages. Add checks where the next step depends on them."
                    ),
                    cx,
                );
            }
            None => self.say("Open a session with messages of yours first.", cx),
        }
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.picked;
        let Some(name) = self.shelf.playbooks.get(at).map(|playbook| playbook.name.clone()) else { return };
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Delete this playbook?")
                .description(format!("\"{name}\" will be deleted. This cannot be undone."))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Delete")
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text("Keep")
                        .show_cancel(true),
                )
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        if at < this.shelf.playbooks.len() {
                            this.shelf.playbooks.remove(at);
                            this.pick(at.saturating_sub(1), cx);
                            this.save(cx);
                        }
                    })
                    .ok();
                    true
                })
        });
    }

    /// Asks for the values and shows what will happen. Nothing is sent yet.
    fn arm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(playbook) = self.shelf.playbooks.get(self.picked).filter(|_| !self.is_running()) else { return };
        if let Some(problem) = playbook.problem() {
            return self.say(problem, cx);
        }
        let values = playbook.used();
        self.run = None;
        self.editing = None;
        self.note = None;
        let values = values
            .into_iter()
            .map(|variable| {
                let input = cx.new(|cx| {
                    let mut input = InputState::new(window, cx).placeholder(variable.hint.clone());
                    input.set_value(variable.default.clone().unwrap_or_default(), window, cx);
                    input
                });
                (variable.name, variable.hint, input)
            })
            .collect::<Vec<_>>();
        match values.first() {
            Some((_, _, input)) => input.update(cx, |input, cx| input.focus(window, cx)),
            None => self.focus.focus(window, cx),
        }
        let fresh = self.state.read(cx).active.is_none();
        self.armed = Some(Armed { fresh, values });
        cx.notify();
    }

    /// The typed values with the built-in ones, or the name of the first that is missing.
    fn values(&self, armed: &Armed, cx: &App) -> Result<BTreeMap<String, String>, String> {
        let state = self.state.read(cx);
        let session = state.active.as_deref().filter(|_| !armed.fresh);
        let mut values = book::built_in(&state.store, session, &state.directory);
        for (name, _, input) in &armed.values {
            let value = input.read(cx).value().trim().to_owned();
            if value.is_empty() {
                return Err(format!("Fill in {name} first."));
            }
            values.insert(name.clone(), value);
        }
        // A default may name another value, like a command that names the test file.
        let known = values.clone();
        values.values_mut().for_each(|value| *value = book::fill(value, &known));
        Ok(values)
    }

    fn keys(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.shelf.playbooks.len().saturating_sub(1);
        match event.keystroke.key.as_str() {
            "escape" if self.armed.is_some() || self.editing.is_some() => {
                self.armed = None;
                self.editing = None;
                self.focus.focus(window, cx);
                cx.notify();
            }
            "up" if self.focus.is_focused(window) => self.pick(self.picked.saturating_sub(1), cx),
            "down" if self.focus.is_focused(window) => self.pick((self.picked + 1).min(last), cx),
            "enter" if self.focus.is_focused(window) && self.armed.is_none() => self.arm(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let running = self.run.as_ref().filter(|run| run.over().is_none()).map(|run| run.book.name.clone());
        let rows = self.shelf.playbooks.iter().enumerate().map(|(ix, playbook)| {
            let on = ix == self.picked;
            let live = running.as_ref() == Some(&playbook.name);
            let count = playbook.steps.len();
            div()
                .id(("playbook", ix))
                .aria_label(playbook.name.clone())
                .px_3()
                .py_2()
                .rounded(px(8.))
                .cursor_pointer()
                .border_1()
                .border_color(if on { p.line_strong } else { gpui_kit::transparent_black() })
                .when(on, |row| row.bg(p.lifted))
                .hover(|row| row.bg(p.lifted))
                .child(div().text_sm().when(on, |name| name.font_semibold()).child(playbook.name.clone()))
                .child(
                    h_flex()
                        .gap_1p5()
                        .text_xs()
                        .text_color(p.muted)
                        .when(live, |line| line.child(div().size(px(6.)).rounded_full().bg(p.lime)).child("Running"))
                        .when(!live, |line| {
                            line.child(if count == 1 { "1 step".into() } else { format!("{count} steps") })
                        }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if !this.is_running() || ix != this.picked {
                        this.pick(ix, cx);
                    }
                }))
        });
        let past = self.shelf.runs.iter().take(8).enumerate().map(|(ix, record)| past(ix, record, p));
        v_flex()
            .w(px(236.))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(p.line)
            .bg(Palette::sheer(p.raised, cx))
            .child(
                v_flex().id("playbook-list").flex_1().min_h_0().overflow_y_scroll().p_2().gap_1().children(rows).when(
                    !self.shelf.runs.is_empty(),
                    |list| {
                        list.child(div().px_3().pt_4().pb_1().text_xs().text_color(p.muted).child("Past runs"))
                            .children(past)
                    },
                ),
            )
            .child(self.sources(cx).p_2().border_t_1().border_color(p.line))
    }

    fn sources(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap_1()
            .child(
                Button::new("new-playbook")
                    .ghost()
                    .small()
                    .icon(icon("plus"))
                    .label("New")
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
            )
            .child(
                Button::new("import-playbook")
                    .ghost()
                    .small()
                    .icon(icon("clipboard-paste"))
                    .label("Import")
                    .tooltip("Add a playbook from the clipboard")
                    .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
            )
            .child(
                Button::new("record-playbook")
                    .ghost()
                    .small()
                    .icon(icon("circle-dot"))
                    .label("Record")
                    .tooltip("Draft a playbook from your messages in the open session")
                    .on_click(cx.listener(|this, _, window, cx| this.record(window, cx))),
            )
    }

    /// The list as a menu, for a narrow panel.
    fn switcher(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let names: Vec<String> = self.shelf.playbooks.iter().map(|playbook| playbook.name.clone()).collect();
        let (picked, view) = (self.picked, cx.entity().downgrade());
        Button::new("playbook-switcher").ghost().small().label("All playbooks").dropdown_caret(true).dropdown_menu(
            move |mut menu: PopupMenu, _, _| {
                for (ix, name) in names.iter().enumerate() {
                    let view = view.clone();
                    menu =
                        menu.item(PopupMenuItem::new(name.clone()).checked(ix == picked).on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| this.pick(ix, cx)).ok();
                        }));
                }
                menu
            },
        )
    }

    fn head(&self, playbook: &Playbook, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let running = self.is_running();
        let view = cx.entity().downgrade();
        let limits = playbook.limits;
        let chips = [
            limits.dollars.map(|dollars| ("circle-dollar-sign", format!("up to ${dollars:.2}"))),
            limits.minutes.map(|minutes| ("timer", format!("{minutes} min"))),
            Some(("repeat", format!("{} rounds", playbook.most_rounds()))),
            limits.stall.then(|| ("octagon-pause", "stops when nothing changes".into())),
        ];
        let chips = chips
            .into_iter()
            .flatten()
            .map(|(name, text)| h_flex().gap_1().child(icon(name).size(px(13.)).text_color(p.faint)).child(text));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_lg().font_semibold().child(playbook.name.clone()))
                            .child(div().text_sm().text_color(p.muted).child(playbook.about.clone())),
                    )
                    .when(!running, |row| {
                        row.child(
                            Button::new("edit-playbook")
                                .ghost()
                                .small()
                                .icon(icon("pencil"))
                                .tooltip("Edit name, limits and variables")
                                .on_click(cx.listener(|this, _, window, cx| this.edit(Place::Head, window, cx))),
                        )
                        .child(
                            Button::new("playbook-more")
                                .ghost()
                                .small()
                                .icon(icon("ellipsis"))
                                .tooltip("More")
                                .dropdown_menu(move |menu, _, _| actions(menu, &view)),
                        )
                    })
                    .when(!running && self.armed.is_none(), |row| {
                        row.child(
                            Button::new("run-playbook")
                                .primary()
                                .small()
                                .icon(icon("play"))
                                .label("Run")
                                .tooltip("Shows what it will do first")
                                .on_click(cx.listener(|this, _, window, cx| this.arm(window, cx))),
                        )
                    }),
            )
            .child(h_flex().flex_wrap().gap_x_4().gap_y_1().text_xs().text_color(p.muted).children(chips))
            .into_any_element()
    }

    /// The last look before a run: values, place, plan.
    fn summary(&self, armed: &Armed, playbook: &Playbook, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let title = state.active.as_ref().map(|id| {
            let known = state.store.session(id).and_then(|session| session.info.title.clone());
            known.unwrap_or_else(|| "Untitled session".into())
        });
        let project = book::built_in(&state.store, None, &state.directory).remove("project").unwrap_or_default();
        let demo = state.demo.is_some();
        let fields =
            armed.values.iter().map(|(name, hint, input)| {
                v_flex()
                    .gap_1()
                    .child(
                        h_flex().gap_2().text_sm().child(name.clone()).child(
                            div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(hint.clone()),
                        ),
                    )
                    .child(Input::new(input).small())
            });
        let place = h_flex()
            .flex_wrap()
            .gap_2()
            .children(title.map(|title| {
                Button::new("run-here")
                    .outline()
                    .small()
                    .selected(!armed.fresh)
                    .label(format!("In \"{}\"", book::heading(&title)))
                    .on_click(cx.listener(|this, _, _, cx| this.set_fresh(false, cx)))
            }))
            .child(
                Button::new("run-fresh")
                    .outline()
                    .small()
                    .selected(armed.fresh)
                    .label(format!("New session in {project}"))
                    .on_click(cx.listener(|this, _, _, cx| this.set_fresh(true, cx))),
            );
        let plan = playbook.plan().into_iter().map(|line| {
            h_flex()
                .items_start()
                .gap_2()
                .text_sm()
                .child(div().mt(px(7.)).size(px(5.)).flex_none().rounded_full().bg(p.muted))
                .child(div().flex_1().min_w_0().child(line))
        });
        panel(p)
            .border_color(p.line_strong)
            .child(div().text_sm().font_semibold().child("Before it runs"))
            .children(fields)
            .child(place)
            .child(v_flex().gap_1().children(plan))
            .child(div().text_xs().text_color(p.muted).child(
                "It pauses when you write in the session or the agent asks something. A run lives in this window: closing the app ends it.",
            ))
            .when(demo, |panel| {
                panel.child(div().text_xs().text_color(p.amber).child(
                    "In the demo the answers are scripted, and typecheck, tests and lint are not available.",
                ))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("start-run")
                            .primary()
                            .small()
                            .icon(icon("play"))
                            .label("Start run")
                            .on_click(cx.listener(|this, _, _, cx| this.begin(cx))),
                    )
                    .child(Button::new("cancel-run").ghost().small().label("Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.armed = None;
                            cx.notify();
                        },
                    ))),
            )
            .into_any_element()
    }

    fn set_fresh(&mut self, fresh: bool, cx: &mut Context<Self>) {
        if let Some(armed) = &mut self.armed {
            armed.fresh = fresh;
        }
        cx.notify();
    }

    fn trouble(&self, why: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        panel(p)
            .m_6()
            .max_w(px(560.))
            .border_color(p.coral)
            .child(div().font_semibold().child("The playbook file cannot be read"))
            .child(div().text_sm().child(why.to_owned()))
            .children(super::file(ID).map(|path| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(format!("The file is {}. Nothing was changed.", path.display()))
            }))
            .child(
                h_flex().child(
                    Button::new("start-over")
                        .small()
                        .label("Set it aside and start with the built-in ones")
                        .on_click(cx.listener(|this, _, _, cx| this.start_over(cx))),
                ),
            )
            .into_any_element()
    }
}

fn actions(menu: PopupMenu, view: &WeakEntity<Playbooks>) -> PopupMenu {
    let act = |label: &'static str, run: fn(&mut Playbooks, &mut Window, &mut Context<Playbooks>)| {
        let view = view.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| run(this, window, cx)).ok();
        })
    };
    menu.item(act("Copy to share", |this, _, cx| this.share(cx)))
        .item(act("Duplicate", |this, _, cx| {
            let copy = this.shelf.playbooks.get(this.picked).cloned();
            this.add(copy.into_iter().collect(), cx);
        }))
        .separator()
        .item(act("Delete...", |this, window, cx| this.remove(window, cx)).danger())
}

/// A bordered block in the right column.
fn panel(p: Palette) -> Div {
    v_flex().p_4().gap_3().rounded(px(10.)).border_1().border_color(p.line).bg(p.raised)
}

fn past(ix: usize, record: &Record, p: Palette) -> impl IntoElement {
    let mut tip = record.end.clone();
    for step in &record.steps {
        tip.push_str(&format!("\n{}: {}", step.title, step.outcome));
        if step.tries > 1 {
            tip.push_str(&format!(", {} tries", step.tries));
        }
    }
    h_flex()
        .id(("past-run", ix))
        .px_3()
        .py_1p5()
        .gap_2()
        .items_start()
        .rounded(px(8.))
        .hover(|row| row.bg(p.lifted))
        .child(div().mt(px(6.)).size(px(7.)).flex_none().rounded_full().bg(if record.passed {
            p.leaf
        } else {
            p.coral
        }))
        .child(v_flex().flex_1().min_w_0().child(div().text_xs().truncate().child(record.playbook.clone())).child(
            div().text_xs().text_color(p.muted).truncate().child(format!(
                "{}, {}, ${:.2}",
                ago(now() - record.started),
                clock(record.elapsed),
                record.spent
            )),
        ))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
}

impl Render for Playbooks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let roomy = f32::from(self.width.get()) >= ROOMY;
        let (width, view) = (self.width.clone(), cx.entity());
        let measure = canvas(
            move |bounds, window, _| {
                if width.replace(bounds.size.width) != bounds.size.width {
                    window.on_next_frame(move |_, cx| view.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let root = h_flex()
            .id("playbooks")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keys))
            .relative()
            .size_full()
            .items_start()
            .bg(Palette::sheer(p.bg, cx))
            .child(measure);
        if let Some(why) = self.broken.clone() {
            return root.child(self.trouble(&why, p, cx)).into_any_element();
        }
        let note = self.note.clone().map(|text| {
            h_flex()
                .gap_2()
                .px_3()
                .py_1p5()
                .rounded(px(8.))
                .bg(p.lifted)
                .text_sm()
                .child(div().flex_1().min_w_0().child(text))
                .child(Button::new("close-note").ghost().xsmall().icon(icon("x")).tooltip("Close").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.note = None;
                        cx.notify();
                    }),
                ))
        });
        // A run shows its own copy, with the values filled in.
        let shown = match &self.run {
            Some(run) => Some(run.book.clone()),
            None => self.shelf.playbooks.get(self.picked).cloned(),
        };
        let body = match shown {
            Some(playbook) => v_flex()
                .gap_4()
                .children(note)
                .child(match &self.editing {
                    Some(editing) if editing.place == Place::Head => self.head_editor(editing, &playbook, p, cx),
                    _ => self.head(&playbook, p, cx),
                })
                .children(self.armed.as_ref().map(|armed| self.summary(armed, &playbook, p, cx)))
                .children(self.run.as_ref().map(|run| self.status(run, p, cx)))
                .child(self.track(&playbook, p, cx)),
            None => v_flex().gap_2().children(note).child(div().font_semibold().child("No playbooks")).child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Make one, paste one from the clipboard, or record your messages in the open session."),
            ),
        };
        let pad = if roomy { px(28.) } else { px(14.) };
        root.when(roomy, |root| root.child(self.list(p, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(!roomy, |column| {
                        column.child(
                            h_flex()
                                .flex_none()
                                .flex_wrap()
                                .px_2()
                                .py_1()
                                .border_b_1()
                                .border_color(p.line)
                                .child(self.switcher(cx))
                                .child(self.sources(cx)),
                        )
                    })
                    .child(
                        div()
                            .id("playbook-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body.w_full().max_w(px(820.)).p(pad).pb_8()),
                    ),
            )
            .into_any_element()
    }
}
