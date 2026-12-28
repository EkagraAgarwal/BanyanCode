//! A ledger of what the agents said and what their tool calls show.

use std::collections::BTreeSet;
use std::time::Duration;

use banyan_client::lab::claims::{self as logic, Claim, Cut, CutKind, Ledger, Line, Sign, Tally, Verdict};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, FontWeight, Hsla, KeyDownEvent, ListAlignment,
    ListState, SharedString, Subscription, Task, WeakEntity, Window, div, list, px,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

pub const FEATURE: Feature = Feature {
    id: "claims",
    name: "Claim check",
    about: "Holds what agents say against what their tool calls show, and points out weakened tests.",
    icon: "badge-check",
    key: "alt-c",
    start,
};

/// Streaming text changes many times a second, so checks wait for a short pause.
const SETTLE: Duration = Duration::from_millis(450);
/// Old sessions are listed but do not interrupt.
const RECENT: Millis = 2.0 * 3_600_000.0;
/// How many sessions "Check recent sessions" loads.
const LOAD: usize = 20;
const REMEMBERED: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    All,
    Verdict(Verdict),
    Cuts,
    Fine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Session(usize),
    Claim(usize, usize),
    Cut(usize, usize),
}

struct Claims {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    ledgers: Vec<Ledger>,
    rows: Vec<Row>,
    filter: Filter,
    /// Findings the user called fine.
    fine: BTreeSet<String>,
    /// Findings whose suggested message went out.
    sent: FxHashSet<String>,
    copied: Option<Id>,
    offered: FxHashMap<Id, String>,
    dirty: FxHashSet<Id>,
    sweep: Option<Task<()>>,
    selected: Option<usize>,
    list: ListState,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, _: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Claims::new(state, lab, cx));
    let focus = view.read(cx).focus.clone();
    super::focus_with(FEATURE.id, focus, cx);
    Running::new(view, |this, _| {
        let count = this.ledgers.iter().map(|ledger| ledger.trouble(|key| this.fine.contains(key))).sum();
        Some(Badge { count, tone: Tone::Bad })
    })
}

impl Claims {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&state, |this, state, signal, cx| match signal {
            Signal::Store(Change::Transcript(id) | Change::Message { session: id, .. } | Change::Session(id)) => {
                // A lead may rest on what its subagents ran.
                let mut parent = Some(id.clone());
                while let Some(id) = parent {
                    parent = state.read(cx).store.session(&id).and_then(|session| session.info.parent.clone());
                    if !this.dirty.insert(id) {
                        break;
                    }
                }
                this.settle(cx);
            }
            Signal::Store(Change::Sessions) | Signal::Playhead => this.all(cx),
            _ => {}
        })];
        let mut this = Self {
            state,
            lab,
            ledgers: Vec::new(),
            rows: Vec::new(),
            filter: Filter::All,
            fine: BTreeSet::new(),
            sent: FxHashSet::default(),
            copied: None,
            offered: FxHashMap::default(),
            dirty: FxHashSet::default(),
            sweep: None,
            selected: None,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.recall(cx);
        this.all(cx);
        this
    }

    /// Reads what the user called fine in earlier runs of the app.
    fn recall(&mut self, cx: &mut Context<Self>) {
        let Some(path) = super::file(FEATURE.id) else { return };
        cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move {
                let text = std::fs::read_to_string(path).ok()?;
                serde_json::from_str::<BTreeSet<String>>(&text).ok()
            });
            let Some(known) = read.await else { return };
            this.update(cx, |this, cx| {
                this.fine.extend(known);
                this.all(cx);
            })
            .ok();
        })
        .detach();
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let Some(path) = super::file(FEATURE.id) else { return };
        let mut fine = self.fine.clone();
        while fine.len() > REMEMBERED {
            fine.pop_first();
        }
        cx.background_executor()
            .spawn(async move {
                if let Ok(text) = serde_json::to_string(&fine)
                    && let Err(error) = std::fs::write(&path, text)
                {
                    eprintln!("could not save {}: {error}", path.display());
                }
            })
            .detach();
    }

    fn all(&mut self, cx: &mut Context<Self>) {
        self.dirty.extend(self.state.read(cx).store.transcripts.keys().cloned());
        self.settle(cx);
    }

    /// Checks the changed sessions once the events pause.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.sweep.is_some() {
            return;
        }
        self.sweep = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.sweep = None;
                this.check(cx);
            })
            .ok();
        }));
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let dirty = std::mem::take(&mut self.dirty);
        let state = self.state.read(cx);
        let mut changed = false;
        for id in &dirty {
            let next = logic::check(&state.store, id, state.playhead).filter(|ledger| !ledger.is_empty());
            let known = self.ledgers.iter().position(|ledger| ledger.session == *id);
            changed |= known.map(|ix| &self.ledgers[ix]) != next.as_ref();
            match (known, next) {
                (Some(ix), Some(next)) => self.ledgers[ix] = next,
                (Some(ix), None) => drop(self.ledgers.remove(ix)),
                (None, Some(next)) => self.ledgers.push(next),
                (None, None) => {}
            }
        }
        let before = self.ledgers.len();
        self.ledgers.retain(|ledger| state.store.session(&ledger.session).is_some());
        if changed || before != self.ledgers.len() {
            self.arrange(cx);
        }
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let fine = &self.fine;
        let latest = |ledger: &Ledger| {
            let claims = ledger.claims.iter().map(|claim| claim.at);
            claims.chain(ledger.cuts.iter().map(|cut| cut.at)).fold(0.0, f64::max)
        };
        let weight = |ledger: &Ledger| {
            let open = ledger.claims.iter().filter(|claim| claim.is_open() && !fine.contains(&claim.key)).count();
            (ledger.trouble(|key| fine.contains(key)), open)
        };
        self.ledgers.sort_by(|a, b| weight(b).cmp(&weight(a)).then(latest(b).total_cmp(&latest(a))));
        self.lay_out(cx);
        self.nudge(cx);
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        for (ix, ledger) in self.ledgers.iter().enumerate() {
            let shown = |key: &str, own: bool| match self.filter {
                Filter::Fine => self.fine.contains(key),
                Filter::All => !self.fine.contains(key),
                _ => own && !self.fine.contains(key),
            };
            let mut claims: Vec<usize> = (0..ledger.claims.len())
                .filter(|ix| shown(&ledger.claims[*ix].key, self.filter == Filter::Verdict(ledger.claims[*ix].verdict)))
                .collect();
            claims.sort_by_key(|ix| !ledger.claims[*ix].is_open());
            let cuts = (0..ledger.cuts.len()).filter(|ix| shown(&ledger.cuts[*ix].key, self.filter == Filter::Cuts));
            let own: Vec<Row> = claims
                .into_iter()
                .map(|claim| Row::Claim(ix, claim))
                .chain(cuts.map(|cut| Row::Cut(ix, cut)))
                .collect();
            if !own.is_empty() {
                rows.push(Row::Session(ix));
                rows.extend(own);
            }
        }
        let top = self.list.logical_scroll_top();
        self.list.reset(rows.len());
        if top.item_ix < rows.len() {
            self.list.scroll_to(top);
        }
        self.selected = self.selected.filter(|ix| *ix < rows.len());
        self.rows = rows;
        cx.notify();
    }

    /// One line per session, about its open contradictions and weakened tests.
    fn nudge(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let mut wanted: Vec<(Id, Nudge)> = Vec::new();
        if state.is_live() {
            let recent = |at: Millis| now() - at < RECENT;
            for ledger in &self.ledgers {
                let quiet = |key: &str| self.fine.contains(key) || self.sent.contains(key);
                let claim = ledger.claims.iter().find(|claim| {
                    claim.verdict == Verdict::Contradicted && claim.is_open() && recent(claim.at) && !quiet(&claim.key)
                });
                let cuts: Vec<&Cut> =
                    ledger.cuts.iter().filter(|cut| cut.kind.is_test() && recent(cut.at) && !quiet(&cut.key)).collect();
                let Some(key) = claim.map(|claim| &claim.key).or_else(|| cuts.last().map(|cut| &cut.key)) else {
                    continue;
                };
                let title = title(state, &ledger.session);
                let text = match (claim, cuts.first()) {
                    (Some(claim), _) => format!("{title}: it said \"{}\" {}", claim.sentence, claim.why),
                    (None, Some(cut)) => {
                        format!("{title}: {} in {}. {}", cut.kind.label().to_lowercase(), cut.place, cut.detail)
                    }
                    (None, None) => continue,
                };
                let steer: Vec<String> = claim
                    .map(|claim| claim.steer().to_owned())
                    .into_iter()
                    .chain(cuts.iter().take(2).map(|cut| cut.steer()))
                    .collect();
                wanted.push((
                    ledger.session.clone(),
                    Nudge {
                        key: format!("claims/{key}"),
                        feature: FEATURE.id,
                        tone: if claim.is_some() { Tone::Bad } else { Tone::Warn },
                        text: text.into(),
                        session: ledger.session.clone(),
                        steer: Some(steer.join(" ").into()),
                    },
                ));
            }
        }
        let stale: Vec<(Id, String)> = self
            .offered
            .iter()
            .filter(|(id, key)| !wanted.iter().any(|(session, nudge)| session == *id && nudge.key == **key))
            .map(|(id, key)| (id.clone(), key.clone()))
            .collect();
        for (id, key) in &stale {
            self.offered.remove(id);
            self.lab.update(cx, |lab, cx| lab.withdraw(key, cx)).ok();
        }
        for (id, nudge) in wanted {
            self.offered.insert(id, nudge.key.clone());
            self.lab.update(cx, |lab, cx| lab.offer(nudge, cx)).ok();
        }
    }

    fn show(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = if self.filter == filter { Filter::All } else { filter };
        self.selected = None;
        self.lay_out(cx);
        self.list.scroll_to(gpui_kit::ListOffset { item_ix: 0, offset_in_item: px(0.) });
    }

    fn set_fine(&mut self, key: &str, fine: bool, cx: &mut Context<Self>) {
        if fine {
            self.fine.insert(key.to_owned());
        } else {
            self.fine.remove(key);
        }
        if self.filter == Filter::Fine && self.fine.is_empty() {
            self.filter = Filter::All;
        }
        self.remember(cx);
        self.arrange(cx);
    }

    fn send(&mut self, session: &Id, key: String, text: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.steer(session, text, cx));
        self.sent.insert(key);
        self.nudge(cx);
        cx.notify();
    }

    fn open(&mut self, session: Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.open(session, cx));
    }

    fn draft(&mut self, session: Id, text: SharedString, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.open(session, cx);
            cx.emit(Signal::Ask(text));
        });
    }

    fn copy(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(ledger) = self.ledgers.get(ix) else { return };
        let title = title(self.state.read(cx), &ledger.session);
        cx.write_to_clipboard(ClipboardItem::new_string(ledger.receipt(&title, logic::utc)));
        self.copied = Some(ledger.session.clone());
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let recent: Vec<Id> =
                state.store.roots().iter().take(LOAD).map(|session| session.info.id.clone()).collect();
            for id in recent {
                state.watch(id, cx);
            }
        });
        self.all(cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let next = self.selected.map_or(0, |ix| ix.saturating_add_signed(by).min(self.rows.len() - 1));
        self.selected = Some(next);
        self.list.scroll_to_reveal_item(next);
        cx.notify();
    }

    fn enter(&mut self, cx: &mut Context<Self>) {
        let row = self.selected.and_then(|ix| self.rows.get(ix));
        let Some(Row::Session(ix) | Row::Claim(ix, _) | Row::Cut(ix, _)) = row else { return };
        let id = self.ledgers[*ix].session.clone();
        self.open(id, cx);
    }

    fn head(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut total = Tally::default();
        self.ledgers.iter().for_each(|ledger| total.add(ledger.tally()));
        let summary = if self.ledgers.is_empty() { "Nothing to check yet".to_owned() } else { total.line() };
        let pills = [
            (Filter::All, "All", total.claims + total.cuts, p.text),
            (Filter::Verdict(Verdict::Contradicted), "Contradicted", total.contradicted, p.coral),
            (Filter::Cuts, "Shortcuts", total.cuts, p.amber),
            (Filter::Verdict(Verdict::OutOfDate), "Out of date", total.outdated, p.amber),
            (Filter::Verdict(Verdict::NoEvidence), "No evidence", total.unproven, p.muted),
            (Filter::Verdict(Verdict::Backed), "Backed", total.backed, p.leaf),
            (Filter::Fine, "Marked fine", self.fine_shown(), p.muted),
        ];
        let pills = pills
            .into_iter()
            .filter(|(filter, _, count, _)| *count > 0 || *filter == Filter::All || *filter == self.filter);
        v_flex()
            .flex_none()
            .px_5()
            .pt_4()
            .pb_3()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Claim check"))
                            .child(div().text_sm().text_color(p.muted).child(summary)),
                    )
                    .child(
                        Button::new("claims-load")
                            .small()
                            .outline()
                            .label("Check recent sessions")
                            .tooltip("Loads the last 20 sessions. Running ones are checked by themselves")
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    ),
            )
            .child(h_flex().flex_wrap().gap_1p5().children(pills.map(|(filter, label, count, color)| {
                let on = self.filter == filter;
                h_flex()
                    .id(SharedString::from(format!("claims-filter-{label}")))
                    .role(gpui_kit::Role::Button)
                    .aria_label(label)
                    .tab_index(0)
                    .px_2p5()
                    .h(px(26.))
                    .gap_1p5()
                    .rounded_full()
                    .border_1()
                    .border_color(if on { p.line_strong } else { p.line })
                    .when(on, |pill| pill.bg(p.lifted))
                    .hover(|pill| pill.bg(p.lifted))
                    .focus_visible(|pill| pill.border_color(p.lime))
                    .cursor_pointer()
                    .text_sm()
                    .text_color(if on { p.text } else { p.muted })
                    .child(div().size(px(6.)).rounded_full().bg(color))
                    .child(label)
                    .child(div().text_color(p.faint).child(count.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(filter, cx)))
            })))
    }

    fn fine_shown(&self) -> usize {
        let keys = self.ledgers.iter().flat_map(|ledger| {
            ledger.claims.iter().map(|claim| &claim.key).chain(ledger.cuts.iter().map(|cut| &cut.key))
        });
        keys.filter(|key| self.fine.contains(*key)).count()
    }

    fn row(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let Some(row) = self.rows.get(at).copied() else { return div().into_any_element() };
        let last = !matches!(self.rows.get(at + 1), Some(Row::Claim(..) | Row::Cut(..)));
        let body = match row {
            Row::Session(ix) => return self.session(at, ix, p, cx),
            Row::Claim(ix, claim) => self.claim(at, ix, claim, p, cx),
            Row::Cut(ix, cut) => self.cut(at, ix, cut, p, cx),
        };
        let selected = self.selected == Some(at);
        div()
            .px_5()
            .child(
                div()
                    .border_l_1()
                    .border_r_1()
                    .border_b_1()
                    .border_color(p.line_strong)
                    .when(last, |card| card.rounded_b(px(10.)).mb_1())
                    .when(selected, |card| card.bg(p.lifted))
                    .child(body),
            )
            .into_any_element()
    }

    fn session(&self, at: usize, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ledger = &self.ledgers[ix];
        let state = self.state.read(cx);
        let id = ledger.session.clone();
        let session = state.store.session(&id);
        let run = session.map_or(p.faint, |session| p.run(session.run));
        let folder =
            session.map(|session| words::file_name(session.info.location.directory.trim_end_matches(['/', '\\'])));
        let parent = session.and_then(|session| session.info.parent.as_ref()).map(|parent| title(state, parent));
        let place = match parent {
            Some(parent) => format!("Works for {parent}"),
            None => folder.unwrap_or_default(),
        };
        let trouble = ledger.trouble(|key| self.fine.contains(key)) > 0;
        let copied = self.copied.as_ref() == Some(&id);
        let selected = self.selected == Some(at);
        let title: SharedString = title(state, &id).into();
        div()
            .px_5()
            .pt_4()
            .child(
                h_flex()
                    .px_4()
                    .py_2p5()
                    .gap_3()
                    .rounded_t(px(10.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(if selected { p.lifted } else { p.raised })
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(run))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title))
                                    .child(div().flex_none().text_xs().text_color(p.faint).child(place)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(if trouble { p.coral } else { p.muted })
                                    .child(ledger.tally().line()),
                            )
                            .when(ledger.partial, |column| {
                                column.child(
                                    div().text_xs().text_color(p.faint).child(
                                        "Part of this session is not loaded, so missing evidence is not reported.",
                                    ),
                                )
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("claims-copy-{id}")))
                            .small()
                            .ghost()
                            .label(if copied { "Copied" } else { "Copy receipt" })
                            .tooltip("Every claim with its evidence, as text for a pull request")
                            .on_click(cx.listener(move |this, _, _, cx| this.copy(ix, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("claims-open-{id}")))
                            .small()
                            .ghost()
                            .label("Open session")
                            .on_click(cx.listener(move |this, _, _, cx| this.open(id.clone(), cx))),
                    ),
            )
            .into_any_element()
    }

    fn claim(&self, at: usize, ix: usize, claim: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ledger = &self.ledgers[ix];
        let claim: &Claim = &ledger.claims[claim];
        let state = self.state.read(cx);
        let moment = state.moment();
        let proof = claim.proof.as_ref().map(|proof| {
            let gap = words::duration((claim.at - proof.at).max(0.0));
            let by = proof.by.as_ref().map(|id| format!(" by {}", title(state, id))).unwrap_or_default();
            (proof.what.clone(), format!("{gap} before this was said{by}"))
        });
        let settled = claim
            .settled
            .map(|at| format!("A run {} later passed, so this is settled.", words::duration(at - claim.at)));
        let quiet = !claim.is_open();
        let problem = (claim.is_open()).then(|| claim.steer().to_owned());
        v_flex()
            .px_4()
            .py_3()
            .gap_2p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x_4()
                    .gap_y_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(210.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_color(if quiet { p.muted } else { p.text })
                                    .child(format!("\u{201c}{}\u{201d}", claim.sentence.replace('`', ""))),
                            )
                            .child(
                                div().text_xs().text_color(p.faint).child(format!("Said {}", ago(claim.at, moment))),
                            ),
                    )
                    .child(stamp(claim.verdict, claim.settled.is_some(), p))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(250.))
                            .gap(px(3.))
                            .child(div().text_sm().child(claim.why.clone()))
                            .children(proof.map(|(what, when)| {
                                v_flex()
                                    .min_w_0()
                                    .child(mono(cx).truncate().text_color(p.muted).child(what))
                                    .child(div().text_xs().text_color(p.faint).child(when))
                            }))
                            .children(settled.map(|text| div().text_xs().text_color(p.leaf).child(text))),
                    ),
            )
            .children(self.actions(at, &ledger.session, &claim.key, problem, p, cx))
            .into_any_element()
    }

    fn cut(&self, at: usize, ix: usize, cut: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ledger = &self.ledgers[ix];
        let cut: &Cut = &ledger.cuts[cut];
        let moment = self.state.read(cx).moment();
        v_flex()
            .px_4()
            .py_3()
            .gap_2p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x_4()
                    .gap_y_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(210.))
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(icon(symbol(cut.kind)).flex_none().text_color(p.amber))
                                    .child(div().font_weight(FontWeight::MEDIUM).child(cut.kind.label())),
                            )
                            .child(div().text_sm().text_color(p.muted).child(cut.detail.clone()))
                            .child(mono(cx).truncate().text_color(p.muted).child(cut.place.clone()))
                            .child(
                                div().text_xs().text_color(p.faint).child(format!("Edited {}", ago(cut.at, moment))),
                            ),
                    )
                    .child(diff(&cut.lines, p, cx)),
            )
            .children(self.actions(at, &ledger.session, &cut.key, Some(cut.steer()), p, cx))
            .into_any_element()
    }

    /// What the user can do about one finding. Nothing for a claim that holds.
    fn actions(
        &self,
        at: usize,
        session: &Id,
        key: &str,
        steer: Option<String>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let button = |name: &str| Button::new(SharedString::from(format!("claims-{name}-{at}"))).small();
        if self.fine.contains(key) {
            let key = key.to_owned();
            return Some(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().text_color(p.muted).child("You marked this as fine."))
                    .child(
                        button("undo")
                            .ghost()
                            .label("Undo")
                            .on_click(cx.listener(move |this, _, _, cx| this.set_fine(&key, false, cx))),
                    )
                    .into_any_element(),
            );
        }
        let steer = steer?;
        let sent = self.sent.contains(key);
        let (send_id, send_key, send_text) = (session.clone(), key.to_owned(), steer.clone());
        let (draft_id, draft_text) = (session.clone(), SharedString::from(steer.clone()));
        let fine_key = key.to_owned();
        Some(
            h_flex()
                .flex_wrap()
                .gap_x_3()
                .gap_y_2()
                .pt_2p5()
                .border_t_1()
                .border_color(p.line)
                .child(div().flex_1().min_w(px(240.)).text_sm().text_color(p.muted).child(if sent {
                    format!("Sent: {steer}")
                } else {
                    steer
                }))
                .child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .when(!sent, |bar| {
                            bar.child(button("send").primary().label("Send to agent").on_click(cx.listener(
                                move |this, _, _, cx| this.send(&send_id, send_key.clone(), send_text.clone(), cx),
                            )))
                            .child(button("edit").ghost().label("Edit first").on_click(
                                cx.listener(move |this, _, _, cx| this.draft(draft_id.clone(), draft_text.clone(), cx)),
                            ))
                        })
                        .child(
                            button("fine")
                                .ghost()
                                .label("This is fine")
                                .tooltip("Hides it and takes it off the count")
                                .on_click(cx.listener(move |this, _, _, cx| this.set_fine(&fine_key, true, cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn empty(&self, p: Palette) -> AnyElement {
        let example = |verdict: Verdict, text: &'static str| {
            h_flex().gap_3().child(stamp(verdict, false, p)).child(div().text_sm().text_color(p.muted).child(text))
        };
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .max_w(px(520.))
                    .gap_4()
                    .child(div().text_lg().child("No claims to check yet"))
                    .child(div().text_color(p.muted).child(
                        "When an agent says that tests pass, a bug is fixed or a file was written, this page looks for the tool call that shows it. It uses fixed rules, and says nothing when a rule cannot tell.",
                    ))
                    .child(example(Verdict::Backed, "A tool call shows it, and no code changed after it."))
                    .child(example(Verdict::OutOfDate, "It was shown once, but code changed since."))
                    .child(example(Verdict::Contradicted, "The last run says otherwise."))
                    .child(example(Verdict::NoEvidence, "Nothing in the session shows it.")),
            )
            .into_any_element()
    }
}

impl Render for Claims {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let view = cx.entity();
        v_flex()
            .id("claims")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "up" => this.step(-1, cx),
                "down" => this.step(1, cx),
                "enter" => this.enter(cx),
                _ => {}
            }))
            .child(self.head(p, cx))
            .map(|page| {
                if self.ledgers.is_empty() {
                    return page.child(self.empty(p));
                }
                if self.rows.is_empty() {
                    return page.child(
                        div().p_6().text_color(p.muted).child("Nothing here. Every finding is in another group."),
                    );
                }
                let rows = list(self.list.clone(), move |ix, _, cx| view.update(cx, |this, cx| this.row(ix, cx)));
                page.child(rows.flex_1().min_h_0().w_full().pb_5())
            })
    }
}

fn title(state: &AppState, id: &Id) -> String {
    let title = state.store.session(id).and_then(|session| session.info.title.clone());
    title.filter(|title| !title.is_empty()).unwrap_or_else(|| "Untitled session".to_owned())
}

fn ago(at: Millis, moment: Millis) -> String {
    let gap = (moment - at).max(0.0);
    if gap < 60_000.0 {
        return "just now".to_owned();
    }
    let minutes = (gap / 60_000.0) as u64;
    match minutes {
        ..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg")).size(px(15.))
}

fn symbol(kind: CutKind) -> &'static str {
    match kind {
        CutKind::Skipped | CutKind::Focused => "skip-forward",
        CutKind::Weakened => "scissors",
        CutKind::Deleted => "trash",
        CutKind::Snapshot => "camera",
        CutKind::Silenced => "volume-x",
        CutKind::Swallowed => "eye-off",
        CutKind::Hooks => "git-commit-horizontal",
        CutKind::Expected => "equal",
        CutKind::Unfinished => "construction",
    }
}

fn mono(cx: &App) -> gpui_kit::Div {
    div().min_w_0().font_family(cx.theme().mono_font_family.clone()).text_size(px(12.))
}

/// Word, icon and colour, framed twice like a rubber stamp.
fn stamp(verdict: Verdict, settled: bool, p: Palette) -> impl IntoElement {
    let (color, symbol): (Hsla, _) = match verdict {
        _ if settled => (p.faint, "circle-check"),
        Verdict::Contradicted => (p.coral, "circle-x"),
        Verdict::OutOfDate => (p.amber, "clock-alert"),
        Verdict::NoEvidence => (p.muted, "circle-question-mark"),
        Verdict::Backed => (p.leaf, "circle-check"),
    };
    div().flex_none().w(px(136.)).p(px(2.)).rounded(px(7.)).border_1().border_color(color).child(
        h_flex()
            .h(px(24.))
            .gap_1p5()
            .justify_center()
            .rounded(px(5.))
            .border_1()
            .border_color(color.opacity(0.45))
            .text_color(color)
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(symbol).text_color(color))
            .child(verdict.label()),
    )
}

fn diff(lines: &[Line], p: Palette, cx: &App) -> impl IntoElement {
    mono(cx).flex_1().min_w(px(300.)).overflow_hidden().rounded(px(7.)).border_1().border_color(p.line).py_1().children(
        lines.iter().map(|line| {
            let (mark, ground, color) = match line.sign {
                Sign::Added => ("+", Some(p.added), p.text),
                Sign::Removed => ("-", Some(p.removed), p.text),
                Sign::Same => (" ", None, p.muted),
            };
            h_flex()
                .px_2()
                .gap_2()
                .text_color(color)
                .when_some(ground, |row, ground| row.bg(ground))
                .child(div().flex_none().w(px(8.)).child(mark))
                .child(div().flex_1().min_w_0().truncate().child(line.text.clone()))
        }),
    )
}
