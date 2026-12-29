//! Fuel: a title bar percent and a panel forecasting whether the usage lasts until it resets. It only reads; the only buttons that act stop an agent or set your own budget, and both wait for you to press them.

use std::collections::BTreeSet;
use std::time::Duration;

use banyan_client::model::{GoLimits, Meter};
use banyan_client::watch::fuel::{
    Budget, Burner, Forecast, HOUR, History, Mark, Step, Tank, Verdict, burners, clock, forecast, rate, relief, steps,
    stretch, verdict,
};
use banyan_client::{Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, MouseDownEvent, ScrollHandle, SharedString, Subscription, Task,
    TestSupportExt, Window, canvas, deferred, div, px,
};
use serde::{Deserialize, Serialize};

use super::super::{is_on, options, set_options};
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal as AppSignal, now};
use crate::theme::Palette;

pub type View = Entity<Fuel>;

pub fn title(_state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !is_on(Settings::get(cx), "fuel") {
        return None;
    }
    let view = super::panels_fuel(cx)?;
    Some(view.update(cx, |fuel, cx| fuel.title(window, cx)))
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Memory {
    #[serde(default)]
    history: History,
    #[serde(default)]
    budget: Option<Budget>,
}

struct Gauge {
    tank: Tank,
    meter: Meter,
    forecast: Forecast,
}

pub struct Fuel {
    state: Entity<AppState>,
    open: bool,
    /// Whether the panel was open when the button went down: that same press closes it before the click arrives.
    was_open: bool,
    drawn: bool,
    gauges: Vec<Gauge>,
    burners: Vec<Burner>,
    steps: Vec<Step>,
    off: BTreeSet<Id>,
    armed: Option<Id>,
    selected: Option<Tank>,
    limits: Option<GoLimits>,
    pulled: Millis,
    recorded: Option<(f64, f64, f64)>,
    failed: Option<String>,
    history: History,
    budget: Option<Budget>,
    dollars: Entity<InputState>,
    hours: Entity<InputState>,
    refreshed: Millis,
    timer: Option<Task<()>>,
    disarm: Option<Task<()>>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

const KEY: &str = "fuel";
const MINUTE: Millis = 60_000.0;
const PULL_EVERY: Millis = 5.0 * MINUTE;

impl Fuel {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let memory: Memory = options(Settings::get(cx), KEY);
        let subscriptions = vec![
            cx.subscribe(&state, |this: &mut Self, _, signal, cx| {
                if matches!(signal, AppSignal::Store(_)) || matches!(signal, AppSignal::Connection) {
                    this.wake(cx);
                }
            }),
            cx.observe_global::<Settings>(|this: &mut Self, cx| {
                if is_on(Settings::get(cx), KEY) {
                    this.wake(cx);
                }
            }),
        ];
        Self {
            state,
            open: false,
            was_open: false,
            drawn: false,
            gauges: Vec::new(),
            burners: Vec::new(),
            steps: Vec::new(),
            off: BTreeSet::new(),
            armed: None,
            selected: None,
            limits: None,
            pulled: 0.0,
            recorded: None,
            failed: None,
            history: memory.history,
            budget: memory.budget,
            dollars: cx.new(|cx| InputState::new(window, cx).placeholder("Dollars")),
            hours: cx.new(|cx| InputState::new(window, cx).placeholder("Hours")),
            refreshed: 0.0,
            timer: None,
            disarm: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.refresh(cx);
        self.wake(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn save(&self, cx: &mut Context<Self>) {
        let memory = Memory { history: self.history.clone(), budget: self.budget.clone() };
        Settings::change(cx, |settings| set_options(settings, KEY, &memory));
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        if self.timer.is_some() || !is_on(Settings::get(cx), KEY) {
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = match this.update(cx, |this, cx| this.tick(cx)) {
                    Ok(Some(wait)) => wait,
                    _ => break,
                };
                if wait.is_zero() {
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        if !is_on(Settings::get(cx), KEY) {
            self.timer = None;
            return None;
        }
        let was_drawn = self.drawn;
        self.drawn = false;
        let at = now();
        if at - self.refreshed >= 5_000.0 {
            self.refresh(cx);
        }
        if self.gauges.is_empty() && !was_drawn && !self.open {
            self.timer = None;
            return None;
        }
        if was_drawn {
            cx.notify();
        }
        Some(Duration::from_secs(if self.open { 5 } else { 30 }))
    }

    fn spent_now(&self, cx: &mut Context<Self>) -> Option<f64> {
        self.budget.as_ref().map(|budget| budget.spent(&self.state.read(cx).store))
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let at = now();
        self.refreshed = at;
        let limits = {
            let app = self.state.read(cx);
            self.steps = steps(&app.store);
            self.burners = burners(&app.store, &self.steps, at);
            app.store.limits.clone().and_then(|usage| usage.go)
        };
        if let Some(limits) = limits {
            self.arrived(limits, at, cx);
        } else if at - self.pulled >= PULL_EVERY {
            self.pull(cx);
        }
        let spent = self.spent_now(cx);
        self.gauges = self.plan(at, spent);
    }

    fn pull(&mut self, cx: &mut Context<Self>) {
        self.pulled = now();
        if self.state.read(cx).api.is_none() {
            return;
        }
        let directory = self.state.read(cx).directory.clone();
        let me = cx.weak_entity();
        self.state.update(cx, |state, cx| {
            state.call_then(
                "read the usage limits",
                cx,
                |api| api.limits(&directory),
                move |_, usage, cx| {
                    let Some(go) = usage.and_then(|usage| usage.go) else { return };
                    me.update(cx, |fuel, cx| {
                        fuel.arrived(go, now(), cx);
                        let spent = fuel.spent_now(cx);
                        fuel.gauges = fuel.plan(now(), spent);
                        cx.notify();
                    })
                    .ok();
                },
            );
        });
    }

    fn arrived(&mut self, limits: GoLimits, at: Millis, cx: &mut Context<Self>) {
        let key = (limits.rolling.percent, limits.weekly.percent, limits.monthly.percent);
        self.limits = Some(limits.clone());
        if self.recorded != Some(key) {
            self.recorded = Some(key);
            self.history.record(&limits, at);
            self.save(cx);
        }
    }

    fn plan(&self, at: Millis, spent: Option<f64>) -> Vec<Gauge> {
        let agents = self.burners.iter().filter(|burner| burner.metered).count();
        let mut gauges = Vec::new();
        if let Some(limits) = &self.limits {
            for tank in [Tank::Rolling, Tank::Weekly, Tank::Monthly] {
                let meter = meter_of(tank, limits);
                let rate = rate(tank, self.history.current(tank), &self.steps, &self.burners, &self.off, at);
                gauges.push(Gauge { tank, forecast: forecast(tank, &meter, rate, agents, at), meter });
            }
        }
        if let (Some(budget), Some(spent)) = (&self.budget, spent) {
            let meter = Meter { percent: 100.0 * spent / budget.dollars, limited: false, resets_at: budget.until };
            let rate = budget.rate(&self.burners, &self.off);
            gauges.push(Gauge { tank: Tank::Own, forecast: forecast(Tank::Own, &meter, rate, agents, at), meter });
        }
        gauges
    }

    fn set_budget(&mut self, cx: &mut Context<Self>) {
        let dollars: f64 = self.dollars.read(cx).value().trim().parse().unwrap_or(0.0);
        let hours: f64 = self.hours.read(cx).value().trim().parse().unwrap_or(0.0);
        if dollars <= 0.0 || hours <= 0.0 {
            self.failed = Some("Give a budget in dollars and how many hours it covers.".into());
            cx.notify();
            return;
        }
        let at = now();
        let mark = {
            let app = self.state.read(cx);
            Mark::new(&app.store, at)
        };
        self.budget = Some(Budget { dollars, until: at + hours * HOUR, mark });
        self.failed = None;
        self.save(cx);
        self.refresh(cx);
        cx.notify();
    }

    fn clear_budget(&mut self, cx: &mut Context<Self>) {
        self.budget = None;
        self.save(cx);
        self.gauges = self.plan(now(), None);
        cx.notify();
    }

    fn stop(&mut self, id: &Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.interrupt(id, cx));
        self.armed = None;
        self.disarm = None;
        self.refresh(cx);
        cx.notify();
    }

    fn arm_disarm(&mut self, cx: &mut Context<Self>) {
        if self.armed.is_none() || self.disarm.is_some() {
            return;
        }
        self.disarm = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                this.armed = None;
                this.disarm = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn worst(&self) -> Option<&Gauge> {
        self.gauges.iter().max_by(|a, b| a.meter.percent.total_cmp(&b.meter.percent))
    }

    fn title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.drawn = true;
        let p = Palette::of(cx);
        if self.gauges.is_empty() && !self.open {
            return div().id("fuel-title").into_any_element();
        }
        let wide = f32::from(window.viewport_size().width) >= 1150.0;
        let (label, tone): (SharedString, gpui_kit::Hsla) = match self.worst() {
            Some(gauge) => {
                let alarming = gauge.forecast.alarming();
                let text = if wide {
                    format!("Usage {:.0}%", gauge.meter.percent)
                } else {
                    format!("{:.0}%", gauge.meter.percent)
                };
                (text.into(), if alarming { p.amber } else { p.muted })
            }
            None => ("Usage".into(), p.muted),
        };
        let button = div()
            .id("fuel-toggle")
            .flex_none()
            .px_2()
            .py_1()
            .text_sm()
            .font_semibold()
            .text_color(tone)
            .cursor_pointer()
            .hover(|el| el.bg(p.lifted))
            .tooltip(|window, cx| Tooltip::new("Usage until it resets").build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                if std::mem::take(&mut this.was_open) || this.open {
                    this.close(window, cx);
                } else {
                    this.open_panel(window, cx);
                }
            }))
            .child(label);
        let mut root = div()
            .id("fuel-titlebar")
            .relative()
            .flex_none()
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.was_open = this.open))
            .child(button);
        if self.open {
            root = root.child(self.popover(window, cx));
        }
        root.into_any_element()
    }

    fn popover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let width = (f32::from(window.viewport_size().width) - 24.0).clamp(280.0, 440.0);
        let panel = v_flex()
            .id("fuel-panel")
            .test_support()
            .track_focus(&self.focus)
            .tab_index(0)
            .w(px(width))
            .max_h(px((f32::from(window.viewport_size().height) - 56.0).max(240.0)))
            .p_3()
            .gap_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .occlude()
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.close(window, cx)))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_weight(gpui_kit::FontWeight::MEDIUM).text_color(p.text).child("Usage"))
                    .child(
                        Button::new("fuel-close")
                            .ghost()
                            .xsmall()
                            .label("Close")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("fuel-scroll")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .child(self.body(p, cx)),
            );
        deferred(div().absolute().top(px(38.0)).right(px(0.0)).mt_1().child(panel)).into_any_element()
    }

    fn body(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        self.arm_disarm(cx);
        let at = now();
        let offset = crate::words::local_offset(at);
        let mut body = v_flex().gap_3();
        if self.gauges.is_empty() {
            body = body.child(
                div().text_sm().text_color(p.muted).child(
                    "The service reports no usage limits, so there is nothing to forecast yet. Set your own budget below and fuel counts dollars from now.",
                ),
            );
        } else {
            let bound = self
                .selected
                .and_then(|tank| self.gauges.iter().find(|gauge| gauge.tank == tank))
                .or_else(|| self.worst());
            if let Some(gauge) = bound {
                let (headline, advice) = verdict(&gauge.forecast, &self.burners, &self.off, at, offset);
                let tone = if gauge.forecast.alarming() {
                    p.coral
                } else if matches!(gauge.forecast.verdict, Verdict::Due) {
                    p.amber
                } else {
                    p.text
                };
                body = body.child(div().text_base().font_semibold().text_color(tone).child(headline));
                if let Some(advice) = advice {
                    body = body.child(div().text_sm().text_color(p.muted).child(advice));
                }
                if let Some(gauge) = self.gauges.iter().find(|g| g.tank == gauge.tank) {
                    let samples = match gauge.tank {
                        Tank::Own => match &self.budget {
                            Some(budget) => budget.past(&self.state.read(cx).store, &self.steps, at),
                            None => Vec::new(),
                        },
                        tank => self.history.current(tank).iter().map(|sample| (sample.at, sample.percent)).collect(),
                    };
                    body = body.child(self.chart(gauge, p, at, samples));
                }
            }
            for ix in 0..self.gauges.len() {
                let gauge = &self.gauges[ix];
                body = body.child(self.gauge_card(gauge, p, cx));
            }
            if let Some(gauge) = self.worst()
                && let Some(stop) = relief(&gauge.forecast, &self.burners, &self.off, at)
            {
                let word =
                    if stop.len() == 1 { "Stopping this one agent gives" } else { "Stopping these agents gives" };
                let names = stop.iter().map(|burner| burner.title.clone()).collect::<Vec<_>>().join(", ");
                body = body.child(div().text_sm().text_color(p.muted).child(format!(
                    "{word} the most room: {names}. Use Leave out below to see it without stopping anything yet."
                )));
            }
        }
        body = body.child(self.burners_card(p, cx));
        body = body.child(self.budget_card(p, cx));
        body.into_any_element()
    }

    fn gauge_card(&self, gauge: &Gauge, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let at = now();
        let offset = crate::words::local_offset(at);
        let forecast = &gauge.forecast;
        let alarming = forecast.alarming();
        // A pace says nothing about more than a day ahead, so no forecast is drawn for it.
        let far = matches!(forecast.verdict, Verdict::Lasts);
        let used_tone = if alarming { p.coral } else { p.moss };
        let more_tone = crate::paint::mix(used_tone, p.bg, 0.5);
        let projected = if far { forecast.percent } else { forecast.at(at, forecast.resets_at, forecast.rate.likely) };
        let bar_w = 388.0_f32;
        let used_px = ((forecast.percent.clamp(0.0, 100.0) / 100.0 * f64::from(bar_w)) as f32)
            .max(if forecast.percent > 0.0 { 3.0 } else { 0.0 });
        let more_px =
            (((projected - forecast.percent).clamp(0.0, 100.0) / 100.0 * f64::from(bar_w)) as f32).min(bar_w - used_px);
        let mut bar =
            h_flex().w(px(bar_w)).h(px(10.0)).rounded(p.corners.small).bg(p.bg).border_1().border_color(p.line);
        if used_px > 0.0 {
            bar = bar.child(div().w(px(used_px)).h_full().rounded(p.corners.small).bg(used_tone));
        }
        if more_px > 0.0 {
            bar = bar.child(div().w(px(more_px)).h_full().bg(more_tone));
        }
        let mut when = format!("{}% used", forecast.percent.round());
        when.push_str(&format!(" · resets {}", clock(forecast.resets_at, at, offset)));
        let range = if far {
            "Lasts more than a day at this pace.".to_owned()
        } else if forecast.percent >= 100.0 {
            "Used up until the reset.".to_owned()
        } else if projected >= 100.0 {
            let left = stretch((100.0 - forecast.percent) / forecast.rate.likely * MINUTE);
            format!("Runs out in about {left} at this pace, before the reset.")
        } else if forecast.rate.likely > 0.0 {
            format!(
                "About {:.0}% used by the reset, between {:.0}% and {:.0}%.",
                projected,
                forecast.at(at, forecast.resets_at, forecast.rate.low),
                forecast.at(at, forecast.resets_at, forecast.rate.high)
            )
        } else {
            "Nothing is spending from here right now.".to_owned()
        };
        let tank = gauge.tank;
        v_flex()
            .id(format!("fuel-card-{}", tank_title(tank)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(tank);
                cx.notify();
            }))
            .gap_2()
            .p_3()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .bg(p.bg)
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .items_center()
                    .child(div().flex_none().text_sm().font_semibold().text_color(p.text).child(tank_title(tank)))
                    .child(div().text_xs().text_color(p.muted).child(when)),
            )
            .child(bar)
            .child(div().text_xs().text_color(p.muted).child(range))
            .into_any_element()
    }

    fn chart(&self, gauge: &Gauge, p: Palette, at: Millis, samples: Vec<(Millis, f64)>) -> AnyElement {
        let forecast = gauge.forecast;
        let alarming = forecast.alarming();
        let trend = if alarming { p.coral } else { p.moss };
        let faint = p.faint;
        let offset = crate::words::local_offset(at);
        let past_span = ((forecast.resets_at - at) / 8.0).max(3.0 * HOUR);
        let start = (at - past_span).min(forecast.resets_at - MINUTE);
        let full_in = if forecast.rate.likely > 0.0 && forecast.percent < 100.0 {
            (100.0 - forecast.percent) / forecast.rate.likely * MINUTE
        } else {
            f64::INFINITY
        };
        let end = (forecast.resets_at + full_in).min(at + 24.0 * HOUR).max(forecast.resets_at);
        let end = if end.is_finite() { end } else { forecast.resets_at };
        let span = (end - start).max(1.0);
        let inner = 388.0_f32;
        let now_left = 26.0 + (((at - start) / span) as f32 * (inner - 32.0)).clamp(0.0, inner);
        let reset_left =
            26.0 + (((forecast.resets_at.min(end) - start) / span) as f32 * (inner - 32.0)).clamp(0.0, inner);
        v_flex()
            .gap_1()
            .child(
                div()
                    .id(format!("fuel-chart-{}", tank_title(gauge.tank)))
                    .relative()
                    .w_full()
                    .h(px(118.0))
                    .child(
                        canvas(
                            move |bounds, _window, _cx| (bounds, forecast, samples.clone()),
                            move |_bounds, prepared, window, _cx| {
                                let (bounds, forecast, samples) = prepared;
                                let mut shapes = Shapes::new(bounds, p);
                                let width = f32::from(bounds.size.width);
                                let raw_height = f32::from(bounds.size.height);
                                let left = 26.0_f32;
                                let right = (width - 6.0).max(left + 10.0);
                                let top = 8.0_f32;
                                let bottom = (raw_height - 18.0).max(top + 10.0);
                                let height = bottom - top;
                                let now = at;
                                let past_span = ((forecast.resets_at - now) / 8.0).max(3.0 * HOUR);
                                let start = (now - past_span).min(forecast.resets_at - MINUTE);
                                let full_in = if forecast.rate.likely > 0.0 && forecast.percent < 100.0 {
                                    (100.0 - forecast.percent) / forecast.rate.likely * MINUTE
                                } else {
                                    f64::INFINITY
                                };
                                let end = (forecast.resets_at + full_in).min(now + 24.0 * HOUR).max(forecast.resets_at);
                                let end = if end.is_finite() { end } else { forecast.resets_at };
                                let span = (end - start).max(1.0);
                                use banyan_scene::math::v2;
                                let x = |time: Millis| left + ((time - start) / span) as f32 * (right - left);
                                let y =
                                    |percent: f64| top + (1.0 - (percent.clamp(0.0, 100.0) / 100.0) as f32) * height;
                                shapes.line(v2(left, y(100.0)), v2(right, y(100.0)), 1.0, faint);
                                shapes.line(v2(left, y(0.0)), v2(right, y(0.0)), 1.0, faint);
                                let mut past: Vec<(Millis, f64)> =
                                    samples.into_iter().filter(|(time, _)| *time <= now).collect();
                                past.push((now, forecast.percent));
                                past.dedup_by(|b, a| b.0 == a.0);
                                for pair in past.windows(2) {
                                    shapes.line(
                                        v2(x(pair[0].0), y(pair[0].1)),
                                        v2(x(pair[1].0), y(pair[1].1)),
                                        2.0,
                                        p.lime,
                                    );
                                }
                                let reset_x = x(forecast.resets_at.min(end));
                                shapes.line(v2(x(now), top), v2(x(now), bottom), 1.0, faint);
                                shapes.line(v2(reset_x, top), v2(reset_x, bottom), 1.0, faint);
                                let shown_end = if alarming && forecast.rate.likely > 0.0 {
                                    (now + full_in).min(end)
                                } else {
                                    forecast.resets_at.min(end)
                                };
                                shapes.line(
                                    v2(x(now), y(forecast.percent)),
                                    v2(x(shown_end), y(forecast.at(now, shown_end, forecast.rate.likely))),
                                    2.5,
                                    trend,
                                );
                                shapes.line(
                                    v2(x(now), y(forecast.percent)),
                                    v2(
                                        x(forecast.resets_at.min(end)),
                                        y(forecast.at(now, forecast.resets_at, forecast.rate.low)),
                                    ),
                                    1.5,
                                    faint,
                                );
                                shapes.line(
                                    v2(x(now), y(forecast.percent)),
                                    v2(
                                        x(forecast.resets_at.min(end)),
                                        y(forecast.at(now, forecast.resets_at, forecast.rate.high)),
                                    ),
                                    1.5,
                                    faint,
                                );
                                if alarming && forecast.rate.likely > 0.0 && shown_end > forecast.resets_at {
                                    let from = forecast.resets_at;
                                    for ix in 0..8 {
                                        let t0 = from + (shown_end - from) * f64::from(ix) / 8.0;
                                        let t1 =
                                            from + (shown_end - from) * f64::from(ix) / 8.0 + (shown_end - from) / 16.0;
                                        shapes.line(
                                            v2(x(t0), y(forecast.at(now, t0, forecast.rate.likely))),
                                            v2(x(t1), y(forecast.at(now, t1, forecast.rate.likely))),
                                            2.0,
                                            p.coral,
                                        );
                                    }
                                }
                                shapes.paint(window);
                            },
                        )
                        .size_full(),
                    )
                    .child(div().absolute().left(px(0.0)).top(px(2.0)).text_xs().text_color(p.muted).child("100%"))
                    .child(
                        div().absolute().left(px(now_left)).bottom(px(0.0)).text_xs().text_color(p.muted).child("Now"),
                    )
                    .child(
                        div()
                            .absolute()
                            .right(px((inner - reset_left).max(0.0)))
                            .bottom(px(0.0))
                            .text_xs()
                            .text_color(p.muted)
                            .child(clock(forecast.resets_at, at, offset)),
                    ),
            )
            .child(div().text_xs().text_color(p.muted).child(if alarming {
                "Red: your pace. Grey: the pace that lasts."
            } else {
                "Green: your pace. Grey: the pace that lasts."
            }))
            .into_any_element()
    }

    fn burners_card(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut card =
            v_flex().gap_2().child(div().text_xs().font_semibold().text_color(p.muted).child("Who is spending"));
        if self.burners.is_empty() {
            card = card.child(div().text_sm().text_color(p.muted).child("No agent is running."));
            return card.into_any_element();
        }
        for burner in &self.burners {
            let id = burner.id.clone();
            let left_out = self.off.contains(&burner.id);
            let armed = self.armed.as_ref() == Some(&burner.id);
            let pace = if burner.pace > 0.0 { format!("${:.2}/min", burner.pace) } else { "not spending".to_owned() };
            let mut row = h_flex()
                .gap_2()
                .items_center()
                .p_2()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(p.line)
                .bg(p.bg)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(if left_out { p.muted } else { p.text })
                                .truncate()
                                .child(burner.title.clone()),
                        )
                        .child(div().text_xs().text_color(p.muted).child(format!(
                            "{pace} · ${:.2} so far{}",
                            burner.total,
                            if burner.metered { "" } else { " · not on the Go plan" }
                        ))),
                );
            let id2 = burner.id.clone();
            row = row.child(
                Button::new(format!("fuel-out-{}", burner.id))
                    .xsmall()
                    .ghost()
                    .label(if left_out { "Count it" } else { "Leave out" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.off.contains(&id2) {
                            this.off.remove(&id2);
                        } else {
                            this.off.insert(id2.clone());
                        }
                        let spent = this.spent_now(cx);
                        this.gauges = this.plan(now(), spent);
                        cx.notify();
                    })),
            );
            let id3 = burner.id.clone();
            row = row.child(
                Button::new(format!("fuel-stop-{}", burner.id))
                    .xsmall()
                    .ghost()
                    .label(if armed { "Stop now" } else { "Stop" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.armed.as_ref() == Some(&id3) {
                            this.stop(&id3, cx);
                        } else {
                            this.armed = Some(id3.clone());
                            this.disarm = None;
                            this.arm_disarm(cx);
                            cx.notify();
                        }
                    })),
            );
            let _ = id;
            card = card.child(row);
        }
        if self.armed.is_some() {
            card = card.child(div().text_xs().text_color(p.muted).child("Press Stop now to interrupt that agent."));
        }
        card.into_any_element()
    }

    fn budget_card(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut card = v_flex()
            .gap_2()
            .p_3()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .child(div().text_xs().font_semibold().text_color(p.muted).child("Your own budget"));
        if let Some(budget) = &self.budget {
            let spent = budget.spent(&self.state.read(cx).store);
            card = card.child(
                div()
                    .text_sm()
                    .text_color(p.text)
                    .child(format!("${spent:.2} of ${:.2} since this budget was set.", budget.dollars)),
            );
            card = card.child(
                Button::new("fuel-budget-clear")
                    .small()
                    .ghost()
                    .label("Clear budget")
                    .on_click(cx.listener(|this, _, _, cx| this.clear_budget(cx))),
            );
        } else {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("No budget yet. One counts dollars from now, for the hours you give it."),
            );
            card = card.child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(110.0)).child(Input::new(&self.dollars).small()))
                    .child(div().w(px(90.0)).child(Input::new(&self.hours).small()))
                    .child(
                        Button::new("fuel-budget-set")
                            .small()
                            .label("Set budget")
                            .on_click(cx.listener(|this, _, _, cx| this.set_budget(cx))),
                    ),
            );
        }
        if let Some(failed) = &self.failed {
            card = card.child(div().text_xs().text_color(p.coral).child(failed.clone()));
        }
        card.into_any_element()
    }
}

fn tank_title(tank: Tank) -> &'static str {
    match tank {
        Tank::Rolling => "5-hour limit",
        Tank::Weekly => "Weekly limit",
        Tank::Monthly => "Monthly limit",
        Tank::Own => "Your budget",
    }
}

fn meter_of(tank: Tank, limits: &GoLimits) -> Meter {
    match tank {
        Tank::Rolling => limits.rolling.clone(),
        Tank::Weekly => limits.weekly.clone(),
        Tank::Monthly => limits.monthly.clone(),
        Tank::Own => Meter::default(),
    }
}
