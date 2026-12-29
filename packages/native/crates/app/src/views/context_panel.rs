//! The context meter in the title bar and the panel under it: what fills the window now.
//!
//! The meter itself is cheap, from the store. The panel runs the same scan as Context X-ray,
//! and only while it is open.

use std::sync::Arc;

use banyan_client::insight::context::{Column, Scan, scan};
use banyan_client::insight::window::Kind;
use banyan_client::{Change, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Escape;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, Hsla, MouseDownEvent, Pixels, Point, Render,
    Role, ScrollHandle, Subscription, TestSupportExt, Window, deferred, div, px, relative,
};

use super::insight::bands::{Chart, Place, round_up, tint};
use super::insight::kit;
use super::insight::ledger::Catalogue;
use super::insight::study::Study;
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;

pub const CELLS: usize = 10;
const SHOW_NUMBER_ABOVE: f32 = 1150.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterTone {
    Calm,
    Amber,
    Coral,
}

pub fn meter_cells(share: f32) -> usize {
    (share.clamp(0.0, 1.0) * CELLS as f32).round() as usize
}

pub fn meter_tone(share: f32) -> MeterTone {
    if share >= 0.9 {
        MeterTone::Coral
    } else if share >= 0.7 {
        MeterTone::Amber
    } else {
        MeterTone::Calm
    }
}

fn meter_color(tone: MeterTone, p: Palette) -> Hsla {
    match tone {
        MeterTone::Calm => p.leaf,
        MeterTone::Amber => p.amber,
        MeterTone::Coral => p.coral,
    }
}

/// "72k" and "1M", with the one decimal the kit count keeps when it matters.
pub fn tokens_short(tokens: f64) -> String {
    kit::count(tokens).replace(".0k", "k").replace(".0M", "M")
}

/// The one percent text the meter and the panel share, so the two never disagree.
pub fn percent_text(share: f32) -> String {
    format!("{:.0}%", share.clamp(0.0, 1.0) * 100.0)
}

/// Tokens in use from the share the server reported for the last step.
pub fn reported_tokens(share: f32, limit: f64) -> f64 {
    f64::from(share.clamp(0.0, 1.0)) * limit.max(0.0)
}

/// Scales the estimated parts to the reported total. No estimate or no report keeps them as they are.
pub fn scale_factor(reported: f64, estimated: f64) -> f64 {
    if estimated > 0.0 && reported >= 0.0 { reported / estimated } else { 1.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelState {
    NoSession,
    Loading,
    Empty,
    UnknownLimit,
    Ready,
}

pub fn panel_state(shown: bool, loading: bool, has_scan: bool, limit_known: bool) -> PanelState {
    if !shown {
        return PanelState::NoSession;
    }
    if loading {
        return PanelState::Loading;
    }
    if !has_scan {
        return PanelState::Empty;
    }
    if limit_known { PanelState::Ready } else { PanelState::UnknownLimit }
}

fn pick_scan(scans: &Arc<Vec<Scan>>, wanted: &Id) -> Option<Scan> {
    scans.iter().find(|scan| &scan.id == wanted).cloned()
}

/// Tokens carried now, by kind, biggest first.
pub fn kind_totals(items: impl Iterator<Item = (Kind, f64)>) -> Vec<(Kind, f64)> {
    let mut totals: Vec<(Kind, f64)> = Kind::ALL.into_iter().map(|kind| (kind, 0.0)).collect();
    for (kind, size) in items {
        if let Some(entry) = totals.iter_mut().find(|(known, _)| *known == kind) {
            entry.1 += size;
        }
    }
    totals.retain(|(_, size)| *size > 0.0);
    totals.sort_by(|a, b| b.1.total_cmp(&a.1));
    totals
}

fn heading(text: &str, p: Palette) -> Div {
    div().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.faint).child(text.to_owned())
}

fn note(text: &str, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.to_owned())
}

pub struct ContextPanel {
    state: Entity<AppState>,
    catalogue: Catalogue,
    study: Option<Entity<Study<Vec<Scan>>>>,
    study_subscription: Option<Subscription>,
    focus: FocusHandle,
    meter_focus: FocusHandle,
    dismissed: Option<Point<Pixels>>,
    place: Place,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ContextPanel {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, state, signal, cx| match signal {
                Signal::Store(Change::Catalog) => {
                    this.catalogue.take(&state, cx);
                    if let Some(study) = &this.study {
                        let study = study.clone();
                        study.update(cx, |study, cx| study.again(cx));
                    }
                    cx.notify();
                }
                _ => cx.notify(),
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        Self {
            state,
            catalogue: Catalogue::default(),
            study: None,
            study_subscription: None,
            focus: cx.focus_handle(),
            meter_focus: cx.focus_handle(),
            dismissed: None,
            place: Place::default(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn is_open(&self) -> bool {
        self.study.is_some()
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.study.is_some() {
            return;
        }
        self.catalogue.take(&self.state, cx);
        let models = self.catalogue.clone();
        let study = Study::new(self.state.clone(), cx, move |case, _| scan(&case, &models.get()));
        self.study_subscription = Some(cx.observe(&study, |_, _, cx| cx.notify()));
        self.study = Some(study);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.study = None;
        self.study_subscription = None;
        self.meter_focus.focus(window, cx);
        cx.notify();
    }

    fn toggle_click(&mut self, click: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismissed.take() == Some(click.position()) {
            return;
        }
        if self.is_open() {
            self.close(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    fn toggle_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissed = None;
        if self.is_open() {
            self.close(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    fn open_xray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        Settings::change(cx, |settings| {
            settings.insight.insert("context".to_owned());
            settings.insight_open = "context".to_owned();
        });
        let state = self.state.clone();
        state.update(cx, |state, cx| state.show(Stage::Insight, cx));
        cx.notify();
    }
}
impl ContextPanel {
    fn meter(&self, p: Palette, used: Option<f32>, wide: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.is_open();
        let tone = used.map_or(MeterTone::Calm, meter_tone);
        let color = meter_color(tone, p);
        let filled = used.map_or(0, meter_cells);
        let cells = (0..CELLS).map(|ix| {
            div().size(px(8.)).flex_none().bg(if ix < filled { color } else { p.line_strong }).into_any_element()
        });
        h_flex()
            .id("context-meter")
            .test_support()
            .role(Role::Button)
            .aria_label("What fills the context window")
            .aria_selected(open)
            .track_focus(&self.meter_focus)
            .tab_index(0)
            .h(px(28.))
            .px_2()
            .gap_1p5()
            .flex_none()
            .items_center()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(if open { p.line_strong } else { p.line })
            .when(open, |meter| meter.bg(p.lifted))
            .hover(|meter| meter.bg(p.lifted))
            .cursor_pointer()
            .when(!open, |meter| {
                meter.tooltip(|window, cx| Tooltip::new("What fills the context window").build(window, cx))
            })
            .child(h_flex().gap(px(2.)).flex_none().w(px(98.)).children(cells))
            .when(wide && used.is_some(), |meter| {
                let share = used.unwrap();
                meter.child(div().flex_none().w(px(32.)).text_sm().text_color(color).child(percent_text(share)))
            })
            .on_click(cx.listener(|this, click: &ClickEvent, window, cx| this.toggle_click(click, window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == " " {
                    this.toggle_key(window, cx);
                }
            }))
    }

    fn xray_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = Settings::get(cx).insight.contains("context");
        Button::new("context-xray")
            .small()
            .label(if on { "Open Context X-ray" } else { "Turn on Insight for the full view" })
            .tooltip("Context X-ray shows what fills the window at every step")
            .on_click(cx.listener(|this, _, window, cx| this.open_xray(window, cx)))
            .into_any_element()
    }

    fn breakdown(&self, scan: &Scan, p: Palette, reported_share: Option<f32>) -> Div {
        let mut panel = v_flex().gap_3();
        let limit = scan.limit.filter(|limit| *limit > 0.0);
        let reported = match (limit, reported_share) {
            (Some(limit), Some(share)) => Some(reported_tokens(share, limit)),
            _ => None,
        };
        let headline = match (limit, reported) {
            (Some(limit), Some(tokens)) => format!(
                "{} of {} tokens ({}).",
                tokens_short(tokens),
                tokens_short(limit),
                percent_text(reported_share.unwrap())
            ),
            (Some(limit), None) => format!(
                "About {} of {} tokens ({:.0}%).",
                tokens_short(scan.next),
                tokens_short(limit),
                (scan.next / limit * 100.0).round()
            ),
            _ => format!("About {} tokens. Its limit is not known.", tokens_short(scan.next)),
        };
        panel = panel.child(div().text_sm().text_color(p.text).child(headline));
        let factor = reported.map_or(1.0, |tokens| scale_factor(tokens, scan.next));
        let totals: Vec<(Kind, f64)> = kind_totals(scan.window.now().map(|(_, item)| (item.kind, item.size * factor)));
        let total: f64 = totals.iter().map(|(_, size)| size).sum();
        let free = limit.map(|limit| (limit - total).max(0.0));
        let denom = limit.unwrap_or(total).max(1.0);
        if total > 0.0 {
            let mut segments: Vec<AnyElement> = totals
                .iter()
                .map(|(kind, size)| {
                    div()
                        .h_full()
                        .flex_none()
                        .w(relative((size / denom).clamp(0.0, 1.0) as f32))
                        .bg(tint(*kind, p))
                        .into_any_element()
                })
                .collect();
            if let Some(free) = free {
                segments.push(
                    div()
                        .h_full()
                        .flex_none()
                        .w(relative((free / denom).clamp(0.0, 1.0) as f32))
                        .bg(p.lifted)
                        .into_any_element(),
                );
            }
            panel = panel
                .child(heading("What fills it now", p))
                .child(
                    div()
                        .h(px(14.))
                        .w_full()
                        .rounded(p.corners.small)
                        .overflow_hidden()
                        .bg(p.lifted)
                        .child(h_flex().h_full().w_full().children(segments)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_x_3()
                        .gap_y_1()
                        .children(totals.iter().map(|(kind, size)| {
                            let pct = size / denom * 100.0;
                            let share = if pct > 0.0 && pct < 1.0 { "<1%".to_owned() } else { format!("{pct:.0}%") };
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .text_xs()
                                .text_color(p.muted)
                                .child(kit::dot(tint(*kind, p)))
                                .child(div().child(format!("{} {} ({share})", kind.label(), tokens_short(*size))))
                        }))
                        .when_some(free, |legend, free| {
                            let pct = free / denom * 100.0;
                            let share = if pct > 0.0 && pct < 1.0 { "<1%".to_owned() } else { format!("{pct:.0}%") };
                            legend.child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(p.lifted)
                                            .border_1()
                                            .border_color(p.line_strong),
                                    )
                                    .child(div().child(format!("Free {} ({share})", tokens_short(free)))),
                            )
                        }),
                );
        }
        panel = panel.child(self.chart(scan, p));
        let room = match scan.room() {
            Some(0) => "No steps fit at the recent growth.".to_owned(),
            Some(steps) if steps < 999 => format!("About {steps} more steps fit at the recent growth."),
            Some(_) => "More than 999 steps fit at the recent growth.".to_owned(),
            None => "Too early to tell how many steps are left.".to_owned(),
        };
        let cost = match scan.next_cost {
            Some(cost) => format!("The next step costs about {}.", kit::money(cost)),
            None => "The cost of the next step is not known yet.".to_owned(),
        };
        panel = panel
            .child(div().text_sm().text_color(p.text).child(room))
            .child(div().text_sm().text_color(p.text).child(cost));
        if scan.heavy.is_empty() {
            panel = panel.child(note("Nothing is being carried yet.", p));
        } else {
            let rows = scan.heavy.iter().take(5).enumerate().map(|(ix, carried)| {
                let label = carried.item.label.lines().next().unwrap_or_default().to_owned();
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_none().w(px(18.)).text_xs().text_color(p.faint).child(format!("{}.", ix + 1)))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.text).child(label))
                    .child(
                        div().flex_none().text_xs().text_color(p.muted).child(tokens_short(carried.item.size * factor)),
                    )
                    .into_any_element()
            });
            panel = panel.child(heading("Largest items", p)).child(v_flex().gap_1().children(rows));
        }
        panel.child(div().text_xs().text_color(p.faint).child(if reported.is_some() {
            "The parts are estimates scaled to the reported total. Thinking is counted from its text."
        } else {
            "Sizes are estimates from the transcript. Thinking is counted from its text."
        }))
    }

    fn chart(&self, scan: &Scan, p: Palette) -> Div {
        if scan.columns.is_empty() {
            return div();
        }
        let most = scan.columns.iter().map(Column::total).fold(0.0, f64::max);
        let limit = scan.limit.filter(|limit| most > *limit * 0.3);
        let top = limit.map_or_else(|| round_up(most), |limit| limit.max(most) * 1.04);
        let kinds: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|kind| scan.columns.iter().any(|column| column.sent[*kind as usize] >= 1.0))
            .collect();
        let bands = kinds
            .iter()
            .map(|kind| {
                let heights = scan.columns.iter().map(|column| (column.sent[*kind as usize] / top) as f32).collect();
                (tint(*kind, p), heights)
            })
            .collect();
        let marks = scan
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| column.compacted)
            .map(|(ix, _)| (ix as f32 / scan.columns.len() as f32, p.muted))
            .collect();
        let chart = Chart {
            bands,
            columns: true,
            level: limit.map(|limit| ((limit / top) as f32, p.coral)),
            marks,
            pointer: None,
        };
        let mut chart_box = v_flex().gap_1().child(heading("Growth by step", p));
        if limit.is_some() {
            chart_box =
                chart_box.child(div().text_xs().text_color(p.faint).child("The line on top is the model limit."));
        }
        chart_box.child(div().h(px(64.)).child(chart.draw(&self.place, p)))
    }
}
impl ContextPanel {
    fn popover(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let shown = state.shown().cloned();
        let reported = shown.as_ref().and_then(|id| state.store.context_used(id));
        let scans = self.study.as_ref().and_then(|study| study.read(cx).answer.clone());
        let scan = shown.as_ref().and_then(|wanted| scans.as_ref().and_then(|scans| pick_scan(scans, wanted)));
        let loading = scans.is_none();
        let kind = panel_state(
            shown.is_some(),
            loading,
            scan.is_some(),
            scan.as_ref().is_some_and(|scan| scan.limit.is_some()),
        );
        let mut body = v_flex().gap_3();
        match kind {
            PanelState::NoSession => {
                body =
                    body.child(note("Start a session and send a message. Then this shows what fills its context.", p));
            }
            PanelState::Loading => {
                body = body.child(note("Reading the transcript.", p));
            }
            PanelState::Empty => {
                body = body.child(note("This agent has not taken a step yet, so nothing was sent.", p));
            }
            PanelState::UnknownLimit | PanelState::Ready => {
                if let Some(scan) = &scan {
                    body = body.child(self.breakdown(scan, p, reported));
                }
            }
        }
        let footer = matches!(kind, PanelState::UnknownLimit | PanelState::Ready);
        let footer_button = footer.then(|| self.xray_button(cx));
        v_flex()
            .id("context-panel")
            .test_support()
            .track_focus(&self.focus)
            .tab_index(0)
            .w(px(352.))
            .max_h(px(((window.viewport_size().height / px(1.0)) - 56.0).max(200.0)))
            .p_3()
            .gap_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .occlude()
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.close(window, cx)))
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, window, cx| {
                this.dismissed = Some(press.position);
                this.close(window, cx);
            }))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child("Context"))
                    .child(
                        Button::new("context-close")
                            .ghost()
                            .xsmall()
                            .label("Close")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("context-panel-scroll")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .child(body),
            )
            .when_some(footer_button, |panel, button| panel.child(button))
    }
}

impl Render for ContextPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let wide = f32::from(window.viewport_size().width) > SHOW_NUMBER_ABOVE;
        let used = {
            let state = self.state.read(cx);
            state.shown().and_then(|id| state.store.context_used(id))
        };
        let meter = self.meter(p, used, wide, cx);
        let mut root = div().relative().flex_none().child(meter);
        if self.is_open() {
            let popover = self.popover(p, window, cx);
            root = root.child(deferred(div().absolute().top_full().right_0().mt_1().child(popover)));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_cells_fill_to_the_share() {
        assert_eq!(meter_cells(0.0), 0);
        assert_eq!(meter_cells(0.04), 0);
        assert_eq!(meter_cells(0.05), 1);
        assert_eq!(meter_cells(0.07), 1);
        assert_eq!(meter_cells(0.69), 7);
        assert_eq!(meter_cells(0.7), 7);
        assert_eq!(meter_cells(0.89), 9);
        assert_eq!(meter_cells(0.9), 9);
        assert_eq!(meter_cells(1.0), 10);
        assert_eq!(meter_cells(1.4), 10);
        assert_eq!(meter_cells(-1.0), 0);
    }

    #[test]
    fn meter_tone_changes_at_70_and_90_percent() {
        assert_eq!(meter_tone(0.0), MeterTone::Calm);
        assert_eq!(meter_tone(0.69), MeterTone::Calm);
        assert_eq!(meter_tone(0.7), MeterTone::Amber);
        assert_eq!(meter_tone(0.89), MeterTone::Amber);
        assert_eq!(meter_tone(0.9), MeterTone::Coral);
        assert_eq!(meter_tone(1.0), MeterTone::Coral);
        let p = crate::theme::SCHEMES[0].palette(false);
        assert_eq!(meter_color(MeterTone::Amber, p), p.amber);
        assert_eq!(meter_color(MeterTone::Coral, p), p.coral);
        assert_eq!(meter_color(MeterTone::Calm, p), p.leaf);
    }

    #[test]
    fn panel_states_cover_no_session_loading_and_unknown_limit() {
        assert_eq!(panel_state(false, false, false, false), PanelState::NoSession);
        assert_eq!(panel_state(true, true, false, false), PanelState::Loading);
        assert_eq!(panel_state(true, false, false, false), PanelState::Empty);
        assert_eq!(panel_state(true, false, true, false), PanelState::UnknownLimit);
        assert_eq!(panel_state(true, false, true, true), PanelState::Ready);
    }

    #[test]
    fn token_counts_are_short() {
        assert_eq!(tokens_short(950.0), "950");
        assert_eq!(tokens_short(72_000.0), "72k");
        assert_eq!(tokens_short(12_400.0), "12.4k");
        assert_eq!(tokens_short(1_000_000.0), "1M");
    }

    #[test]
    fn kind_totals_add_up_and_sort_biggest_first() {
        let totals = kind_totals(
            [(Kind::Read, 10.0), (Kind::Prompt, 100.0), (Kind::Read, 5.0), (Kind::Thinking, 0.0)].into_iter(),
        );
        assert_eq!(totals, vec![(Kind::Prompt, 100.0), (Kind::Read, 15.0)]);
    }

    #[test]
    fn the_panel_agrees_with_the_meter() {
        // The server reported 65% of a 200k limit. The scan estimated 119k.
        let share = 0.65f32;
        let limit = 200_000.0;
        let reported = reported_tokens(share, limit);
        assert_eq!(tokens_short(reported), "130k");
        assert_eq!(tokens_short(limit), "200k");
        assert_eq!(percent_text(share), "65%");
        // Scaling the estimated parts to the reported total keeps their sum on the same number.
        let factor = scale_factor(reported, 119_000.0);
        let scaled: f64 = kind_totals([(Kind::Prompt, 118_000.0), (Kind::Words, 1_000.0)].into_iter())
            .iter()
            .map(|(_, size)| size * factor)
            .sum();
        assert!((scaled - reported).abs() < 1.0, "{scaled} vs {reported}");
        // The free part is whatever is left of the limit.
        assert_eq!(tokens_short(limit - scaled), "70k");
    }
}
