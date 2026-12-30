//! "Lost time": steps that led nowhere, what they took, and what to write down to avoid them.

use std::collections::HashSet;
use std::sync::Arc;

use banyan_client::insight::case::Case;
use banyan_client::insight::receipts::Evidence;
use banyan_client::insight::waste::{self as logic, Finding, Habit, Kind, Report};
use banyan_client::{Id, Millis};
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardItem, Context, Div, Entity, FontWeight, Hsla, SharedString, Stateful,
    Subscription, Task, Window, div, px, relative,
};

use super::kit;
use super::receipts::{moment_bar, step_row, switch_tab, wide};
use super::study::{Archive, Study};
use crate::state::{self, AppState, Signal};
use crate::theme::Palette;
use crate::words;

/// Findings shown per kind before "Show more", and steps shown per finding.
const FIRST: usize = 4;
const STEPS: usize = 4;
/// Sessions looked at together.
const RECENT: usize = 40;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Waste::new(state, cx)).into()
}

struct Answer {
    report: Report,
    began: Millis,
}

struct Past {
    id: Id,
    title: SharedString,
    time: Millis,
    cost: f64,
    total_time: Millis,
    total_cost: f64,
    /// Its dearest kind.
    most: Option<Kind>,
}

#[derive(Default)]
struct Overview {
    sessions: Vec<Past>,
    habits: Vec<Habit>,
    silent: usize,
}

struct Waste {
    state: Entity<AppState>,
    study: Entity<Study<Answer>>,
    archive: Entity<Archive>,
    recent: bool,
    overview: Option<Arc<Overview>>,
    tally: Option<Task<()>>,
    /// Kinds whose findings are all listed.
    open: HashSet<Kind>,
    /// What was copied last, so its button can say so.
    copied: Option<SharedString>,
    /// The list a step was opened from stays while the window stands at that step.
    held: Option<(Id, Millis, Arc<Answer>)>,
    _subscriptions: Vec<Subscription>,
}

impl Waste {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let study = Study::new(state.clone(), cx, |case, moment| {
            let began = case.span().map_or(0.0, |(from, _)| from);
            Answer { report: logic::report(&case, moment), began }
        });
        let archive = Archive::shared(&state, cx);
        let subscriptions = vec![
            cx.observe(&study, |_, _, cx| cx.notify()),
            cx.observe(&archive, |this, _, cx| this.tally_up(cx)),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => {
                    this.held = None;
                    this.open.clear();
                    cx.notify();
                }
                Signal::Playhead => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            state,
            study,
            archive,
            recent: false,
            overview: None,
            tally: None,
            open: HashSet::new(),
            copied: None,
            held: None,
            _subscriptions: subscriptions,
        }
    }

    fn look_at(&mut self, recent: bool, cx: &mut Context<Self>) {
        self.recent = recent;
        if recent {
            self.archive.update(cx, |archive, cx| archive.load(RECENT, cx));
            self.tally_up(cx);
        }
        cx.notify();
    }

    fn tally_up(&mut self, cx: &mut Context<Self>) {
        if !self.recent {
            return;
        }
        let cases = self.archive.read(cx).all();
        self.tally = Some(cx.spawn(async move |this, cx| {
            let now = state::now();
            let overview = cx.background_executor().spawn(async move { overview(&cases, now) }).await;
            this.update(cx, |this, cx| {
                this.overview = Some(Arc::new(overview));
                cx.notify();
            })
            .ok();
        }));
    }

    fn answer(&self, cx: &App) -> Option<Arc<Answer>> {
        let playhead = self.state.read(cx).playhead;
        match &self.held {
            Some((_, at, answer)) if playhead == Some(*at) => Some(answer.clone()),
            _ => self.study.read(cx).answer.clone(),
        }
    }

    /// The moment being looked at, and the item that led there if this page led there.
    fn past_clicked(&self, cx: &App) -> (Option<Millis>, Option<(Id, Millis)>) {
        let playhead = self.state.read(cx).playhead;
        match &self.held {
            Some((session, at, _)) if playhead == Some(*at) => (playhead, Some((session.clone(), *at))),
            _ => (playhead, None),
        }
    }

    fn follow(&mut self, session: &Id, at: Millis, cx: &mut Context<Self>) {
        self.held = self.answer(cx).map(|answer| (session.clone(), at, answer));
        let root = self.state.read(cx).active.clone().unwrap_or_else(|| session.clone());
        kit::go_to(&self.state, &root, session, Some(at), cx);
    }

    fn copy_button(&self, id: &str, label: &'static str, text: String, cx: &mut Context<Self>) -> Button {
        let id = SharedString::from(id.to_owned());
        let done = self.copied.as_ref() == Some(&id);
        Button::new(id.clone()).small().label(if done { "Copied" } else { label }).on_click(cx.listener(
            move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                this.copied = Some(id.clone());
                cx.notify();
            },
        ))
    }
}

fn overview(cases: &[Arc<Case>], now: Millis) -> Overview {
    let mut all = Overview::default();
    let mut reports = Vec::new();
    for case in cases {
        let Some(root) = case.root() else { continue };
        let report = logic::report(case, now);
        if report.steps == 0 {
            all.silent += 1;
            continue;
        }
        all.sessions.push(Past {
            id: root.info.id.clone(),
            title: root.title().to_owned().into(),
            time: report.time,
            cost: report.cost,
            total_time: report.total_time,
            total_cost: report.total_cost,
            most: report.findings.first().map(|finding| finding.kind),
        });
        reports.push(report);
    }
    all.habits = logic::habits(&reports);
    let share = |past: &Past| past.time / past.total_time.max(1.0);
    all.sessions.sort_by(|a, b| share(b).total_cmp(&share(a)));
    all
}

fn tone(kind: Kind, p: Palette) -> Hsla {
    match kind {
        Kind::SameFailure | Kind::BadInput | Kind::Provider => p.coral,
        Kind::Rework => p.leaf,
        Kind::Reread | Kind::ReadByMany => p.sky,
        Kind::UnusedAgent => p.violet,
        Kind::Waiting => p.faint,
        Kind::Bulky => p.bark,
        Kind::Unfinished => p.amber,
    }
}

/// "about 32s and $0.01". A finding with neither is only worth knowing.
fn amount(time: Millis, cost: f64) -> String {
    let long = time >= 500.0;
    match (long, cost > 0.0) {
        (true, true) => format!("about {} and {}", spell(time), rough(cost)),
        (true, false) => format!("about {}", spell(time)),
        (false, true) if cost < 0.01 => rough(cost),
        (false, true) => format!("about {}", rough(cost)),
        (false, false) => "not counted".into(),
    }
}

/// An estimate is not good to a hundredth of a cent.
fn rough(cost: f64) -> String {
    if cost > 0.0 && cost < 0.01 { "under $0.01".into() } else { kit::money(cost) }
}

/// Rounds up to a full second, so that a short stretch never reads as nothing.
fn spell(time: Millis) -> String {
    words::duration((time / 1_000.0).ceil() * 1_000.0)
}

/// Lost and total, side by side with a bar.
fn measure(name: &'static str, share: f64, text: String, p: Palette) -> Div {
    h_flex()
        .flex_wrap()
        .gap_x_3()
        .text_sm()
        .child(div().w(px(48.)).flex_none().text_color(p.muted).child(name))
        .child(div().flex_1().min_w(px(80.)).child(kit::bar(share as f32, p.amber, p)))
        .child(div().flex_none().min_w(px(128.)).text_right().child(text))
}

impl Waste {
    fn session(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let Some(answer) = self.answer(cx) else {
            let text = if self.state.read(cx).active.is_some() {
                "Reading the session."
            } else {
                "Open a session to see which of its steps led nowhere."
            };
            return kit::empty(text, p).into_any_element();
        };
        let report = &answer.report;
        if report.steps == 0 {
            let text = if report.running {
                "No step has finished yet. Lost time shows up here as the agents work."
            } else {
                "This session's log holds no steps, so there is nothing to look through."
            };
            return kit::empty(text, p).into_any_element();
        }
        let (past, clicked) = self.past_clicked(cx);
        let mut groups: Vec<(Kind, Vec<(usize, &Finding)>)> = Vec::new();
        for (ix, finding) in report.findings.iter().enumerate() {
            // A finding after the moment being looked at does not show, unless it holds the clicked step.
            let led = clicked.as_ref().is_some_and(|(session, at)| {
                finding.evidence.iter().any(|step| &step.session == session && step.at == *at)
            });
            if !led && past.is_some_and(|past| finding.evidence.iter().all(|step| step.at > past)) {
                continue;
            }
            match groups.iter_mut().find(|(kind, _)| *kind == finding.kind) {
                Some((_, group)) => group.push((ix, finding)),
                None => groups.push((finding.kind, vec![(ix, finding)])),
            }
        }
        v_flex()
            .gap_4()
            .children(moment_bar(&self.state, answer.began, p, cx))
            .child(self.summary(&answer, p, cx))
            .children(groups.into_iter().map(|(kind, group)| self.group(kind, &group, answer.began, p, cx)))
            .into_any_element()
    }

    fn summary(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> Div {
        let report = &answer.report;
        let whole = format!("{} and {}", words::duration(report.total_time), kit::money(report.total_cost));
        let head = if report.findings.is_empty() {
            format!("Nothing stands out in {whole}")
        } else if report.time < 500.0 && report.cost <= 0.0 {
            "Nothing that can be counted, but one thing to know".to_owned()
        } else {
            let lost = amount(report.time, report.cost);
            format!("About {} of {whole}", lost.trim_start_matches("about "))
        };
        let mut note = "Estimates. The calls of a message share its cost evenly. Time is time on the clock, even where another agent worked beside it. Nothing is counted twice.".to_owned();
        if report.partial {
            note.push_str(" Older steps are not loaded, so there may be more.");
        }
        let share = |part: f64, whole: f64| if whole > 0.0 { part / whole } else { 0.0 };
        let of = |lost: String, whole: String| format!("{lost} of {whole}");
        v_flex()
            .gap_3()
            .child(
                v_flex().child(div().text_lg().font_weight(FontWeight::MEDIUM).child(head)).child(kit::note(note, p)),
            )
            .when(!report.findings.is_empty(), |page| {
                page.child(
                    v_flex()
                        .gap_1()
                        .child(measure(
                            "Time",
                            share(report.time, report.total_time),
                            of(spell(report.time), words::duration(report.total_time)),
                            p,
                        ))
                        .child(measure(
                            "Money",
                            share(report.cost, report.total_cost),
                            of(rough(report.cost), kit::money(report.total_cost)),
                            p,
                        )),
                )
                .when(!report.strip.is_empty(), |page| page.child(self.strip(answer, p, cx)))
            })
    }

    /// The whole session as one line, with the lost stretches in the colour of their kind.
    fn strip(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> Div {
        let report = &answer.report;
        let (past, clicked) = self.past_clicked(cx);
        v_flex()
            .gap_1()
            .child(
                div().relative().h(px(22.)).w_full().rounded(p.corners.normal).overflow_hidden().bg(p.lifted).children(
                    report.strip.iter().enumerate().filter_map(|(nth, &(from, to, ix))| {
                        let finding = report.findings.get(ix)?;
                        let led = clicked.as_ref().is_some_and(|(session, at)| {
                            finding.evidence.iter().any(|step| &step.session == session && step.at == *at)
                        });
                        if !led && past.is_some_and(|past| finding.evidence.iter().all(|step| step.at > past)) {
                            return None;
                        }
                        let color = tone(finding.kind, p);
                        let step = finding.evidence.last()?;
                        let (session, at) = (step.session.clone(), step.at);
                        let tip = SharedString::from(format!("{}: {}", finding.kind.label(), finding.text));
                        Some(
                            div()
                                .id(("waste-strip", nth))
                                .role(gpui_kit::Role::Button)
                                .aria_label(tip.clone())
                                .tab_index(0)
                                .focus_visible(|part| part.bg(p.text))
                                .absolute()
                                .top_0()
                                .h_full()
                                .left(relative(from))
                                .w(relative(to - from))
                                .min_w(px(2.))
                                .bg(color)
                                .cursor_pointer()
                                .hover(|part| part.bg(p.text))
                                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| this.follow(&session, at, cx))),
                        )
                    }),
                ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .text_xs()
                    .text_color(p.faint)
                    .child("Start")
                    .child("Coloured: lost")
                    .child(if report.running { "Now" } else { "End" }),
            )
    }

    fn group(&self, kind: Kind, group: &[(usize, &Finding)], began: Millis, p: Palette, cx: &mut Context<Self>) -> Div {
        let color = tone(kind, p);
        let time: Millis = group.iter().map(|(_, finding)| finding.time).sum();
        let cost: f64 = group.iter().map(|(_, finding)| finding.cost).sum();
        let shown = if self.open.contains(&kind) { group.len() } else { FIRST.min(group.len()) };
        v_flex()
            .pt_3()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .child(kit::dot(color))
                    .child(wide(div()).text_sm().font_weight(FontWeight::MEDIUM).child(kind.label()))
                    .child(div().flex_none().text_sm().child(amount(time, cost))),
            )
            .children(
                group[..shown]
                    .iter()
                    .map(|(ix, finding)| self.finding(*ix, finding, group.len() > 1, color, began, p, cx)),
            )
            .when(shown < group.len(), |list| {
                list.child(
                    div().child(
                        Button::new(SharedString::from(format!("waste-more-{kind:?}")))
                            .small()
                            .label(format!("Show {} more", group.len() - shown))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open.insert(kind);
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(self.advice(kind, p, cx))
    }

    #[allow(clippy::too_many_arguments)]
    fn finding(
        &self,
        ix: usize,
        finding: &Finding,
        several: bool,
        color: Hsla,
        began: Millis,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let more = finding.evidence.len().saturating_sub(STEPS);
        let (past, clicked) = self.past_clicked(cx);
        let led = clicked.as_ref().is_some_and(|(session, at)| {
            finding.evidence.iter().any(|step| &step.session == session && step.at == *at)
        });
        v_flex()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x_3()
                    .text_sm()
                    .child(wide(div()).line_clamp(4).child(finding.text.clone()))
                    .when(several, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .pt(px(2.))
                                .text_color(p.faint)
                                .child(amount(finding.time, finding.cost)),
                        )
                    }),
            )
            .child(
                v_flex()
                    .mt_1()
                    .pl_2()
                    .border_l_2()
                    .border_color(color)
                    .children(
                        finding
                            .evidence
                            .iter()
                            .enumerate()
                            .filter(|(_, evidence)| !past.is_some_and(|past| evidence.at > past) || led)
                            .take(STEPS)
                            .map(|(step, evidence)| self.step(format!("waste-{ix}-{step}"), evidence, began, p, cx)),
                    )
                    .when(more > 0, |list| {
                        list.child(div().px_2().text_xs().text_color(p.faint).child(format!("{more} more like these")))
                    }),
            )
    }

    fn step(&self, id: String, step: &Evidence, began: Millis, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let (session, at) = (step.session.clone(), step.at);
        step_row(id.into(), step, began, p, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.follow(&session, at, cx)))
    }

    /// What could go into AGENTS.md, ready to copy.
    fn advice(&self, kind: Kind, p: Palette, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_x_3()
            .gap_y_1()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .text_sm()
            .child(wide(div()).text_color(p.muted).child(format!("For AGENTS.md: {}", kind.advice())))
            .child(div().flex_none().child(self.copy_button(
                &format!("waste-copy-{kind:?}"),
                "Copy",
                format!("- {}\n", kind.advice()),
                cx,
            )))
    }

    fn overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let archive = self.archive.read(cx);
        let (waiting, failed) = (archive.waiting, archive.failed);
        let Some(all) = self.overview.clone() else {
            return kit::empty("Reading recent sessions.", p).into_any_element();
        };
        if all.sessions.is_empty() && waiting == 0 {
            return kit::empty("No recent session has steps to look through.", p).into_any_element();
        }
        let sum = |of: fn(&Past) -> f64| all.sessions.iter().map(of).sum::<f64>();
        let (time, cost) = (sum(|past| past.time), sum(|past| past.cost));
        let whole =
            format!("{} and {}", words::duration(sum(|past| past.total_time)), kit::money(sum(|past| past.total_cost)));
        let count = all.sessions.len();
        let mut note = format!("Estimated over the {count} most recent sessions with steps in their log.");
        if waiting > 0 {
            note.push_str(&format!(" {waiting} more are loading."));
        }
        if failed > 0 {
            note.push_str(&format!(" {failed} could not be read."));
        }
        if all.silent > 0 {
            note.push_str(&format!(" {} without any step are left out.", all.silent));
        }
        // What happened once may be chance. A rule is worth writing for what comes back.
        let mut habits: Vec<Kind> =
            all.habits.iter().filter(|habit| habit.sessions > 1).map(|habit| habit.kind).collect();
        if habits.is_empty() {
            habits = all.habits.iter().map(|habit| habit.kind).collect();
        }
        let head = if all.habits.is_empty() {
            format!("Nothing stands out in {whole}")
        } else {
            format!("About {} and {} of {whole}", spell(time), rough(cost))
        };
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .child(
                        wide(v_flex())
                            .child(div().text_lg().font_weight(FontWeight::MEDIUM).child(head))
                            .child(kit::note(note, p)),
                    )
                    .when(!habits.is_empty(), |row| {
                        row.child(
                            div().flex_none().child(
                                self.copy_button("waste-rules", "Copy rules for AGENTS.md", logic::rules(&habits), cx)
                                    .tooltip("One line for each kind that came back in more than one session"),
                            ),
                        )
                    }),
            )
            .when(!all.habits.is_empty(), |page| {
                page.child(v_flex().gap_1().child(kit::title("What comes back most", p)).children(
                    all.habits.iter().map(|habit| {
                        h_flex()
                            .py_2()
                            .gap_x_3()
                            .items_start()
                            .border_t_1()
                            .border_color(p.line)
                            .text_sm()
                            .child(div().pt(px(6.)).child(kit::dot(tone(habit.kind, p))))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .gap_x_3()
                                            .child(
                                                wide(div()).font_weight(FontWeight::MEDIUM).child(habit.kind.label()),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .child(format!("{} of {count} sessions", habit.sessions)),
                                            )
                                            .child(
                                                div()
                                                    .w(px(150.))
                                                    .flex_none()
                                                    .text_color(p.muted)
                                                    .child(amount(habit.time, habit.cost)),
                                            ),
                                    )
                                    .child(div().text_color(p.muted).child(habit.kind.advice())),
                            )
                    }),
                ))
            })
            .child(v_flex().gap_1().child(kit::title("Sessions", p)).children(all.sessions.iter().enumerate().map(
                |(ix, past)| {
                    let id = past.id.clone();
                    let share = past.time / past.total_time.max(1.0);
                    let line = match past.most {
                        Some(kind) => format!(
                            "{} of {}, mostly: {}",
                            amount(past.time, past.cost),
                            words::duration(past.total_time),
                            kind.label().to_lowercase()
                        ),
                        None => format!("Nothing stands out in {}", words::duration(past.total_time)),
                    };
                    kit::row(SharedString::from(format!("waste-past-{ix}")), format!("Open {}", past.title), p)
                        .py_2()
                        .gap_3()
                        .child(
                            wide(v_flex())
                                .child(div().truncate().text_sm().child(past.title.clone()))
                                .child(div().truncate().text_xs().text_color(p.muted).child(line)),
                        )
                        .child(div().w(px(120.)).flex_shrink(1.).min_w(px(50.)).child(kit::bar(
                            share as f32,
                            p.amber,
                            p,
                        )))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.recent = false;
                            kit::go_to(&this.state, &id, &id, None, cx);
                            cx.notify();
                        }))
                },
            )))
            .into_any_element()
    }
}

impl Render for Waste {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = if self.recent { self.overview(cx) } else { self.session(cx) };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .pt_2()
                    .gap_1()
                    .child(
                        switch_tab("waste-session", "This session", !self.recent, p)
                            .on_click(cx.listener(|this, _, _, cx| this.look_at(false, cx))),
                    )
                    .child(
                        switch_tab("waste-recent", "Recent sessions", self.recent, p)
                            .on_click(cx.listener(|this, _, _, cx| this.look_at(true, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(kit::page("waste").child(body)))
    }
}
