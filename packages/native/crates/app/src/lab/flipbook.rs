//! The open session as one animated SVG that grows its tree the way the work went.

use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::story::{self, Story};
use banyan_scene::lab::flipbook::{Flipbook, RATE, Reel, Words};
use banyan_scene::lab::sheet::{Bar, Sheet};
use banyan_scene::math::v2;
use banyan_scene::tree::Role;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Subscription, Task, Window, div, px};

use super::sheets::{
    LEAVES, Options, Press, Studio, actions, bars, choice, figures, file_name, follow, heading, hint, ink, inputs,
    names, preview, redo, rgb, settings, side, story, tint,
};
use super::{Kit, LabView, parts};
use crate::settings::Settings;
use crate::theme::Palette;

pub const VIEW: LabView = LabView {
    id: "flipbook",
    name: "Flipbook",
    about: "The open session as a short film: its tree grows step by step in the order the work happened. Saved as one animated SVG file for a README or a pull request.",
    icon: "icons/film.svg",
    open: |kit, window, cx| cx.new(|cx| FlipbookView::new(kit, window, cx)).into(),
};

struct FlipbookView {
    kit: Kit,
    options: Options,
    repeat: bool,
    press: Press,
    made: Option<Made>,
    /// Tick being shown. None stays at the end, also when the film gets longer.
    tick: Option<u16>,
    slider: Entity<SliderState>,
    playing: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Made {
    sheet: Rc<Sheet>,
    svg: String,
    name: String,
    last: u16,
    /// More steps than the tree has room for, or messages that are not loaded.
    short: Option<String>,
}

impl FlipbookView {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().min(0.0).max(1.0).step(0.001).default_value(1.0));
        let subscriptions = vec![
            cx.subscribe(&kit.state, |view, _, signal, cx| {
                if view.press.hear(signal) {
                    cx.notify();
                }
            }),
            cx.observe_global_in::<Settings>(window, |view, _, cx| {
                if !Settings::get(cx).effects.motion {
                    view.playing = None;
                }
                redo(view, cx);
            }),
            cx.subscribe(&slider, |view, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let Some(made) = &view.made else { return };
                let tick = (value.start() * f32::from(made.last)).round() as u16;
                (view.tick, view.playing) = ((tick < made.last).then_some(tick), None);
                cx.notify();
            }),
        ];
        Self {
            kit,
            options: Options::new(cx),
            repeat: false,
            press: Press::new(),
            made: None,
            tick: None,
            slider,
            playing: None,
            _subscriptions: subscriptions,
        }
    }

    fn play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playing.take().is_some() {
            return cx.notify();
        }
        self.tick = Some(self.tick.unwrap_or(0));
        self.playing = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs_f32(1.0 / RATE)).await;
                let on = this.update_in(cx, |view, window, cx| view.turn_page(window, cx));
                if !on.unwrap_or(false) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// The next tick. False at the end.
    fn turn_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Some(made), Some(tick)) = (&self.made, self.tick) else { return false };
        let last = made.last.max(1);
        let next = tick + 1;
        self.tick = (next < last).then_some(next);
        let share = f32::from(next.min(last)) / f32::from(last);
        self.slider.update(cx, |slider, cx| slider.set_value(share, window, cx));
        if self.tick.is_none() {
            self.playing = None;
        }
        cx.notify();
        self.tick.is_some()
    }

    fn controls(&self, last: u16, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let motion = Settings::get(cx).effects.motion;
        let playing = self.playing.is_some();
        let (icon, tip) = match (motion, playing) {
            (false, _) => ("icons/play.svg", "Motion is switched off in the settings. Move the slider instead."),
            (true, false) => ("icons/play.svg", "Play"),
            (true, true) => ("icons/pause.svg", "Pause"),
        };
        let second = |tick: u16| format!("{:.1}s", f32::from(tick) / RATE);
        h_flex()
            .flex_none()
            .px_4()
            .py_2()
            .gap_3()
            .border_t_1()
            .border_color(p.line)
            .child(
                Button::new("flipbook-play")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path(icon))
                    .tooltip(tip)
                    .disabled(!motion)
                    .on_click(cx.listener(|view, _, window, cx| view.play(window, cx))),
            )
            .child(div().flex_1().min_w_0().child(Slider::new(&self.slider)))
            .child(div().flex_none().text_xs().text_color(p.muted).child(format!(
                "{} of {}",
                second(self.tick.unwrap_or(last)),
                second(last)
            )))
    }
}

fn make(story: &Story, options: &Options, repeat: bool, p: Palette) -> Reel {
    let (limbs, leaves) = inputs(story);
    let bars: Vec<Bar> = bars(story, p);
    let kinds = story.kinds();
    let kind = |step: &story::Step| kinds.iter().position(|(kind, ..)| *kind == step.kind).unwrap_or(0);
    // The clock and the counter say the first and third number all along.
    let figures = figures(story, options).into_iter().enumerate();
    let words = Words {
        title: story.title.clone().filter(|_| options.title),
        project: if options.project { story.project.clone() } else { String::new() },
        date: story::date(story.start),
        figures: figures.filter(|(ix, _)| ![0, 2].contains(ix)).map(|(_, figure)| figure).collect(),
        names: names(story, options),
    };
    let flipbook = Flipbook {
        words: &words,
        ink: ink(p),
        wood: rgb(p.role(Role::Wood)),
        limbs: &limbs,
        leaves: &leaves,
        bars: &bars,
        kinds: &story.steps.iter().map(kind).collect::<Vec<_>>(),
        end: ((story.end - story.start) / 1000.0) as f32,
        turn: options.turn,
        color: &tint(p),
        repeat,
    };
    flipbook.reel()
}

impl Studio for FlipbookView {
    type Made = (Reel, String, String, Option<String>);

    fn press(&mut self) -> &mut Press {
        &mut self.press
    }

    fn options(&mut self) -> &mut Options {
        &mut self.options
    }

    fn job(&self, cx: &App) -> Option<Box<dyn FnOnce() -> Self::Made + Send>> {
        let story = story(self.kit.state.read(cx))?;
        let (repeat, p, mut options) = (self.repeat, self.options.palette(cx), self.options);
        if !Settings::get(cx).effects.three_d {
            options.turn = v2(0.0, 0.0);
        }
        Some(Box::new(move || {
            let reel = make(&story, &options, repeat, p);
            let svg = reel.sheet.svg();
            let name = file_name(story.title.as_deref().filter(|_| options.title), "flipbook");
            let short = match (story.partial, story.steps.len() > LEAVES) {
                (true, _) => Some("Older messages are not loaded, so the first steps are missing.".to_owned()),
                (_, true) => Some(format!("The tree shows the newest {} steps.", story::grouped(LEAVES as u64))),
                _ => None,
            };
            (reel, svg, name, short)
        }))
    }

    fn made(&mut self, made: Option<Self::Made>, _: &mut Context<Self>) {
        self.made = made.map(|(reel, svg, name, short)| Made {
            last: reel.film.ticks(),
            sheet: Rc::new(reel.sheet),
            svg,
            name,
            short,
        });
    }

    fn file(&self) -> Option<(String, String)> {
        self.made.as_ref().map(|made| (made.name.clone(), made.svg.clone()))
    }
}

impl Render for FlipbookView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        follow(self, cx);
        let p = Palette::of(cx);
        if self.kit.state.read(cx).active.is_none() {
            return parts::message(p, "Open a session to turn it into a flipbook.").into_any_element();
        }
        let last = self.made.as_ref().map_or(0, |made| made.last);
        let stage = match &self.made {
            Some(made) => preview(made.sheet.clone(), self.tick.unwrap_or(last).min(last), p, cx).into_any_element(),
            None => div().flex_1().child(parts::message(p, "Drawing the flipbook.")).into_any_element(),
        };
        let bytes = self.made.as_ref().map_or(0, |made| made.svg.len());
        let short = self.made.as_ref().and_then(|made| made.short.clone());
        let plays = |id, label, repeat: bool, cx: &mut Context<Self>| {
            choice(id, label, self.repeat == repeat).on_click(cx.listener(move |view, _, _, cx| {
                view.repeat = repeat;
                redo(view, cx);
            }))
        };
        let note = |text: String| div().text_xs().text_color(p.muted).child(text);
        let film = v_flex()
            .gap_2()
            .child(heading(p, "The file plays"))
            .child(h_flex().gap_1().child(plays("flipbook-once", "Once", false, cx)).child(plays(
                "flipbook-repeat",
                "Again and again",
                true,
                cx,
            )))
            .child(note(format!(
                "{} seconds. Quiet time is cut short. People who asked for less motion see the finished tree.",
                (f32::from(last) / RATE).round()
            )));
        let options = settings(self.options, p, cx);
        let actions = actions(self.made.is_some(), bytes, p, self, cx);
        let panel = v_flex()
            .p_4()
            .gap_3()
            .text_sm()
            .child(film)
            .child(options)
            .child(div().h(px(1.)).bg(p.line))
            .child(actions)
            .children(short.map(note))
            .children(hint(p, cx));
        let controls = self.controls(last, p, cx);
        h_flex()
            .size_full()
            .items_stretch()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(h_flex().flex_1().min_h_0().items_stretch().child(stage))
                    .child(controls),
            )
            .child(side(p, panel))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::sheets::tests::{options, session};
    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn it_ends_on_the_real_numbers_and_hides_what_it_should() {
        let story = session();
        let p = SCHEMES[0].palette(true);
        let full = make(&story, &options(true), false, p).sheet.svg();
        for text in [story.steps.len().to_string(), format!("${:.2}", story.cost)] {
            assert!(full.contains(&format!(">{text}<")), "{text}");
        }
        let bare = make(&story, &options(false), true, p).sheet.svg();
        for gone in ["passkey", "harbor", "$", "Review"] {
            assert!(!bare.contains(gone), "{gone}");
        }
    }

    /// Writes the demo session's file where `BANYAN_SHOTS` points, to be looked at in a browser.
    #[test]
    fn sample() {
        let Some(folder) = std::env::var_os("BANYAN_SHOTS").map(std::path::PathBuf::from) else { return };
        let svg = make(&session(), &options(true), false, SCHEMES[0].palette(true)).sheet.svg();
        std::fs::write(folder.join("flipbook.svg"), svg).unwrap();
    }
}
