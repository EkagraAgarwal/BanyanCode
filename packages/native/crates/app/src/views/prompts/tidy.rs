//! Makes pasted logs smaller, and shows what each step takes away before anything is replaced.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::prompts::tidy::{self as logic, Kind, Section, Step, Tidied};
use banyan_client::prompts::{self as store, grouped};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, UniformListScrollHandle, Window, canvas, div, px,
    uniform_list,
};

use super::{Desk, DeskEvent, kit};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "tidy",
    name: "Tidy up",
    about: "Makes pasted logs and output smaller without losing what they say.",
    group: super::Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const SETTLE: Duration = Duration::from_millis(200);
/// Below this width the preview moves under the steps.
const STACK_BELOW: f32 = 520.;
const SHORT: f32 = 300.;
const WIDEST: usize = 400;

/// What the last run worked on and made of it.
#[derive(Default)]
struct Run {
    from: SharedString,
    sections: Vec<Section>,
    tidied: Tidied,
    before: Vec<Shown>,
    after: Vec<Shown>,
}

struct Shown {
    text: SharedString,
    /// Part of a paste, in the text as it was.
    pasted: bool,
}

pub struct View {
    desk: Entity<Desk>,
    /// Text pasted here instead of into the draft.
    own: Entity<TextareaState>,
    in_draft: bool,
    off: Vec<Step>,
    /// Parts the user does not want touched, by their place in the list.
    spared: HashSet<usize>,
    run: Arc<Run>,
    running: Option<Task<()>>,
    show_after: bool,
    /// The draft before "Use this", and after it.
    undo: Option<(SharedString, SharedString)>,
    scroll: UniformListScrollHandle,
    stacked: bool,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = cx.new(|cx| TextareaState::new(window, cx).placeholder("Paste a log or output here"));
        let subscriptions = vec![
            cx.subscribe(&own, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) && !this.in_draft {
                    this.start(cx);
                }
            }),
            cx.subscribe(&desk, |this, desk, event, cx| match event {
                DeskEvent::Draft if this.in_draft => this.start(cx),
                DeskEvent::Draft if this.undo.is_some() => {
                    let text = desk.read(cx).text(cx);
                    this.undo = this.undo.take().filter(|(_, after)| *after == text);
                }
                DeskEvent::Session => this.undo = None,
                _ => {}
            }),
        ];
        let mut view = Self {
            desk,
            own,
            in_draft: true,
            off: Vec::new(),
            spared: HashSet::new(),
            run: Arc::default(),
            running: None,
            show_after: true,
            undo: None,
            scroll: UniformListScrollHandle::new(),
            stacked: false,
            _subscriptions: subscriptions,
        };
        view.in_draft = !view.desk.read(cx).text(cx).trim().is_empty();
        view.recall(cx);
        view.start(cx);
        view
    }

    fn file(&self, cx: &gpui_kit::App) -> PathBuf {
        self.desk.read(cx).folders(cx).shared.join("tidy-steps-off.txt")
    }

    fn recall(&mut self, cx: &mut Context<Self>) {
        let path = self.file(cx);
        let read = cx.background_executor().spawn(async move { store::load(&path) });
        cx.spawn(async move |this, cx| {
            let Ok(Some(text)) = read.await else { return };
            this.update(cx, |this, cx| {
                this.off = logic::read_off(&text);
                this.start(cx);
            })
            .ok();
        })
        .detach();
    }

    fn switch(&mut self, step: Step, on: bool, cx: &mut Context<Self>) {
        self.off.retain(|other| *other != step);
        if !on {
            self.off.push(step);
        }
        let (path, text) = (self.file(cx), logic::write_off(&self.off));
        let desk = self.desk.downgrade();
        let write = cx.background_executor().spawn(async move { store::keep(&path, &text) });
        cx.spawn(async move |_, cx| {
            if let Err(error) = write.await {
                desk.update(cx, |desk, cx| desk.say(format!("The choice of steps was not saved: {error}"), cx)).ok();
            }
        })
        .detach();
        self.start(cx);
    }

    fn source(&self, cx: &gpui_kit::App) -> SharedString {
        if self.in_draft { self.desk.read(cx).text(cx) } else { self.own.read(cx).value() }
    }

    fn choose(&mut self, in_draft: bool, cx: &mut Context<Self>) {
        self.in_draft = in_draft;
        self.spared.clear();
        self.start(cx);
    }

    /// Works on the text as it is now, away from the window's thread.
    fn start(&mut self, cx: &mut Context<Self>) {
        let (in_draft, spared) = (self.in_draft, self.spared.clone());
        let on: Vec<Step> = Step::ALL.into_iter().filter(|step| !self.off.contains(step)).collect();
        let project = self.desk.read(cx).state.read(cx).directory.clone();
        self.running = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok(text) = this.read_with(cx, |this, cx| this.source(cx)) else { return };
            let work = cx.background_executor().spawn(async move { run(text, in_draft, &spared, &on, &project) });
            let run = work.await;
            this.update(cx, |this, cx| {
                if run.sections.len() != this.run.sections.len() {
                    this.spared.retain(|ix| *ix < run.sections.len());
                }
                this.run = Arc::new(run);
                this.running = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A key pressed since the last run would be lost.
        if self.source(cx) != self.run.from {
            return self.start(cx);
        }
        let text = self.run.tidied.text.clone();
        let said = change(&self.run.tidied);
        let before = self.desk.read(cx).text(cx);
        if self.in_draft {
            self.desk.update(cx, |desk, cx| desk.set_text(text, window, cx));
        } else {
            self.desk.update(cx, |desk, cx| desk.add(&text, window, cx));
            self.own.update(cx, |own, cx| own.set_value("", window, cx));
        }
        self.undo = Some((before, self.desk.read(cx).text(cx)));
        self.spared.clear();
        self.start(cx);
        // The draft's own change events come first and clear the desk's last word.
        let desk = self.desk.downgrade();
        let note = if self.in_draft { format!("Tidied up. {said}") } else { format!("Added to the prompt. {said}") };
        cx.defer(move |cx| {
            desk.update(cx, |desk, cx| desk.say(note, cx)).ok();
        });
    }

    fn take_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((before, _)) = self.undo.take() else { return };
        self.desk.update(cx, |desk, cx| desk.set_text(before, window, cx));
        self.start(cx);
    }

    fn try_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.in_draft = false;
        self.own.update(cx, |own, cx| {
            own.set_value("", window, cx);
            own.insert(logic::SAMPLE, window, cx);
        });
        self.start(cx);
    }

    fn top(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let places = [(true, "tidy-draft", "In the prompt"), (false, "tidy-own", "Paste here")];
        let places = places.map(|(in_draft, id, label)| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .selected(self.in_draft == in_draft)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(in_draft, cx)))
        });
        let tidied = &self.run.tidied;
        let changed = !self.run.sections.is_empty() && tidied.text != *self.run.from;
        let undo = self.undo.as_ref().is_some_and(|(_, after)| *after == self.desk.read(cx).text(cx));
        kit::bar()
            .child(h_flex().flex_none().gap_1().children(places))
            .child(
                div()
                    .flex_1()
                    .min_w(px(150.))
                    .text_right()
                    .text_sm()
                    .text_color(if changed { p.text } else { p.muted })
                    .child(match (changed, self.run.sections.is_empty()) {
                        (true, _) => change(tidied),
                        (false, false) => "Nothing left to tidy up".to_owned(),
                        (false, true) => String::new(),
                    }),
            )
            .when(undo, |bar| {
                bar.child(
                    Button::new("tidy-undo")
                        .ghost()
                        .small()
                        .label("Undo")
                        .tooltip("Put the prompt back as it was")
                        .on_click(cx.listener(|this, _, window, cx| this.take_back(window, cx))),
                )
            })
            .when(changed, |bar| {
                bar.child(
                    Button::new("tidy-use")
                        .primary()
                        .small()
                        .label(if self.in_draft { "Use this" } else { "Add to the prompt" })
                        .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx))),
                )
            })
            .into_any_element()
    }

    /// What counts as pasted. Only these lines are ever changed.
    fn parts(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.in_draft {
            return None;
        }
        let rows = self.run.sections.iter().enumerate().map(|(ix, section)| {
            let what = match (section.kind, section.fenced) {
                (Kind::Code, _) => "code in a fence",
                (Kind::Log, true) => "output in a fence",
                (Kind::Log, false) => "looks like output",
            };
            let (first, last) = section.lines;
            Checkbox::new(("tidy-part", ix))
                .small()
                .checked(!self.spared.contains(&ix))
                .label(format!("Lines {} to {}, {what}", grouped(first), grouped(last)))
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    if *on {
                        this.spared.remove(&ix);
                    } else {
                        this.spared.insert(ix);
                    }
                    this.start(cx);
                }))
        });
        Some(
            v_flex()
                .w_full()
                .gap_1()
                .pb_1()
                .child(kit::small("Counts as pasted. The rest is never changed.", p))
                .children(rows)
                .into_any_element(),
        )
    }

    fn steps(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.run.tidied.saved.iter().map(|&(step, saved)| {
            let on = !self.off.contains(&step);
            let effect = match saved {
                0 => "nothing to do".to_owned(),
                saved if saved > 0 => format!("−{}", grouped(saved.unsigned_abs())),
                saved => format!("+{}", grouped(saved.unsigned_abs())),
            };
            let color = match saved {
                0 => p.faint,
                _ if !on => p.muted,
                saved if saved > 0 => p.leaf,
                _ => p.muted,
            };
            h_flex()
                .id(step.id())
                .w_full()
                .min_w_0()
                .min_h(px(26.))
                .gap_2()
                .tooltip(move |window, cx| Tooltip::new(step.about()).build(window, cx))
                .child(
                    Switch::new(SharedString::from(format!("tidy-{}", step.id())))
                        .small()
                        .checked(on)
                        .accessibility_label(step.label())
                        .on_click(cx.listener(move |this, on: &bool, _, cx| this.switch(step, *on, cx))),
                )
                .child(div().flex_1().min_w_0().truncate().text_sm().child(step.label()))
                .child(div().flex_none().text_xs().text_color(color).child(effect))
        });
        v_flex().w_full().children(rows).into_any_element()
    }

    fn preview(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let after = self.show_after;
        let run = self.run.clone();
        let sides = [(false, "tidy-before", "Before"), (true, "tidy-after", "After")].map(|(side, id, label)| {
            Button::new(id).ghost().xsmall().label(label).selected(after == side).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.show_after = side;
                    cx.notify();
                },
            ))
        });
        let size = if after { run.tidied.after } else { run.tidied.before };
        let count = if after { run.after.len() } else { run.before.len() };
        let list = uniform_list(
            if after { "tidy-after-lines" } else { "tidy-before-lines" },
            count,
            cx.processor(move |_, range: Range<usize>, _, _| {
                let lines = if after { &run.after } else { &run.before };
                range.filter_map(|ix| lines.get(ix)).map(|line| row(line, after, p)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        v_flex()
            .size_full()
            .min_h_0()
            .gap_1()
            .child(
                h_flex().flex_none().w_full().gap_1().children(sides).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_xs()
                        .text_color(p.muted)
                        .child(format!("about {} tokens", grouped(size.tokens))),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.bg)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(11.5))
                    .child(list),
            )
            .into_any_element()
    }
}

fn change(tidied: &Tidied) -> String {
    format!("{} characters down to {}", grouped(tidied.before.characters), grouped(tidied.after.characters))
}

fn run(text: SharedString, in_draft: bool, spared: &HashSet<usize>, on: &[Step], project: &str) -> Run {
    let sections = if in_draft { logic::pasted(&text) } else { logic::everything(&text) };
    let chosen: Vec<Section> = sections
        .iter()
        .enumerate()
        .filter(|(ix, _)| !spared.contains(ix))
        .map(|(_, section)| section.clone())
        .collect();
    let tidied = logic::tidy(&text, &chosen, on, project);
    let mut next = chosen.iter().peekable();
    let before = text.split('\n').enumerate().map(|(ix, line)| {
        while next.peek().is_some_and(|section| section.lines.1 < ix + 1) {
            next.next();
        }
        Shown { text: clipped(line), pasted: next.peek().is_some_and(|section| section.lines.0 <= ix + 1) }
    });
    let before = before.collect();
    let after = tidied.text.split('\n').map(|line| Shown { text: clipped(line), pasted: false }).collect();
    Run { from: text, sections, tidied, before, after }
}

/// Escape codes show as a mark, so it is plain what the first step takes out.
fn clipped(line: &str) -> SharedString {
    let shown = |c: char| match c {
        '\t' => ' ',
        c if c.is_control() => '\u{b7}',
        c => c,
    };
    line.trim_end_matches('\r').chars().take(WIDEST).map(shown).collect::<String>().into()
}

fn row(line: &Shown, after: bool, p: Palette) -> AnyElement {
    let note = after && line.text.trim_start().starts_with('[') && line.text.ends_with(']');
    h_flex()
        .h(px(17.))
        .w_full()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(div().flex_none().w(px(2.)).h_full().mr_2().when(line.pasted, |mark| mark.bg(p.sky)))
        .child(div().flex_1().min_w_0().when(note, |text| text.text_color(p.sky)).child(line.text.clone()))
        .into_any_element()
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let nothing = self.run.from.trim().is_empty();
        let demo = self.desk.read(cx).state.read(cx).demo.is_some();
        let example = demo.then(|| {
            Button::new("tidy-sample")
                .small()
                .label("Try an example")
                .tooltip("Puts a made up log in the box")
                .on_click(cx.listener(|this, _, window, cx| this.try_sample(window, cx)))
        });
        let own = (!self.in_draft).then(|| {
            div()
                .flex_none()
                .w_full()
                .h(px(if nothing { 110. } else { 58. }))
                .rounded(px(6.))
                .border_1()
                .border_color(p.line)
                .child(Textarea::new(&self.own).appearance(false).h_full().aria_label("Text to tidy up"))
        });
        let (parts, steps, preview) = (self.parts(p, cx), self.steps(p, cx), self.preview(p, cx));
        let body = if nothing || self.run.sections.is_empty() {
            let text = match (nothing, self.in_draft) {
                (true, true) => "Paste a log or output into the prompt below, or use the box under Paste here.",
                (true, false) => "What you paste is made smaller here, on this computer. No model is asked.",
                (false, _) => {
                    "Nothing in the prompt looks pasted, so nothing is changed. Put a fence around output to have it tidied up."
                }
            };
            v_flex()
                .flex_1()
                .min_h(px(90.))
                .items_center()
                .justify_center()
                .gap_2()
                .child(div().px_6().text_center().text_sm().text_color(p.faint).child(text))
                .children(example)
                .into_any_element()
        } else if self.stacked {
            v_flex()
                .w_full()
                .gap_2()
                .children(parts)
                .child(steps)
                .child(div().w_full().h(px(220.)).child(preview))
                .into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_start()
                .gap_3()
                .child(
                    v_flex()
                        .id("tidy-steps")
                        .w(px(262.))
                        .flex_none()
                        .h_full()
                        .overflow_y_scroll()
                        .children(parts)
                        .child(steps),
                )
                .child(div().flex_1().min_w_0().h_full().child(preview))
                .into_any_element()
        };
        let (measure, stacked) = (cx.entity().downgrade(), self.stacked);
        let watch = canvas(
            move |bounds, _, cx| {
                let next = f32::from(bounds.size.width) < STACK_BELOW || f32::from(bounds.size.height) < SHORT;
                if next == stacked {
                    return;
                }
                let measure = measure.clone();
                cx.defer(move |cx| {
                    measure
                        .update(cx, |this, cx| {
                            this.stacked = next;
                            cx.notify();
                        })
                        .ok();
                });
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let page = if self.stacked {
            kit::page("tidy-page").pt_2().child(self.top(p, cx)).children(own).child(body).into_any_element()
        } else {
            kit::fixed().pt_2().child(self.top(p, cx)).children(own).child(body).into_any_element()
        };
        div().relative().size_full().child(watch).child(page)
    }
}
