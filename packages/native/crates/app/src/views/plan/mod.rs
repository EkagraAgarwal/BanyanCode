//! The plan and the to-do list of the open session, as the agent keeps them.
//!
//! The outline follows the plan's sections, with each step's to-do items below it. The document beside it is the
//! plan itself. Approving, asking for changes and commenting all go through the chat, so the agent hears them there.

mod blocks;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use banyan_client::plan::{Plan, PlanState, Section};
use banyan_client::todo::{self, Todo, TodoStatus};
use banyan_client::{Change, Id};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, Role, ScrollHandle, SharedString, Subscription, TestSupportExt, Window,
    canvas, div, px, relative,
};

use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::views::goal;
use crate::words;
use blocks::Pictures;

/// Below this width of the view, the outline moves above the document.
const STACK_BELOW: f32 = 680.0;
/// Wider lines are hard to read.
const READABLE: f32 = 780.0;

pub struct PlanView {
    state: Entity<AppState>,
    scroll: ScrollHandle,
    narrow: bool,
    /// Details the user opened, by element id.
    open: HashSet<SharedString>,
    /// One focus handle per section row, kept across renders, so a section knows when its Comment button holds focus.
    section_focus: HashMap<SharedString, FocusHandle>,
    pictures: Pictures,
    shown: Option<Id>,
    _subscriptions: Vec<Subscription>,
}

impl PlanView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe_in(&state, window, |this, state, signal, window, cx| match signal {
                Signal::Active => {
                    this.shown = state.read(cx).active.clone();
                    this.open.clear();
                    this.scroll.set_offset(Default::default());
                    this.prepare(window, cx);
                    cx.notify();
                }
                Signal::Plan(id) if this.shown.as_ref() == Some(id) => {
                    this.prepare(window, cx);
                    cx.notify();
                }
                // The to-do list of a service without plans comes from the transcript.
                Signal::Store(Change::Transcript(id) | Change::Session(id)) if this.shown.as_ref() == Some(id) => {
                    cx.notify()
                }
                _ => {}
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        let shown = state.read(cx).active.clone();
        let mut view = Self {
            state,
            scroll: ScrollHandle::new(),
            narrow: false,
            open: HashSet::new(),
            section_focus: HashMap::new(),
            pictures: Pictures::default(),
            shown,
            _subscriptions: subscriptions,
        };
        view.prepare(window, cx);
        view
    }

    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.shown.as_ref().and_then(|id| self.state.read(cx).plan(id));
        if let Some(plan) = state.as_ref().and_then(|state| state.plan.as_ref()) {
            self.pictures.prepare(plan, Palette::of(cx), window, cx);
        }
    }

    /// Puts the start of a message in the chat's input. Only the lead keeps the plan, so it goes there.
    fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        if !Settings::get(cx).show_chat {
            Settings::change(cx, |settings| settings.show_chat = true);
        }
        self.state.update(cx, |state, cx| {
            if state.focus.is_some() {
                state.focus_on(None, cx);
            }
            cx.emit(Signal::Ask(text.into()));
        });
    }

    fn open_page(&mut self, page: &str, cx: &mut Context<Self>) {
        let path = PathBuf::from(page);
        if path.is_file() {
            return cx.open_with_system(&path);
        }
        self.state.update(cx, |state, cx| {
            state.notice("The page is not on this computer. The service that wrote it runs somewhere else.", cx)
        });
    }

    fn empty(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let waiting = self.shown.is_none();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_6()
            .child(Icon::new(IconName::ListTodo).size(px(22.)).text_color(p.faint))
            .child(div().child("No plan yet"))
            .child(div().max_w(px(420.)).text_sm().text_center().text_color(p.muted).child(if waiting {
                "Open a session, or start one. The agent writes a plan here when the work is large enough to need one."
            } else {
                "The agent writes a plan here when the work is large enough to need one. You can also ask for it."
            }))
            .child(
                Button::new("ask-for-plan")
                    .small()
                    .mt_2()
                    .label("Ask for a plan")
                    .on_click(cx.listener(|this, _, _, cx| this.ask("Write a plan first: ".into(), cx))),
            )
            .into_any_element()
    }

    fn outline(&self, state: &PlanState, todos: &[Todo], p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let summary = todo::progress(todos);
        let sections = state.plan.as_ref().map(|plan| plan.sections.as_slice()).unwrap_or_default();
        let known = |todo: &Todo| sections.iter().any(|section| Some(&section.id) == todo.section.as_ref());
        let mut list = v_flex().gap(px(2.));
        if summary.total > 0 {
            let share = summary.done as f32 / summary.total as f32;
            list = list.child(
                v_flex()
                    .px_2()
                    .pb_3()
                    .gap_2()
                    .child(div().text_sm().child(format!("{} of {} done", summary.done, summary.total)))
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded(p.corners.small)
                            .bg(p.lifted)
                            .child(div().h_full().w(relative(share)).rounded(p.corners.small).bg(p.leaf)),
                    ),
            );
        }
        let mut number = 0;
        for (ix, section) in sections.iter().enumerate() {
            number += usize::from(section.step);
            let changed = state.plan.as_ref().is_some_and(|plan| plan.changed_since_approval(section));
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("plan-outline-{}", section.id)))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(section.title.clone())
                    .tab_index(0)
                    .cursor_pointer()
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_start()
                    .rounded(p.corners.normal)
                    .text_sm()
                    .hover(|row| row.bg(p.lifted))
                    .focus_visible(|row| row.bg(p.lifted))
                    .child(if section.step {
                        mark(state.progress(&section.id), p).into_any_element()
                    } else {
                        div().w(px(14.)).flex_none().into_any_element()
                    })
                    .child(div().flex_1().min_w_0().child(if section.step {
                        format!("{number}. {}", section.title)
                    } else {
                        section.title.clone()
                    }))
                    .when(changed, |row| {
                        row.child(div().mt(px(7.)).size(px(6.)).flex_none().rounded(px(1.)).bg(p.amber))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The document starts with its heading.
                        this.scroll.scroll_to_top_of_item(ix + 1);
                        cx.notify();
                    })),
            );
            let mine = todos.iter().filter(|todo| todo.section.as_ref() == Some(&section.id));
            list = list.children(mine.map(|todo| item(todo, true, p)));
        }
        let mut other = todos.iter().filter(|todo| !known(todo)).peekable();
        if other.peek().is_some() {
            if !sections.is_empty() {
                list = list.child(div().px_2().pt_3().pb_1().text_xs().text_color(p.faint).child("Other work"));
            }
            list = list.children(other.map(|todo| item(todo, false, p)));
        }
        list.into_any_element()
    }

    /// The plan itself. `outline` goes below its heading when there is no room for a column.
    fn document(
        &mut self,
        state: &PlanState,
        plan: &Plan,
        outline: Option<AnyElement>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = self.heading(state, plan, p, cx);
        let mut parts = vec![v_flex().child(heading).children(outline).into_any_element()];
        let mut number = 0;
        for section in &plan.sections {
            number += usize::from(section.step);
            parts.push(self.section(state, plan, section, number, p, window, cx));
        }
        div()
            .id("plan-document")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(parts.into_iter().map(|part| div().w_full().max_w(px(READABLE)).mx_auto().px_6().child(part)))
            .child(div().h(px(48.)))
            .into_any_element()
    }

    fn heading(&mut self, state: &PlanState, plan: &Plan, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let changed = plan.sections.iter().filter(|section| plan.changed_since_approval(section)).count();
        let summary = todo::progress(&state.todos);
        // Nothing is left to agree to once every to-do is ticked.
        let finished = summary.total > 0 && summary.done == summary.total;
        let status = match plan.approved {
            _ if finished => Some(("Everything on this plan is done".to_owned(), p.leaf)),
            Some(_) if plan.is_approved() => Some(("You approved this plan".to_owned(), p.leaf)),
            Some(_) if changed == 1 => Some(("1 section changed since you approved".to_owned(), p.amber)),
            Some(_) if changed > 1 => Some((format!("{changed} sections changed since you approved"), p.amber)),
            Some(_) => Some(("Changed since you approved".to_owned(), p.amber)),
            None => None,
        };
        let age = now() - plan.updated;
        let age = if age < 60_000.0 { "just now".to_owned() } else { format!("{} ago", words::duration(age)) };
        let intro = blocks::draw(&plan.summary, "plan-summary", &mut self.pictures, &self.open, p, cx);
        v_flex()
            .pt_6()
            .pb_5()
            .gap_3()
            .child(div().text_xl().font_semibold().child(plan.title.clone()))
            .child(div().text_color(p.muted).child(intro))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .when(!plan.is_approved() && !finished, |row| {
                        row.child(
                            Button::new("approve-plan")
                                .primary()
                                .small()
                                .label(if plan.approved.is_some() { "Approve changes" } else { "Approve plan" })
                                .tooltip("Tells the agent to carry the plan out")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.approve_plan(cx))
                                })),
                        )
                    })
                    .child(
                        Button::new("change-plan")
                            .small()
                            .label("Request changes")
                            .on_click(cx.listener(|this, _, _, cx| this.ask("Change the plan: ".into(), cx))),
                    )
                    .when_some(state.page.clone(), |row, page| {
                        row.child(
                            Button::new("open-plan-page")
                                .ghost()
                                .small()
                                .label("Open in browser")
                                .on_click(cx.listener(move |this, _, _, cx| this.open_page(&page, cx))),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .text_sm()
                    .text_color(p.muted)
                    .when_some(status, |row, (text, colour)| row.child(div().text_color(colour).child(text)))
                    .child(format!("Version {}, updated {age}", plan.version)),
            )
            .when_some(plan.note.clone(), |head, note| {
                head.child(
                    v_flex()
                        .px_3()
                        .py_2()
                        .rounded(p.corners.normal)
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.line)
                        .text_sm()
                        .child(div().text_xs().text_color(p.faint).child("Last change"))
                        .child(note),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn section(
        &mut self,
        state: &PlanState,
        plan: &Plan,
        section: &Section,
        number: usize,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("plan-section-{}", section.id));
        let focus = self.section_focus.entry(id.clone()).or_insert_with(|| cx.focus_handle()).clone();
        let focused = focus.contains_focused(window, cx);
        let status = state.progress(&section.id);
        let title = section.title.clone();
        let body = blocks::draw(&section.blocks, &id, &mut self.pictures, &self.open, p, cx);
        v_flex()
            .id(id.clone())
            .group(id.clone())
            .py_5()
            .gap_3()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .when(section.step, |row| row.child(mark(status, p)))
                    .child(div().min_w_0().text_lg().font_semibold().child(if section.step {
                        format!("{number}. {}", section.title)
                    } else {
                        section.title.clone()
                    }))
                    .when(plan.changed_since_approval(section), |row| {
                        row.child(
                            div()
                                .flex_none()
                                .px(px(6.))
                                .rounded(p.corners.small)
                                .border_1()
                                .border_color(p.amber)
                                .text_xs()
                                .text_color(p.amber)
                                .child("Changed"),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .track_focus(&focus)
                            .invisible()
                            .when(focused, |button| button.visible())
                            .group_hover(id.clone(), |button| button.visible())
                            .child(
                                Button::new(SharedString::from(format!("comment-{}", section.id)))
                                    .ghost()
                                    .xsmall()
                                    .label("Comment")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ask(format!("About \"{title}\" in the plan: "), cx)
                                    })),
                            ),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    fn toggle(&mut self, id: SharedString, cx: &mut Context<Self>) {
        if !self.open.remove(&id) {
            self.open.insert(id);
        }
        cx.notify();
    }
}

/// How far a step or an item is: an empty box, a box half filled, a full one.
fn mark(status: TodoStatus, p: Palette) -> impl IntoElement {
    let (line, fill) = match status {
        TodoStatus::Completed => (p.leaf, Some(p.leaf)),
        TodoStatus::InProgress => (p.lime, None),
        TodoStatus::Pending | TodoStatus::Cancelled => (p.faint, None),
    };
    div()
        .mt(px(4.))
        .size(px(13.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(p.corners.small)
        .border_1()
        .border_color(line)
        .when_some(fill, |mark, fill| mark.bg(fill).child(Icon::new(IconName::Check).size(px(10.)).text_color(p.bg)))
        .when(status == TodoStatus::InProgress, |mark| mark.child(div().size(px(5.)).rounded(px(1.)).bg(p.lime)))
}

fn item(todo: &Todo, inside: bool, p: Palette) -> impl IntoElement + use<> {
    let done = matches!(todo.status, TodoStatus::Completed | TodoStatus::Cancelled);
    h_flex()
        .px_2()
        .py(px(3.))
        .when(inside, |row| row.pl(px(30.)))
        .gap_2()
        .items_start()
        .text_sm()
        .text_color(match todo.status {
            TodoStatus::InProgress => p.text,
            _ if done => p.faint,
            _ => p.muted,
        })
        .child(mark(todo.status, p))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(todo.status == TodoStatus::Cancelled, |text| text.line_through())
                .child(todo.content.clone()),
        )
}

fn column(id: &'static str) -> gpui_kit::Stateful<gpui_kit::Div> {
    div().id(id).h_full().overflow_y_scroll().px_2().py_4()
}

impl Render for PlanView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let app = self.state.read(cx);
        let state = self.shown.as_ref().and_then(|id| app.plan(id));
        // The chat's own to-dos can be there first. Showing them alone would move everything a moment later.
        let loading = state.is_none() && self.shown.as_ref().is_some_and(|id| !app.plan_known(id));
        let from_chat = || self.shown.as_ref().map(|id| goal::todos_for(app, id)).unwrap_or_default();
        let todos = match &state {
            Some(state) if !state.todos.is_empty() => state.todos.clone(),
            _ => from_chat(),
        };
        let state = state.unwrap_or_default();
        self.pictures.keep(p, cx);
        let body = match &state.plan {
            None if loading => div().p_6().text_sm().text_color(p.muted).child("Loading the plan").into_any_element(),
            None if todos.is_empty() => self.empty(p, cx),
            None => div()
                .size_full()
                .flex()
                .justify_center()
                .child(column("plan-todos").w_full().max_w(px(READABLE)).child(self.outline(&state, &todos, p, cx)))
                .into_any_element(),
            Some(plan) => {
                let outline = self.outline(&state, &todos, p, cx);
                if self.narrow {
                    let outline = div().pb_5().child(outline).into_any_element();
                    self.document(&state, plan, Some(outline), p, window, cx)
                } else {
                    let document = self.document(&state, plan, None, p, window, cx);
                    h_flex()
                        .size_full()
                        .items_stretch()
                        .child(
                            column("plan-outline")
                                .w(px(250.))
                                .flex_none()
                                .border_r_1()
                                .border_color(p.line)
                                .child(outline),
                        )
                        .child(div().flex_1().min_w_0().child(document))
                        .into_any_element()
                }
            }
        };
        let (view, narrow) = (cx.weak_entity(), self.narrow);
        div().id("plan").relative().size_full().child(body).child(
            canvas(
                move |bounds, _, cx| {
                    let next = f32::from(bounds.size.width) < STACK_BELOW;
                    if next == narrow {
                        return;
                    }
                    let view = view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |view, cx| {
                            view.narrow = next;
                            cx.notify();
                        })
                        .ok();
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
    }
}
