//! Context X-ray: what one agent's window held at every step, and what sits in it now.

use std::sync::Arc;

use banyan_client::insight::context::{Carried, Column, Fate, Scan, scan};
use banyan_client::insight::window::{ByKind, Kind};
use banyan_client::{Change, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClickEvent, Context, Div, Entity, Hsla, MouseMoveEvent, Role, Subscription, Window,
    canvas, div, px, relative,
};

use super::bands::{Chart, Place, round_up, tint};
use super::kit;
use super::ledger::{Catalogue, plural, scale};
use super::study::Study;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

/// Below the first width the list drops its bars, below the second its costs too.
const NARROW: f32 = 520.0;
const TINY: f32 = 380.0;
const AGENTS: usize = 8;
const ITEMS: usize = 10;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| XRay::new(state, cx)).into()
}

struct XRay {
    state: Entity<AppState>,
    study: Entity<Study<Vec<Scan>>>,
    /// The agent picked here. None follows the one whose chat shows.
    picked: Option<Id>,
    place: Place,
    /// Where the pointer is on the chart, 0 to 1.
    pointer: Option<f32>,
    all_agents: bool,
    all_items: bool,
    only_waste: bool,
    narrow: bool,
    tiny: bool,
    _subscriptions: Vec<Subscription>,
}

impl XRay {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let catalogue = Catalogue::default();
        catalogue.take(&state, cx);
        let models = catalogue.clone();
        let study = Study::new(state.clone(), cx, move |case, _| scan(&case, &models.get()));
        let subscriptions = vec![
            cx.observe(&study, |_, _, cx| cx.notify()),
            cx.subscribe(&state, move |this, state, signal, cx| match signal {
                Signal::Store(Change::Catalog) => {
                    catalogue.take(&state, cx);
                    this.study.update(cx, |study, cx| study.again(cx));
                }
                Signal::Active | Signal::Focus => {
                    this.picked = None;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        Self {
            state,
            study,
            picked: None,
            place: Place::default(),
            pointer: None,
            all_agents: false,
            all_items: false,
            only_waste: false,
            narrow: false,
            tiny: false,
            _subscriptions: subscriptions,
        }
    }

    fn agents(&self, scans: &[Scan], chosen: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let cap = if self.all_agents { usize::MAX } else { AGENTS };
        // The chosen agent stays in sight, however many there are.
        let shown = scans.iter().enumerate().filter(|(ix, _)| *ix < cap || *ix == chosen);
        let chips = shown.map(|(ix, scan)| {
            let active = ix == chosen;
            let fill = scan.limit.filter(|_| !scan.columns.is_empty()).map(|limit| scan.next / limit);
            let id = scan.id.clone();
            let tip = scan.title.clone();
            h_flex()
                .id(("xray-agent", ix))
                .role(Role::Button)
                .aria_label(scan.title.clone())
                .aria_selected(active)
                .tab_index(0)
                .max_w(if self.tiny { relative(1.) } else { px(210.).into() })
                .h(px(24.))
                .px_2()
                .gap_1p5()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(if active { p.line_strong } else { p.line })
                .when(active, |chip| chip.bg(p.lifted))
                .hover(|chip| chip.bg(p.lifted))
                .focus_visible(|chip| chip.bg(p.lifted).border_color(p.lime))
                .cursor_pointer()
                .text_xs()
                .child(div().min_w_0().truncate().child(scan.title.clone()))
                .child(div().flex_none().text_color(p.muted).child(match fill {
                    Some(fill) => percent(fill),
                    None => "new".into(),
                }))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.picked = Some(id.clone());
                    this.pointer = None;
                    this.all_items = false;
                    cx.notify();
                }))
        });
        h_flex().flex_wrap().gap_1p5().children(chips).when(scans.len() > AGENTS, |row| {
            let label =
                if self.all_agents { "Show fewer".into() } else { format!("Show {} more", scans.len() - AGENTS) };
            row.child(Button::new("xray-agents").ghost().xsmall().label(label).on_click(cx.listener(
                |this, _, _, cx| {
                    this.all_agents = !this.all_agents;
                    cx.notify();
                },
            )))
        })
    }

    fn stats(&self, scan: &Scan, p: Palette, cx: &App) -> Div {
        let fill = scan.limit.map(|limit| scan.next / limit);
        let tone = if fill.is_some_and(|fill| fill > 0.8) { p.amber } else { p.text };
        let filled = match (fill, scan.limit) {
            (Some(fill), Some(limit)) => {
                format!("tokens in the window, about {} of {}", percent(fill), kit::count(limit))
            }
            _ => "tokens in the window, about. Its limit is not known".into(),
        };
        let room = match scan.room() {
            Some(0) => ("None".to_owned(), "the next step may not fit".to_owned()),
            Some(room) if room > 999 => ("999+".to_owned(), "more steps fit".to_owned()),
            Some(room) => (room.to_string(), "more steps fit, at the recent growth".to_owned()),
            None => ("-".to_owned(), "too early to tell when it is full".to_owned()),
        };
        let again = scan.next_cost.map_or_else(|| "-".to_owned(), kit::money);
        let (count, tokens, _) = scan.waste;
        let idle_tone = if tokens > scan.next * 0.1 { p.amber } else { p.text };
        h_flex()
            .flex_wrap()
            .items_stretch()
            .gap_2()
            .child(kit::stat(kit::count(scan.next), filled, tone, p, cx))
            .child(kit::stat(room.0, room.1, p.text, p, cx))
            .child(kit::stat(again, "about, to send it all once more", p.text, p, cx))
            .child(kit::stat(
                if count == 0 { "Nothing".to_owned() } else { kit::count(tokens) },
                if count == 0 {
                    "carried for nothing".into()
                } else {
                    format!("tokens carried for nothing, {}", plural(count, "item"))
                },
                idle_tone,
                p,
                cx,
            ))
    }

    fn chart(&self, scans: &Arc<Vec<Scan>>, chosen: usize, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let scan = scans.get(chosen)?;
        let count = scan.columns.len();
        let most = scan.columns.iter().map(Column::total).fold(0.0, f64::max);
        // Far below the limit the bands would be a thin strip, so the chart then stops at the fullest step.
        let limit = scan.limit.filter(|limit| most > limit * 0.3);
        let top = limit.map_or_else(|| round_up(most), |limit| limit.max(most) * 1.04);
        let kinds: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|kind| scan.columns.iter().any(|column| column.sent[*kind as usize] >= 1.0))
            .collect();
        let bands = kinds.iter().map(|kind| {
            let heights = scan.columns.iter().map(|column| (column.sent[*kind as usize] / top) as f32).collect();
            (tint(*kind, p), heights)
        });
        let marks = scan.columns.iter().enumerate().filter(|(_, column)| column.compacted);
        let at = self.pointer.map(|along| ((along * count as f32) as usize).min(count.saturating_sub(1)));
        let chart = Chart {
            bands: bands.collect(),
            columns: true,
            level: limit.map(|limit| ((limit / top) as f32, p.coral)),
            marks: marks.map(|(ix, _)| (ix as f32 / count as f32, p.muted)).collect(),
            pointer: at.map(|ix| (ix as f32 + 0.5) / count as f32),
        };
        let column = scan.columns.get(at.unwrap_or(count.saturating_sub(1)))?;
        let step = scan.window.steps.get(column.step)?;
        let guess = if step.reported() { "" } else { "about " };
        let mut read_out = format!(
            "Step {} of {}, {guess}{} sent",
            column.step + 1,
            scan.window.steps.len(),
            kit::count(column.total())
        );
        if let Some(cost) = step.worth().filter(|cost| *cost > 0.0) {
            read_out.push_str(&format!(", {}", kit::money(cost)));
        }
        let summed = scan.columns.iter().any(|column| column.compacted);
        let level = match (limit, scan.limit) {
            (Some(limit), _) => format!("Limit {}", kit::count(limit)),
            (None, Some(limit)) => format!("{}, limit {}", kit::count(top), kit::count(limit)),
            _ => kit::count(top),
        };
        let (place, all) = (self.place.clone(), scans.clone());
        let picture = div()
            .id("xray-chart")
            .h(px(200.))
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
                let Some(scan) = all.get(chosen) else { return };
                let ix = (place.along(event.position()) * scan.columns.len() as f32) as usize;
                let column = scan.columns.get(ix.min(scan.columns.len().saturating_sub(1)));
                if let Some(step) = column.and_then(|column| scan.window.steps.get(column.step)) {
                    // Its size is reported when it ends, so that is the moment to look at.
                    let root = all.first().map_or_else(|| scan.id.clone(), |lead| lead.id.clone());
                    kit::go_to(&this.state, &root, &scan.id, Some(step.end.unwrap_or(step.at)), cx);
                }
            }));
        let mut about = "The totals are the server's. What they hold is an estimate from the length of the texts. \
                         Click a step to go there."
            .to_owned();
        if scan.window.loose {
            about.push_str(
                " Here the server counts far more tokens than the visible text explains, so treat it as rough.",
            );
        }
        Some(
            kit::card(p, cx)
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_between()
                        .gap_x_3()
                        .child(kit::title("What it was sent at every step", p))
                        .child(div().text_sm().text_color(p.muted).child(read_out)),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(scale(level, if summed { "Upright lines: older steps were summarised" } else { "" }, p))
                        .child(picture)
                        .child(scale("Step 1", format!("Step {}", scan.window.steps.len()), p)),
                )
                .child(self.legend(&kinds, &column.sent, p))
                .child(kit::note(about, p).text_xs()),
        )
    }

    fn legend(&self, kinds: &[Kind], sent: &ByKind, p: Palette) -> Div {
        let total: f64 = sent.iter().sum::<f64>().max(1.0);
        h_flex().flex_wrap().gap_x_4().gap_y_1().children(kinds.iter().map(|kind| {
            let tokens = sent[*kind as usize];
            h_flex().gap_1p5().text_xs().text_color(p.muted).child(kit::dot(tint(*kind, p))).child(kind.label()).child(
                div().text_color(p.text).child(match tokens {
                    none if none < 1.0 => "-".into(),
                    tokens => format!("{} · {}", kit::count(tokens), percent(tokens / total)),
                }),
            )
        }))
    }

    fn heavy(&self, scans: &Arc<Vec<Scan>>, chosen: usize, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let scan = scans.get(chosen)?;
        let (count, _, cost) = scan.waste;
        let only_waste = self.only_waste && count > 0;
        let listed: Vec<(usize, &Carried)> =
            scan.heavy.iter().enumerate().filter(|(_, carried)| !only_waste || carried.fate.is_waste()).collect();
        let most = listed.first().map_or(1.0, |(_, carried)| carried.item.size);
        let cap = if self.all_items { usize::MAX } else { ITEMS };
        let rows = listed.iter().take(cap).map(|(ix, carried)| {
            let item = &carried.item;
            let (verdict, tip, tone) = verdict(&carried.fate, p);
            let hidden = *ix < scan.heavy.len() && item.at <= 0.0;
            let mut detail = vec![what(carried)];
            if let Some(since) = item.since.filter(|_| !hidden) {
                detail.push(format!("since step {}", since + 1));
            }
            detail.push(match carried.repeats {
                0 if item.since.is_none() => "not sent yet".into(),
                0 => "sent once".into(),
                repeats => {
                    format!("sent again {}", if repeats == 1 { "once".into() } else { format!("{repeats} times") })
                }
            });
            let (all, ix) = (scans.clone(), *ix);
            let share = (item.size / most) as f32;
            kit::row(("xray-item", ix), item.label.clone(), p)
                .w_full()
                .child(kit::dot(tint(item.kind, p)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_sm().child(item.label.clone()))
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_1p5()
                                .text_xs()
                                .text_color(p.muted)
                                .child(div().min_w_0().truncate().child(detail.join(" · ")))
                                .when(!self.tiny, |line| {
                                    line.children(
                                        verdict.clone().map(|text| div().flex_none().text_color(tone).child(text)),
                                    )
                                }),
                        )
                        .when(self.tiny, |cell| {
                            cell.children(verdict.map(|text| div().truncate().text_xs().text_color(tone).child(text)))
                        }),
                )
                .when(!self.narrow, |row| {
                    row.child(div().w(px(100.)).flex_none().child(kit::bar(share, tint(item.kind, p), p)))
                })
                .child(number(kit::count(item.size), p.text))
                .when(scan.priced && !self.tiny, |row| row.child(number(cents(item.carried), p.muted)))
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(scan) = all.get(chosen) else { return };
                    let Some(item) = scan.heavy.get(ix).map(|carried| &carried.item) else { return };
                    let first = scan.window.steps.first().map(|step| step.at);
                    let at = if item.at > 0.0 { Some(item.at) } else { first };
                    let root = all.first().map_or_else(|| scan.id.clone(), |lead| lead.id.clone());
                    kit::go_to(&this.state, &root, &scan.id, at, cx);
                }))
        });
        let head = h_flex()
            .px_2()
            .pb_1()
            .gap_2()
            .text_xs()
            .text_color(p.faint)
            .child(div().flex_1().min_w_0().child("Item"))
            .when(!self.narrow, |row| row.child(div().w(px(100.)).flex_none()))
            .child(number("Tokens".into(), p.faint).text_xs())
            .when(scan.priced && !self.tiny, |row| row.child(number("Resending".into(), p.faint).text_xs()));
        let sum = match count {
            0 => "Nothing that was read here has been carried along without being used.".to_owned(),
            _ => {
                let spent = if scan.priced && cost > 0.0 {
                    format!(
                        " Sending {} again has cost about {}.",
                        if count == 1 { "it" } else { "them" },
                        kit::money(cost)
                    )
                } else {
                    String::new()
                };
                format!("{} read and not used since, or read twice.{spent}", was(count))
            }
        };
        let more = listed.len().saturating_sub(ITEMS);
        Some(
            kit::card(p, cx)
                .child(
                    h_flex().justify_between().gap_3().child(kit::title("Biggest things in the window now", p)).when(
                        count > 0,
                        |row| {
                            row.child(
                                Button::new("xray-waste")
                                    .ghost()
                                    .xsmall()
                                    .label(if only_waste { "Show all" } else { "Only unused" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.only_waste = !this.only_waste;
                                        cx.notify();
                                    })),
                            )
                        },
                    ),
                )
                .child(kit::note(sum, p))
                .child(v_flex().child(head).children(rows))
                .when(more > 0, |card| {
                    let label = if self.all_items { "Show fewer".into() } else { format!("Show {more} more") };
                    card.child(h_flex().child(Button::new("xray-items").ghost().xsmall().label(label).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.all_items = !this.all_items;
                            cx.notify();
                        }),
                    )))
                })
                .child(
                    kit::note(
                        "Sizes are estimates. Used means a later step edits the file, names it, or uses a name that \
                         first showed up in it. An agent can also learn from a text without leaving such a trace.",
                        p,
                    )
                    .text_xs(),
                ),
        )
    }
}

impl Render for XRay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        if state.active.is_none() {
            return kit::empty("Open a session to see what fills its agents' windows.", p).into_any_element();
        }
        let Some(scans) = self.study.read(cx).answer.clone() else {
            return kit::empty("Reading the steps.", p).into_any_element();
        };
        let wanted = self.picked.as_ref().or(state.shown());
        let chosen = scans.iter().position(|scan| Some(&scan.id) == wanted).unwrap_or_default();
        let Some(scan) = scans.get(chosen) else {
            return kit::empty("This session has no steps yet.", p).into_any_element();
        };
        let mut parts = vec![self.agents(&scans, chosen, p, cx)];
        if scan.columns.is_empty() {
            parts.push(
                div()
                    .py_8()
                    .child(kit::note("This agent has not taken a step yet, so nothing was sent.", p).text_center()),
            );
        } else {
            parts.push(self.stats(scan, p, cx));
            parts.extend(self.chart(&scans, chosen, p, cx));
            parts.extend(self.heavy(&scans, chosen, p, cx));
        }
        let parts: Vec<AnyElement> = parts.into_iter().map(|part| part.flex_none().into_any_element()).collect();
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
            .child(kit::page("xray").gap_3().children(parts))
            .into_any_element()
    }
}

/// What kind of thing an item is, in a word or two.
fn what(carried: &Carried) -> String {
    match carried.item.kind {
        Kind::Prompt if carried.item.at <= 0.0 => "Not shown by the server",
        Kind::Prompt => "Prompt",
        Kind::Read => "File read",
        Kind::Search => "Search",
        Kind::Run => "Command",
        Kind::Edit => "Edit",
        Kind::Web => "Web page",
        Kind::Agent => "Other agent",
        Kind::Other if carried.item.tool.is_empty() => "Kept steps",
        Kind::Other => "Tool",
        Kind::Words => "Its own words",
        Kind::Thinking => "Thinking",
    }
    .into()
}

/// A few words on what became of an item, more of them for the tooltip, and a tone.
fn verdict(fate: &Fate, p: Palette) -> (Option<String>, &'static str, Hsla) {
    let used = |text: String, tip| (Some(text), tip, p.leaf);
    match fate {
        Fate::Edited(step) => used(format!("edited at step {}", step + 1), "A later step edited this file"),
        Fate::Named(step) => used(format!("named at step {}", step + 1), "A later step names this file"),
        Fate::Quoted(step, word) => {
            let word: String = word.chars().take(28).collect();
            used(format!("{word} used at step {}", step + 1), "A later step uses a name that came from here")
        }
        Fate::Doubled(step) => (
            Some(format!("read again at step {}", step + 1)),
            "The same text was read again later, so this copy is carried twice",
            p.amber,
        ),
        Fate::Unused => (Some("not used since".into()), "No later step edits, names or quotes it", p.amber),
        Fate::New => (Some("just read".into()), "Too new to tell whether it is used", p.muted),
        Fate::Unknown => (None, "Go to this moment", p.muted),
    }
}

fn was(count: usize) -> String {
    if count == 1 { "1 item was".into() } else { format!("{count} items were") }
}

/// "0.4%", "48%".
fn percent(share: f64) -> String {
    let percent = share * 100.0;
    if percent > 0.0 && percent < 1.0 { "<1%".into() } else { format!("{percent:.0}%") }
}

fn cents(dollars: f64) -> String {
    match dollars {
        d if d < 0.000_05 => "-".into(),
        d if d < 0.005 => "<$0.01".into(),
        d => format!("${d:.2}"),
    }
}

fn number(text: String, tone: Hsla) -> Div {
    div().w(px(64.)).flex_none().text_right().text_sm().text_color(tone).child(text)
}
