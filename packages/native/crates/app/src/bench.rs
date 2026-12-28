//! Timings of the whole window on a large made-up session. Run with
//! `cargo test --locked -p banyan-app --features driver bench -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use banyan_client::stress::{self, Size};
use banyan_client::{Event, StreamItem};
use gpui_kit::{AppContext, Entity, TestAppContext, VisualTestContext};

use crate::settings::Settings;
use crate::shell::{self, Shell};
use crate::state::{AppState, Source, follow, now};

const BURST: usize = 5000;

/// Shortest and middle time of many runs, in milliseconds.
fn report(what: &str, mut runs: Vec<Duration>) {
    runs.sort();
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    println!("{what:<44} best {:>9.3} ms   middle {:>9.3} ms", ms(runs[0]), ms(runs[runs.len() / 2]));
}

fn many(runs: usize, mut run: impl FnMut()) -> Vec<Duration> {
    let time = |_| {
        let start = Instant::now();
        run();
        start.elapsed()
    };
    (0..runs).map(time).collect()
}

fn burst(state: &Entity<AppState>, events: &[Event], cx: &mut VisualTestContext) -> Duration {
    let (sender, stream) = async_channel::unbounded();
    for event in events {
        sender.try_send(StreamItem::Event(event.clone())).unwrap();
    }
    drop(sender);
    let start = Instant::now();
    let task = state.update(cx, |_, cx| cx.spawn(async move |this, cx| follow(this, stream, cx).await));
    while !task.is_ready() {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(1));
    }
    start.elapsed()
}

#[gpui_kit::test]
#[ignore = "takes a while and prints timings"]
fn bench(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Settings::parse("{}", false));
        shell::bind_keys(cx);
    });
    let size = std::env::var("STRESS").ok().and_then(|name| Size::named(&name)).unwrap_or(Size::LARGE);
    let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo, cx)));
    let at = now();
    let seed = stress::seed(size, at);
    let active = seed.active.clone();
    state.update(cx, |state, cx| {
        state.store = stress::store(&seed);
        state.open(active, cx);
    });
    let events = stress::events(size, at);
    println!(
        "{} sessions, {} messages loaded, {} events",
        seed.sessions.len(),
        seed.messages.iter().map(|(_, messages)| messages.len()).sum::<usize>(),
        events.len(),
    );
    let (_, cx) = cx.add_window_view(|window, cx| Shell::new(state.clone(), window, cx));
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
    };
    draw(cx);
    state.read_with(cx, |state, _| report("list the session tree", many(200, || drop(state.family()))));

    let (first, rest) = events.split_at(2000);
    let mut single = Vec::new();
    for event in first {
        let start = Instant::now();
        state.update(cx, |state, cx| state.apply(event, cx));
        single.push(start.elapsed());
    }
    let total: Duration = single.iter().sum();
    report("one event and the frame it causes", single);
    println!("{:<44} {:>14.1} ms", "2000 single events with their frames", total.as_secs_f64() * 1000.0);

    // A real window draws at most once per screen refresh, so the burst is timed without drawing.
    cx.skip_drawing();
    let (mut together, mut frames) = (Vec::new(), Vec::new());
    for chunk in rest.chunks(BURST).take(6) {
        together.push(burst(&state, chunk, cx));
        frames.extend(many(3, || draw(cx)));
    }
    report("a burst of 5000 events, all views alive", together);
    report("draw the whole window", frames);
}
