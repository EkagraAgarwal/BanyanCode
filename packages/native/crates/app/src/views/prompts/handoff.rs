//! A brief for a new session, read from the open one without asking a model.

use banyan_client::prompts::handoff::{self, Brief, Part, Section};
use banyan_client::prompts::{Size, grouped, joined, load};
use banyan_client::{Change, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, px};
use std::collections::HashMap;

use super::{Desk, DeskEvent, kit};
use crate::state::{AppState, Signal};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "handoff",
    name: "Hand over",
    about: "Writes a brief from the open session, to carry on in a new one.",
    group: super::Group::Next,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

pub struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    /// The session the brief was read from.
    from: Option<Id>,
    brief: Brief,
    branch: Option<SharedString>,
    held: Option<(usize, usize)>,
    /// The size of the text as ticked.
    size: Size,
    next: Entity<InputState>,
    /// The session went on after it was read.
    stale: bool,
    whole: bool,
    /// Text for the new session, until the desk has changed to its draft.
    moving: Option<String>,
    asking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let next = cx.new(|cx| InputState::new(window, cx).placeholder("What should the new session do first?"));
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| {
                if *event == DeskEvent::Session {
                    this.arrived(window, cx);
                }
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => this.follow(cx),
                Signal::Store(Change::Transcript(id) | Change::Message { session: id, .. }) => this.changed(id, cx),
                _ => {}
            }),
            cx.subscribe(&next, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.measure(cx);
                }
            }),
        ];
        let mut view = Self {
            desk,
            state,
            from: None,
            brief: Brief::default(),
            branch: None,
            held: None,
            size: Size::default(),
            next,
            stale: false,
            whole: false,
            moving: None,
            asking: None,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Reads another session when another one is open.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let open = self.state.read(cx).active.clone();
        if self.from == open {
            return;
        }
        self.from = open;
        self.branch = None;
        self.brief = Brief::default();
        self.read(cx);
        self.ask_branch(cx);
    }

    fn changed(&mut self, id: &Id, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(from) = &self.from else { return };
        if id != from && state.store.root_of(id).is_none_or(|root| root.info.id != *from) {
            return;
        }
        // The log arrives after the session opens. Later changes wait, so ticks do not jump while reading.
        if self.brief.messages == 0 {
            return self.read(cx);
        }
        if !self.stale {
            self.stale = true;
            cx.notify();
        }
    }

    /// Reads the log again. What was unticked before stays so.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let Some(from) = &self.from else {
            self.brief = Brief::default();
            return self.measure(cx);
        };
        let store = &self.state.read(cx).store;
        let mut brief = handoff::collect(store, from, self.branch.as_deref());
        self.held = handoff::held(store, from);
        let known: HashMap<(Part, &str), bool> = self
            .brief
            .sections
            .iter()
            .flat_map(|section| section.entries.iter().map(|entry| ((section.part, entry.text.as_str()), entry.on)))
            .collect();
        for section in &mut brief.sections {
            for entry in &mut section.entries {
                if let Some(on) = known.get(&(section.part, entry.text.as_str())) {
                    entry.on = *on;
                }
            }
        }
        self.brief = brief;
        self.measure(cx);
    }

    fn ask_branch(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(api), Some(_)) = (state.api.clone(), &self.from) else { return };
        let answer = api.vcs_branch(&state.directory);
        self.asking = Some(cx.spawn(async move |this, cx| {
            // A folder without git has no branch, which is nothing to report.
            let Ok((Some(branch), _)) = answer.await else { return };
            this.update(cx, |this, cx| {
                this.branch = Some(branch.into());
                this.read(cx);
            })
            .ok();
        }));
    }

    fn text(&self, cx: &App) -> String {
        self.brief.text(&self.next.read(cx).value())
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        self.size = Size::of(&self.text(cx));
        cx.notify();
    }

    fn tick(&mut self, section: usize, entry: Option<usize>, on: bool, cx: &mut Context<Self>) {
        let Some(section) = self.brief.sections.get_mut(section) else { return };
        for (ix, known) in section.entries.iter_mut().enumerate() {
            if entry.is_none_or(|entry| entry == ix) {
                known.on = on;
            }
        }
        self.measure(cx);
    }

    fn put(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        self.desk.update(cx, |desk, cx| {
            desk.add(&text, window, cx);
            desk.say("The brief is in the draft of this session.", cx);
        });
    }

    /// Leaves the open session and puts the brief in the draft of the next new one.
    fn move_on(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        if text.is_empty() || self.moving.is_some() {
            return;
        }
        // The desk swaps drafts as soon as the session closes, and would write over one kept for a new session.
        let key = format!("new in {}", self.state.read(cx).directory);
        let kept = self.desk.read(cx).folders(cx).draft(&key);
        let read = cx.background_executor().spawn(async move { load(&kept) });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let kept = read.await.ok().flatten().unwrap_or_default();
            this.update(cx, |this, cx| {
                this.moving = Some(if kept.contains(&text) { kept } else { joined(&kept, &text) });
                this.state.update(cx, |state, cx| state.close(cx));
            })
            .ok();
        }));
    }

    fn arrived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.moving.take() else { return };
        self.next.update(cx, |next, cx| next.set_value("", window, cx));
        // The desk is still changing drafts while it tells about it.
        let desk = self.desk.clone();
        window.defer(cx, move |window, cx| {
            desk.update(cx, |desk, cx| {
                desk.set_text(text, window, cx);
                desk.say("This is a new session's draft. Put it in the chat and press Send to start.", cx);
            });
        });
    }

    fn section(&self, ix: usize, section: &Section, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let on = section.entries.iter().filter(|entry| entry.on).count();
        let all = section.entries.len();
        let more = section.more;
        kit::card(p)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new(("part", ix))
                            .checked(on == all)
                            .indeterminate(on > 0 && on < all)
                            .accessibility_label(section.part.title())
                            .on_click(cx.listener(move |this, on: &bool, _, cx| this.tick(ix, None, *on, cx))),
                    )
                    .child(kit::name(section.part.title()).flex_1())
                    .child(kit::small(format!("{on} of {all}"), p)),
            )
            .children(section.entries.iter().enumerate().map(|(at, entry)| {
                let text = entry.text.clone();
                h_flex()
                    .items_start()
                    .gap_2()
                    .pl_4()
                    .min_w_0()
                    .child(
                        div().flex_none().pt(px(2.)).child(
                            Checkbox::new(SharedString::from(format!("entry-{ix}-{at}")))
                                .small()
                                .checked(entry.on)
                                .accessibility_label(text.chars().take(80).collect::<String>())
                                .on_click(cx.listener(move |this, on: &bool, _, cx| this.tick(ix, Some(at), *on, cx))),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(if entry.on { p.text } else { p.faint })
                            .when(!self.whole, |text| text.line_clamp(3))
                            .child(SharedString::from(text)),
                    )
            }))
            .when(more > 0, |card| card.child(kit::small(format!("{more} older ones are left out."), p).pl_4()))
            .into_any_element()
    }

    fn footer(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.size.characters == 0;
        let held = self.held.map(|(used, limit)| {
            format!("The session holds about {} of {} tokens now.", grouped(used), grouped(limit))
        });
        let less = self.held.filter(|(used, _)| !empty && *used > self.size.tokens * 2).map(|(used, _)| {
            format!(" That is about {} times as much.", grouped(used / self.size.tokens.max(1)))
        });
        let size = if empty {
            "Nothing is ticked.".to_owned()
        } else {
            format!("The brief is about {} tokens.", grouped(self.size.tokens))
        };
        let words = format!("{size} {}{}", held.unwrap_or_default(), less.unwrap_or_default());
        v_flex()
            .flex_none()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(p.line)
            .child(kit::small(words, p))
            .child(
                kit::bar()
                    .child(
                        Button::new("hand-over-new")
                            .primary()
                            .small()
                            .label("Start a new session with this")
                            .tooltip("Leaves the open session and puts the brief in the draft of a new one. You send it.")
                            .disabled(empty || self.moving.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.move_on(cx))),
                    )
                    .child(
                        Button::new("hand-over-draft")
                            .outline()
                            .small()
                            .label("Put in the draft")
                            .disabled(empty)
                            .on_click(cx.listener(|this, _, window, cx| this.put(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.from.clone() else { return };
        // Reading starts again by itself once the older messages are here.
        self.brief.messages = 0;
        self.state.update(cx, |state, cx| state.load_older(&from, cx));
        cx.notify();
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let page = kit::page("handoff-page").flex_1().h_auto().min_h_0().pt_2();
        if self.brief.messages == 0 && self.brief.sections.iter().all(|section| section.part == Part::Place) {
            let text = match self.from {
                Some(_) => "Nothing has happened in this session yet.",
                None => "Open a session to write a brief of it. A new session's draft has nothing to hand over.",
            };
            return v_flex().size_full().min_h_0().child(page.child(kit::empty(text, p))).into_any_element();
        }
        let summarized = self.brief.sections.iter().any(|section| section.part == Part::Summary);
        let sections: Vec<_> =
            self.brief.sections.iter().enumerate().map(|(ix, section)| self.section(ix, section, p, cx)).collect();
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                page.child(kit::hint("Found in the log by plain rules, without asking a model. Untick what does not matter.", p))
                    .when(summarized, |page| {
                        page.child(kit::small("The summary stands for what came before it, so older entries start without a tick.", p))
                    })
                    .child(
                        kit::bar()
                            .child(Checkbox::new("whole-entries").label("Show long entries in full").checked(self.whole).on_click(
                                cx.listener(|this, on: &bool, _, cx| {
                                    this.whole = *on;
                                    cx.notify();
                                }),
                            ))
                            .when(self.stale, |bar| {
                                bar.child(kit::small("The session went on since.", p).text_color(p.amber)).child(
                                    Button::new("read-again")
                                        .outline()
                                        .xsmall()
                                        .label("Read again")
                                        .on_click(cx.listener(|this, _, _, cx| this.read(cx))),
                                )
                            })
                            .when(self.brief.partial, |bar| {
                                bar.child(kit::small("Older messages are not loaded.", p)).child(
                                    Button::new("read-older")
                                        .outline()
                                        .xsmall()
                                        .label("Load older ones")
                                        .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
                                )
                            }),
                    )
                    .children(sections)
                    .child(kit::heading("Do this next"))
                    .child(Input::new(&self.next).small().aria_label("What the new session should do first")),
            )
            .child(self.footer(p, cx))
            .into_any_element()
    }
}
