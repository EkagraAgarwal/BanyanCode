//! What the open session has cost, in the title bar, and the panel under it: who spent it, and the limit.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use banyan_client::Id;
use banyan_client::spend::{LimitSource, Spend, lowered, raised, suggested};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Escape;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, Hsla, MouseDownEvent, Pixels, Point, Render,
    Role, SharedString, Subscription, Task, TestSupportExt, Window, deferred, div, px, relative,
};

use super::insight::kit;
use super::map::agent_color;
use super::pointing;
use super::roll::{Roll, SMALL};
use crate::paint::mix;
use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

/// Presses on the limit within this time go to the service as one change.
const SETTLES: Duration = Duration::from_millis(450);
/// How far back the pace looks, and how much of it has to be known before it is worth saying.
const PACE_OVER: Duration = Duration::from_secs(600);
const PACE_FROM: Duration = Duration::from_secs(90);
const ROOM_FOR_LIMIT: f32 = 1000.0;

/// One agent's part of the cost.
#[derive(Clone, Debug, PartialEq)]
struct Share {
    id: Id,
    name: SharedString,
    cost: f64,
    slot: usize,
    waiting: bool,
}

pub struct SpendPanel {
    state: Entity<AppState>,
    root: Option<Id>,
    shares: Vec<Share>,
    total: Roll,
    spent: f64,
    /// What was spent when, for the pace. Only what this window saw itself.
    seen: VecDeque<(Instant, f64)>,
    /// A limit still being pressed into place.
    draft: Option<(Option<f64>, Task<()>)>,
    open: bool,
    focus: FocusHandle,
    meter_focus: FocusHandle,
    dismissed: Option<Point<Pixels>>,
    _subscriptions: Vec<Subscription>,
}

impl SpendPanel {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(_) | Signal::Active => this.read(cx),
                Signal::Spend(_) => {
                    this.read(cx);
                    cx.notify();
                }
                Signal::Pointed if this.open => cx.notify(),
                _ => {}
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        let mut panel = Self {
            state,
            root: None,
            shares: Vec::new(),
            total: Roll::new(kit::money(0.0)),
            spent: 0.0,
            seen: VecDeque::new(),
            draft: None,
            open: false,
            focus: cx.focus_handle(),
            meter_focus: cx.focus_handle(),
            dismissed: None,
            _subscriptions: subscriptions,
        };
        panel.read(cx);
        panel
    }

    /// Reads the costs again. Events come many times a second, so it only draws when one of them moved.
    fn read(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let root = state.active.clone();
        let waiting = root.as_ref().and_then(|root| state.spend(root)).map(|spend| spend.waiting.as_slice());
        let waiting = waiting.unwrap_or_default();
        let mut shares: Vec<Share> = state
            .family()
            .iter()
            .enumerate()
            .filter_map(|(slot, id)| {
                let session = state.store.session(id)?;
                let title = session.info.title.clone().unwrap_or_else(|| "Untitled".to_owned());
                let name = if slot == 0 { "Lead".into() } else { title.into() };
                Some(Share { id: id.clone(), name, cost: session.info.cost, slot, waiting: waiting.contains(id) })
            })
            .collect();
        shares.sort_by(|a, b| b.cost.total_cmp(&a.cost));
        if shares == self.shares && root == self.root {
            return;
        }
        let spent: f64 = shares.iter().map(|share| share.cost).sum();
        if root == self.root {
            self.total.set(kit::money(spent), spent > self.spent);
        } else {
            self.total.jump(kit::money(spent));
            self.seen.clear();
            self.draft = None;
            self.root = root;
        }
        if spent != self.spent || self.seen.is_empty() {
            self.seen.push_back((Instant::now(), spent));
            // One sample from before the window stays, so the pace covers all of it.
            while self.seen.get(1).is_some_and(|(at, _)| at.elapsed() > PACE_OVER) {
                self.seen.pop_front();
            }
        }
        (self.shares, self.spent) = (shares, spent);
        cx.notify();
    }

    fn spend<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Spend> {
        self.state.read(cx).spend(self.root.as_ref()?)
    }

    /// The limit as the panel shows it: the one being pressed into place, else the one in force.
    fn limit(&self, cx: &Context<Self>) -> Option<f64> {
        match &self.draft {
            Some((limit, _)) => *limit,
            None => self.spend(cx).and_then(|spend| spend.limit),
        }
    }

    fn aim(&mut self, limit: Option<f64>, cx: &mut Context<Self>) {
        let send = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLES).await;
            this.update(cx, |this, cx| this.settle(cx)).ok();
        });
        self.draft = Some((limit, send));
        cx.notify();
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let Some((limit, _)) = self.draft.take() else { return };
        self.state.update(cx, |state, cx| state.limit_spending(limit, cx));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        self.open = false;
        self.state.update(cx, |state, cx| state.point_at(None, cx));
        self.meter_focus.focus(window, cx);
        cx.notify();
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return self.close(window, cx);
        }
        self.open = true;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn toggle_click(&mut self, click: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The press that closed the panel is the start of this click.
        if self.dismissed.take() == Some(click.position()) {
            return;
        }
        self.toggle(window, cx);
    }

    fn meter(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let motion = Settings::get(cx).effects.motion;
        let limit = self.limit(cx);
        let waiting = self.shares.iter().filter(|share| share.waiting).count();
        let share = limit.map(|limit| (self.spent / limit.max(0.01)).clamp(0.0, 1.0) as f32);
        let tone = share.map_or(p.muted, |share| tone(share, waiting > 0, p));
        let wide = f32::from(window.viewport_size().width) > ROOM_FOR_LIMIT;
        h_flex()
            .id("spend-meter")
            .test_support()
            .role(Role::Button)
            .aria_label("What this session costs")
            .aria_selected(self.open)
            .track_focus(&self.meter_focus)
            .tab_index(0)
            .relative()
            .h(px(28.))
            .px_2()
            .gap_1()
            .flex_none()
            .overflow_hidden()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(if self.open { p.line_strong } else { p.line })
            .when(self.open, |meter| meter.bg(p.lifted))
            .hover(|meter| meter.bg(p.lifted))
            .focus_visible(|meter| meter.bg(p.lifted).border_color(p.line_strong))
            .cursor_pointer()
            .when(!self.open, |meter| {
                meter.tooltip(|window, cx| Tooltip::new("What this session costs").build(window, cx))
            })
            .text_color(if share.is_some_and(|share| share >= 0.7) || waiting > 0 { tone } else { p.text })
            .child(self.total.draw(SMALL, motion, window))
            .when_some(limit.filter(|_| wide), |meter, limit| {
                meter.child(div().text_size(SMALL).text_color(p.faint).child(format!("of {}", short_money(limit))))
            })
            // How much of the limit is gone, along the lower edge.
            .when_some(share, |meter, share| {
                meter
                    .child(div().absolute().bottom_0().left_0().w_full().h(px(2.)).bg(p.line))
                    .child(div().absolute().bottom_0().left_0().w(relative(share)).h(px(2.)).bg(tone))
            })
            // Enter and Space reach on_click through the keyboard click GPUI sends a focused element.
            .on_click(cx.listener(|this, click: &ClickEvent, window, cx| this.toggle_click(click, window, cx)))
    }

    /// The whole bar is the limit, or what is spent when there is none. Each agent has its part of it.
    fn bar(&self, p: Palette, limit: Option<f64>, cx: &mut Context<Self>) -> Div {
        let whole = limit.unwrap_or(0.0).max(self.spent).max(1e-6);
        let pointed = self.state.read(cx).pointed.clone();
        let parts = self.shares.iter().filter(|share| share.cost > 0.0).map(|share| {
            let own = agent_color(p, share.slot);
            let back = pointed.as_ref().is_some_and(|pointed| *pointed != share.id);
            div()
                .id(SharedString::from(format!("spend-part-{}", share.id)))
                .h_full()
                .flex_none()
                .w(relative((share.cost / whole) as f32))
                .bg(if back { mix(own, p.raised, 0.7) } else { own })
                .border_r_1()
                .border_color(p.raised)
                .on_hover(pointing(&self.state, share.id.clone()))
        });
        div()
            .relative()
            .h(px(12.))
            .w_full()
            .bg(p.lifted)
            .overflow_hidden()
            .rounded(p.corners.small)
            .child(h_flex().size_full().children(parts.collect::<Vec<_>>()))
            // Past the limit, a mark shows where it was.
            .when_some(limit.filter(|limit| *limit < self.spent), |bar, limit| {
                bar.child(div().absolute().top_0().h_full().w(px(2.)).left(relative((limit / whole) as f32)).bg(p.text))
            })
    }

    fn rows(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pointed = self.state.read(cx).pointed.clone();
        self.shares
            .iter()
            .map(|share| {
                let (id, root) = (share.id.clone(), share.slot == 0);
                h_flex()
                    .id(SharedString::from(format!("spend-row-{}", share.id)))
                    .role(Role::Button)
                    .aria_label(share.name.clone())
                    .tab_index(0)
                    .focus_visible(|row| row.bg(p.lifted))
                    .h(px(28.))
                    .px_1p5()
                    .gap_2()
                    .rounded(p.corners.small)
                    .text_sm()
                    .cursor_pointer()
                    .hover(|row| row.bg(p.lifted))
                    .when(pointed.as_ref() == Some(&share.id), |row| row.bg(p.lifted))
                    .on_hover(pointing(&self.state, share.id.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let id = (!root).then(|| id.clone());
                        this.close(window, cx);
                        this.state.update(cx, |state, cx| state.focus_on(id, cx));
                    }))
                    .child(kit::dot(agent_color(p, share.slot)))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(share.name.clone()))
                    .when(share.waiting, |row| row.child(div().text_xs().text_color(p.amber).child("Waiting")))
                    .child(div().flex_none().text_color(p.muted).child(kit::money(share.cost)))
                    .into_any_element()
            })
            .collect()
    }

    /// Everything about the limit: its amount, how to move it, and what happens when it is reached.
    fn limit_part(&self, p: Palette, spend: &Spend, cx: &mut Context<Self>) -> Div {
        let limit = self.limit(cx);
        let paused = !spend.waiting.is_empty() && self.draft.is_none();
        let title = div().flex_1().text_sm().text_color(p.text).child("Limit for this session");
        let Some(limit) = limit else {
            let first = suggested(self.spent);
            return v_flex().gap_2().child(
                h_flex().child(title).child(
                    Button::new("spend-set")
                        .small()
                        .label(format!("Set to {}", short_money(first)))
                        .tooltip("Agents pause when the session reaches this cost")
                        .on_click(cx.listener(move |this, _, _, cx| this.aim(Some(first), cx))),
                ),
            );
        };
        let step = |id: &'static str, label: &'static str, tip: &'static str, to: f64| {
            Button::new(id)
                .small()
                .ghost()
                .label(label)
                .tooltip(tip)
                .disabled(to == limit)
                .on_click(cx.listener(move |this, _, _, cx| this.aim(Some(to), cx)))
        };
        let words: SharedString = match () {
            _ if paused => {
                let count = spend.waiting.len();
                let who = if count == 1 { "1 agent waits".to_owned() } else { format!("{count} agents wait") };
                format!("{who} at the limit. Raise it and they go on from where they stopped.").into()
            }
            _ if limit <= self.spent => "This is already spent. Agents pause after the step they are on.".into(),
            _ => match self.pace().and_then(|pace| minutes_left(self.spent, limit, pace)) {
                Some(left) => format!("At the pace of the last minutes it is reached in about {left}. Agents then finish their step and pause.").into(),
                None => "At the limit, each agent finishes its step and pauses. Nothing is lost, and you can raise it to go on.".into(),
            },
        };
        let own = spend.source == LimitSource::Session && self.draft.is_none();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_1()
                    .child(title)
                    .child(step("spend-less", "−", "Lower the limit", lowered(limit)))
                    .child(
                        div()
                            .w(px(64.))
                            .text_center()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if paused { p.amber } else { p.text })
                            .child(kit::money(limit)),
                    )
                    .child(step("spend-more", "+", "Raise the limit", raised(limit))),
            )
            .child(div().text_xs().text_color(if paused { p.amber } else { p.muted }).child(words))
            .child(
                h_flex()
                    .gap_1()
                    .when(paused, |row| {
                        let next = raised(limit.max(self.spent));
                        row.child(
                            Button::new("spend-go-on")
                                .small()
                                .primary()
                                .label(format!("Raise to {} and go on", short_money(next)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.draft = None;
                                    this.state.update(cx, |state, cx| state.limit_spending(Some(next), cx));
                                })),
                        )
                    })
                    .child(
                        Button::new("spend-none")
                            .small()
                            .ghost()
                            .label("No limit")
                            .on_click(cx.listener(|this, _, _, cx| this.aim(None, cx))),
                    )
                    .when(own, |row| {
                        row.child(
                            Button::new("spend-default")
                                .small()
                                .ghost()
                                .label("Use the default")
                                .tooltip("Goes back to the limit in your settings file, or to none")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.default_spending(cx))
                                })),
                        )
                    }),
            )
    }

    /// Dollars a second over the last minutes, once enough of them were seen.
    fn pace(&self) -> Option<f64> {
        let (at, from) = self.seen.front()?;
        let over = at.elapsed();
        (over >= PACE_FROM && self.spent > *from).then(|| (self.spent - from) / over.as_secs_f64())
    }

    fn popover(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let spend = self.spend(cx).cloned();
        let limit = self.limit(cx);
        let motion = Settings::get(cx).effects.motion;
        let tall = (f32::from(window.viewport_size().height) - 56.0).max(200.0);
        let head = h_flex()
            .items_end()
            .gap_1p5()
            .text_color(p.text)
            .child(self.total.draw(px(22.), motion, window).font_weight(FontWeight::MEDIUM))
            .when_some(limit, |head, limit| {
                head.child(div().pb(px(4.)).text_sm().text_color(p.muted).child(format!("of {}", kit::money(limit))))
            });
        v_flex()
            .id("spend-panel")
            .test_support()
            .track_focus(&self.focus)
            .tab_index(0)
            .w(px(332.))
            .max_h(px(tall))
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
            .child(head)
            .child(self.bar(p, limit, cx))
            .child(
                v_flex()
                    .id("spend-rows")
                    .flex_1()
                    .min_h_0()
                    .max_h(px(28. * 7.5))
                    .overflow_y_scroll()
                    .children(self.rows(p, cx)),
            )
            .child(div().h(px(1.)).w_full().flex_none().bg(p.line))
            .child(match &spend {
                Some(spend) => self.limit_part(p, spend, cx),
                None => div()
                    .text_xs()
                    .text_color(p.muted)
                    .child("The running BanyanCode service has no spending limits yet. Update it to set one."),
            })
    }
}

impl Render for SpendPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.root.is_none() {
            return div();
        }
        let root = div().relative().flex_none().child(self.meter(p, window, cx));
        if !self.open {
            return root;
        }
        let popover = self.popover(p, window, cx);
        root.child(deferred(div().absolute().top_full().right_0().mt_1().child(popover)))
    }
}

fn tone(share: f32, paused: bool, p: Palette) -> Hsla {
    match share {
        _ if paused => p.amber,
        share if share >= 0.9 => p.coral,
        share if share >= 0.7 => p.amber,
        _ => p.leaf,
    }
}

/// "$5" and "$2.50": an even amount needs no cents.
fn short_money(dollars: f64) -> String {
    let text = kit::money(dollars);
    text.strip_suffix(".00").map(str::to_owned).unwrap_or(text)
}

/// "12 min" or "3 h" until the limit at this pace. None once it is further away than a day.
fn minutes_left(spent: f64, limit: f64, pace: f64) -> Option<String> {
    let minutes = (limit - spent) / pace / 60.0;
    match minutes {
        m if !(0.0..1440.0).contains(&m) => None,
        m if m < 1.0 => Some("a minute".to_owned()),
        m if m < 90.0 => Some(format!("{m:.0} min")),
        m => Some(format!("{:.0} h", m / 60.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_amounts_drop_their_cents() {
        assert_eq!(short_money(5.0), "$5");
        assert_eq!(short_money(2.5), "$2.50");
        assert_eq!(short_money(100.0), "$100");
    }

    #[test]
    fn time_left_is_rough_and_ends_at_a_day() {
        assert_eq!(minutes_left(1.0, 5.0, 4.0 / 720.0).as_deref(), Some("12 min"));
        assert_eq!(minutes_left(1.0, 1.01, 1.0).as_deref(), Some("a minute"));
        assert_eq!(minutes_left(0.0, 60.0, 0.005).as_deref(), Some("3 h"));
        assert_eq!(minutes_left(0.0, 1000.0, 0.0001), None);
        assert_eq!(minutes_left(5.0, 1.0, 0.1), None);
    }

    #[test]
    fn the_meter_warns_before_the_limit() {
        let p = crate::theme::SCHEMES[0].palette(false);
        assert_eq!(tone(0.5, false, p), p.leaf);
        assert_eq!(tone(0.7, false, p), p.amber);
        assert_eq!(tone(0.95, false, p), p.coral);
        assert_eq!(tone(1.0, true, p), p.amber);
    }
}
