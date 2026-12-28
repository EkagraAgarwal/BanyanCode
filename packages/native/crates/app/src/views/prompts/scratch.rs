//! The scratchpad: thoughts kept while agents work, each one press away from the draft.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use banyan_client::prompts::scratch::{self as pad, Item, Place, Used};
use gpui_kit::Focusable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Position, Textarea, TextareaState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Task, Window, canvas, div, px};

use super::{Desk, DeskEvent, Group, kit};
use crate::state::Signal;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "scratch",
    name: "Scratchpad",
    about: "A pad per project for thoughts while agents work. Send any of them to the draft.",
    group: Group::Next,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| Scratch::new(desk, window, cx)).into()
    },
});

const SAVE_AFTER: Duration = Duration::from_millis(400);
/// Below this width the pad goes above its items.
const STACK_BELOW: f32 = 440.;
/// Rows drawn at first, and with each press of "Show more".
const PAGE: usize = 100;

struct Scratch {
    desk: Entity<Desk>,
    editor: Entity<TextareaState>,
    quick: Entity<InputState>,
    search: Entity<InputState>,
    place: Place,
    /// What the file held when it was last read or written.
    base: String,
    /// The file was read, so the pad on screen may be written over it.
    ready: bool,
    text: SharedString,
    items: Vec<Item>,
    shown: Vec<usize>,
    /// Items whose text is in the draft right now.
    drafted: HashSet<usize>,
    used: Used,
    /// Texts of open items that just went to the chat.
    sent: Vec<String>,
    rows: usize,
    note: Option<SharedString>,
    failed: bool,
    narrow: bool,
    saving: Option<Task<()>>,
    /// One look at the file at a time. A second one waits for the first.
    syncing: bool,
    again: bool,
    _subscriptions: Vec<Subscription>,
}

impl Scratch {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Write anything. Every paragraph, bullet or check box line becomes an item.")
        });
        let quick = cx.new(|cx| InputState::new(window, cx).placeholder("Add a thought and press Enter"));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search items"));
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.typed(window, cx),
                InputEvent::Focus => this.sync(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&quick, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.quick_add(window, cx),
                InputEvent::Focus => this.sync(window, cx),
                _ => {}
            }),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rows = PAGE;
                    this.filter(cx);
                }
            }),
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Draft => this.mark(cx),
                DeskEvent::Session => this.follow(window, cx),
                DeskEvent::Handed(text) => this.handed(text, cx),
            }),
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| {
                if matches!(signal, Signal::Active | Signal::Connection) {
                    this.follow(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.sync(window, cx);
                }
            }),
            cx.on_app_quit(|this, _| {
                this.write_now();
                async {}
            }),
        ];
        let mut this = Self {
            place: Self::find(&desk, cx),
            desk,
            editor,
            quick,
            search,
            base: String::new(),
            ready: false,
            text: SharedString::default(),
            items: Vec::new(),
            shown: Vec::new(),
            drafted: HashSet::new(),
            used: Used::default(),
            sent: Vec::new(),
            rows: PAGE,
            note: None,
            failed: false,
            narrow: false,
            saving: None,
            syncing: false,
            again: false,
            _subscriptions: subscriptions,
        };
        this.open(window, cx);
        this
    }

    fn find(desk: &Entity<Desk>, cx: &gpui_kit::App) -> Place {
        let desk = desk.read(cx);
        let state = desk.state.read(cx);
        let directory = if state.demo.is_some() { "demo" } else { state.directory.as_str() };
        Place::new(&desk.folders(cx), directory)
    }

    /// Another project may be open now, with a pad of its own.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = Self::find(&self.desk, cx);
        if place == self.place {
            return;
        }
        self.write_now();
        self.place = place;
        self.show("", window, cx);
        self.open(window, cx);
    }

    /// Reads the pad of `self.place` for the first time.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.ready, self.syncing, self.again, self.failed) = (false, false, false, false);
        (self.base, self.note, self.sent) = (String::new(), None, Vec::new());
        let demo = self.desk.read(cx).state.read(cx).demo.is_some();
        let place = self.place.clone();
        let read = cx.background_executor().spawn(async move {
            let start = if demo && !place.pad.exists() { pad::SAMPLE } else { "" };
            (pad::sync(&place.pad, "", start), Used::load(&place.used))
        });
        let path = self.place.pad.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (found, used) = read.await;
            this.update_in(cx, |this, window, cx| {
                if this.place.pad != path {
                    return;
                }
                this.used = used;
                match found {
                    Ok((text, _)) => {
                        let ours = this.text.to_string();
                        this.ready = true;
                        this.base.clone_from(&text);
                        this.show(&pad::merge("", &ours, &text).text, window, cx);
                        if !ours.is_empty() {
                            this.save_soon(window, cx);
                        }
                    }
                    Err(error) => this.trouble("The pad could not be read", &error, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn trouble(&mut self, what: &str, error: &std::io::Error, cx: &mut Context<Self>) {
        self.failed = true;
        self.note = Some(format!("{what}: {error}. Your text stays here. Press Try again when it is fixed.").into());
        cx.notify();
    }

    /// Puts a text in the editor and leaves the cursor on its line.
    fn show(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.read(cx).value() != text {
            self.editor.update(cx, |editor, cx| {
                let (at, focus) = (editor.cursor_position(), editor.focus_handle(cx).is_focused(window));
                editor.replace_all(text.to_owned(), window, cx);
                if focus {
                    editor.set_cursor_position(at, window, cx);
                }
            });
        }
        self.read_items(cx);
    }

    fn read_items(&mut self, cx: &mut Context<Self>) {
        self.text = self.editor.read(cx).value();
        self.items = pad::items(&self.text);
        self.mark(cx);
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        self.shown = pad::shown(&self.items, &self.search.read(cx).value());
        cx.notify();
    }

    /// Finds the items the draft holds.
    fn mark(&mut self, cx: &mut Context<Self>) {
        let draft = self.desk.read(cx).text(cx);
        let drafted =
            (0..self.items.len()).filter(|&ix| !draft.is_empty() && pad::holds(&draft, &self.items[ix])).collect();
        if self.drafted != drafted {
            self.drafted = drafted;
            cx.notify();
        }
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.read(cx).value() == self.text {
            return;
        }
        self.read_items(cx);
        self.save_soon(window, cx);
    }

    fn save_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update_in(cx, |this, window, cx| {
                // Dropping the task here would stop it halfway, so it only marks that nothing waits.
                this.sync(window, cx);
            })
            .ok();
        }));
    }

    /// Brings the screen and the file together, keeping what either of them has.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        if self.syncing {
            self.again = true;
            return;
        }
        self.syncing = true;
        let (path, base, ours) = (self.place.pad.clone(), self.base.clone(), self.text.to_string());
        let (file, before) = (path.clone(), ours.clone());
        let work = cx.background_executor().spawn(async move { pad::sync(&file, &base, &ours) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                if this.place.pad != path {
                    return;
                }
                this.syncing = false;
                match result {
                    Ok((text, found)) => {
                        let now = this.text.to_string();
                        if text != before {
                            this.show(&pad::merge(&before, &now, &text).text, window, cx);
                        }
                        this.base = text;
                        if this.failed || found.note().is_some() {
                            this.note = found.note().map(SharedString::from);
                            this.failed = false;
                            cx.notify();
                        }
                    }
                    Err(error) => this.trouble("The pad was not saved", &error, cx),
                }
                if std::mem::take(&mut this.again) {
                    this.sync(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// For when there is no time left: the project changes or the app closes.
    fn write_now(&mut self) {
        self.saving = None;
        if self.ready
            && self.base != *self.text
            && let Err(error) = pad::sync(&self.place.pad, &self.base, &self.text)
        {
            tracing::warn!(%error, "the scratchpad was not saved");
        }
    }

    fn change(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show(text, window, cx);
        self.save_soon(window, cx);
    }

    fn quick_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let thought = self.quick.read(cx).value();
        if thought.trim().is_empty() {
            return;
        }
        self.quick.update(cx, |quick, cx| quick.set_value("", window, cx));
        self.change(&pad::append(&self.text, &thought), window, cx);
    }

    fn tick(&mut self, ix: usize, done: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ticked = self.items.get(ix).and_then(|item| pad::tick(&self.text, item, done));
        if let Some(text) = ticked {
            self.change(&text, window, cx);
        }
    }

    fn add(&mut self, picked: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<&Item> = picked.iter().filter_map(|&ix| self.items.get(ix)).collect();
        if items.is_empty() {
            return;
        }
        let passage = pad::passage(&items);
        let texts: Vec<String> = items.into_iter().map(|item| item.text.clone()).collect();
        self.desk.update(cx, |desk, cx| desk.add(&passage, window, cx));
        texts.into_iter().for_each(|text| self.used.add(text));
        self.keep_used(cx);
        self.mark(cx);
        cx.notify();
    }

    fn keep_used(&self, cx: &mut Context<Self>) {
        let (used, path): (Used, PathBuf) = (self.used.clone(), self.place.used.clone());
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = used.save(&path) {
                    tracing::warn!(%error, "the list of added items was not saved");
                }
            })
            .detach();
    }

    fn handed(&mut self, text: &str, cx: &mut Context<Self>) {
        self.sent =
            self.items.iter().filter(|item| !item.done() && pad::holds(text, item)).map(|i| i.text.clone()).collect();
        if !self.sent.is_empty() {
            self.sent.clone().into_iter().for_each(|text| self.used.add(text));
            self.keep_used(cx);
        }
        cx.notify();
    }

    fn tick_sent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut text = self.text.to_string();
        for sent in std::mem::take(&mut self.sent) {
            let found = pad::items(&text).into_iter().find(|item| !item.done() && item.text == sent);
            if let Some(ticked) = found.and_then(|item| pad::tick(&text, &item, true)) {
                text = ticked;
            }
        }
        self.change(&text, window, cx);
    }

    fn go_to(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.items.get(ix).map(|item| item.lines.start) else { return };
        self.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line as u32, 0), window, cx);
        });
    }

    fn row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = &self.items[ix];
        let done = item.done();
        let state = if self.drafted.contains(&ix) {
            Some("In the draft")
        } else {
            self.used.has(item).then_some("Added before")
        };
        let text: String = item.text.chars().take(300).map(|c| if c == '\n' { ' ' } else { c }).collect();
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .py(px(5.))
            .border_b_1()
            .border_color(p.line)
            .child(
                div().flex_none().pt(px(1.)).child(
                    Checkbox::new(("scratch-tick", ix))
                        .checked(done)
                        .accessibility_label(format!("Tick off {text}"))
                        .on_change(cx.listener(move |this, &done: &bool, window, cx| this.tick(ix, done, window, cx))),
                ),
            )
            .child(
                v_flex()
                    .id(("scratch-item", ix))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(if done { p.faint } else { p.text })
                    .hover(|text| text.text_color(p.lime))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new("Show it in the pad").build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to(ix, window, cx)))
                    .child(div().line_clamp(3).when(done, |text| text.line_through()).child(text))
                    .children(state.map(|state| div().text_xs().text_color(p.muted).child(state))),
            )
            .child(
                Button::new(("scratch-add", ix))
                    .ghost()
                    .xsmall()
                    .label("Add")
                    .tooltip("Add this to the end of the draft")
                    .on_click(cx.listener(move |this, _, window, cx| this.add(&[ix], window, cx))),
            )
    }

    /// Open items that no draft has had yet.
    fn waiting(&self) -> Vec<usize> {
        (0..self.items.len())
            .filter(|ix| {
                let item = &self.items[*ix];
                !item.done() && !self.drafted.contains(ix) && !self.used.has(item)
            })
            .collect()
    }

    fn list(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let waiting = self.waiting().len();
        let open = self.items.iter().filter(|item| !item.done()).count();
        let done = self.items.len() - open;
        let counts = if done == 0 { format!("{open} open") } else { format!("{open} open, {done} done") };
        let rows: Vec<_> = self.shown.iter().take(self.rows).map(|&ix| self.row(ix, p, cx)).collect();
        let more = self.shown.len().saturating_sub(self.rows);
        let nothing = if self.items.is_empty() {
            "Nothing in the pad yet. What you write shows here as items you can add to the draft."
        } else {
            "No item matches the search."
        };
        v_flex()
            .size_full()
            .min_h_0()
            .gap_1()
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(div().flex_1().min_w(px(60.)).child(Input::new(&self.search).xsmall().cleanable(true)))
                    .when(waiting > 0, |bar| {
                        bar.child(
                            Button::new("scratch-add-all")
                                .xsmall()
                                .label(format!("Add all open ({waiting})"))
                                .tooltip("Adds every open item that was not in a draft before")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let waiting = this.waiting();
                                    this.add(&waiting, window, cx);
                                })),
                        )
                    }),
            )
            .when(!self.items.is_empty(), |list| list.child(kit::small(counts, p).flex_none()))
            .child(
                v_flex()
                    .id("scratch-items")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .when(more > 0, |list| {
                        list.child(
                            div().py_1().child(
                                Button::new("scratch-more")
                                    .ghost()
                                    .xsmall()
                                    .label(format!("Show more ({more} left)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rows += PAGE;
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .when(self.shown.is_empty(), |list| list.child(kit::empty(nothing, p))),
            )
    }

    fn notes(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if let Some(note) = &self.note {
            let failed = self.failed;
            return Some(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(if failed { p.coral } else { p.amber })
                            .child(note.clone()),
                    )
                    .child(
                        Button::new("scratch-note")
                            .ghost()
                            .xsmall()
                            .label(if failed { "Try again" } else { "OK" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.note = None;
                                cx.notify();
                                match (failed, this.ready) {
                                    (true, true) => this.sync(window, cx),
                                    (true, false) => this.open(window, cx),
                                    _ => {}
                                }
                            })),
                    ),
            );
        }
        let count = self.sent.len();
        if count == 0 {
            return None;
        }
        let text = if count == 1 {
            "One item from the pad went to the chat.".to_owned()
        } else {
            format!("{count} items from the pad went to the chat.")
        };
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(text))
                .child(
                    Button::new("scratch-tick-sent")
                        .xsmall()
                        .label(if count == 1 { "Tick it off" } else { "Tick them off" })
                        .on_click(cx.listener(|this, _, window, cx| this.tick_sent(window, cx))),
                )
                .child(Button::new("scratch-leave").ghost().xsmall().label("Leave open").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.sent.clear();
                        cx.notify();
                    },
                ))),
        )
    }
}

impl Render for Scratch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let (measure, narrow) = (cx.entity().downgrade(), self.narrow);
        let path = self.place.pad.display().to_string();
        let writing = v_flex()
            .size_full()
            .min_h_0()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_1()
                    .child(Textarea::new(&self.editor).appearance(false).h_full().aria_label("Scratchpad")),
            );
        let width = if narrow { gpui_kit::relative(1.) } else { gpui_kit::relative(0.5) };
        kit::fixed()
            .relative()
            .pt_2()
            .child(div().flex_none().child(Input::new(&self.quick).small().aria_label("Add a thought")))
            .children(self.notes(p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .when(narrow, |both| both.flex_col())
                    .child(
                        div()
                            .min_w_0()
                            .w(width)
                            .when(narrow, |pad| pad.flex_none().h(px(84.)))
                            .when(!narrow, |pad| pad.h_full())
                            .child(writing),
                    )
                    .child(div().flex_1().min_w_0().min_h_0().child(self.list(p, cx))),
            )
            .child(
                div()
                    .id("scratch-path")
                    .flex_none()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.faint)
                    .child(format!("Saved as you type in {path}")),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width) < STACK_BELOW;
                        if next != narrow {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        this.narrow = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }
}
