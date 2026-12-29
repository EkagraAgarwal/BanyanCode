//! Money: what a session cost, what the tokens were for, and how long a budget lasts.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use banyan_client::insight::case::Case;
use banyan_client::insight::ledger::{Basis, Ledger, Moment, Outlook, Swap};
use banyan_client::insight::window::Kind;
use banyan_client::{Change, Id, MessageBody, Millis, ModelInfo, Part};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClickEvent, Context, Div, Entity, Hsla, MouseMoveEvent, SharedString, Stateful,
    Subscription, Window, canvas, div, px, relative,
};

use super::bands::{Chart, Place, agent_tint, round_up, tint};
use super::kit;
use super::study::Study;
use crate::paint::mix;
use crate::settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::words;

/// Below the first width the tables drop their bars, below the second all numbers but the last.
const NARROW: f32 = 520.0;
const TINY: f32 = 380.0;
const AGENTS: usize = 6;
const SWAPS: usize = 6;
const AMOUNTS: [f64; 4] = [1.0, 2.0, 5.0, 10.0];

pub fn build(state: Entity<AppState>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Money::new(state, window, cx)).into()
}

/// The ledger with the words the view needs from the transcript.
struct Page {
    ledger: Ledger,
    agents: Vec<Agent>,
    /// What each of the dearest steps did.
    dearest: Vec<String>,
}

struct Agent {
    id: Id,
    name: String,
    title: String,
}

/// The catalogue may arrive after the session, so the background work reads it from here.
#[derive(Clone, Default)]
pub struct Catalogue(Arc<RwLock<Arc<Vec<ModelInfo>>>>);

impl Catalogue {
    pub fn take(&self, state: &Entity<AppState>, cx: &App) {
        let models = Arc::new(state.read(cx).store.models.clone());
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = models;
    }

    pub fn get(&self) -> Arc<Vec<ModelInfo>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

struct Money {
    state: Entity<AppState>,
    study: Entity<Study<Page>>,
    /// Dollars one session may cost.
    budget: Option<f64>,
    amount: Entity<InputState>,
    place: Place,
    /// Where the pointer is on the chart, 0 to 1.
    pointer: Option<f32>,
    /// Lists shown in full.
    open: HashSet<&'static str>,
    narrow: bool,
    tiny: bool,
    _subscriptions: Vec<Subscription>,
}

impl Money {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let catalogue = Catalogue::default();
        catalogue.take(&state, cx);
        let models = catalogue.clone();
        let study = Study::new(state.clone(), cx, move |case, moment| page(&case, moment, &models.get()));
        let budget = load_budget();
        let amount = cx.new(|cx| {
            let own = budget.filter(|budget| !AMOUNTS.contains(budget)).map(|budget| budget.to_string());
            InputState::new(window, cx).placeholder("Other").default_value(own.unwrap_or_default())
        });
        let subscriptions = vec![
            cx.observe(&study, |_, _, cx| cx.notify()),
            cx.subscribe(&state, move |this, state, signal, cx| {
                if matches!(signal, Signal::Store(Change::Catalog)) {
                    catalogue.take(&state, cx);
                    this.study.update(cx, |study, cx| study.again(cx));
                }
            }),
            cx.subscribe(&amount, |this, amount, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let typed = parse_amount(&amount.read(cx).value());
                    if typed.is_some() {
                        this.set_budget(typed, cx);
                    }
                }
            }),
        ];
        Self {
            state,
            study,
            budget,
            amount,
            place: Place::default(),
            pointer: None,
            open: HashSet::new(),
            narrow: false,
            tiny: false,
            _subscriptions: subscriptions,
        }
    }

    fn set_budget(&mut self, budget: Option<f64>, cx: &mut Context<Self>) {
        if self.budget == budget {
            return;
        }
        self.budget = budget;
        if let Some(path) = budget_path() {
            let text = serde_json::json!({ "session": budget }).to_string();
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = std::fs::write(path, text) {
                        tracing::warn!(%error, "the budget was not saved");
                    }
                })
                .detach();
        }
        cx.notify();
    }

    fn go(&self, page: &Page, step: &Moment, cx: &mut App) {
        if let Some(agent) = page.agents.get(step.record) {
            let root = page.agents.first().map_or_else(|| agent.id.clone(), |lead| lead.id.clone());
            kit::go_to(&self.state, &root, &agent.id, Some(step.at), cx);
        }
    }

    fn more(&self, key: &'static str, count: usize, cap: usize, cx: &mut Context<Self>) -> Option<Div> {
        let open = self.open.contains(key);
        (count > cap).then(|| {
            let label = if open { "Show fewer".to_owned() } else { format!("Show {} more", count - cap) };
            h_flex().child(Button::new(key).ghost().xsmall().label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    if !this.open.remove(key) {
                        this.open.insert(key);
                    }
                    cx.notify();
                },
            )))
        })
    }

    fn cap(&self, key: &'static str, cap: usize) -> usize {
        if self.open.contains(key) { usize::MAX } else { cap }
    }

    fn stats(&self, ledger: &Ledger, live: bool, p: Palette, cx: &App) -> Div {
        let total = spent(ledger, live);
        let (sent, wrote) = {
            let tokens = &ledger.tokens;
            (tokens.input + tokens.cache.read + tokens.cache.write, tokens.output + tokens.reasoning)
        };
        let label = match ledger.basis {
            Basis::Charged => "spent",
            Basis::Listed => "at catalogue prices, not charged",
            Basis::Unknown => "no prices known",
        };
        let money = |dollars: f64| if ledger.basis == Basis::Unknown { "-".to_owned() } else { kit::money(dollars) };
        let pace = &ledger.pace;
        let (now, now_label) = match () {
            () if pace.idle => ("Idle".to_owned(), "nothing is being spent"),
            () if pace.recent <= 0.0 => ("-".to_owned(), "no price in the last 5 minutes"),
            () => (money(pace.recent), "a minute, last 5 minutes"),
        };
        h_flex()
            .flex_wrap()
            .items_stretch()
            .gap_2()
            .child(kit::stat(money(total), label, p.text, p, cx))
            .child(kit::stat(now, now_label, if pace.recent > 0.0 { p.text } else { p.muted }, p, cx))
            .child(kit::stat(money(pace.whole), "a minute, while working", p.text, p, cx))
            .child(kit::stat(kit::count(sent + wrote), format!("tokens, {} written", kit::count(wrote)), p.text, p, cx))
    }

    fn budget_card(&self, ledger: &Ledger, live: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let total = spent(ledger, live);
        let choices = AMOUNTS.into_iter().map(|amount| {
            Button::new(("budget", amount as usize))
                .ghost()
                .xsmall()
                .label(format!("${amount:.0}"))
                .selected(self.budget == Some(amount))
                .on_click(cx.listener(move |this, _, _, cx| this.set_budget(Some(amount), cx)))
        });
        let head = h_flex()
            .flex_wrap()
            .gap_1()
            .child(div().flex_1().min_w(px(150.)).child(kit::title("Budget for each session", p)))
            .children(choices)
            .child(div().w(px(72.)).child(Input::new(&self.amount).xsmall().prefix(div().text_xs().child("$"))))
            .child(
                Button::new("budget-none")
                    .ghost()
                    .xsmall()
                    .label("None")
                    .selected(self.budget.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.set_budget(None, cx))),
            );
        let card = kit::card(p, cx).child(head);
        let Some(budget) = self.budget else {
            return card.child(kit::note("Choose an amount to see when it runs out at the current pace.", p));
        };
        if ledger.basis == Basis::Unknown {
            return card.child(kit::note("No prices are known for these models, so a budget cannot be followed.", p));
        }
        let (tone, text) = budget_words(ledger.outlook(budget, total), budget, live, p);
        let line = format!("{} of {}", kit::money(total), kit::money(budget));
        card.child(kit::bar((total / budget) as f32, tone, p).h(px(8.))).child(
            h_flex()
                .flex_wrap()
                .gap_x_3()
                .text_sm()
                .child(
                    div().flex_1().min_w(px(220.)).text_color(if tone == p.leaf { p.muted } else { tone }).child(text),
                )
                .child(div().text_color(p.muted).child(line)),
        )
    }

    fn chart_card(&self, page: &Arc<Page>, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let curve = &page.ledger.curve;
        let (from, to) = (*curve.at.first()?, *curve.at.last()?);
        let last = curve.at.len() - 1;
        if curve.total(last) <= 0.0 {
            return None;
        }
        let top = round_up(curve.total(last));
        let tones: Vec<Hsla> =
            (0..).zip(&curve.bands).map(|(ix, band)| agent_tint(band.record.map(|_| ix), p)).collect();
        let bands = curve
            .bands
            .iter()
            .zip(&tones)
            .map(|(band, tone)| (*tone, band.spent.iter().map(|spent| (spent / top) as f32).collect()));
        let chart = Chart { bands: bands.collect(), pointer: self.pointer, ..Default::default() };
        let point = self.pointer.map_or(last, |along| (along * last as f32).round() as usize).min(last);
        let read_out = match self.pointer {
            Some(_) => format!("{} after {}", kit::money(curve.total(point)), words::duration(curve.at[point] - from)),
            None => format!("{} in {}", kit::money(curve.total(last)), words::duration(to - from)),
        };
        let legend = curve.bands.iter().zip(&tones).enumerate().map(|(ix, (band, tone))| {
            let agent = band.record.and_then(|record| page.agents.get(record));
            let label = agent.map_or("Other agents", |agent| agent.title.as_str());
            let cost = band.spent.get(point).copied().unwrap_or_default();
            h_flex()
                .id(("money-legend", ix))
                .max_w(if self.tiny { relative(1.) } else { px(260.).into() })
                .gap_1p5()
                .text_xs()
                .text_color(p.muted)
                .child(kit::dot(*tone))
                .child(div().min_w_0().truncate().child(label.to_owned()))
                .child(div().flex_none().text_color(p.text).child(kit::money(cost)))
        });
        let place = self.place.clone();
        let seek = page.clone();
        let picture = div()
            .id("money-chart")
            .h(px(150.))
            .w_full()
            .cursor_pointer()
            .child(chart.draw(&self.place, p))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let along = Some(this.place.along(event.position));
                if this.pointer != along {
                    this.pointer = along;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.pointer.take().is_some() {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let at = &seek.ledger.curve.at;
                let point = (place.along(event.position()) * (at.len().saturating_sub(1)) as f32).round() as usize;
                let to = at.get(point).copied();
                this.state.update(cx, |state, cx| state.seek(to, cx));
            }));
        Some(
            kit::card(p, cx)
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(kit::title("Spent over time", p))
                        .child(div().text_sm().text_color(p.muted).child(read_out)),
                )
                .child(v_flex().gap_1().child(scale(kit::money(top), "", p)).child(picture).child(scale(
                    "Start",
                    words::duration(to - from),
                    p,
                )))
                .child(h_flex().flex_wrap().gap_x_4().gap_y_1().children(legend))
                .child(
                    kit::note("Each step's price is spread evenly over the time it took. Click to go there.", p)
                        .text_xs(),
                ),
        )
    }

    fn purposes(&self, page: &Arc<Page>, p: Palette, cx: &mut Context<Self>) -> Div {
        let ledger = &page.ledger;
        let basis = ledger.basis;
        let most =
            ledger.purposes.iter().map(|purpose| amount(basis, purpose.cost(), purpose.tokens())).fold(0.0, f64::max);
        let rows = ledger.purposes.iter().enumerate().map(|(ix, purpose)| {
            let tone = tint(purpose.kind, p);
            let name = purpose_name(purpose.kind);
            let all = amount(basis, purpose.cost(), purpose.tokens());
            let sent = amount(basis, purpose.sent, purpose.sent_tokens);
            let wrote = amount(basis, purpose.wrote, purpose.wrote_tokens);
            let bar = div().h(px(6.)).w_full().rounded(p.corners.small).bg(p.lifted).overflow_hidden().child(
                h_flex()
                    .h_full()
                    .child(div().h_full().bg(tone).w(relative(share(sent, most))))
                    .child(div().h_full().bg(mix(tone, p.text, 0.45)).w(relative(share(wrote, most)))),
            );
            let tip = format!(
                "About {} tokens sent and {} written. Click for the step that spent most on it.",
                kit::count(purpose.sent_tokens),
                kit::count(purpose.wrote_tokens)
            );
            let jump = page.clone();
            self.line(("purpose", ix), name, p)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(kit::dot(tone))
                .child(cell_name(name.to_owned(), None, p))
                .when(!self.narrow, |row| row.child(div().w(px(120.)).flex_none().child(bar)))
                .children(self.numbers([
                    (show(basis, sent), p.muted),
                    (show(basis, wrote), p.muted),
                    (show(basis, all), p.text),
                ]))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(step) = jump.ledger.purposes.get(ix).and_then(|purpose| purpose.peak.as_ref()) {
                        this.go(&jump, step, cx);
                    }
                }))
        });
        let mut about = "The server gives one price per step. The split is an estimate from the length of the texts: \
                         everything an agent has read is sent again with each later step."
            .to_owned();
        if ledger.loose {
            about.push_str(
                " Here the server counts far more tokens than the visible text explains, so treat it as rough.",
            );
        }
        kit::card(p, cx)
            .child(kit::title("What it was for, about", p))
            .child(v_flex().child(self.head("Kind", 120., &["Sent", "Written", "Total"], p)).children(rows))
            .child(kit::note(about, p).text_xs())
    }

    fn agents(&self, page: &Arc<Page>, live: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let ledger = &page.ledger;
        let basis = ledger.basis;
        let most = ledger
            .agents
            .iter()
            .map(|agent| amount(basis, agent.sum.cost, agent.sum.tokens.total()))
            .fold(0.0, f64::max);
        let rows = ledger.agents.iter().take(self.cap("money-agents", AGENTS)).enumerate().filter_map(|(ix, slice)| {
            let agent = page.agents.get(slice.record)?;
            let band = ledger.curve.bands.iter().position(|band| band.record == Some(slice.record));
            let tone = agent_tint(band, p);
            let own = amount(basis, slice.sum.cost, slice.sum.tokens.total());
            let gap = live.then_some(slice.gap).filter(|gap| *gap > 0.0);
            let mut detail = vec![agent.name.clone(), plural(slice.sum.steps, "step")];
            if slice.running && live {
                detail.push("working".into());
            }
            if let Some(gap) = gap {
                detail.push(format!("{} more outside its steps", kit::money(gap)));
            }
            let id = agent.id.clone();
            let root = page.agents.first().map_or_else(|| id.clone(), |lead| lead.id.clone());
            let peak = slice.peak.as_ref().map(|step| step.at);
            Some(
                self.line(("money-agent", ix), agent.title.clone(), p)
                    .child(kit::dot(tone))
                    .child(cell_name(agent.title.clone(), Some(detail.join(" · ")), p))
                    .when(!self.narrow, |row| {
                        row.child(div().w(px(120.)).flex_none().child(kit::bar(share(own, most), tone, p)))
                    })
                    .children(match basis {
                        Basis::Unknown => vec![number(kit::count(slice.sum.tokens.total()), p.text)],
                        _ => self.numbers([
                            (kit::count(slice.sum.tokens.total()), p.muted),
                            (cents(slice.sum.cost), p.text),
                        ]),
                    })
                    .tooltip(|window, cx| Tooltip::new("Go to its dearest step").build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        kit::go_to(&this.state, &root, &id, peak, cx);
                    })),
            )
        });
        let columns: &[&'static str] = if basis == Basis::Unknown { &["Tokens"] } else { &["Tokens", "Cost"] };
        kit::card(p, cx)
            .child(kit::title("By agent", p))
            .child(v_flex().child(self.head("Agent", 120., columns, p)).children(rows))
            .children(self.more("money-agents", ledger.agents.len(), AGENTS, cx))
    }

    fn models(&self, ledger: &Ledger, p: Palette, cx: &mut Context<Self>) -> Div {
        let basis = ledger.basis;
        let state = self.state.read(cx);
        let rows: Vec<Div> = ledger
            .models
            .iter()
            .map(|slice| {
                let known = state.store.models.iter().find(|known| {
                    known.id == slice.model.id && known.provider == slice.model.provider && !known.name.is_empty()
                });
                let name = known.map_or(slice.model.id.as_str(), |known| known.name.as_str());
                let tokens = &slice.sum.tokens;
                let sent = tokens.input + tokens.cache.read + tokens.cache.write;
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .child(cell_name(name.to_owned(), Some(plural(slice.sum.steps, "step")), p))
                    .children(self.numbers([
                        (kit::count(sent), p.muted),
                        (kit::count(tokens.output + tokens.reasoning), p.muted),
                        (show(basis, amount(basis, slice.sum.cost, tokens.total())), p.text),
                    ]))
            })
            .collect();
        kit::card(p, cx)
            .child(kit::title("By model", p))
            .child(v_flex().child(self.head("Model", 0., &["Sent", "Written", "Total"], p)).children(rows))
    }

    fn swaps(&self, ledger: &Ledger, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if ledger.swaps.is_empty() {
            return None;
        }
        let now = ledger.steps_cost;
        let shown: Vec<&Swap> = ledger.swaps.iter().take(self.cap("money-swaps", SWAPS)).collect();
        let most = shown.iter().map(|swap| swap.cost).fold(now, f64::max);
        let rows = shown.iter().enumerate().map(|(ix, swap)| {
            let tone = if swap.cost <= now { p.leaf } else { p.muted };
            let mut detail = vec![swap.model.provider.clone()];
            if swap.used {
                detail.push("used here".into());
            }
            if swap.small {
                detail.push("too small for the biggest step".into());
            }
            if swap.no_cache {
                detail.push("no price for cached tokens".into());
            }
            h_flex()
                .id(("money-swap", ix))
                .px_2()
                .py_1()
                .gap_2()
                .child(cell_name(swap.name.clone(), Some(detail.join(" · ")), p))
                .when(!self.narrow, |row| {
                    row.child(div().w(px(120.)).flex_none().child(kit::bar(share(swap.cost, most), tone, p)))
                })
                .children(self.numbers([(against(swap.cost, now), tone), (cents(swap.cost), p.text)]))
        });
        Some(
            kit::card(p, cx)
                .child(kit::title("The same tokens on another model", p))
                .child(v_flex().child(self.head("Model", 120., &["Than now", "Cost"], p)).children(rows))
                .children(self.more("money-swaps", ledger.swaps.len(), SWAPS, cx))
                .child(
                    kit::note(
                        "This only swaps the prices. Another model would have read, thought and written different \
                         amounts, and may have needed more or fewer steps.",
                        p,
                    )
                    .text_xs(),
                ),
        )
    }

    fn savings(&self, ledger: &Ledger, p: Palette, cx: &App) -> Div {
        let card = kit::card(p, cx).child(kit::title("Cache", p));
        let Some(savings) = &ledger.savings else {
            return card
                .child(kit::note("These models have no price for cached tokens, so savings cannot be told.", p));
        };
        let saved = savings.full - savings.paid;
        let hits = savings.hits * 100.0;
        let mut text = if saved >= 0.0 {
            format!(
                "{hits:.0}% of the tokens sent came from the cache. At full price they would have cost {} instead of {}.",
                kit::money(savings.full),
                kit::money(savings.paid)
            )
        } else {
            format!("Filling the cache has cost {} more than it saved so far.", kit::money(-saved))
        };
        if savings.unpriced > 0 {
            text.push_str(&format!(" {} left out, for want of a price.", plural(savings.unpriced, "step")));
        }
        card.when(saved >= 0.0, |card| {
            card.child(
                h_flex()
                    .gap_3()
                    .child(div().flex_none().text_xl().text_color(p.leaf).child(format!("{} saved", kit::money(saved))))
                    .child(kit::bar(savings.hits as f32, p.leaf, p)),
            )
        })
        .child(kit::note(text, p))
        .child(
            kit::note("Worked out from catalogue prices, for what was sent and not for what was written.", p).text_xs(),
        )
    }

    fn dearest(&self, page: &Arc<Page>, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if page.ledger.dearest.is_empty() {
            return None;
        }
        let rows = page.ledger.dearest.iter().zip(&page.dearest).enumerate().map(|(ix, (step, did))| {
            let title = page.agents.get(step.record).map_or("", |agent| agent.title.as_str());
            let jump = page.clone();
            let detail = format!("{title} · {} sent, {} written", kit::count(step.sent), kit::count(step.wrote));
            self.line(("dearest", ix), did.clone(), p)
                .child(cell_name(did.clone(), Some(detail), p))
                .child(number(cents(step.cost), p.text))
                .tooltip(|window, cx| Tooltip::new("Go to this step").build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(step) = jump.ledger.dearest.get(ix) {
                        this.go(&jump, step, cx);
                    }
                }))
        });
        Some(kit::card(p, cx).child(kit::title("Dearest steps", p)).child(v_flex().children(rows)))
    }

    fn line(&self, id: impl Into<gpui_kit::ElementId>, label: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
        kit::row(id, label, p).w_full()
    }

    /// The numbers a row ends in. Only the last one stays when there is no room.
    fn numbers<const N: usize>(&self, all: [(String, Hsla); N]) -> Vec<Div> {
        let skip = if self.tiny { N.saturating_sub(1) } else { 0 };
        all.into_iter().skip(skip).map(|(text, tone)| number(text, tone)).collect()
    }

    /// Column names over a table whose rows end in as many numbers.
    fn head(&self, name: &'static str, bar: f32, columns: &[&'static str], p: Palette) -> Div {
        h_flex()
            .px_2()
            .pb_1()
            .gap_2()
            .text_xs()
            .text_color(p.faint)
            .child(div().flex_1().min_w_0().child(name))
            .when(bar > 0.0 && !self.narrow, |row| row.child(div().w(px(bar)).flex_none()))
            .children(
                columns
                    .iter()
                    .skip(if self.tiny { columns.len() - 1 } else { 0 })
                    .map(|column| div().w(px(64.)).flex_none().text_right().child(*column)),
            )
    }

    fn remarks(&self, ledger: &Ledger, live: bool, p: Palette, cx: &App) -> Option<Div> {
        let mut lines = Vec::new();
        if !live {
            lines.push("You are looking at an earlier moment. Only steps that had finished by then count.".to_owned());
        }
        lines.extend(live.then(|| gap_words(ledger, self.study_partial(cx))).flatten());
        if ledger.basis == Basis::Charged && ledger.free > 0 && ledger.free_listed > 0.0 {
            lines.push(format!(
                "{} charged nothing. At catalogue prices that would be about {}.",
                plural(ledger.free, "step"),
                kit::money(ledger.free_listed)
            ));
        }
        (!lines.is_empty()).then(|| v_flex().gap_1().children(lines.into_iter().map(|line| kit::note(line, p))))
    }

    fn study_partial(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        let older = |id: &Id| state.store.transcript(id).is_some_and(|transcript| transcript.older.is_some());
        state.family().iter().any(older)
    }
}

impl Render for Money {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.state.read(cx).active.is_none() {
            return kit::empty("Open a session to see what it cost.", p).into_any_element();
        }
        let Some(page) = self.study.read(cx).answer.clone() else {
            return kit::empty("Adding up the steps.", p).into_any_element();
        };
        let live = self.state.read(cx).is_live();
        let ledger = &page.ledger;
        if ledger.steps == 0 {
            return kit::empty("No step has started yet. What it costs shows here once the first one finishes.", p)
                .into_any_element();
        }
        let parts: Vec<AnyElement> = [
            Some(self.stats(ledger, live, p, cx)),
            self.remarks(ledger, live, p, cx),
            Some(self.budget_card(ledger, live, p, cx)),
            self.chart_card(&page, p, cx),
            Some(self.purposes(&page, p, cx)),
            Some(self.agents(&page, live, p, cx)),
            Some(self.models(ledger, p, cx)),
            self.swaps(ledger, p, cx),
            Some(self.savings(ledger, p, cx)),
            self.dearest(&page, p, cx),
        ]
        .into_iter()
        .flatten()
        .map(|part| part.flex_none().into_any_element())
        .collect();
        let (measure, narrow, tiny) = (cx.weak_entity(), self.narrow, self.tiny);
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let width = f32::from(bounds.size.width);
                        let next = (width < NARROW, width < TINY);
                        if next != (narrow, tiny) {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        (this.narrow, this.tiny) = next;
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
            .child(kit::page("money").gap_3().children(parts))
            .into_any_element()
    }
}

fn page(case: &Case, moment: Millis, models: &[ModelInfo]) -> Page {
    let ledger = Ledger::of(case, moment, models);
    let dearest = ledger.dearest.iter().map(|step| did(case, step)).collect();
    let agents = case.records.iter().map(|record| Agent {
        id: record.info.id.clone(),
        name: record.agent().to_owned(),
        title: record.title().to_owned(),
    });
    Page { agents: agents.collect(), dearest, ledger }
}

/// What a step did, in one line.
fn did(case: &Case, step: &Moment) -> String {
    let messages = case.records.get(step.record).map(|record| record.messages.as_slice()).unwrap_or_default();
    let Some(MessageBody::Assistant(assistant)) =
        messages.iter().find(|message| message.id == step.message).map(|message| &message.body)
    else {
        return "A step".into();
    };
    let mut tools =
        assistant.content.iter().filter_map(|part| if let Part::Tool(tool) = part { Some(tool) } else { None });
    if let Some(first) = tools.next() {
        return match tools.count() {
            0 => words::action(first),
            rest => format!("{} and {rest} more", words::action(first)),
        };
    }
    let said = assistant.content.iter().find_map(|part| match part {
        Part::Text { text } => text.lines().map(str::trim).find(|line| !line.is_empty()),
        _ => None,
    });
    said.map_or_else(|| "Thinking".into(), |line| line.chars().take(160).collect())
}

/// The session's cost so far. The server's own total is ahead of its steps while one runs.
fn spent(ledger: &Ledger, live: bool) -> f64 {
    if live && ledger.basis == Basis::Charged { ledger.session_cost.max(ledger.steps_cost) } else { ledger.steps_cost }
}

fn gap_words(ledger: &Ledger, partial: bool) -> Option<String> {
    let gap = ledger.gap()?;
    let (steps, session) = (kit::money(ledger.steps_cost), kit::money(ledger.session_cost));
    if gap < 0.0 {
        return Some(format!(
            "The steps here add up to {steps}, more than the {session} the server counts. It does not say why."
        ));
    }
    let mut text =
        format!("The steps here add up to {steps}. The server counts {session}, so {} is missing.", kit::money(gap));
    let mut why = Vec::new();
    if partial {
        why.push("older steps are not loaded".to_owned());
    }
    if ledger.unseen > 0 {
        why.push(format!(
            "{} no steps here",
            if ledger.unseen == 1 { "1 agent has".into() } else { format!("{} agents have", ledger.unseen) }
        ));
    }
    if ledger.open > 0 {
        why.push(format!(
            "{} still running",
            if ledger.open == 1 { "1 step is".into() } else { format!("{} steps are", ledger.open) }
        ));
    }
    if ledger.summaries > 0 {
        why.push("the price of summaries is not sent to the app".to_owned());
    }
    match why.as_slice() {
        [] => text.push_str(" It does not say what for."),
        why => text.push_str(&format!(" It may include this: {}.", why.join(", "))),
    }
    Some(text)
}

fn budget_words(outlook: Outlook, budget: f64, live: bool, p: Palette) -> (Hsla, String) {
    match outlook {
        Outlook::Over { by } => (p.amber, format!("Over the budget by {}.", kit::money(by))),
        Outlook::Holding { left } => {
            let calm = if live { "Nothing is being spent right now." } else { "Nothing was being spent then." };
            (if left < budget * 0.1 { p.amber } else { p.leaf }, format!("{} left. {calm}", kit::money(left)))
        }
        Outlook::Lasts { left, minutes, recent } => {
            let tone = if minutes < 15.0 || left < budget * 0.1 { p.amber } else { p.leaf };
            let pace = if recent { "this" } else { "the session's usual" };
            (tone, format!("At {pace} pace the budget runs out {}.", in_words(minutes)))
        }
    }
}

fn in_words(minutes: f64) -> String {
    match minutes {
        m if m < 1.0 => "in less than a minute".into(),
        m if m < 1.5 => "in about a minute".into(),
        m if m < 90.0 => format!("in about {m:.0} minutes"),
        m if m < 48.0 * 60.0 => format!("in about {:.0} hours", m / 60.0),
        _ => "in more than two days".into(),
    }
}

fn purpose_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Read => "Reading files",
        Kind::Search => "Searching",
        Kind::Run => "Commands and checks",
        Kind::Edit => "Editing",
        Kind::Web => "Web pages",
        Kind::Agent => "Handing work to agents",
        Kind::Words => "Its own words",
        kind => kind.label(),
    }
}

/// "62% less", "2.4x", "the same".
fn against(cost: f64, now: f64) -> String {
    match cost / now {
        _ if now <= 0.0 => String::new(),
        ratio if ratio < 0.99 => format!("{:.0}% less", (1.0 - ratio) * 100.0),
        ratio if ratio < 1.01 => "same".into(),
        ratio if ratio < 2.0 => format!("{:.0}% more", (ratio - 1.0) * 100.0),
        ratio => format!("{ratio:.1}x"),
    }
}

fn amount(basis: Basis, dollars: f64, tokens: f64) -> f64 {
    if basis == Basis::Unknown { tokens } else { dollars }
}

fn show(basis: Basis, amount: f64) -> String {
    if basis == Basis::Unknown { kit::count(amount) } else { cents(amount) }
}

/// Money in whole cents, for columns that must line up.
fn cents(dollars: f64) -> String {
    match dollars {
        d if d < 0.000_05 => "-".into(),
        d if d < 0.005 => "<$0.01".into(),
        d => format!("${d:.2}"),
    }
}

fn share(part: f64, whole: f64) -> f32 {
    if whole > 0.0 { (part / whole) as f32 } else { 0.0 }
}

pub fn plural(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}

fn number(text: String, tone: Hsla) -> Div {
    div().w(px(64.)).flex_none().text_right().text_sm().text_color(tone).child(text)
}

fn cell_name(name: String, detail: Option<String>, p: Palette) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_sm().child(name))
        .children(detail.map(|detail| div().truncate().text_xs().text_color(p.muted).child(detail)))
}

pub fn scale(left: impl Into<SharedString>, right: impl Into<SharedString>, p: Palette) -> Div {
    h_flex().justify_between().text_xs().text_color(p.faint).child(left.into()).child(right.into())
}

/// "5", "$5", "5.50". Nothing for anything that is not an amount.
fn parse_amount(text: &str) -> Option<f64> {
    let amount = text.trim().trim_start_matches('$').trim().replace(',', ".").parse::<f64>().ok()?;
    (amount.is_finite() && amount > 0.0).then_some(amount)
}

fn budget_path() -> Option<PathBuf> {
    Some(settings::path()?.with_extension("budget.json"))
}

fn load_budget() -> Option<f64> {
    let text = std::fs::read_to_string(budget_path()?).ok()?;
    let saved = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    saved.get("session")?.as_f64().filter(|budget| *budget > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_is_a_positive_number() {
        assert_eq!(parse_amount(" $5.50 "), Some(5.5));
        assert_eq!(parse_amount("5,5"), Some(5.5));
        assert_eq!(parse_amount("0"), None);
        assert_eq!(parse_amount("lots"), None);
        assert_eq!(parse_amount("inf"), None);
    }

    #[test]
    fn a_price_is_compared_in_words() {
        assert_eq!(against(0.38, 1.0), "62% less");
        assert_eq!(against(2.4, 1.0), "2.4x");
        assert_eq!(against(1.0, 1.0), "same");
        assert_eq!(in_words(12.2), "in about 12 minutes");
    }
}
