//! A small panel for whoever works on the app: how long frames take, how busy the event stream is
//! and how much the app holds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Context, Entity, SharedString, Subscription, Task, Window, canvas, div, fill, point, px, size};

use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

const FRAMES: usize = 120;
const BAR: f32 = 2.0;
const CHART: f32 = 44.0;
/// One frame at 60 a second, in milliseconds.
const SMOOTH: f32 = 1000.0 / 60.0;
const REFRESH: Duration = Duration::from_secs(1);

pub struct Performance {
    state: Entity<AppState>,
    /// When the frame being drawn began.
    began: Cell<Option<Instant>>,
    frames: Rc<RefCell<Frames>>,
    sample: Sample,
    /// Present while the panel is open and the window in front, so it costs nothing otherwise.
    watch: Option<Watch>,
    _subscriptions: Vec<Subscription>,
}

struct Watch {
    since: Instant,
    events: u64,
    signals: u64,
    _signals: Subscription,
    _refresh: Task<()>,
}

/// The slow numbers, taken once a second.
#[derive(Default)]
struct Sample {
    events: f64,
    signals: f64,
    sessions: usize,
    messages: usize,
    memory: Option<f64>,
}

/// How long the latest frames took, in milliseconds, oldest first.
#[derive(Default)]
struct Frames(Vec<f32>);

impl Frames {
    fn push(&mut self, time: f32) {
        if self.0.len() == FRAMES {
            self.0.remove(0);
        }
        self.0.push(time);
    }

    fn worst(&self) -> f32 {
        self.0.iter().copied().fold(0.0, f32::max)
    }

    fn average(&self) -> f32 {
        self.0.iter().sum::<f32>() / self.0.len().max(1) as f32
    }
}

impl Performance {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_global_in::<Settings>(window, |this, window, cx| this.follow(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| this.follow(window, cx)),
        ];
        let mut panel = Self {
            state,
            began: Cell::new(None),
            frames: Rc::default(),
            sample: Sample::default(),
            watch: None,
            _subscriptions: subscriptions,
        };
        panel.follow(window, cx);
        panel
    }

    /// The window starts a frame. The panel is drawn last, so it knows when the frame is done.
    pub fn begin(&self) {
        self.began.set(Some(Instant::now()));
    }

    fn follow(&mut self, window: &Window, cx: &mut Context<Self>) {
        let open = Settings::get(cx).show_performance;
        if !open {
            self.frames.borrow_mut().0.clear();
        }
        if !open || !window.is_window_active() {
            self.watch = None;
            return;
        }
        if self.watch.is_some() {
            return;
        }
        self.watch = Some(Watch {
            since: Instant::now(),
            events: self.state.read(cx).events,
            signals: 0,
            _signals: cx.subscribe(&self.state, |this, _, _: &Signal, _| {
                if let Some(watch) = &mut this.watch {
                    watch.signals += 1;
                }
            }),
            _refresh: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH).await;
                    let alive = this.update(cx, |this, cx| {
                        this.measure(cx);
                        cx.notify();
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            }),
        });
        self.measure(cx);
        cx.notify();
    }

    fn measure(&mut self, cx: &Context<Self>) {
        let state = self.state.read(cx);
        let Some(watch) = &mut self.watch else { return };
        let seconds = watch.since.elapsed().as_secs_f64().max(0.001);
        self.sample = Sample {
            events: (state.events - watch.events) as f64 / seconds,
            signals: watch.signals as f64 / seconds,
            sessions: state.store.sessions.len(),
            messages: state.store.transcripts.values().map(|known| known.messages.len()).sum(),
            memory: memory(),
        };
        (watch.since, watch.events, watch.signals) = (Instant::now(), state.events, 0);
    }

    fn chart(&self, p: Palette) -> impl IntoElement + use<> {
        let (frames, began) = (self.frames.clone(), self.began.take());
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut frames = frames.borrow_mut();
                let top = frames.worst().max(SMOOTH * 1.2);
                let floor = bounds.origin.y + bounds.size.height;
                for (ix, time) in frames.0.iter().enumerate() {
                    let height = px((time / top * CHART).max(1.0));
                    let at = point(bounds.origin.x + px(ix as f32 * BAR), floor - height);
                    let color = if *time > SMOOTH { p.amber } else { p.sky };
                    window.paint_quad(fill(Bounds::new(at, size(px(BAR), height)), color));
                }
                let limit = point(bounds.origin.x, floor - px(SMOOTH / top * CHART));
                window.paint_quad(fill(Bounds::new(limit, size(bounds.size.width, px(1.))), p.muted));
                if let Some(began) = began {
                    frames.push(began.elapsed().as_secs_f32() * 1000.0);
                }
            },
        )
        .w(px(FRAMES as f32 * BAR))
        .h(px(CHART))
    }
}

/// Memory of this process in megabytes, where the system tells without extra libraries.
fn memory() -> Option<f64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
    Some(line.trim().trim_end_matches("kB").trim().parse::<f64>().ok()? / 1024.0)
}

impl Render for Performance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let frames = self.frames.borrow();
        let ms = |time: f32| format!("{time:.1} ms");
        let sample = &self.sample;
        let rows: [(&'static str, String); 8] = [
            ("Last frame", frames.0.last().map_or_else(|| "None yet".into(), |time| ms(*time))),
            ("Average frame", ms(frames.average())),
            ("Slowest frame", ms(frames.worst())),
            ("Events", format!("{:.0} a second", sample.events)),
            ("Signals to views", format!("{:.0} a second", sample.signals)),
            ("Sessions", sample.sessions.to_string()),
            ("Messages loaded", sample.messages.to_string()),
            ("Memory", sample.memory.map_or_else(|| "not available here".into(), |used| format!("{used:.0} MB"))),
        ];
        drop(frames);
        v_flex()
            .id("performance")
            .absolute()
            .left_3()
            .bottom_3()
            .w(px(FRAMES as f32 * BAR + 26.0))
            .p_3()
            .gap_2()
            .occlude()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_xs()
            .child(
                h_flex().child(div().flex_1().text_sm().font_medium().child("Performance")).child(
                    Button::new("close-performance")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Close")
                        .on_click(|_, _, cx| Settings::change(cx, |s| s.show_performance = false)),
                ),
            )
            .child(self.chart(p))
            .child(div().text_color(p.muted).child("The last 120 frames. The line is 60 a second."))
            .children(rows.map(|(label, value)| {
                h_flex()
                    .child(div().flex_1().text_color(p.muted).child(label))
                    .child(div().child(SharedString::from(value)))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_latest_frames() {
        let mut frames = Frames::default();
        assert_eq!((frames.average(), frames.worst()), (0.0, 0.0));
        frames.push(500.0);
        (0..FRAMES).for_each(|ix| frames.push(if ix % 2 == 0 { 2.0 } else { 4.0 }));
        assert_eq!((frames.0.len(), frames.average(), frames.worst()), (FRAMES, 3.0, 4.0));
        assert_eq!(frames.0.last(), Some(&4.0));
    }

    #[test]
    fn reads_the_memory_of_this_process() {
        assert_eq!(memory().is_some(), cfg!(target_os = "linux"));
        assert!(memory().is_none_or(|used| used > 1.0));
    }
}
