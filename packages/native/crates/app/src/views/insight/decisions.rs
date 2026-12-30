//! The forks in the road: what the agents chose, what they turned down, and what they assumed.

use std::sync::Arc;

use banyan_client::Millis;
use banyan_client::insight::decisions::{Assumption, Backing, Decision, Decisions, Kind, decisions, heading, markdown};
use banyan_client::insight::why::{Spot, Verdict};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardItem, Context, Div, Entity, FontWeight, Hsla, Role, SharedString, Stateful,
    Subscription, Window, canvas, div, px,
};

use super::kit;
use super::study::Study;
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::words;

/// From this width on the assumptions stand beside the decisions.
const BESIDE: f32 = 860.0;
/// Below this width labels go above their text.
const TIGHT: f32 = 420.0;
const LABEL: f32 = 84.0;
/// Cards shown before "Show more", and how many each press adds.
const PAGE: usize = 25;
const FILES: usize = 4;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Forks::new(state, cx)).into()
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Decisions,
    Assumptions,
}

struct Forks {
    state: Entity<AppState>,
    study: Entity<Study<Decisions>>,
    tab: Tab,
    /// Only this agent's.
    agent: Option<usize>,
    /// Kept while the window is at a moment this page led to, so the page does not empty itself.
    held: Option<(Arc<Decisions>, Millis, Spot)>,
    /// Cards shown of decisions and of assumptions.
    shown: (usize, usize),
    width: f32,
    copied: bool,
    _subscriptions: Vec<Subscription>,
}

/// What every card needs to draw itself.
struct Page {
    found: Arc<Decisions>,
    past: Option<Millis>,
    clicked: Option<Spot>,
    p: Palette,
    tight: bool,
}

impl Page {
    fn name(&self, agent: usize) -> SharedString {
        self.found.agents.get(agent).map_or("An agent".into(), |agent| agent.name.clone().into())
    }

    fn since(&self, at: Millis) -> String {
        format!("{} in", words::duration(at - self.found.start))
    }

    fn later(&self, at: Millis) -> bool {
        self.past.is_some_and(|past| at > past)
    }

    /// After the moment being looked at, and not the item that led there.
    fn hidden(&self, spot: &Spot) -> bool {
        self.later(spot.at) && self.clicked.as_ref() != Some(spot)
    }

    /// Whether the card `spot` belongs to is the one the user just clicked.
    fn is_clicked(&self, spot: &Spot) -> bool {
        self.clicked.as_ref() == Some(spot)
    }

    /// A label and its text, in two columns that line up down the page.
    fn line(&self, label: &'static str, text: impl Into<SharedString>, tone: Hsla) -> Div {
        let label = div().flex_none().text_xs().text_color(self.p.faint).child(label);
        let text = div().min_w_0().text_sm().text_color(tone).child(text.into());
        match self.tight {
            true => v_flex().child(label).child(text),
            false => h_flex().items_start().gap_2().child(label.w(px(LABEL)).pt(px(2.))).child(text.flex_1()),
        }
    }
}

impl Forks {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let study = Study::new(state.clone(), cx, |case, _| decisions(&case));
        let subscriptions = vec![
            cx.observe(&study, |this, _, cx| {
                this.copied = false;
                cx.notify();
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => {
                    (this.agent, this.held, this.shown) = (None, None, (PAGE, PAGE));
                    cx.notify();
                }
                Signal::Playhead => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            state,
            study,
            tab: Tab::Decisions,
            agent: None,
            held: None,
            shown: (PAGE, PAGE),
            width: 0.0,
            copied: false,
            _subscriptions: subscriptions,
        }
    }

    fn answer(&self, cx: &App) -> Option<(Arc<Decisions>, Option<Millis>, Option<Spot>)> {
        let playhead = self.state.read(cx).playhead;
        if let Some((answer, at, spot)) = &self.held
            && playhead == Some(*at)
        {
            return Some((answer.clone(), playhead, Some(spot.clone())));
        }
        self.study.read(cx).answer.clone().map(|answer| (answer, None, None))
    }

    fn go(&mut self, spot: &Spot, cx: &mut Context<Self>) {
        let Some((answer, _, _)) = self.answer(cx) else { return };
        let Some(agent) = answer.agents.get(spot.agent) else { return };
        let session = agent.session.clone();
        let root = answer.agents.first().map_or_else(|| session.clone(), |lead| lead.session.clone());
        self.held = Some((answer, spot.at, spot.clone()));
        kit::go_to(&self.state, &root, &session, Some(spot.at), cx);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some((answer, _, _)) = self.answer(cx) else { return };
        let state = self.state.read(cx);
        let session = state.active.as_ref().and_then(|id| state.store.session(id));
        let title = session.and_then(|session| session.info.title.clone()).filter(|title| !title.is_empty());
        let text = markdown(&answer, title.as_deref().unwrap_or("Untitled session"), words::duration);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        cx.notify();
    }

    fn bar(&self, page: &Page, beside: bool, counts: (usize, usize), cx: &mut Context<Self>) -> Div {
        let p = page.p;
        let tab = |tab: Tab, id: &'static str, label: String, cx: &mut Context<Self>| {
            Button::new(id).ghost().small().label(label).selected(self.tab == tab).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                },
            ))
        };
        let found = &page.found;
        let revised = found
            .decisions
            .iter()
            .filter(|decision| !page.hidden(&decision.spot))
            .filter(|decision| {
                decision
                    .revised
                    .and_then(|later| found.decisions.get(later))
                    .is_some_and(|revision| !page.hidden(&revision.spot) || page.is_clicked(&decision.spot))
            })
            .count();
        let bare = found
            .assumptions
            .iter()
            .filter(|assumption| !page.hidden(&assumption.spot))
            .filter(|assumption| match &assumption.backing {
                Backing::Nothing => true,
                Backing::Passed(check) => page.hidden(&check.spot) && !page.is_clicked(&assumption.spot),
                Backing::Failed(check) => page.hidden(&check.spot) && !page.is_clicked(&assumption.spot),
                Backing::Read { spot, .. } => page.hidden(spot) && !page.is_clicked(&assumption.spot),
            })
            .count();
        let mut facts = Vec::new();
        if revised > 0 {
            facts.push(format!("{revised} revised later"));
        }
        if bare > 0 {
            facts.push(format!("{bare} assumed and never checked"));
        }
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .when(!beside, |bar| {
                bar.child(tab(Tab::Decisions, "forks-decisions", format!("Decisions {}", counts.0), cx)).child(tab(
                    Tab::Assumptions,
                    "forks-assumptions",
                    format!("Assumptions {}", counts.1),
                    cx,
                ))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(if bare > 0 { p.amber } else { p.muted })
                    .child(facts.join(", ")),
            )
            .when(found.decisions.len() + found.assumptions.len() > 0, |bar| {
                bar.child(
                    Button::new("forks-copy")
                        .small()
                        .icon(if self.copied { IconName::Check } else { IconName::Copy })
                        .label(if self.copied { "Copied" } else { "Copy as a decision record" })
                        .tooltip("Copies all of it as Markdown")
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                )
            })
    }

    /// One chip per agent, when more than one decided or assumed something.
    fn agents(&self, page: &Page, cx: &mut Context<Self>) -> Option<Div> {
        let p = page.p;
        let found = &page.found;
        let spots = found.decisions.iter().map(|one| one.spot.agent);
        let mut agents: Vec<usize> = spots.chain(found.assumptions.iter().map(|one| one.spot.agent)).collect();
        agents.sort_unstable();
        agents.dedup();
        if agents.len() < 2 {
            return None;
        }
        let chip = |id: usize, agent: Option<usize>, label: SharedString, cx: &mut Context<Self>| {
            let on = self.agent == agent;
            h_flex()
                .id(("forks-agent", id))
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_selected(on)
                .tab_index(0)
                .h(px(22.))
                .px_2()
                .gap_1p5()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(if on { p.line_strong } else { p.line })
                .when(on, |chip| chip.bg(p.lifted))
                .hover(|chip| chip.bg(p.lifted))
                .focus_visible(|chip| chip.bg(p.lifted).border_color(p.lime))
                .cursor_pointer()
                .text_xs()
                .text_color(if on { p.text } else { p.muted })
                .children(agent.map(|agent| kit::dot(agent_color(p, agent))))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    (this.agent, this.shown) = (agent, (PAGE, PAGE));
                    cx.notify();
                }))
        };
        let mut row = h_flex().flex_wrap().gap_1().child(chip(0, None, "All agents".into(), cx));
        for agent in agents.into_iter().take(12) {
            // Two agents can share a name, so the title tells them apart.
            let label = page.name(agent);
            let title = found.agents.get(agent).map(|agent| agent.title.clone()).unwrap_or_default();
            row = row.child(chip(agent + 1, Some(agent), label, cx).tooltip(tip(title)));
        }
        Some(row)
    }

    fn decision(&self, ix: usize, decision: &Decision, page: &Page, cx: &mut Context<Self>) -> Div {
        let p = page.p;
        let color = agent_color(p, decision.spot.agent);
        // A revision after the moment being looked at stays on the clicked card, marked later.
        let revision_shown = decision
            .revised
            .and_then(|later| page.found.decisions.get(later))
            .is_some_and(|revision| !page.hidden(&revision.spot) || page.is_clicked(&decision.spot));
        let (tag, tone) = match (revision_shown, decision.kind) {
            (true, _) => ("Revised later", p.amber),
            (_, Kind::Weighed) => ("Weighed options", p.muted),
            (_, Kind::Corrected) => ("Changed course", p.sky),
            (_, Kind::Settled) => ("Picked", p.muted),
        };
        let spot = decision.spot.clone();
        let how = if decision.said { "said" } else { "thought" };
        let head = v_flex()
            .id(("fork", ix))
            .role(Role::Button)
            .aria_label(heading(decision))
            .tab_index(0)
            .px_3()
            .pt_2()
            .pb_2()
            .gap_0p5()
            .cursor_pointer()
            .rounded_t(p.corners.large)
            .hover(|head| head.bg(p.lifted))
            .focus_visible(|head| head.bg(p.lifted))
            .tooltip(tip("Go to this moment"))
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(kit::dot(color))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} {how}, {}",
                        page.name(decision.spot.agent),
                        page.since(decision.spot.at)
                    )))
                    .child(div().flex_none().text_color(tone).child(tag)),
            )
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(heading(decision)))
            .on_click(cx.listener(move |this, _, _, cx| this.go(&spot, cx)));

        let body = v_flex()
            .flex_none()
            .px_3()
            .pb_3()
            .gap_1p5()
            .children(decision.rejected.iter().enumerate().map(|(ix, text)| {
                let label = match ix {
                    _ if decision.fell_short(ix) => "Not enough",
                    0 => "Turned down",
                    1 if decision.fell_short(0) => "Turned down",
                    _ if page.tight => "Turned down",
                    _ => "",
                };
                page.line(label, text.clone(), p.muted)
            }))
            .children(decision.reason.as_ref().map(|text| page.line("Because", text.clone(), p.text)))
            .when(decision.inferred, |body| {
                body.child(page.line(
                    "Not certain",
                    "It named the options but not its pick. The next edit uses the words of this one.",
                    p.amber,
                ))
            })
            .when(!decision.edits.is_empty(), |body| body.child(self.edited(ix, decision, page, cx)))
            .children(decision.revised.and_then(|later| {
                if !revision_shown {
                    return None;
                }
                let revision = page.found.decisions.get(later)?;
                let text = format!("{}, by {}", heading(revision), page.name(revision.spot.agent));
                Some(self.link(("fork-revised", ix), "Then became", text, p.amber, &revision.spot, page, cx))
            }))
            .child(
                div()
                    .mt_1()
                    .pl_3()
                    .border_l_2()
                    .border_color(p.line_strong)
                    .text_sm()
                    .text_color(p.muted)
                    .child(decision.quote.clone()),
            );
        shell(page).child(head).child(body)
    }

    /// The files edited next, and the check after them. Each leads to its moment.
    fn edited(&self, ix: usize, decision: &Decision, page: &Page, cx: &mut Context<Self>) -> Div {
        let p = page.p;
        // The last edit of a file says where it ended up; its size is that of all of them.
        let mut files: Vec<(String, Spot, u32, u32)> = Vec::new();
        for edit in &decision.edits {
            if page.hidden(&edit.spot) && !page.is_clicked(&decision.spot) {
                continue;
            }
            match files.iter_mut().find(|file| file.0 == edit.path) {
                Some(file) => {
                    (file.1, file.2, file.3) = (edit.spot.clone(), file.2 + edit.additions, file.3 + edit.deletions);
                }
                None => files.push((edit.path.clone(), edit.spot.clone(), edit.additions, edit.deletions)),
            }
        }
        let more = files.len().saturating_sub(FILES);
        let chip = |id: usize, tone: Hsla, text: String, tip_text: String, spot: Spot, cx: &mut Context<Self>| {
            h_flex()
                .id(SharedString::from(format!("fork-{ix}-{id}")))
                .role(Role::Button)
                .aria_label(tip_text.clone())
                .tab_index(0)
                .min_w_0()
                .h(px(22.))
                .px_2()
                .gap_1p5()
                .rounded(p.corners.normal)
                .bg(p.lifted)
                .border_1()
                .border_color(p.lifted)
                .hover(|chip| chip.border_color(p.line_strong))
                .focus_visible(|chip| chip.border_color(p.lime))
                .cursor_pointer()
                .text_xs()
                .child(kit::dot(tone))
                .child(div().min_w_0().truncate().child(text))
                .tooltip(tip(tip_text))
                .on_click(cx.listener(move |this, _, _, cx| this.go(&spot, cx)))
        };
        let mut row = h_flex().min_w_0().flex_wrap().gap_1();
        for (at, (path, spot, added, removed)) in files.into_iter().take(FILES).enumerate() {
            let text = format!("{} +{added} \u{2212}{removed}", words::file_name(&path));
            let about = format!("{path}, by {}, {}", page.name(spot.agent), page.since(spot.at));
            row = row.child(chip(at, p.leaf, text, about, spot, cx));
        }
        if more > 0 {
            row = row.child(div().text_xs().text_color(p.faint).child(format!("and {more} more")));
        }
        if let Some(check) = &decision.check
            && (!page.hidden(&check.spot) || page.is_clicked(&decision.spot))
        {
            let (tone, text) = match check.verdict {
                Verdict::Passed => (p.leaf, "Next check passed"),
                Verdict::Failed => (p.coral, "Next check failed"),
                Verdict::Running => (p.lime, "Next check is running"),
            };
            let about = format!("{}, {}", check.command, page.since(check.spot.at));
            row = row.child(chip(FILES, tone, text.into(), about, check.spot.clone(), cx));
        }
        let label = div().flex_none().text_xs().text_color(p.faint).child("Edited next");
        match page.tight {
            true => v_flex().gap_1().child(label).child(row),
            false => h_flex().items_start().gap_2().child(label.w(px(LABEL)).pt(px(3.))).child(row.flex_1()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn link(
        &self,
        id: (&'static str, usize),
        label: &'static str,
        text: String,
        tone: Hsla,
        spot: &Spot,
        page: &Page,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (p, spot) = (page.p, spot.clone());
        page.line(label, text.clone(), tone)
            .id(id)
            .role(Role::Button)
            .aria_label(text)
            .tab_index(0)
            .rounded(p.corners.small)
            .cursor_pointer()
            .hover(|line| line.bg(p.lifted))
            .focus_visible(|line| line.bg(p.lifted))
            .tooltip(tip(format!("Go to that moment, {}", page.since(spot.at))))
            .on_click(cx.listener(move |this, _, _, cx| this.go(&spot, cx)))
    }

    fn assumption(&self, ix: usize, assumption: &Assumption, page: &Page, cx: &mut Context<Self>) -> Div {
        let p = page.p;
        let spot = assumption.spot.clone();
        let head = v_flex()
            .id(("assumption", ix))
            .role(Role::Button)
            .aria_label(assumption.quote.clone())
            .tab_index(0)
            .px_3()
            .py_2()
            .gap_1()
            .cursor_pointer()
            .rounded_t(p.corners.large)
            .hover(|head| head.bg(p.lifted))
            .focus_visible(|head| head.bg(p.lifted))
            .tooltip(tip("Go to this moment"))
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(kit::dot(agent_color(p, spot.agent)))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} {}, {}",
                        page.name(spot.agent),
                        if assumption.said { "said" } else { "thought" },
                        page.since(spot.at)
                    )))
                    .child(div().flex_none().text_color(p.faint).child(format!("\"{}\"", assumption.cue))),
            )
            .child(div().text_sm().child(assumption.quote.clone()))
            .on_click(cx.listener(move |this, _, _, cx| this.go(&spot, cx)));
        let (tone, text, to) = match &assumption.backing {
            Backing::Passed(check) => (p.leaf, format!("Passed later: {}", check.command), Some(&check.spot)),
            Backing::Failed(check) => (p.coral, format!("Failed later: {}", check.command), Some(&check.spot)),
            Backing::Read { spot, path } => (p.sky, format!("Read later: {path}"), Some(spot)),
            Backing::Nothing => (p.amber, "Nothing on record checked this.".into(), None),
        };
        // A backing after the moment being looked at counts only on the clicked card.
        let (tone, text, to) = match to {
            Some(to) if page.hidden(to) && !page.is_clicked(&assumption.spot) => {
                (p.amber, "Nothing on record checked this.".to_owned(), None)
            }
            other => (tone, text, other),
        };
        let foot =
            h_flex().px_3().py_1p5().gap_2().text_xs().border_t_1().border_color(p.line).child(kit::dot(tone)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if to.is_some() { p.muted } else { p.amber })
                    .child(text),
            );
        let foot = match to.cloned() {
            Some(to) => {
                let about = format!("Go to that moment, {}", page.since(to.at));
                foot.id(("assumption-backing", ix))
                    .role(Role::Button)
                    .aria_label(about.clone())
                    .tab_index(0)
                    .cursor_pointer()
                    .rounded_b(p.corners.large)
                    .hover(|foot| foot.bg(p.lifted))
                    .focus_visible(|foot| foot.bg(p.lifted))
                    .tooltip(tip(about))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(&to, cx)))
                    .into_any_element()
            }
            None => foot.into_any_element(),
        };
        shell(page).child(head).child(foot)
    }

    fn decided(&self, page: &Page, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let found = &page.found.decisions;
        let own: Vec<usize> =
            (0..found.len()).filter(|ix| self.wants(found[*ix].spot.agent) && !page.hidden(&found[*ix].spot)).collect();
        if own.is_empty() {
            let text = match page.found.read {
                0 => "The agents have not thought or said anything yet.",
                _ => "No decision was found in what the agents thought and said.",
            };
            return vec![kit::note(text, page.p).py_4().into_any_element()];
        }
        let mut cards: Vec<AnyElement> = own
            .iter()
            .take(self.shown.0)
            .map(|ix| self.decision(*ix, &found[*ix], page, cx).into_any_element())
            .collect();
        cards.extend(self.more(own.len(), self.shown.0, Tab::Decisions, cx));
        cards
    }

    fn assumed(&self, page: &Page, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let found = &page.found.assumptions;
        let mut own: Vec<usize> =
            (0..found.len()).filter(|ix| self.wants(found[*ix].spot.agent) && !page.hidden(&found[*ix].spot)).collect();
        // What nothing checked is what a reader has to look at.
        own.sort_by_key(|ix| match found[*ix].backing {
            Backing::Nothing => 0,
            Backing::Failed(_) => 1,
            _ => 2,
        });
        if own.is_empty() {
            return vec![kit::note("No open assumption was found.", page.p).py_4().into_any_element()];
        }
        let mut cards: Vec<AnyElement> = own
            .iter()
            .take(self.shown.1)
            .map(|ix| self.assumption(*ix, &found[*ix], page, cx).into_any_element())
            .collect();
        cards.extend(self.more(own.len(), self.shown.1, Tab::Assumptions, cx));
        cards.push(
            kit::note("A check that passed later may not cover the assumption. Read it before you rely on it.", page.p)
                .text_xs()
                .into_any_element(),
        );
        cards
    }

    fn wants(&self, agent: usize) -> bool {
        self.agent.is_none_or(|wanted| wanted == agent)
    }

    fn more(&self, total: usize, shown: usize, tab: Tab, cx: &mut Context<Self>) -> Option<AnyElement> {
        let left = total.checked_sub(shown).filter(|left| *left > 0)?;
        let id = if tab == Tab::Decisions { "forks-more-decisions" } else { "forks-more-assumptions" };
        let button = Button::new(id).small().label(format!("Show more ({left} left)")).on_click(cx.listener(
            move |this, _, _, cx| {
                match tab {
                    Tab::Decisions => this.shown.0 += PAGE,
                    Tab::Assumptions => this.shown.1 += PAGE,
                }
                cx.notify();
            },
        ));
        Some(h_flex().justify_center().child(button).into_any_element())
    }
}

fn shell(page: &Page) -> Div {
    v_flex().flex_none().rounded(page.p.corners.large).border_1().border_color(page.p.line).bg(page.p.raised)
}

fn agent_color(p: Palette, slot: usize) -> Hsla {
    match slot % 8 {
        0 => p.lime,
        1 => p.sky,
        2 => p.violet,
        3 => p.amber,
        4 => p.leaf,
        5 => p.coral,
        6 => p.accent,
        _ => p.moss,
    }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

impl Render for Forks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some((found, past, clicked)) = self.answer(cx) else {
            let chosen = self.state.read(cx).active.is_some();
            let text = if chosen { "Reading the session." } else { "Open a session to see what its agents decided." };
            return kit::empty(text, p).into_any_element();
        };
        let beside = self.width >= BESIDE;
        let column = if beside { self.width * 0.6 } else { self.width };
        let page = Page { found, past, clicked, p, tight: column < TIGHT };
        let decided =
            page.found.decisions.iter().filter(|one| self.wants(one.spot.agent) && !page.hidden(&one.spot)).count();
        let assumed =
            page.found.assumptions.iter().filter(|one| self.wants(one.spot.agent) && !page.hidden(&one.spot)).count();
        let silent = page.found.read > 0 && page.found.thoughts == 0;
        let note = || {
            let mut text =
                "Found by wording, so it can miss some. What was edited next is by order, not proof.".to_owned();
            if silent {
                text.push_str(" This session has no thinking on record, so only what the agents said was read.");
            }
            kit::note(text, p).text_xs()
        };
        let agents = self.agents(&page, cx);
        let column = |id: &'static str| kit::page(id).gap_3();
        let body = if beside {
            h_flex()
                .size_full()
                .items_stretch()
                .child(
                    div().flex_1().min_w_0().child(
                        column("forks-left")
                            .child(kit::title(format!("Decisions ({decided})"), p))
                            .children(agents)
                            .children(self.decided(&page, cx))
                            .child(note()),
                    ),
                )
                .child(
                    div().flex_none().w(gpui_kit::relative(0.4)).border_l_1().border_color(p.line).child(
                        column("forks-right")
                            .child(kit::title(format!("Assumptions ({assumed})"), p))
                            .children(self.assumed(&page, cx)),
                    ),
                )
                .into_any_element()
        } else {
            let cards = match self.tab {
                Tab::Decisions => self.decided(&page, cx),
                Tab::Assumptions => self.assumed(&page, cx),
            };
            let id = if self.tab == Tab::Decisions { "forks-list" } else { "forks-assumed" };
            column(id).children(agents).children(cards).child(note()).into_any_element()
        };
        let measure = cx.weak_entity();
        let width = self.width;
        v_flex()
            .id("forks")
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width);
                        if (next - width).abs() > 0.5 {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        this.width = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(page.past.map(|past| {
                h_flex()
                    .flex_none()
                    .px_4()
                    .py_1()
                    .gap_3()
                    .bg(p.lifted)
                    .text_xs()
                    .child(div().flex_1().min_w_0().child(format!(
                        "The window is at {} into the session. What came later is not shown here.",
                        words::duration(past - page.found.start)
                    )))
                    .child(Button::new("forks-now").ghost().xsmall().label("Back to live").on_click(
                        cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))),
                    ))
            }))
            .child(self.bar(&page, beside, (decided, assumed), cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
