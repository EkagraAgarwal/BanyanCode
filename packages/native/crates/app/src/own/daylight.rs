//! One look for the day and another for the evening, following the clock.
//!
//! The user's own scheme and mode stay as they are in the settings. This only covers them, so
//! turning it off brings them back.

use std::time::Duration;

use banyan_client::Millis;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::time_field::{TimeField, TimeFieldEvent, TimeFieldState};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, Entity, Global, Role, SharedString, Subscription, Task, Window, div, px, relative,
};
use serde::{Deserialize, Serialize};

use crate::own::{self, Command, Feature};
use crate::settings::{Appearance, Settings};
use crate::state::{AppState, now};
use crate::theme::{self, Palette, SCHEMES};

const KEY: &str = "daylight";
const DAY_MINUTES: u16 = 24 * 60;
const DAY_SECONDS: u32 = 24 * 60 * 60;

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Schemes by time of day",
    line: "One scheme for the day and another for the evening. Your own scheme comes back when you turn this off.",
    commands: &[
        Command { id: "daylight.day", label: "Use the day look for now", run: |_, window, cx| hold(Part::Day, window, cx) },
        Command {
            id: "daylight.evening",
            label: "Use the evening look for now",
            run: |_, window, cx| hold(Part::Evening, window, cx),
        },
        Command { id: "daylight.open", label: "Set the day and evening schemes", run: open },
    ],
    open: Some(open),
    start: Some(start),
    ..Feature::EMPTY
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Day,
    Evening,
}

/// What the app wears from a time on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Look {
    /// Minutes after midnight, local time.
    at: u16,
    scheme: String,
    mode: Appearance,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Plan {
    day: Look,
    evening: Look,
}

impl Default for Plan {
    fn default() -> Self {
        let look = |hour: u16, mode| Look { at: hour * 60, scheme: "neutral".to_owned(), mode };
        Self { day: look(7, Appearance::Light), evening: look(19, Appearance::Dark) }
    }
}

impl Plan {
    /// A time from a damaged file wraps into the day.
    fn of(settings: &Settings) -> Self {
        let mut plan: Self = own::options(settings, KEY);
        plan.day.at %= DAY_MINUTES;
        plan.evening.at %= DAY_MINUTES;
        plan
    }

    fn look(&self, part: Part) -> &Look {
        match part {
            Part::Day => &self.day,
            Part::Evening => &self.evening,
        }
    }

    fn look_mut(&mut self, part: Part) -> &mut Look {
        match part {
            Part::Day => &mut self.day,
            Part::Evening => &mut self.evening,
        }
    }

    /// Which look it is time for. With equal times there is no evening.
    fn part(&self, minute: u16) -> Part {
        let since = |at: u16| (minute + DAY_MINUTES - at) % DAY_MINUTES;
        // Whichever began last is on.
        if since(self.day.at) <= since(self.evening.at) { Part::Day } else { Part::Evening }
    }

    /// Seconds to the next change, from a second of the day. Never zero, so a timer always moves on.
    fn until(&self, second: u32) -> Option<u32> {
        if self.day.at == self.evening.at {
            return None;
        }
        let to = |at: u16| match (u32::from(at) * 60 + DAY_SECONDS - second % DAY_SECONDS) % DAY_SECONDS {
            0 => DAY_SECONDS,
            wait => wait,
        };
        Some(to(self.day.at).min(to(self.evening.at)))
    }

    /// The day from midnight to midnight as pieces of one look each.
    fn bands(&self) -> Vec<(u16, u16, Part)> {
        let mut edges = vec![0, self.day.at, self.evening.at, DAY_MINUTES];
        edges.sort_unstable();
        edges.dedup();
        edges.windows(2).map(|edge| (edge[0], edge[1], self.part(edge[0]))).collect()
    }
}

fn time_words(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn wait_words(seconds: u32) -> String {
    let minutes = seconds.div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// Something other than the clock decides, until the next change.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    /// The user picked a scheme or mode of their own, so that one shows.
    Own,
    Look(Part),
}

/// Follows the clock for one window.
struct Clock {
    plan: Plan,
    on: bool,
    /// The user's own choice, to notice when they change it.
    own: (String, Appearance),
    hold: Option<(Hold, Millis)>,
    timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Running(Entity<Clock>);

impl Global for Running {}

fn start(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let clock = cx.new(|cx| {
        let settings = Settings::get(cx);
        let mut clock = Clock {
            plan: Plan::of(settings),
            on: own::is_on(settings, KEY),
            own: (settings.scheme.clone(), settings.appearance),
            hold: None,
            timer: None,
            _subscriptions: vec![
                cx.observe_global_in::<Settings>(window, Clock::follow),
                // A timer stands still while the computer sleeps, so look again when the user is back.
                cx.observe_window_activation(window, |clock: &mut Clock, window, cx| {
                    if window.is_window_active() {
                        clock.check(window, cx);
                    }
                }),
            ],
        };
        clock.check(window, cx);
        clock
    });
    cx.set_global(Running(clock));
}

fn hold(part: Part, window: &mut Window, cx: &mut App) {
    let Some(clock) = cx.try_global::<Running>().map(|running| running.0.clone()) else { return };
    clock.update(cx, |clock, cx| clock.keep(Hold::Look(part), window, cx));
}

impl Clock {
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings::get(cx);
        let (plan, on) = (Plan::of(settings), own::is_on(settings, KEY));
        let own = (settings.scheme.clone(), settings.appearance);
        let (planned, chose) = (plan != self.plan || on != self.on, own != self.own);
        (self.plan, self.on, self.own) = (plan, on, own);
        if planned {
            self.hold = None;
            self.check(window, cx);
        } else if chose && self.on {
            self.keep(Hold::Own, window, cx);
        }
    }

    /// Lets something else decide until the clock would change the look anyway.
    fn keep(&mut self, hold: Hold, window: &mut Window, cx: &mut Context<Self>) {
        let wait = self.plan.until(second_of_day()).unwrap_or(DAY_SECONDS);
        self.hold = Some((hold, now() + Millis::from(wait) * 1000.0));
        self.check(window, cx);
    }

    /// Shows what this moment asks for and sets one timer for the next change.
    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.timer = None;
        if !self.on {
            self.hold = None;
            theme::cover(None, window, cx);
            return cx.notify();
        }
        self.hold = self.hold.filter(|(_, until)| now() < *until);
        let second = second_of_day();
        let part = match self.hold {
            Some((Hold::Own, _)) => None,
            Some((Hold::Look(part), _)) => Some(part),
            None => Some(self.plan.part((second / 60) as u16)),
        };
        let look = part.map(|part| self.plan.look(part)).map(|look| (look.scheme.clone(), look.mode));
        theme::cover(look, window, cx);
        // Without two looks nothing changes by itself, but a choice made for now still ends.
        let held = self.hold.map(|(_, until)| ((until - now()) / 1000.0).ceil().max(1.0) as u32);
        if let Some(wait) = held.or_else(|| self.plan.until(second)) {
            self.timer = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(wait.into())).await;
                this.update_in(cx, |clock, window, cx| clock.check(window, cx)).ok();
            }));
        }
        cx.notify();
    }

    /// What is on, and what comes next, in words.
    fn status(&self, second: u32) -> String {
        let name = |part| if part == Part::Day { "day" } else { "evening" };
        let next = self.plan.until(second).map(|wait| {
            let minute = ((second + wait) / 60 % u32::from(DAY_MINUTES)) as u16;
            (name(self.plan.part(minute)), time_words(minute), wait_words(wait))
        });
        match (self.hold, next) {
            (None, None) => "Both start at the same time, so the day look is used all day.".to_owned(),
            (None, Some((next, at, wait))) => {
                let part = name(self.plan.part((second / 60) as u16));
                format!("Now the {part} look. The {next} look starts at {at}, in {wait}.")
            }
            (Some((Hold::Own, _)), Some((_, at, _))) => {
                format!("You picked a scheme or mode yourself, so that one shows until {at}.")
            }
            (Some((Hold::Own, _)), None) => "You picked a scheme or mode yourself, so that one shows.".to_owned(),
            (Some((Hold::Look(part), _)), Some((_, at, _))) => {
                format!("The {} look is on because you asked, until {at}.", name(part))
            }
            (Some((Hold::Look(part), _)), None) => format!("The {} look is on because you asked.", name(part)),
        }
    }
}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(clock) = cx.try_global::<Running>().map(|running| running.0.clone()) else { return };
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Screen::new(clock, window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(520.));
        dialog
            .title("Schemes by time of day")
            .w((size.width - px(48.)).min(px(800.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

struct Screen {
    clock: Entity<Clock>,
    day: Entity<TimeFieldState>,
    evening: Entity<TimeFieldState>,
    _subscriptions: Vec<Subscription>,
}

impl Screen {
    fn new(clock: Entity<Clock>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let plan = clock.read(cx).plan.clone();
        let mut subscriptions = vec![cx.observe(&clock, |_, _, cx| cx.notify())];
        let mut field = |part: Part, cx: &mut Context<Self>| {
            let at = plan.look(part).at;
            let state = cx.new(|cx| TimeFieldState::new(window, cx));
            state.update(cx, |state, cx| {
                let time = state.time().with().hour((at / 60) as i8).minute((at % 60) as i8).build();
                if let Ok(time) = time {
                    state.set_time(time, window, cx);
                }
            });
            subscriptions.push(cx.subscribe(&state, move |_, _, TimeFieldEvent::Change(time), cx| {
                let at = u16::from(time.hour().unsigned_abs()) * 60 + u16::from(time.minute().unsigned_abs());
                change(cx, |plan| plan.look_mut(part).at = at);
            }));
            state
        };
        let (day, evening) = (field(Part::Day, cx), field(Part::Evening, cx));
        Self { clock, day, evening, _subscriptions: subscriptions }
    }

    fn card(&self, part: Part, p: Palette, cx: &mut Context<Self>) -> Div {
        let (id, title, icon, field) = match part {
            Part::Day => ("day", "Day", "icons/sun.svg", &self.day),
            Part::Evening => ("evening", "Evening", "icons/moon.svg", &self.evening),
        };
        let settings = Settings::get(cx).clone();
        let look = self.clock.read(cx).plan.look(part).clone();
        let modes = [(Appearance::Light, "Light"), (Appearance::Dark, "Dark"), (Appearance::System, "System")];
        let modes = modes.map(|(mode, label)| {
            let on = look.mode == mode;
            let button = Button::new(SharedString::from(format!("{id}-{label}"))).xsmall().label(label).selected(on);
            let button = if on { button } else { gpui_kit::component::button::ButtonVariants::ghost(button) };
            button
                .accessibility_label(SharedString::from(format!("{title}: {label}")))
                .on_click(move |_, _, cx| change(cx, |plan| plan.look_mut(part).mode = mode))
        });
        let shown_dark = is_dark(look.mode, p);
        let schemes = SCHEMES
            .iter()
            .map(|scheme| (scheme.id.to_owned(), SharedString::from(scheme.name)))
            .chain(settings.custom_schemes.iter().map(|own| (own.id(), own.name.clone().into())));
        let rows: Vec<_> = schemes
            .map(|(scheme, name)| {
                let on = look.scheme == scheme;
                let colors = theme::scheme_palette(&settings, &scheme, shown_dark);
                h_flex()
                    .id(SharedString::from(format!("{id}-{scheme}")))
                    .role(Role::RadioButton)
                    .aria_label(SharedString::from(format!("{title}: {name}")))
                    .aria_selected(on)
                    .tab_index(0)
                    .w(relative(0.485))
                    .h(px(38.))
                    .px_2()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if on { p.lime } else { p.line })
                    .cursor_pointer()
                    .hover(|row| row.bg(p.lifted))
                    .child(swatch(colors))
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
                    .on_click(move |_, _, cx| change(cx, |plan| plan.look_mut(part).scheme.clone_from(&scheme)))
            })
            .collect();
        let known = settings.custom_schemes.iter().any(|own| own.id() == look.scheme)
            || SCHEMES.iter().any(|scheme| scheme.id == look.scheme);
        v_flex()
            .flex_1()
            .min_w(px(280.))
            .p_3()
            .gap_3()
            .rounded(px(10.))
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::empty().path(icon).small().text_color(p.muted))
                    .child(div().flex_1().font_medium().child(title))
                    .child(div().text_sm().text_color(p.muted).child("Starts at"))
                    .child(div().w(px(84.)).child(TimeField::new(field).small())),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().text_sm().text_color(p.muted).child("Mode"))
                    .children(modes),
            )
            .child(h_flex().flex_wrap().justify_between().gap_y_2().children(rows))
            .when(!known, |card| {
                card.child(
                    div()
                        .text_sm()
                        .text_color(p.amber)
                        .child("The scheme chosen here is gone. Neutral is used until you pick another."),
                )
            })
    }

    /// Midnight to midnight in the colours each look has then.
    fn ribbon(&self, second: u32, p: Palette, cx: &App) -> Div {
        let settings = Settings::get(cx);
        let plan = &self.clock.read(cx).plan;
        let share = |minutes: u16| f32::from(minutes) / f32::from(DAY_MINUTES);
        let bands: Vec<_> = plan
            .bands()
            .into_iter()
            .map(|(from, to, part)| {
                let look = plan.look(part);
                let colors = theme::scheme_palette(settings, &look.scheme, is_dark(look.mode, p));
                let label = if part == Part::Day { "Day" } else { "Evening" };
                h_flex()
                    .w(relative(share(to - from)))
                    .h_full()
                    .justify_center()
                    .overflow_hidden()
                    .bg(colors.bg)
                    .when(from > 0, |band| band.border_l_1().border_color(p.line_strong))
                    .text_sm()
                    .text_color(colors.text)
                    .when(to - from >= 150, |band| band.child(label))
            })
            .collect();
        let hours = [0, 6, 12, 18, 24].map(|hour| div().child(format!("{hour:02}")));
        v_flex()
            .gap_1()
            .child(
                div()
                    .relative()
                    .h(px(44.))
                    .border_1()
                    .border_color(p.line_strong)
                    .child(h_flex().size_full().children(bands))
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .bottom(px(-4.))
                            .left(relative(second as f32 / DAY_SECONDS as f32))
                            .w(px(2.))
                            .bg(p.lime),
                    ),
            )
            .child(h_flex().justify_between().text_xs().text_color(p.faint).children(hours))
    }
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let second = second_of_day();
        let clock = self.clock.read(cx);
        let (status, held) = (clock.status(second), clock.hold.is_some());
        let try_out = |id: &'static str, label: &'static str, part: Part| {
            Button::new(id).small().label(label).on_click(move |_, window, cx| hold(part, window, cx))
        };
        v_flex()
            .id("daylight")
            .size_full()
            .pr_3()
            .pb_3()
            .gap_4()
            .overflow_y_scroll()
            .child(self.ribbon(second, p, cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(div().flex_1().min_w(px(240.)).text_sm().child(status))
                    .when(held, |row| {
                        row.child(Button::new("daylight-resume").small().label("Follow the clock").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.clock.update(cx, |clock, cx| {
                                    clock.hold = None;
                                    clock.check(window, cx);
                                });
                            },
                        )))
                    })
                    .child(try_out("daylight-day", "Day now", Part::Day))
                    .child(try_out("daylight-evening", "Evening now", Part::Evening)),
            )
            .child(
                h_flex()
                    .items_stretch()
                    .flex_wrap()
                    .gap_3()
                    .child(self.card(Part::Day, p, cx))
                    .child(self.card(Part::Evening, p, cx)),
            )
            .child(div().text_sm().text_color(p.muted).child(
                "Your own scheme stays saved. If you pick another scheme or mode yourself, it shows until the next change.",
            ))
    }
}

fn change(cx: &mut App, edit: impl FnOnce(&mut Plan)) {
    Settings::change(cx, |s| {
        let mut plan = Plan::of(s);
        edit(&mut plan);
        own::set_options(s, KEY, &plan);
    });
}

fn is_dark(mode: Appearance, p: Palette) -> bool {
    match mode {
        Appearance::Light => false,
        Appearance::Dark => true,
        Appearance::System => p.dark,
    }
}

fn swatch(colors: Palette) -> Div {
    let marks = [colors.text, colors.accent, colors.leaf, colors.lime];
    h_flex()
        .flex_none()
        .px_1p5()
        .h(px(22.))
        .gap(px(3.))
        .rounded(px(5.))
        .border_1()
        .border_color(colors.line_strong)
        .bg(colors.bg)
        .children(marks.map(|color| div().size(px(6.)).rounded_full().bg(color)))
}

fn second_of_day() -> u32 {
    let at = now();
    let local = (at / 1000.0) as i64 + offset_seconds(at);
    local.rem_euclid(DAY_SECONDS.into()) as u32
}

/// Local time minus UTC. The standard library only knows UTC.
#[cfg(windows)]
fn offset_seconds(at: Millis) -> i64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        // Other views may declare this with types of their own.
        #[allow(clashing_extern_declarations)]
        fn FileTimeToLocalFileTime(utc: *const u64, local: *mut u64) -> i32;
    }
    // Windows counts 100 ns ticks from 1601.
    let utc = (at as i64 + 11_644_473_600_000) as u64 * 10_000;
    let mut local = utc;
    // SAFETY: both pointers are to live, aligned values of the size FILETIME has.
    let converted = unsafe { FileTimeToLocalFileTime(&utc, &mut local) };
    if converted == 0 { 0 } else { (local as i64 - utc as i64) / 10_000_000 }
}

#[cfg(unix)]
fn offset_seconds(at: Millis) -> i64 {
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: core::ffi::c_long,
        zone: *const u8,
    }
    unsafe extern "C" {
        // Other views declare this with a struct of their own.
        #[allow(clashing_extern_declarations)]
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let time = (at / 1000.0) as i64;
    let mut out = Tm { fields: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: `Tm` matches the layout of `struct tm` on Linux and macOS, and the call only fills it.
    let filled = unsafe { localtime_r(&time, &mut out) };
    if filled.is_null() { 0 } else { out.offset }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(day: u16, evening: u16) -> Plan {
        let mut plan = Plan::default();
        (plan.day.at, plan.evening.at) = (day, evening);
        plan
    }

    #[test]
    fn the_look_that_began_last_is_on() {
        let usual = plan(7 * 60, 19 * 60);
        for (minute, part) in [
            (0, Part::Evening),
            (7 * 60 - 1, Part::Evening),
            (7 * 60, Part::Day),
            (19 * 60 - 1, Part::Day),
            (19 * 60, Part::Evening),
            (DAY_MINUTES - 1, Part::Evening),
        ] {
            assert_eq!(usual.part(minute), part, "{minute}");
        }
    }

    #[test]
    fn a_day_look_may_run_over_midnight() {
        let night_owl = plan(20 * 60, 4 * 60);
        for (hour, part) in [(21, Part::Day), (0, Part::Day), (3, Part::Day), (4, Part::Evening), (12, Part::Evening)] {
            assert_eq!(night_owl.part(hour * 60), part, "{hour}");
        }
        assert_eq!(
            night_owl.bands(),
            [(0, 240, Part::Day), (240, 1200, Part::Evening), (1200, 1440, Part::Day)]
        );
    }

    #[test]
    fn equal_times_mean_one_look_and_no_timer() {
        let same = plan(480, 480);
        assert!((0..DAY_MINUTES).all(|minute| same.part(minute) == Part::Day));
        assert_eq!(same.until(100), None);
        assert_eq!(same.bands(), [(0, 480, Part::Day), (480, 1440, Part::Day)]);
    }

    #[test]
    fn every_wait_ends_exactly_when_the_look_changes() {
        for (day, evening) in [(420, 1140), (1200, 240), (0, 720), (720, 0), (1439, 0)] {
            let plan = plan(day, evening);
            for second in (0..DAY_SECONDS).step_by(577) {
                let wait = plan.until(second).unwrap();
                assert!(wait > 0);
                let part = |second: u32| plan.part((second % DAY_SECONDS / 60) as u16);
                assert_eq!(part(second), part(second + wait - 1), "{day} {evening} {second}");
                assert_ne!(part(second), part(second + wait), "{day} {evening} {second}");
            }
        }
        assert_eq!(plan(420, 1140).until(420 * 60), Some(12 * 3600));
    }

    #[test]
    fn damaged_options_give_a_usable_plan() {
        let read = |text: &str| Plan::of(&Settings::parse(text, false));
        assert_eq!(read(r#"{"extras":{"daylight":{"on":true,"day":7}}}"#), Plan::default());
        let far = read(r#"{"extras":{"daylight":{"day":{"at":60000,"scheme":"tide","mode":"light"}}}}"#);
        assert!(far.day.at < DAY_MINUTES);
        assert_eq!((far.day.scheme.as_str(), far.evening.at), ("tide", 19 * 60));
    }

    #[test]
    fn waits_read_like_words() {
        let words = [45, 60, 3600, 3601, 11_520].map(wait_words);
        assert_eq!(words, ["1 min", "1 min", "1 h", "1 h 1 min", "3 h 12 min"]);
        assert_eq!(time_words(425), "07:05");
    }

    #[test]
    fn the_local_offset_is_a_real_one() {
        let offset = offset_seconds(now());
        assert!(offset.abs() <= 14 * 3600 && offset % 60 == 0, "{offset}");
    }
}
