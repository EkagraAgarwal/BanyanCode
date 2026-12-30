//! "Said and did": what agents claim, held against what the log shows.

use std::sync::Arc;

use banyan_client::insight::case::Case;
use banyan_client::insight::receipts::{self as logic, Ask, Check, Claim, Evidence, Report, Topic, Trace, Verdict};
use banyan_client::{Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FontWeight, Hsla, Role, SharedString, Stateful, Subscription, Task,
    Window, div, px,
};

use super::kit;
use super::study::{Archive, Study};
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::words;

/// Rows shown before "Show more".
const FIRST: usize = 30;
/// Sessions looked at together.
const RECENT: usize = 40;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Receipts::new(state, cx)).into()
}

struct Answer {
    report: Report,
    /// When the session began, for "4m 05s in".
    began: Millis,
}

/// One session in the list of recent ones.
struct Past {
    id: Id,
    title: SharedString,
    counts: [usize; 5],
    loose: usize,
    steps: usize,
}

/// How often the claims of one model held up.
struct Model {
    name: SharedString,
    held: usize,
    claims: usize,
}

#[derive(Default)]
struct Overview {
    sessions: Vec<Past>,
    models: Vec<Model>,
    /// Sessions without a single step in their log.
    silent: usize,
}

struct Receipts {
    state: Entity<AppState>,
    study: Entity<Study<Answer>>,
    archive: Entity<Archive>,
    /// Looks at recent sessions instead of the open one.
    recent: bool,
    overview: Option<Arc<Overview>>,
    tally: Option<Task<()>>,
    only: Option<Verdict>,
    shown: usize,
    /// Lists the sentences that could not be checked.
    unchecked: bool,
    /// The list a step was opened from stays while the window stands at that step, so that
    /// following a claim back to its evidence does not take the claim away.
    held: Option<(Id, Millis, Arc<Answer>)>,
    _subscriptions: Vec<Subscription>,
}

impl Receipts {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let study = Study::new(state.clone(), cx, |case, _| {
            let began = case.span().map_or(0.0, |(from, _)| from);
            Answer { report: logic::report(&case), began }
        });
        let archive = Archive::shared(&state, cx);
        let subscriptions = vec![
            cx.observe(&study, |_, _, cx| cx.notify()),
            cx.observe(&archive, |this, _, cx| this.tally_up(cx)),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => {
                    (this.held, this.only, this.shown) = (None, None, FIRST);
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
            only: None,
            shown: FIRST,
            unchecked: false,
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
            let overview = cx.background_executor().spawn(async move { overview(&cases) }).await;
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
}

fn overview(cases: &[Arc<Case>]) -> Overview {
    let mut all = Overview::default();
    for case in cases {
        let Some(root) = case.root() else { continue };
        let report = logic::report(case);
        if report.steps == 0 {
            all.silent += 1;
            continue;
        }
        for claim in &report.claims {
            let name = if claim.model.is_empty() { "Unknown model" } else { &claim.model };
            let ix = all.models.iter().position(|model| model.name == name).unwrap_or_else(|| {
                all.models.push(Model { name: name.to_owned().into(), held: 0, claims: 0 });
                all.models.len() - 1
            });
            all.models[ix].claims += 1;
            all.models[ix].held += usize::from(claim.verdict == Verdict::Backed);
        }
        all.sessions.push(Past {
            id: root.info.id.clone(),
            title: root.title().to_owned().into(),
            counts: Verdict::ALL.map(|verdict| report.count(verdict)),
            loose: report.loose().count(),
            steps: report.steps,
        });
    }
    all.models.sort_by_key(|model| std::cmp::Reverse(model.claims));
    // Contradictions first, then stale and unseen claims. Ties stay newest first.
    all.sessions.sort_by_key(|past| std::cmp::Reverse((past.counts[0], past.counts[1], past.counts[2] + past.loose)));
    all
}

fn tone(verdict: Verdict, p: Palette) -> Hsla {
    match verdict {
        Verdict::Contradicted => p.coral,
        Verdict::OutOfDate => p.amber,
        Verdict::NoEvidence => p.sky,
        Verdict::InPart => p.moss,
        Verdict::Backed => p.leaf,
    }
}

fn meaning(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Contradicted => "The last check before the claim says otherwise",
        Verdict::OutOfDate => "True when it was checked, but files changed after that",
        Verdict::NoEvidence => "It may be true. The log just does not show it",
        Verdict::InPart => "The log backs less than what was said",
        Verdict::Backed => "The log shows it",
    }
}

fn topic_name(topic: Topic) -> &'static str {
    match topic {
        Topic::Check(Check::Tests) => "Tests",
        Topic::Check(Check::Types) => "Type check",
        Topic::Check(Check::Lint) => "Lint",
        Topic::Check(Check::Build) => "Build",
        Topic::Checks => "Checks",
        Topic::Change => "Change",
        Topic::Read => "Reading",
        Topic::Alone => "Nothing else",
        Topic::Figure => "Numbers",
        Topic::Behaviour => "Behaviour",
    }
}

fn trace_look(trace: Trace, p: Palette) -> (&'static str, Hsla) {
    match trace {
        Trace::Missing => ("No trace of this yet", p.coral),
        Trace::Failing => ("A check about it fails", p.amber),
        Trace::Partly => ("Done in part, it seems", p.amber),
        Trace::Mentioned => ("Only talked about", p.sky),
        Trace::Judge => ("For you to judge", p.muted),
        Trace::Found => ("Worked on", p.leaf),
    }
}

/// Two choices in one frame. The caller adds what a press does.
pub(super) fn switch_tab(id: &'static str, label: &'static str, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label)
        .aria_selected(active)
        .tab_index(0)
        .px_2()
        .h(px(24.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(p.corners.normal)
        .text_sm()
        .cursor_pointer()
        .text_color(if active { p.text } else { p.muted })
        .when(active, |tab| tab.bg(p.lifted))
        .hover(|tab| tab.text_color(p.text))
        .focus_visible(|tab| tab.bg(p.lifted).text_color(p.text))
        .child(label)
}

/// Says that the window stands at an earlier moment, with a way back.
pub(super) fn moment_bar(state: &Entity<AppState>, began: Millis, p: Palette, cx: &App) -> Option<Div> {
    let at = state.read(cx).playhead?;
    let state = state.clone();
    Some(
        h_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .text_sm()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("You are at {} of this session.", words::duration(at - began))),
            )
            .child(
                Button::new("insight-back-to-live")
                    .small()
                    .label("Back to live")
                    .on_click(move |_, _, cx| state.update(cx, |state, cx| state.seek(None, cx))),
            ),
    )
}

/// A step that backs something up: what ran, who ran it, when, and the lines that matter.
pub(super) fn step_row(id: SharedString, step: &Evidence, began: Millis, p: Palette, cx: &App) -> Stateful<Div> {
    let mono = cx.theme().mono_font_family.clone();
    let color = if step.failed { p.coral } else { p.tool(step.kind) };
    let when = words::duration(step.at - began);
    let shown = step.lines.len();
    kit::row(id, format!("Go to: {}", step.what), p)
        .min_w_0()
        .items_start()
        .flex_wrap()
        .gap_y_0()
        .child(div().pt(px(6.)).child(kit::dot(color)))
        .child(
            wide(v_flex())
                .flex_basis(px(150.))
                .child(div().truncate().text_sm().text_color(p.text).child(step.what.clone()))
                .when(shown > 0, |body| {
                    body.child(v_flex().min_w_0().font_family(mono).text_xs().children(step.lines.iter().map(|line| {
                        div().truncate().text_color(if step.failed { p.coral } else { p.muted }).child(line.clone())
                    })))
                }),
        )
        .child(div().flex_none().pt(px(2.)).text_xs().text_color(p.faint).child(if step.agent.is_empty() {
            when
        } else {
            format!("{} at {when}", step.agent)
        }))
}

/// The main column of a row. On a narrow stage what stands beside it moves below.
pub(super) fn wide(column: Div) -> Div {
    column.flex_grow(1.).flex_shrink(1.).flex_basis(px(210.)).min_w_0()
}

/// A sentence without Markdown marks.
fn plain(text: &str) -> String {
    text.replace('`', "")
}

impl Receipts {
    fn session(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let Some(answer) = self.answer(cx) else {
            let text = if self.state.read(cx).active.is_some() {
                "Reading the session."
            } else {
                "Open a session to hold what its agents said against what they did."
            };
            return kit::empty(text, p).into_any_element();
        };
        let report = &answer.report;
        if report.claims.is_empty() && report.asks.is_empty() {
            let text = if report.running {
                "The agents have not claimed anything yet. Claims show up here as they finish their answers."
            } else {
                "No agent said that something passed, was changed or was read, so there is nothing to check."
            };
            return kit::empty(text, p).into_any_element();
        }
        let page = v_flex()
            .gap_4()
            .children(moment_bar(&self.state, answer.began, p, cx))
            .child(self.summary(&answer, p, cx))
            .when(!report.claims.is_empty(), |page| page.child(self.claims(&answer, p, cx)))
            .when(!report.asks.is_empty(), |page| page.child(self.asks(&answer, p, cx)))
            .when(!report.unchecked.is_empty(), |page| page.child(self.unchecked(report, p, cx)));
        page.into_any_element()
    }

    fn summary(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> Div {
        let report = &answer.report;
        let (past, clicked) = self.past_clicked(cx);
        let shown_claim = |claim: &Claim| {
            !past.is_some_and(|past| claim.at > past)
                || clicked.as_ref().is_some_and(|(session, at)| session == &claim.session && *at == claim.at)
        };
        let total = report.claims.iter().filter(|claim| shown_claim(claim)).count();
        let flagged =
            report.claims.iter().filter(|claim| shown_claim(claim) && claim.verdict != Verdict::Backed).count();
        let head = match (total, flagged) {
            (0, _) => "No claims to check yet".to_owned(),
            (1, 0) => "The log backs the one claim made".to_owned(),
            (2, 0) => "The log backs both claims".to_owned(),
            (_, 0) => format!("The log backs all {total} claims"),
            (_, 1) => format!("1 of {total} claims needs a look"),
            _ => format!("{flagged} of {total} claims need a look"),
        };
        let mut note = match report.steps {
            0 => "This session's log holds no steps, so nothing said in it can be checked.".to_owned(),
            1 => "Held against 1 step in the log.".to_owned(),
            steps => format!("Held against {steps} steps in the log."),
        };
        if report.partial {
            note.push_str(" Older steps are not loaded, so evidence may be missing.");
        }
        if report.running {
            note.push_str(" Agents are still working, so this can change.");
        }
        let follow_up = report.follow_up();
        let state = self.state.clone();
        let button = Button::new("receipts-follow-up")
            .small()
            .when(follow_up.is_some(), |button| button.primary())
            .label("Write a follow-up")
            .tooltip(if follow_up.is_some() {
                "Puts what does not add up into the chat input. You can edit it before sending."
            } else {
                "Nothing to follow up on"
            })
            .disabled(follow_up.is_none())
            .on_click(move |_, _, cx| {
                let Some(text) = follow_up.clone() else { return };
                // It is written to the lead, so the chat goes back there and to the present first.
                state.update(cx, |state, cx| {
                    state.focus_on(None, cx);
                    state.seek(None, cx);
                    cx.emit(Signal::Ask(text.into()));
                });
            });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_start()
                    .child(
                        wide(v_flex())
                            .child(div().text_lg().font_weight(FontWeight::MEDIUM).child(head))
                            .child(kit::note(note, p)),
                    )
                    .child(div().flex_none().child(button)),
            )
            .when(total > 0, |page| {
                page.child(parts_bar(
                    &Verdict::ALL.map(|verdict| {
                        (
                            report.claims.iter().filter(|claim| shown_claim(claim) && claim.verdict == verdict).count(),
                            tone(verdict, p),
                        )
                    }),
                    p,
                ))
                .child(h_flex().flex_wrap().gap_1().children(Verdict::ALL.into_iter().filter_map(
                    |verdict| {
                        let count =
                            report.claims.iter().filter(|claim| shown_claim(claim) && claim.verdict == verdict).count();
                        (count > 0).then(|| {
                            let active = self.only == Some(verdict);
                            kit::row(
                                SharedString::from(format!("receipts-only-{verdict:?}")),
                                format!("Show only: {}", verdict.label()),
                                p,
                            )
                            .border_1()
                            .border_color(if active { p.line_strong } else { gpui_kit::transparent_black() })
                            .when(active, |chip| chip.bg(p.lifted))
                            .text_sm()
                            .child(kit::dot(tone(verdict, p)))
                            .child(div().text_color(if active { p.text } else { p.muted }).child(verdict.label()))
                            .child(div().font_weight(FontWeight::MEDIUM).child(count.to_string()))
                            .tooltip(move |window, cx| Tooltip::new(meaning(verdict)).build(window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.only = (this.only != Some(verdict)).then_some(verdict);
                                this.shown = FIRST;
                                cx.notify();
                            }))
                        })
                    },
                )))
            })
    }

    fn claims(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> Div {
        // One sentence can hold several claims. It is shown once, by its worst one.
        let mut groups: Vec<Vec<&Claim>> = Vec::new();
        for claim in &answer.report.claims {
            match groups.last_mut() {
                Some(group) if group[0].text == claim.text && group[0].session == claim.session => group.push(claim),
                _ => groups.push(vec![claim]),
            }
        }
        for group in &mut groups {
            group.sort_by_key(|claim| claim.verdict);
        }
        let (past, clicked) = self.past_clicked(cx);
        groups.retain(|group| {
            let first = group[0];
            let after = past.is_some_and(|past| first.at > past);
            let led = clicked.as_ref().is_some_and(|(session, at)| session == &first.session && *at == first.at);
            (!after || led) && self.only.is_none_or(|only| group.iter().any(|claim| claim.verdict == only))
        });
        groups.sort_by_key(|group| group[0].verdict);
        let left = groups.len().saturating_sub(self.shown);
        v_flex()
            .gap_1()
            .child(kit::title("What they said", p))
            .children(
                groups
                    .iter()
                    .take(self.shown)
                    .enumerate()
                    .map(|(ix, group)| self.claim(ix, group, answer.began, p, cx)),
            )
            .when(left > 0, |list| {
                list.child(
                    Button::new("receipts-more").small().label(format!("Show {} more", left.min(FIRST))).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.shown += FIRST;
                            cx.notify();
                        }),
                    ),
                )
            })
    }

    fn claim(&self, ix: usize, group: &[&Claim], began: Millis, p: Palette, cx: &mut Context<Self>) -> Div {
        let first = group[0];
        let (session, at) = (first.session.clone(), first.at);
        let (past, clicked) = self.past_clicked(cx);
        let led = clicked.as_ref().is_some_and(|(here, when)| here == &session && *when == at);
        let quote = plain(&first.text);
        // Two claims in one sentence often rest on the same step. It is listed once.
        let seen = |nth: usize, step: &Evidence| {
            let mut before = group[..nth].iter().flat_map(|claim| &claim.evidence);
            before.any(|known| known.at == step.at && known.what == step.what)
        };
        v_flex()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(p.line)
            .child(
                kit::row(SharedString::from(format!("claim-{ix}")), format!("Go to: {quote}"), p)
                    .items_start()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_0()
                    .child(wide(div()).text_sm().line_clamp(4).child(format!("\u{201c}{quote}\u{201d}")))
                    .child(div().flex_none().pt(px(2.)).text_xs().text_color(p.faint).child(format!(
                        "{} at {}",
                        first.agent,
                        words::duration(at - began)
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| this.follow(&session, at, cx))),
            )
            .children(group.iter().enumerate().map(|(nth, claim)| {
                let color = tone(claim.verdict, p);
                v_flex()
                    .ml_2()
                    .pl_2()
                    .border_l_2()
                    .border_color(color)
                    .child(
                        h_flex()
                            .flex_wrap()
                            .px_2()
                            .gap_x_2()
                            .items_start()
                            .text_sm()
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color)
                                    .child(claim.verdict.label()),
                            )
                            .child(wide(div()).text_color(p.muted).child(claim.why.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .pt(px(2.))
                                    .text_color(p.faint)
                                    .child(topic_name(claim.topic)),
                            ),
                    )
                    .children(
                        claim
                            .evidence
                            .iter()
                            .enumerate()
                            .filter(|(_, evidence)| {
                                !seen(nth, evidence) && (!past.is_some_and(|past| evidence.at > past) || led)
                            })
                            .map(|(step, evidence)| {
                                self.step(format!("claim-{ix}-{nth}-{step}"), evidence, began, p, cx)
                            }),
                    )
            }))
    }

    fn step(&self, id: String, step: &Evidence, began: Millis, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let (session, at) = (step.session.clone(), step.at);
        step_row(id.into(), step, began, p, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.follow(&session, at, cx)))
    }

    fn asks(&self, answer: &Arc<Answer>, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut asks: Vec<&Ask> = answer.report.asks.iter().collect();
        let order = |trace: Trace| match trace {
            Trace::Missing => 0,
            Trace::Failing => 1,
            Trace::Partly => 2,
            Trace::Mentioned => 3,
            Trace::Judge => 4,
            Trace::Found => 5,
        };
        asks.sort_by_key(|ask| order(ask.trace));
        let (past, clicked) = self.past_clicked(cx);
        asks.retain(|ask| {
            !past.is_some_and(|past| ask.at > past)
                || clicked.as_ref().is_some_and(|(session, at)| session == &ask.session && *at == ask.at)
        });
        let loose = asks.iter().filter(|ask| !matches!(ask.trace, Trace::Found | Trace::Judge)).count();
        let head = match loose {
            0 => "Loose ends: none found".to_owned(),
            1 => "Loose ends: 1 of the things you asked for".to_owned(),
            count => format!("Loose ends: {count} of the things you asked for"),
        };
        v_flex()
            .gap_1()
            .child(kit::title(head, p))
            .child(kit::note(
                "A guess from the words you used and the steps that followed. Have a look before you rely on it.",
                p,
            ))
            .children(asks.into_iter().take(self.shown).enumerate().map(|(ix, ask)| {
                let (label, color) = trace_look(ask.trace, p);
                let (session, at) = (ask.session.clone(), ask.at);
                let led = clicked.as_ref().is_some_and(|(here, when)| here == &session && *when == at);
                v_flex()
                    .py_2()
                    .border_t_1()
                    .border_color(p.line)
                    .child(
                        kit::row(SharedString::from(format!("ask-{ix}")), format!("Go to: {}", ask.text), p)
                            .items_start()
                            .flex_wrap()
                            .gap_x_3()
                            .gap_y_0()
                            .child(
                                wide(v_flex())
                                    .child(div().text_sm().line_clamp(3).child(capital(&ask.text)))
                                    .child(div().text_sm().text_color(p.muted).child(ask.why.clone())),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(color)
                                    .child(kit::dot(color))
                                    .child(label),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.follow(&session, at, cx))),
                    )
                    .when(!ask.evidence.is_empty(), |row| {
                        row.child(
                            v_flex().ml_2().pl_2().border_l_2().border_color(p.line).children(
                                ask.evidence
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, evidence)| !past.is_some_and(|past| evidence.at > past) || led)
                                    .map(|(step, evidence)| {
                                        self.step(format!("ask-{ix}-{step}"), evidence, answer.began, p, cx)
                                    }),
                            ),
                        )
                    })
            }))
    }

    fn unchecked(&self, report: &Report, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = report.unchecked.len();
        let label = match count {
            1 => "1 more sentence speaks of a change but names nothing to look for".to_owned(),
            _ => format!("{count} more sentences speak of a change but name nothing to look for"),
        };
        v_flex()
            .gap_1()
            .child(
                kit::row("receipts-unchecked", label.clone(), p)
                    .child(div().flex_1().min_w_0().text_sm().text_color(p.muted).child(label))
                    .child(div().flex_none().text_sm().child(if self.unchecked { "Hide" } else { "Show" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.unchecked = !this.unchecked;
                        cx.notify();
                    })),
            )
            .when(self.unchecked, |list| {
                list.children(
                    report
                        .unchecked
                        .iter()
                        .take(FIRST)
                        .map(|text| div().px_2().text_sm().line_clamp(2).text_color(p.muted).child(plain(text))),
                )
            })
    }

    fn overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let archive = self.archive.read(cx);
        let (waiting, failed) = (archive.waiting, archive.failed);
        let Some(all) = self.overview.clone() else {
            return kit::empty("Reading recent sessions.", p).into_any_element();
        };
        if all.sessions.is_empty() && waiting == 0 {
            return kit::empty("No recent session has steps to check claims against.", p).into_any_element();
        }
        let mut note = format!("The {} most recent sessions with steps in their log.", all.sessions.len());
        if waiting > 0 {
            note.push_str(&format!(" {waiting} more are loading."));
        }
        if failed > 0 {
            note.push_str(&format!(" {failed} could not be read."));
        }
        if all.silent > 0 {
            note.push_str(&format!(" {} without any step are left out.", all.silent));
        }
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(kit::title("How often each model's claims held up", p))
                    .child(kit::note("Claims the log backs in full, out of all that could be recognised. A few claims say little about a model.", p))
                    .children(all.models.iter().take(8).map(|model| {
                        let share = model.held as f32 / model.claims.max(1) as f32;
                        h_flex()
                            .py_1()
                            .gap_3()
                            .text_sm()
                            .child(div().w(px(170.)).flex_shrink(1.).min_w(px(80.)).truncate().child(model.name.clone()))
                            .child(div().flex_1().min_w(px(30.)).child(kit::bar(share, p.leaf, p)))
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(p.muted)
                                    .child(format!("{} of {}", model.held, model.claims)),
                            )
                    })),
            )
            .child(
                v_flex().gap_1().child(kit::title("Sessions", p)).child(kit::note(note, p)).children(
                    all.sessions.iter().enumerate().map(|(ix, past)| {
                        let id = past.id.clone();
                        kit::row(SharedString::from(format!("past-{ix}")), format!("Open {}", past.title), p)
                            .py_2()
                            .gap_3()
                            .child(
                                wide(v_flex()).child(div().truncate().text_sm().child(past.title.clone())).child(
                                    div().truncate().text_xs().text_color(p.muted).child(past_line(past)),
                                ),
                            )
                            .child(
                                div().w(px(120.)).flex_shrink(1.).min_w(px(50.)).child(parts_bar(
                                    &[0, 1, 2, 3, 4].map(|ix| (past.counts[ix], tone(Verdict::ALL[ix], p))),
                                    p,
                                )),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.recent = false;
                                kit::go_to(&this.state, &id, &id, None, cx);
                                cx.notify();
                            }))
                    }),
                ),
            )
            .into_any_element()
    }
}

/// "2 contradicted, 1 loose end".
fn past_line(past: &Past) -> String {
    let mut parts = Vec::new();
    for (count, name) in past.counts.iter().zip(["contradicted", "out of date", "without evidence", "backed in part"]) {
        if *count > 0 {
            parts.push(format!("{count} {name}"));
        }
    }
    match past.loose {
        0 => {}
        1 => parts.push("1 loose end".into()),
        count => parts.push(format!("{count} loose ends")),
    }
    if !parts.is_empty() {
        return parts.join(", ");
    }
    match past.counts[4] {
        0 => format!("No claims in {} steps", past.steps),
        1 => "The one claim is backed".into(),
        count => format!("All {count} claims backed"),
    }
}

/// Parts of a sentence start in lower case.
fn capital(text: &str) -> String {
    let text = plain(text);
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// How a total splits, as one flat bar.
fn parts_bar(parts: &[(usize, Hsla)], p: Palette) -> Div {
    let total: usize = parts.iter().map(|(count, _)| count).sum();
    h_flex()
        .h(px(6.))
        .w_full()
        .gap(px(2.))
        .rounded(p.corners.small)
        .overflow_hidden()
        .when(total == 0, |bar| bar.bg(p.lifted))
        .children(
            parts
                .iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, color)| div().h_full().bg(*color).flex_basis(px(0.)).flex_grow(*count as f32)),
        )
}

impl Render for Receipts {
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
                        switch_tab("receipts-session", "This session", !self.recent, p)
                            .on_click(cx.listener(|this, _, _, cx| this.look_at(false, cx))),
                    )
                    .child(
                        switch_tab("receipts-recent", "Recent sessions", self.recent, p)
                            .on_click(cx.listener(|this, _, _, cx| this.look_at(true, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(kit::page("receipts").child(body)))
    }
}
