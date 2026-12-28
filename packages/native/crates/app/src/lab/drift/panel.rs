//! The compass panel: agents on top, the chart, and what was asked, kept and left open beside it.

use std::rc::Rc;

use banyan_client::lab::drift::{
    Chart, Course, Detour, EXAMPLE, Held, Leg, Reach, Step, Touched, Verdict, folder_name,
};
use banyan_client::{Id, ToolKind};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, Hsla, KeyDownEvent, MouseButton, MouseMoveEvent, SharedString, Stateful, Window, canvas,
    div, px, relative,
};

use super::chart::{self, Frame, Look};
use super::{Compass, Draft, allowed, title};
use crate::paint::mix;
use crate::settings::Settings;
use crate::state::Signal;
use crate::theme::Palette;

const SIDE: f32 = 292.0;
/// Below this the chart and the details stand one above the other.
const NARROW: f32 = 600.0;
const BARS: usize = 90;

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn money(cost: f64) -> String {
    if cost < 0.005 { "under $0.01".into() } else { format!("${cost:.2}") }
}

fn steps(count: usize) -> String {
    if count == 1 { "1 step".into() } else { format!("{count} steps") }
}

fn heading(text: &'static str, p: Palette) -> Div {
    div().text_xs().font_medium().text_color(p.faint).child(text)
}

fn verdict_color(verdict: Verdict, p: Palette) -> Hsla {
    match verdict {
        Verdict::Unclear => p.faint,
        Verdict::OnCourse => p.leaf,
        Verdict::Wanders | Verdict::OffCourse => p.amber,
        Verdict::OffLimits => p.coral,
    }
}

fn verdict_words(verdict: Verdict) -> (&'static str, &'static str) {
    match verdict {
        Verdict::Unclear => ("Hard to say", "The ask names no file, word or place that rules can compare with."),
        Verdict::OnCourse => ("On course", "The latest steps stay close to what you asked for."),
        Verdict::Wanders => ("Wandering", "Some of the latest steps have no link to the ask."),
        Verdict::OffCourse => ("Off course", "Most of the latest work has no link to the ask."),
        Verdict::OffLimits => ("Crossed a limit", "A change went against something you ruled out."),
    }
}

fn reach_words(reach: Reach, p: Palette) -> (&'static str, Hsla) {
    match reach {
        Reach::Asked => ("Asked", p.leaf),
        Reach::Near => ("Near", p.muted),
        Reach::Far => ("Far", p.amber),
        Reach::OffLimits => ("Off limits", p.coral),
    }
}

impl Compass {
    fn title_row(&self, course: Option<&Course>, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = course.map_or(0, |course| course.steps.len());
        let motion = Settings::get(cx).effects.motion;
        let playing = self.playing.is_some();
        h_flex()
            .flex_none()
            .px_4()
            .pt_3()
            .pb_2()
            .gap_3()
            .child(
                v_flex().flex_1().min_w_0().child(div().text_base().font_semibold().child("Drift compass")).child(
                    div()
                        .text_sm()
                        .text_color(p.muted)
                        .truncate()
                        .child("Is each agent still doing what you asked? A hint from plain rules, not a verdict."),
                ),
            )
            .when(motion && count > 1, |row| {
                row.child(
                    Button::new("drift-play")
                        .small()
                        .outline()
                        .icon(icon(if playing { "square" } else { "play" }))
                        .label(if playing { "Stop" } else { "Play the path" })
                        .on_click(cx.listener(move |this, _, _, cx| this.play(count, cx))),
                )
            })
    }

    fn chips(&self, shown: Option<&Id>, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = self.state.read(cx);
        let agents: Vec<(Id, String, String, bool)> = self
            .order
            .iter()
            .map(|id| {
                let session = state.store.session(id);
                let lead =
                    session.and_then(|session| session.info.parent.as_ref()).map(|lead| state.store.session(lead));
                let name = title(session);
                let hint = lead.map_or_else(|| name.clone(), |lead| format!("{name}, for {}", title(lead)));
                (id.clone(), name, hint, session.is_some_and(|session| session.run.is_live()))
            })
            .collect();
        let mut chips: Vec<Stateful<Div>> = Vec::new();
        for (id, name, hint, live) in agents {
            let Some(path) = self.paths.get(&id) else { continue };
            chips.push(self.chip(&id, name, hint, Some(path.course.as_ref()), live, shown == Some(&id), p, cx));
        }
        let example: Id = EXAMPLE.into();
        let on = shown == Some(&example);
        let course = self.example.as_ref().map(|(course, _)| course.clone());
        chips.push(self.chip(
            &example,
            "Example".into(),
            "A made-up session that leaves its course".into(),
            course.as_deref().filter(|_| on),
            true,
            on,
            p,
            cx,
        ));
        h_flex().id("drift-agents").flex_none().overflow_x_scroll().px_4().pb_3().gap_1p5().children(chips)
    }

    #[allow(clippy::too_many_arguments)]
    fn chip(
        &self,
        id: &Id,
        name: String,
        hint: String,
        course: Option<&Course>,
        live: bool,
        on: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let color = course.map_or(p.faint, |course| verdict_color(course.verdict, p));
        let drift = course.map(Course::now).filter(|drift| *drift >= 0.05);
        let picked = id.clone();
        let dot = div().flex_none().size(px(7.)).rounded_full();
        h_flex()
            .id(SharedString::from(format!("drift-{id}")))
            .flex_none()
            .h(px(26.))
            .px_2()
            .gap_1p5()
            .rounded(px(7.))
            .border_1()
            .border_color(if on { p.line_strong } else { p.line })
            .when(on, |chip| chip.bg(p.lifted))
            .hover(|chip| chip.bg(p.lifted))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            .child(if live { dot.bg(color) } else { dot.border_1().border_color(color) })
            .child(
                div()
                    .max_w(px(150.))
                    .truncate()
                    .text_xs()
                    .text_color(if on || live { p.text } else { p.muted })
                    .child(name),
            )
            .children(
                drift.map(|drift| {
                    div().text_xs().text_color(color).child(format!("{}%", (drift * 100.0).round() as i32))
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.pick(picked.clone(), cx);
            }))
    }

    fn sea(&self, course: &Rc<Course>, chart: &Rc<Chart>, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let bounds = self.sea.get();
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let frame = Frame::new(width, height);
        let shown = self.playing.unwrap_or(course.steps.len().saturating_sub(1) as f32);
        let marked = self.marked().filter(|_| self.playing.is_none());
        let span = self
            .draft
            .as_ref()
            .and_then(|draft| course.detours.get(draft.detour))
            .map(|detour| (detour.from, detour.to));
        let look = Look { frame, palette: p, shown, marked, span };
        let (known, this) = (self.sea.clone(), cx.entity());
        let (drawn, places) = (course.clone(), chart.clone());
        let scene = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            move |bounds, _, window, _| {
                if width > 1.0 {
                    chart::paint(&drawn, &places, &look, bounds, window);
                }
            },
        )
        .absolute()
        .size_full();
        let (moved, count) = (chart.clone(), course.steps.len());
        div()
            .id("drift-sea")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(scene)
            .when(width > 1.0, |sea| sea.children(rim(chart, frame, p)).children(rings(frame, p)))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let at = event.position - this.sea.get().origin;
                let hover = frame.hit(&moved, f32::from(at.x), f32::from(at.y)).filter(|ix| *ix < count);
                if this.hover != hover {
                    this.hover = hover;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.pinned = this.hover;
                    cx.notify();
                }),
            )
    }

    fn marked(&self) -> Option<usize> {
        self.hover.or(self.pinned)
    }

    /// The step under the pointer in words, or the latest one.
    fn caption(&self, course: &Course, p: Palette) -> Div {
        let last = course.steps.len().saturating_sub(1);
        let ix = self.playing.map_or(self.marked().unwrap_or(last), |at| at as usize).min(last);
        let Some(step) = course.steps.get(ix) else { return div() };
        let (words, color) = reach_words(step.reach, p);
        let latest = ix == last && self.marked().is_none();
        let place = format!(
            "{}{}",
            if latest { "Latest step" } else { "Step" },
            if latest { String::new() } else { format!(" {} of {}", ix + 1, last + 1) }
        );
        v_flex()
            .px_3()
            .py_2()
            .gap_0p5()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(p.tool(step.kind)))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(step.text.clone()))
                    .child(div().flex_none().text_color(p.faint).child(place)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(div().flex_none().text_color(color).child(words))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(step.why.clone())),
            )
    }

    fn bars(&self, course: &Course, p: Palette, cx: &mut Context<Self>) -> Div {
        let from = course.drift.len().saturating_sub(BARS);
        let marked = self.marked();
        let shown = self.playing.map_or(usize::MAX, |at| at as usize);
        let bars = course.drift.iter().enumerate().skip(from).map(|(ix, drift)| {
            let step = &course.steps[ix];
            let color = match step.reach {
                Reach::OffLimits => p.coral,
                Reach::Far => p.amber,
                _ if *drift >= 0.25 => mix(p.amber, p.lifted, 0.45),
                _ => p.faint,
            };
            div()
                .id(("drift-bar", ix))
                .flex_1()
                .min_w(px(2.))
                .max_w(px(14.))
                .h_full()
                .flex()
                .items_end()
                .cursor_pointer()
                .when(marked == Some(ix), |bar| bar.bg(p.lifted))
                .child(div().w_full().min_h(px(2.)).h(relative(drift.clamp(0.0, 1.0))).bg(if ix > shown {
                    p.line
                } else {
                    color
                }))
                .on_hover(cx.listener(move |this, over, _, cx| {
                    this.hover = if *over { Some(ix) } else { this.hover.filter(|known| *known != ix) };
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pinned = Some(ix);
                    cx.notify();
                }))
        });
        v_flex()
            .px_3()
            .pt_2()
            .pb_2()
            .gap_1()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .justify_between()
                    .child(heading("Drift, step by step", p))
                    .child(div().text_xs().text_color(p.faint).child("Line at 50%: off course")),
            )
            .child(
                div()
                    .relative()
                    .h(px(34.))
                    .child(div().absolute().left_0().right_0().top(px(17.)).h(px(1.)).bg(p.line_strong))
                    .child(h_flex().size_full().items_end().gap(px(1.)).children(bars)),
            )
    }

    fn details(&self, id: &Id, course: &Course, p: Palette, cx: &mut Context<Self>) -> Div {
        let (state_words, why) = verdict_words(course.verdict);
        let color = verdict_color(course.verdict, p);
        let share = (course.now() * 100.0).round() as i32;
        let demo_like = &**id == EXAMPLE;
        let status = v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(9.)).rounded_full().bg(color))
                    .child(div().flex_1().text_base().font_semibold().child(state_words))
                    .child(
                        div()
                            .id("drift-share")
                            .text_sm()
                            .text_color(p.muted)
                            .tooltip(|window, cx| {
                                Tooltip::new("Share of the last 12 steps with no link to the ask. Changes count five times as much as reading.")
                                    .build(window, cx)
                            })
                            .child(format!("{share}% drift")),
                    ),
            )
            .child(div().text_sm().text_color(p.muted).child(why))
            .when(demo_like, |status| {
                status.child(div().text_xs().text_color(p.faint).child("This is an example, not one of your sessions."))
            });
        let asked = v_flex()
            .gap_1()
            .child(heading("What was asked", p))
            .child(div().text_sm().line_clamp(5).child(course.ask.text.clone()))
            .when(course.partial, |asked| {
                let id = id.clone();
                asked.child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(p.amber)
                                .child("Earlier messages are not loaded, so the first ask may be missing."),
                        )
                        .child(Button::new("drift-older").xsmall().outline().label("Load").on_click(cx.listener(
                            move |this, _, _, cx| this.state.update(cx, |state, cx| state.load_older(&id, cx)),
                        ))),
                )
            });
        v_flex()
            .gap_4()
            .p_3()
            .child(status)
            .child(asked)
            .children(self.limits(course, p))
            .children(self.parts(course, p))
            .children(self.fine(id, p, cx))
            .child(self.way(id, course, p, cx))
    }

    fn limits(&self, course: &Course, p: Palette) -> Option<Div> {
        if course.ask.limits.is_empty() {
            return None;
        }
        let rows = course.ask.limits.iter().zip(&course.held).enumerate().map(|(ix, (limit, held))| {
            let (name, color, hint) = match held {
                Held::Kept => ("check", p.leaf, "No step crossed it".to_owned()),
                Held::Crossed(step) => {
                    let text = course.steps.get(*step).map(|step| step.text.clone()).unwrap_or_default();
                    ("x", p.coral, format!("Crossed at step {}: {text}", step + 1))
                }
                Held::Unknown => ("circle-dashed", p.faint, "Rules cannot check this one. Look yourself.".to_owned()),
            };
            let note = match held {
                Held::Crossed(_) => Some(hint.clone()),
                Held::Unknown => Some("Rules cannot check this".to_owned()),
                Held::Kept => None,
            };
            row(("drift-limit", ix).into(), name, color, limit.text.clone(), note, hint, p)
        });
        Some(v_flex().gap_1p5().child(heading("Limits", p)).children(rows))
    }

    fn parts(&self, course: &Course, p: Palette) -> Option<Div> {
        if course.ask.parts.is_empty() {
            return None;
        }
        let rows = course.ask.parts.iter().zip(&course.touched).enumerate().map(|(ix, (part, touched))| {
            let (name, color, note, hint) = match touched {
                Touched::Worked => ("circle-check", p.leaf, None, "A change mentions this"),
                Touched::Handed => ("users", p.moss, Some("With a subagent"), "A subagent got this part"),
                Touched::LookedAt => {
                    ("eye", p.sky, Some("Looked at, nothing changed"), "Read or searched, but no change yet")
                }
                Touched::Not => ("circle", p.amber, Some("Not started"), "No step mentions this"),
            };
            row(("drift-part", ix).into(), name, color, part.text.clone(), note.map(str::to_owned), hint.to_owned(), p)
        });
        Some(v_flex().gap_1p5().child(heading("Parts of the ask", p)).children(rows))
    }

    fn fine(&self, id: &Id, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let folders = allowed(id, cx);
        if folders.is_empty() {
            return None;
        }
        let rows = folders.into_iter().enumerate().map(|(ix, folder)| {
            let (id, gone) = (id.clone(), folder.clone());
            h_flex()
                .gap_2()
                .child(icon("check").small().text_color(p.leaf))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(folder))
                .child(
                    Button::new(("drift-forget", ix))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip("Judge this folder again")
                        .on_click(cx.listener(move |this, _, _, cx| this.forget(&id, &gone, cx))),
                )
        });
        Some(v_flex().gap_1().child(heading("You said these are fine", p)).children(rows))
    }

    fn way(&self, id: &Id, course: &Course, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut way = v_flex().gap_2().child(heading("How it got here", p));
        if course.steps.is_empty() {
            return way.child(div().text_sm().text_color(p.muted).child("No steps yet."));
        }
        for leg in &course.legs {
            way = way.child(match leg {
                Leg::Course { steps: count, cost, story, .. } => h_flex()
                    .items_stretch()
                    .gap_2p5()
                    .child(div().w(px(3.)).flex_none().rounded_full().bg(p.line_strong))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(format!(
                                "Close to the ask: {}, {}",
                                steps(*count),
                                money(*cost)
                            )))
                            .when(!story.is_empty(), |leg| {
                                leg.child(div().text_xs().text_color(p.muted).child(sentence(story)))
                            }),
                    )
                    .into_any_element(),
                Leg::Detour(ix) => match course.detours.get(*ix) {
                    Some(detour) => self.detour(id, *ix, course, detour, p, cx),
                    None => continue,
                },
            });
        }
        way
    }

    fn detour(
        &self,
        id: &Id,
        ix: usize,
        course: &Course,
        detour: &Detour,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = if detour.crossed.is_some() { p.coral } else { p.amber };
        let example = &**id == EXAMPLE;
        let head = format!("Detour: {}, {} in {}", steps(detour.steps), money(detour.cost), detour.place());
        let after = detour.after.as_ref().map(|after| format!("It began after: {after}"));
        let crossed = detour
            .crossed
            .and_then(|limit| course.ask.limits.get(limit))
            .map(|limit| format!("Crossed: {}", limit.text));
        let (allow_id, allow) = (id.clone(), detour.clone());
        let compose = |split: bool, text: String| {
            cx.listener(
                move |this: &mut Compass, _: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut Context<Compass>| {
                    let open = this.draft.as_ref().is_some_and(|draft| draft.detour == ix && draft.split == split);
                    this.draft = (!open).then(|| Draft { detour: ix, text: text.clone(), split });
                    cx.notify();
                },
            )
        };
        let buttons = h_flex()
            .flex_wrap()
            .gap_1p5()
            .child(
                Button::new(("drift-back", ix))
                    .xsmall()
                    .outline()
                    .label("Bring it back")
                    .tooltip("Write a message that names the detour and what is left")
                    .on_click(compose(false, course.bring_back(detour))),
            )
            .child(
                Button::new(("drift-split", ix))
                    .xsmall()
                    .outline()
                    .label("Split it off")
                    .tooltip("Leave the finding to a session of its own")
                    .on_click(compose(true, course.leave_it(detour))),
            )
            .when(!example && detour.folders.iter().any(|folder| !folder.is_empty()), |row| {
                row.child(
                    Button::new(("drift-fine", ix))
                        .xsmall()
                        .ghost()
                        .label("This is fine")
                        .tooltip("Count this folder as part of the ask from now on")
                        .on_click(cx.listener(move |this, _, _, cx| this.allow(&allow_id, &allow, cx))),
                )
            });
        let draft = self.draft.as_ref().filter(|draft| draft.detour == ix);
        h_flex()
            .items_stretch()
            .gap_2p5()
            .child(div().w(px(3.)).flex_none().rounded_full().bg(color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().font_medium().child(head))
                    .child(div().text_xs().text_color(p.muted).child(sentence(&detour.story)))
                    .children(crossed.map(|text| div().text_xs().text_color(p.coral).child(text)))
                    .children(after.map(|text| div().text_xs().text_color(p.faint).child(text)))
                    .child(buttons.pt_1())
                    .children(draft.map(|draft| self.draft(id, draft, course.hand_over(detour), p, cx))),
            )
            .into_any_element()
    }

    fn draft(&self, id: &Id, draft: &Draft, task: String, p: Palette, cx: &mut Context<Self>) -> Div {
        let example = &**id == EXAMPLE;
        let (send_id, sent) = (id.clone(), draft.text.clone());
        let (edit_id, edited) = (id.clone(), draft.text.clone());
        let split_id = id.clone();
        let buttons = h_flex()
            .flex_wrap()
            .gap_1p5()
            .child(
                Button::new("drift-send")
                    .xsmall()
                    .primary()
                    .label("Send to agent")
                    .on_click(cx.listener(move |this, _, _, cx| this.send(&send_id, sent.clone(), cx))),
            )
            .child(Button::new("drift-edit").xsmall().ghost().label("Edit first").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.draft = None;
                    this.state.update(cx, |state, cx| {
                        state.open(edit_id.clone(), cx);
                        cx.emit(Signal::Ask(edited.clone().into()));
                    });
                },
            )))
            .when(draft.split, |row| {
                row.child(
                    Button::new("drift-new")
                        .xsmall()
                        .outline()
                        .label("Start a session for it")
                        .tooltip("A new session in the same project looks at the finding. It uses the same model.")
                        .on_click(cx.listener(move |this, _, _, cx| this.split_off(&split_id, task.clone(), cx))),
                )
            });
        v_flex()
            .mt_1()
            .p_2()
            .gap_2()
            .rounded(px(7.))
            .border_1()
            .border_color(p.line_strong)
            .bg(p.bg)
            .child(div().text_xs().text_color(p.faint).child(if example {
                "Example of a suggested message"
            } else {
                "Suggested message"
            }))
            .child(div().text_xs().child(draft.text.clone()))
            .when(!example, |card| card.child(buttons))
    }

    fn empty(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        v_flex().size_full().items_center().justify_center().child(
            v_flex()
                .max_w(px(380.))
                .items_center()
                .gap_3()
                .text_center()
                .child(icon("compass").size(px(30.)).text_color(p.faint))
                .child(div().text_base().font_medium().child("No agent to follow yet"))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.muted)
                        .child("Once an agent works on something you asked for, its path shows here, with the distance from your words."),
                )
                .child(
                    Button::new("drift-example")
                        .small()
                        .outline()
                        .label("See an example")
                        .on_click(cx.listener(|this, _, _, cx| this.pick(EXAMPLE.into(), cx))),
                ),
        )
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown(cx).and_then(|id| self.path(&id));
        let count = shown.as_ref().map_or(0, |(course, _)| course.steps.len());
        let last = count.saturating_sub(1);
        match event.keystroke.key.as_str() {
            "left" | "right" if count > 0 => {
                let at = self.pinned.unwrap_or(last) as isize;
                let by = if event.keystroke.key == "left" { -1 } else { 1 };
                self.pinned = Some((at + by).clamp(0, last as isize) as usize);
                self.hover = None;
                cx.notify();
            }
            "up" => self.step_agent(-1, cx),
            "down" => self.step_agent(1, cx),
            "space" => self.play(count, cx),
            "escape" if self.pinned.is_some() || self.draft.is_some() => {
                self.pinned = None;
                self.draft = None;
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str())
}

fn row(
    id: gpui_kit::ElementId,
    name: &str,
    color: Hsla,
    text: String,
    note: Option<String>,
    hint: String,
    p: Palette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .items_start()
        .gap_2()
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
        .child(div().flex_none().pt(px(3.)).child(icon(name).size(px(14.)).text_color(color)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(text))
                .children(note.map(|note| div().text_xs().text_color(p.muted).child(note))),
        )
}

/// Folder names around the rim. Two folders with the same name keep the one above them too.
fn rim(chart: &Chart, frame: Frame, p: Palette) -> Vec<Stateful<Div>> {
    let last = |folder: &str| folder.rsplit('/').next().unwrap_or(folder).to_owned();
    let names: Vec<String> = chart.sectors.iter().map(|sector| last(&sector.folder)).collect();
    chart
        .sectors
        .iter()
        .enumerate()
        .map(|(ix, sector)| {
            let twin = names.iter().filter(|name| **name == names[ix]).count() > 1;
            let name = match sector.folder.rsplit_once('/') {
                _ if sector.folder.is_empty() => "root".to_owned(),
                Some((above, own)) if twin => format!("{}/{own}", last(above)),
                _ => names[ix].clone(),
            };
            let (dx, dy) = (sector.middle.sin(), -sector.middle.cos());
            let (x, y) = (frame.x + dx * (frame.radius + 9.0), frame.y + dy * (frame.radius + 9.0));
            let hint = folder_name(&sector.folder);
            let label = div()
                .id(("drift-folder", ix))
                .absolute()
                .top(px(y - 8.0 + dy * 7.0))
                .w(px(74.))
                .truncate()
                .text_xs()
                .text_color(p.muted)
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .child(name);
            if dx > 0.35 {
                label.left(px(x))
            } else if dx < -0.35 {
                label.left(px(x - 74.0)).text_right()
            } else {
                label.left(px(x - 37.0)).text_center()
            }
        })
        .collect()
}

fn rings(frame: Frame, p: Palette) -> Vec<Div> {
    [("Asked", 0.34), ("Near", 0.62), ("Far", 0.88)]
        .into_iter()
        .map(|(name, share)| {
            div()
                .absolute()
                .left(px(frame.x - 20.0))
                .top(px(frame.y - frame.radius * share + 2.0))
                .w(px(40.))
                .text_center()
                .text_size(px(10.))
                .text_color(p.faint)
                .child(name)
        })
        .collect()
}

fn legend(course: &Course, p: Palette) -> Div {
    let kinds = [
        (ToolKind::Edit, "Change"),
        (ToolKind::Read, "Read"),
        (ToolKind::Search, "Search"),
        (ToolKind::Shell, "Command"),
        (ToolKind::Agent, "Subagent"),
        (ToolKind::Web, "Web"),
    ];
    let used = |kind: ToolKind| course.steps.iter().any(|step: &Step| step.kind == kind && !step.is_neutral());
    h_flex().flex_wrap().gap_3().px_3().pt_2().children(kinds.into_iter().filter(|(kind, _)| used(*kind)).map(
        |(kind, name)| {
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(p.muted)
                .child(div().size(px(if kind == ToolKind::Edit { 9. } else { 7. })).rounded_full().bg(p.tool(kind)))
                .child(name)
        },
    ))
}

impl Render for Compass {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let shown = self.shown(cx);
        let path = shown.as_ref().and_then(|id| self.path(id));
        let (known, this) = (self.size.clone(), cx.entity());
        let measure = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let mut width = f32::from(self.size.get().size.width);
        if width < 1.0 {
            width = f32::from(window.viewport_size().width) - 700.0;
        }
        let narrow = width < NARROW;
        let body = match (&shown, path) {
            (Some(id), Some((course, chart))) => {
                let sea = v_flex()
                    .min_w_0()
                    .child(legend(&course, p))
                    .child(div().flex_1().min_h_0().child(self.sea(&course, &chart, p, cx)))
                    .child(self.caption(&course, p))
                    .child(self.bars(&course, p, cx));
                let details = self.details(id, &course, p, cx);
                if narrow {
                    v_flex()
                        .id("drift-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .border_t_1()
                        .border_color(p.line)
                        .child(sea.flex_none().h(px(390.)))
                        .child(details.flex_none().border_t_1().border_color(p.line))
                        .into_any_element()
                } else {
                    let side = SIDE.max(width * 0.36).min(400.0);
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_stretch()
                        .border_t_1()
                        .border_color(p.line)
                        .child(sea.flex_1().h_full())
                        .child(
                            v_flex()
                                .id("drift-details")
                                .w(px(side))
                                .flex_none()
                                .h_full()
                                .overflow_y_scroll()
                                .border_l_1()
                                .border_color(p.line)
                                .child(details),
                        )
                        .into_any_element()
                }
            }
            _ => self.empty(p, cx).into_any_element(),
        };
        let course = shown.as_ref().and_then(|id| self.path(id)).map(|(course, _)| course);
        v_flex()
            .id("drift")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key))
            .child(measure)
            .child(self.title_row(course.as_deref(), p, cx))
            .when(!self.order.is_empty() || shown.is_some(), |panel| panel.child(self.chips(shown.as_ref(), p, cx)))
            .child(body)
    }
}
