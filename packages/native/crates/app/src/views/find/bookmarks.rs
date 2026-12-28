//! Bookmarks: keep the place being read with an optional note, and come back to it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use banyan_client::bookmarks::{Bookmark, Bookmarks, Group, Kind, PINS, Pinned, ago, shorten};
use banyan_client::store::Transcript;
use banyan_client::{Id, Message, MessageBody, Millis, Part, Place, ToolKind};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, AnyView, App, ClipboardItem, Context, Decorations, Div, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, Hsla, KeyBinding, KeyDownEvent, Role, SharedString, Stateful, Subscription, Task,
    WeakEntity, Window, actions, div, px,
};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use rustc_hash::FxHashSet;

use super::picker::{Picker, Row, Source, ranges};
use super::{Feature, Reach, view_name};
use crate::settings::Settings;
use crate::state::{AppState, Stage, now};
use crate::theme::Palette;
use crate::words;

actions!(banyan_find, [KeepPlace, ShowBookmarks]);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = banyan_find, no_json)]
struct GoToPin(u8);

pub const FEATURE: Feature = Feature {
    id: "bookmarks",
    label: "Bookmarks",
    line: "Keep a message, a file, an agent or a moment with a note, and come back to it later.",
    action: || Box::new(KeepPlace),
    keys,
    make: |reach, _, cx| cx.new(|cx| BookmarkLayer::new(reach, cx)).into(),
    listen,
};

const MAC: bool = cfg!(target_os = "macos");
const MAIN: &str = if MAC { "Cmd" } else { "Ctrl" };
const ALT: &str = if MAC { "Option" } else { "Alt" };

/// How long an untouched card stays.
const LINGER: Duration = Duration::from_millis(6500);
const CARD: f32 = 420.;
/// The shell's own measures, which the pins and the card keep clear of.
const TITLE_BAR: f32 = 44.;
/// From the left edge to the title: the sessions button and the state dot, after the buttons a Mac draws there.
const BEFORE_TITLE: f32 = if MAC { 131. } else { 63. };
/// The buttons at the right end of the title bar, and the status and cost before them, which grow with the text.
const BAR_BUTTONS: f32 = 110.;
const STATUS_REMS: f32 = 17.5;
/// Minimise, maximise and close, where the app draws them itself.
const WINDOW_BUTTONS: f32 = 102.;
const SESSIONS: f32 = 250.;
const TIMELINE: f32 = 116.;

fn keys(cx: &mut App) {
    const PIN_KEYS: [&str; PINS as usize] =
        ["alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9"];
    // In a terminal ctrl-d ends the input, which it must keep doing.
    let keep = if MAC { None } else { Some("!Terminal") };
    cx.bind_keys([
        KeyBinding::new(if MAC { "cmd-d" } else { "ctrl-d" }, KeepPlace, keep),
        KeyBinding::new(if MAC { "cmd-shift-d" } else { "ctrl-shift-d" }, ShowBookmarks, None),
    ]);
    cx.bind_keys(PIN_KEYS.iter().zip(1..).map(|(key, pin)| KeyBinding::new(key, GoToPin(pin), None)));
}

fn listen(root: Stateful<Div>, view: &AnyView) -> Stateful<Div> {
    let Ok(view) = view.clone().downcast::<BookmarkLayer>() else { return root };
    let (keep, list, pin) = (view.clone(), view.clone(), view);
    root.on_action(move |_: &KeepPlace, window, cx| keep.update(cx, |layer, cx| layer.keep_here(window, cx)))
        .on_action(move |_: &ShowBookmarks, window, cx| open_list(&list, window, cx))
        .on_action(move |action: &GoToPin, window, cx| {
            pin.update(cx, |layer, cx| {
                let Some(id) = layer.all.pin(action.0).map(|bookmark| bookmark.id) else {
                    let text = format!("Nothing is pinned at {}. Press {MAIN}+D, then the pin.", action.0);
                    return layer.notice(text, cx);
                };
                layer.go(id, window, cx);
            })
        })
}

pub struct BookmarkLayer {
    reach: Reach,
    all: Bookmarks,
    file: Option<PathBuf>,
    /// Nothing may be written before the file was read, or it would be lost.
    ready: bool,
    unsaved: bool,
    saving: Option<Task<()>>,
    card: Option<Card>,
    /// Counts cards, so a timer only closes the one it was set for.
    turn: u64,
    /// Sessions the service no longer has.
    gone: FxHashSet<Id>,
    checking: Option<Task<()>>,
    list: Option<WeakEntity<Picker<List>>>,
    list_keys: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

struct Card {
    face: Face,
    input: Entity<InputState>,
    /// Typing, hovering or pressing something keeps the card open.
    touched: bool,
    focus: FocusHandle,
    /// What had the keyboard before.
    back: Option<FocusHandle>,
    _typing: Subscription,
}

enum Face {
    Edit {
        id: u64,
        /// Made by the key press that opened the card.
        fresh: bool,
        /// Other things that could be meant by "here".
        others: Vec<Bookmark>,
    },
    Removed(Bookmark),
    /// Shown on the way back to a place, for its note.
    Arrived(u64),
}

impl BookmarkLayer {
    fn new(reach: Reach, cx: &mut Context<Self>) -> Self {
        let file = crate::settings::path().map(|path| path.with_file_name("native-bookmarks.json"));
        let subscriptions = vec![
            // A change made just before closing would otherwise be lost.
            cx.on_app_quit(|layer, _| {
                layer.save_now();
                async {}
            }),
            cx.on_release(|layer, _| layer.save_now()),
        ];
        let mut layer = Self {
            reach,
            all: Bookmarks::default(),
            file,
            ready: false,
            unsaved: false,
            saving: None,
            card: None,
            turn: 0,
            gone: FxHashSet::default(),
            checking: None,
            list: None,
            list_keys: None,
            _subscriptions: subscriptions,
        };
        layer.load(cx);
        layer
    }

    fn notice(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.reach.state.update(cx, |state, cx| state.notice(text, cx));
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            self.ready = true;
            return;
        };
        let read = cx.background_executor().spawn(async move { read(&file) });
        cx.spawn(async move |this, cx| {
            let (loaded, problem) = read.await;
            this.update(cx, |layer, cx| {
                match loaded {
                    Some(all) => layer.all = all,
                    // Without a copy of what is there, writing would destroy it.
                    None => layer.file = None,
                }
                layer.ready = true;
                if let Some(problem) = problem {
                    layer.notice(problem, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.unsaved = true;
        let Some(file) = self.file.clone() else { return };
        let before = self.saving.take();
        self.saving = Some(cx.spawn(async move |this, cx| {
            // One after the other, so an older list never lands on a newer one.
            if let Some(before) = before {
                before.await;
            }
            let Ok(text) = this.update(cx, |layer, _| {
                layer.unsaved = false;
                layer.all.to_json()
            }) else {
                return;
            };
            let written = cx.background_executor().spawn(async move { write(&file, &text) }).await;
            let Err(error) = written else { return };
            this.update(cx, |layer, cx| {
                layer.unsaved = true;
                layer.notice(format!("Bookmarks could not be saved: {error}."), cx);
            })
            .ok();
        }));
    }

    fn save_now(&mut self) {
        let Some(file) = self.file.as_ref().filter(|_| self.unsaved) else { return };
        self.unsaved = false;
        if let Err(error) = write(file, &self.all.to_json()) {
            tracing::warn!(%error, "bookmarks were not saved");
        }
    }

    fn keep_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        // Pressed again while the note is open: the answer is already on the screen.
        if let Some(Card { face: Face::Edit { .. }, input, .. }) = &self.card {
            return input.clone().update(cx, |input, cx| input.focus(window, cx));
        }
        let mut places = places(&self.reach, cx);
        if places.is_empty() {
            return self.notice("Open a session first. Then you can bookmark a place in it.", cx);
        }
        let place = places.remove(0);
        self.keep(place, places, String::new(), window, cx);
    }

    fn keep(
        &mut self,
        place: Bookmark,
        others: Vec<Bookmark>,
        typed: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, fresh) = self.all.add(place);
        if fresh && !typed.is_empty() {
            self.all.note(id, &typed);
        }
        if fresh {
            self.changed(cx);
        }
        self.show(Face::Edit { id, fresh, others }, window, cx);
    }

    fn show(&mut self, face: Face, window: &mut Window, cx: &mut Context<Self>) {
        let asks = matches!(face, Face::Edit { .. });
        let note = match &face {
            Face::Edit { id, .. } => self.all.get(*id).map(|bookmark| bookmark.note.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add a note, or just carry on").default_value(note));
        let typing = cx.subscribe_in(&input, window, |layer, _, event, window, cx| match event {
            InputEvent::Change => layer.touch(cx),
            InputEvent::PressEnter { .. } => layer.close(true, true, window, cx),
            _ => {}
        });
        // A card that follows another one goes back to where the first was called from.
        let back = self.card.take().and_then(|card| card.back).or_else(|| window.focused(cx)).filter(|_| asks);
        let focus = cx.focus_handle();
        self.card = Some(Card { face, input: input.clone(), touched: false, focus, back, _typing: typing });
        if asks {
            window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
        }
        self.turn += 1;
        let turn = self.turn;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(LINGER).await;
            this.update_in(cx, |layer, window, cx| {
                if layer.turn == turn && layer.card.as_ref().is_some_and(|card| !card.touched) {
                    layer.close(false, true, window, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn touch(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = self.card.as_mut().filter(|card| !card.touched) {
            card.touched = true;
            cx.notify();
        }
    }

    /// `back` returns the keyboard to where it was, unless it already moved on.
    fn close(&mut self, save: bool, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.card.take() else { return };
        if let Face::Edit { id, .. } = card.face
            && save
            && self.all.note(id, &card.input.read(cx).value())
        {
            self.changed(cx);
        }
        if back
            && card.focus.contains_focused(window, cx)
            && let Some(focus) = card.back
        {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn remove(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = matches!(self.card, Some(Card { face: Face::Edit { fresh: true, .. }, .. }));
        let Some(removed) = self.all.remove(id) else { return };
        self.changed(cx);
        if fresh {
            return self.close(false, true, window, cx);
        }
        let back = self.card.as_ref().and_then(|card| card.back.clone());
        self.show(Face::Removed(removed), window, cx);
        if let Some(back) = back {
            back.focus(window, cx);
        }
    }

    fn put_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Card { face: Face::Removed(removed), .. }) = &self.card else { return };
        self.all.restore(removed.clone());
        self.changed(cx);
        self.close(false, true, window, cx);
    }

    /// Keeps something else than the first guess, with what was typed so far.
    fn instead(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Card { face: Face::Edit { id, fresh, others }, input, .. }) = &self.card else { return };
        let (id, fresh, mut others) = (*id, *fresh, others.clone());
        if ix >= others.len() {
            return;
        }
        let typed = input.read(cx).value().trim().to_owned();
        let next = others.remove(ix);
        if !fresh {
            self.all.note(id, &typed);
            self.changed(cx);
            return self.keep(next, others, String::new(), window, cx);
        }
        if let Some(first) = self.all.remove(id) {
            others.insert(0, first);
        }
        self.changed(cx);
        self.keep(next, others, typed, window, cx);
        self.touch(cx);
    }

    fn pin(&mut self, id: u64, cx: &mut Context<Self>) -> Pinned {
        let pinned = self.all.toggle_pin(id);
        match pinned {
            Pinned::Full => self.notice("All nine pins are in use. Unpin one first.", cx),
            Pinned::At(_) | Pinned::Off => self.changed(cx),
        }
        pinned
    }

    fn go(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bookmark) = self.all.get(id).cloned() else { return };
        if bookmark.place.session.as_ref().is_some_and(|session| self.gone.contains(session)) {
            return self.notice("That session is gone. The bookmark still has your note and its first lines.", cx);
        }
        // The layer is part of the window's own update here, and going changes what it observes.
        let (reach, place) = (self.reach.clone(), bookmark.place.clone());
        cx.defer(move |cx| reach.go(place, cx));
        if !bookmark.note.is_empty() {
            self.close(true, false, window, cx);
            self.show(Face::Arrived(id), window, cx);
        }
    }

    /// Takes over titles and texts that changed since, so they still read well when the session is gone.
    fn learn(&mut self, cx: &mut Context<Self>) {
        let state = self.reach.state.read(cx);
        let mut news = Vec::new();
        for bookmark in self.all.iter() {
            let title = bookmark.root.as_ref().and_then(|root| title_of(state, root));
            let message = bookmark.place.message.as_ref().zip(bookmark.place.session.as_ref());
            let said = message
                .and_then(|(message, session)| state.store.transcript(session)?.get(message))
                .and_then(|message| said(state, message));
            let (who, snippet) = said.map_or((None, None), |(who, text)| (Some(who), Some(shorten(&text))));
            news.push((bookmark.id, title, who, snippet));
        }
        let mut changed = false;
        for (id, title, who, snippet) in news {
            changed |= self.all.learn(id, title.as_deref(), who.as_deref(), snippet.as_deref());
        }
        if changed {
            self.changed(cx);
        }
    }

    /// Asks the service about sessions that are not in the list, because it only holds the latest ones.
    fn check_gone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.reach.state.read(cx);
        let known = |id: &Id| state.store.session(id).is_some();
        self.gone.retain(|id| !known(id));
        let unknown: FxHashSet<Id> = self
            .all
            .iter()
            .filter_map(|bookmark| bookmark.place.session.clone())
            .filter(|id| !known(id) && !self.gone.contains(id))
            .collect();
        if state.demo.is_some() {
            self.gone.extend(unknown);
            return;
        }
        let Some(api) = state.api.clone() else { return };
        self.checking = Some(cx.spawn_in(window, async move |this, cx| {
            for id in unknown {
                let missing = matches!(api.session(&id).await, Err(error) if error.status == Some(404));
                let told = this.update_in(cx, |layer, window, cx| {
                    if !missing {
                        return;
                    }
                    layer.gone.insert(id);
                    // The list reads this layer, so it is refreshed after this update.
                    let list = layer.list.clone();
                    window.defer(cx, move |window, cx| {
                        if let Some(list) = list {
                            list.update(cx, |list, cx| list.refresh(window, cx)).ok();
                        }
                    });
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        }));
    }

    fn card(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.card.as_ref()?;
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let size = window.viewport_size();
        let width = CARD.min(f32::from(size.width) - 32.);
        let (left, stage) = stage_span(settings, size.width.into());
        let left = (left + (stage - width) / 2.).clamp(16., (f32::from(size.width) - width - 16.).max(16.));
        let bottom = if settings.show_timeline { TIMELINE + 14. } else { 16. };
        let body = match &card.face {
            Face::Edit { id, fresh, others } => self.edit(card, self.all.get(*id)?, *fresh, others, p, cx),
            Face::Removed(bookmark) => h_flex()
                .gap_2()
                .child(mark("icons/bookmark-x.svg", p.muted))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(format!("Removed \"{}\"", bookmark.title())))
                .child(
                    Button::new("bookmark-put-back")
                        .small()
                        .label("Put it back")
                        .on_click(cx.listener(|layer, _, window, cx| layer.put_back(window, cx))),
                )
                .into_any_element(),
            Face::Arrived(id) => h_flex()
                .items_start()
                .gap_2()
                .child(div().pt(px(2.)).child(mark("icons/bookmark.svg", p.lime)))
                .child(div().flex_1().min_w_0().text_sm().line_clamp(4).child(self.all.get(*id)?.note.clone()))
                .into_any_element(),
        };
        Some(
            div()
                .id("bookmark-card")
                .track_focus(&card.focus)
                .role(Role::Group)
                .aria_label("Bookmark")
                .absolute()
                .left(px(left))
                .bottom(px(bottom))
                .w(px(width))
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(p.line_strong)
                .bg(p.raised)
                .occlude()
                .on_hover(cx.listener(|layer, over: &bool, _, cx| {
                    if *over {
                        layer.touch(cx);
                    }
                }))
                .on_mouse_down_out(cx.listener(|layer, _, window, cx| layer.close(true, false, window, cx)))
                .capture_action(cx.listener(|layer, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    layer.close(false, true, window, cx);
                }))
                // With a button focused, Escape arrives as a plain key.
                .on_key_down(cx.listener(|layer, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        layer.close(false, true, window, cx);
                    }
                }))
                .child(body)
                .into_any_element(),
        )
    }

    fn edit(
        &self,
        card: &Card,
        bookmark: &Bookmark,
        fresh: bool,
        others: &[Bookmark],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = bookmark.id;
        let head = match ago(bookmark.created, now()).as_str() {
            _ if fresh => format!("Bookmarked {}", thing(bookmark)),
            "now" => "Already bookmarked".to_owned(),
            when => format!("Already bookmarked, {when}"),
        };
        let pin = match bookmark.pin {
            Some(number) => format!("Pinned at {ALT}+{number}. Click to unpin"),
            None => format!("Pin it, to reach it with {ALT} and a number"),
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(mark("icons/bookmark-check.svg", p.lime))
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_medium().child(head))
                    .child(
                        Button::new("bookmark-pin")
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/pin.svg"))
                            .when_some(bookmark.pin, |button, number| button.label(format!("{ALT}+{number}")))
                            .selected(bookmark.pin.is_some())
                            .tooltip(pin)
                            .on_click(cx.listener(move |layer, _, _, cx| {
                                layer.touch(cx);
                                layer.pin(id, cx);
                            })),
                    )
                    .child(
                        Button::new("bookmark-undo")
                            .ghost()
                            .small()
                            .label(if fresh { "Undo" } else { "Remove" })
                            .on_click(cx.listener(move |layer, _, window, cx| layer.remove(id, window, cx))),
                    ),
            )
            .child(div().truncate().text_xs().text_color(p.muted).child(context(bookmark)))
            .child(Input::new(&card.input).small())
            .when(!others.is_empty(), |body| {
                body.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(div().text_xs().text_color(p.faint).pr_1().child(if fresh {
                            "Or keep"
                        } else {
                            "Also keep"
                        }))
                        .children(others.iter().enumerate().map(|(ix, other)| {
                            Button::new(("bookmark-instead", ix))
                                .ghost()
                                .xsmall()
                                .label(chip(other))
                                .on_click(cx.listener(move |layer, _, window, cx| layer.instead(ix, window, cx)))
                        }))
                        .child(div().flex_1())
                        .child(div().text_xs().text_color(p.faint).child("Enter saves")),
                )
            })
            .into_any_element()
    }

    /// Pinned bookmarks between the title and the status. The title bar is the one row whose room does not
    /// change when the chat is dragged wider. Hidden where they would cover something.
    fn strip(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pinned = self.all.pinned();
        if pinned.is_empty() {
            return None;
        }
        let p = Palette::of(cx);
        let drawn = cfg!(windows) || matches!(window.window_decorations(), Decorations::Client { .. });
        let right = BAR_BUTTONS + f32::from(window.rem_size()) * STATUS_REMS + if drawn { WINDOW_BUTTONS } else { 0. };
        let title = title_width(self.reach.state.read(cx), window);
        let room = f32::from(window.viewport_size().width) - right - BEFORE_TITLE - title - 24.;
        let fit = fit(room, pinned.len())?;
        let view = cx.entity();
        let chips: Vec<AnyElement> = if matches!(fit, Fit::Count) {
            let label = if pinned.len() == 1 { "1 pin".to_owned() } else { format!("{} pins", pinned.len()) };
            let chip = pin_chip("bookmark-pins".into(), p)
                .aria_label(label.clone())
                .child(label)
                .tooltip(|window, cx| Tooltip::new("Show bookmarks").build(window, cx))
                .on_click(move |_, window, cx| open_list(&view, window, cx));
            vec![chip.into_any_element()]
        } else {
            pinned
                .iter()
                .filter_map(|bookmark| {
                    let (id, number, title) = (bookmark.id, bookmark.pin?, bookmark.title().to_owned());
                    let tip = format!("{title} ({ALT}+{number})");
                    let chip = pin_chip(("bookmark-pinned", usize::from(number)).into(), p)
                        .aria_label(format!("Pinned: {title}"))
                        .child(div().size(px(6.)).flex_none().rounded_full().bg(color(bookmark.kind, p)))
                        .child(div().flex_none().text_color(p.faint).child(number.to_string()))
                        .when_some(fit.label(), |chip, width| {
                            chip.child(div().max_w(px(width)).truncate().child(title))
                        })
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(cx.listener(move |layer, _, window, cx| layer.go(id, window, cx)));
                    Some(chip.into_any_element())
                })
                .collect()
        };
        Some(
            h_flex()
                .absolute()
                .right(px(right))
                .top_0()
                .h(px(TITLE_BAR))
                .gap(px(GAP))
                .children(chips)
                .into_any_element(),
        )
    }
}

impl Render for BookmarkLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (strip, card) = (self.strip(window, cx), self.card(window, cx));
        if strip.is_none() && card.is_none() {
            return div();
        }
        div().absolute().top_0().left_0().size_full().children(strip).children(card)
    }
}

fn pin_chip(id: ElementId, p: Palette) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(24.))
        .px(px(7.))
        .gap(px(5.))
        .rounded(px(7.))
        .border_1()
        .border_color(p.line)
        .text_xs()
        .text_color(p.muted)
        .cursor_pointer()
        .occlude()
        .hover(|chip| chip.bg(p.lifted).text_color(p.text))
}

fn mark(icon: &'static str, tone: Hsla) -> Icon {
    Icon::empty().path(icon).small().text_color(tone)
}

const GAP: f32 = 4.;

#[derive(Debug, PartialEq)]
enum Fit {
    /// Dot, number and a title this wide.
    Titles(f32),
    Numbers,
    Count,
}

impl Fit {
    fn label(&self) -> Option<f32> {
        if let Self::Titles(width) = self { Some(*width) } else { None }
    }
}

/// The fullest way to show the pins in the room there is. None when not even a count fits.
fn fit(room: f32, pins: usize) -> Option<Fit> {
    let each = (room + GAP) / pins as f32 - GAP;
    // The dot, the number, the gaps and the edges of a chip.
    let title = each - 42.;
    match () {
        () if title >= 56. => Some(Fit::Titles(title.min(140.))),
        () if each >= 35. => Some(Fit::Numbers),
        () if room >= 60. => Some(Fit::Count),
        () => None,
    }
}

/// Left edge and width of the stage where the split starts out. Only the split itself knows how far it was
/// dragged, which is near enough to place a card that floats for a moment.
fn stage_span(settings: &Settings, window: f32) -> (f32, f32) {
    let left = if settings.show_sessions { SESSIONS } else { 0. };
    let chat = if settings.show_chat { settings.chat_width.clamp(320., 900.) } else { 0. };
    (left, (window - left - chat).max(280.))
}

/// How wide the title of the open session is drawn.
fn title_width(state: &AppState, window: &Window) -> f32 {
    let title = state.active.as_ref().and_then(|id| title_of(state, id)).unwrap_or_else(|| "New session".into());
    let title: SharedString = title.lines().collect::<Vec<_>>().join(" ").into();
    let mut run = window.text_style().to_run(title.len());
    run.font.weight = FontWeight::MEDIUM;
    window.text_system().shape_line(title, window.rem_size(), &[run], None).width().into()
}

fn color(kind: Kind, p: Palette) -> Hsla {
    match kind {
        Kind::Message => p.sky,
        Kind::File => p.leaf,
        Kind::Agent => p.moss,
        Kind::Session => p.bark,
        Kind::View => p.violet,
        Kind::Moment => p.lime,
    }
}

/// What a bookmark points at, as the object of a sentence.
fn thing(bookmark: &Bookmark) -> String {
    match bookmark.kind {
        Kind::Message if bookmark.who == YOU => "your message".into(),
        Kind::Message if bookmark.who.is_empty() => "this message".into(),
        Kind::Message => format!("this message from {}", bookmark.who),
        Kind::File => words::file_name(&bookmark.snippet),
        Kind::Agent if !bookmark.who.is_empty() => bookmark.who.clone(),
        Kind::Agent => "this agent".into(),
        Kind::Session => "this session".into(),
        Kind::View => format!("the {} view", bookmark.snippet.to_lowercase()),
        Kind::Moment => "this moment".into(),
    }
}

/// The quiet line under it.
fn context(bookmark: &Bookmark) -> String {
    let line = bookmark.line();
    match bookmark.kind {
        Kind::Message | Kind::File | Kind::Agent => line.to_owned(),
        Kind::Session | Kind::View => bookmark.session.clone(),
        Kind::Moment if line.is_empty() => bookmark.session.clone(),
        Kind::Moment => match bookmark.who.as_str() {
            "" => format!("When it said: {line}"),
            YOU => format!("When you wrote: {line}"),
            who => format!("When {who} wrote: {line}"),
        },
    }
}

fn chip(bookmark: &Bookmark) -> String {
    match bookmark.kind {
        Kind::Message => "Message".into(),
        Kind::File => words::file_name(&bookmark.snippet),
        Kind::Agent => "Agent".into(),
        Kind::Session => "Session".into(),
        Kind::View => bookmark.snippet.clone(),
        Kind::Moment => "Moment".into(),
    }
}

const YOU: &str = "You";

fn title_of(state: &AppState, id: &Id) -> Option<String> {
    let title = state.store.session(id)?.info.title.clone();
    Some(title.filter(|title| !title.is_empty()).unwrap_or_else(|| "Untitled session".into()))
}

fn agent_name(state: &AppState, agent: &str) -> String {
    let known = state.store.agents.iter().find(|known| known.id == agent && !known.name.is_empty());
    known.map_or(agent, |known| &known.name).to_owned()
}

/// Who wrote a message and what it says, or None when there is nothing to read in it.
fn said(state: &AppState, message: &Message) -> Option<(String, String)> {
    let (who, text) = match &message.body {
        MessageBody::User { text, .. } => (YOU.to_owned(), text.clone()),
        MessageBody::Assistant(assistant) => {
            let texts: Vec<&str> = assistant
                .content
                .iter()
                .filter_map(|part| match part {
                    Part::Text { text } => Some(text.trim()).filter(|text| !text.is_empty()),
                    _ => None,
                })
                .collect();
            let acted = || {
                assistant.content.iter().rev().find_map(|part| match part {
                    Part::Tool(tool) => Some(words::action(tool)),
                    _ => None,
                })
            };
            let text = if texts.is_empty() { acted().unwrap_or_default() } else { texts.join("\n\n") };
            (agent_name(state, &assistant.agent), text)
        }
        MessageBody::Synthetic { text, .. } | MessageBody::System { text, .. } => (String::new(), text.clone()),
        MessageBody::Shell { command, .. } => (YOU.to_owned(), format!("Ran {command}")),
        MessageBody::Compaction { summary, .. } => (String::new(), summary.clone()),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some((who, text))
}

/// Whether an agent wrote words in it, not only used tools.
fn has_words(message: &Message) -> bool {
    let MessageBody::Assistant(assistant) = &message.body else { return true };
    assistant.content.iter().any(|part| matches!(part, Part::Text { text } if !text.trim().is_empty()))
}

/// The message nearest to `from` that says something, looking down the page first.
fn nearest<'a>(state: &AppState, transcript: &'a Transcript, from: usize) -> Option<(&'a Message, String, String)> {
    let messages = &transcript.messages;
    let from = from.min(messages.len());
    messages[from..]
        .iter()
        .chain(messages[..from].iter().rev())
        .find_map(|message| said(state, message).map(|(who, text)| (message, who, text)))
}

/// The file a message read or changed last, as a path inside the project.
fn file_in(state: &AppState, message: &Message) -> Option<String> {
    let MessageBody::Assistant(assistant) = &message.body else { return None };
    let path = assistant.content.iter().rev().find_map(|part| match part {
        Part::Tool(tool) if matches!(ToolKind::of(&tool.name), ToolKind::Read | ToolKind::Edit) => {
            let (_, path) = words::describe(&tool.name, tool.state.input(), false);
            (!path.is_empty()).then_some(path)
        }
        _ => None,
    })?;
    let inside = path.strip_prefix(&state.directory).unwrap_or(&path);
    Some(inside.trim_start_matches(['/', '\\']).replace('\\', "/"))
}

/// Everything "here" can mean, the most likely first. Empty while no session is open.
fn places(reach: &Reach, cx: &App) -> Vec<Bookmark> {
    let here = reach.here(cx);
    let state = reach.state.read(cx);
    let Some(shown) = here.session.clone() else { return Vec::new() };
    let root = state.store.root_of(&shown).map_or_else(|| shown.clone(), |root| root.info.id.clone());
    let at = now();
    let base = Bookmark {
        root: Some(root.clone()),
        session: title_of(state, &root).unwrap_or_else(|| "Untitled session".into()),
        at,
        created: at,
        ..Bookmark::default()
    };
    let chat = Settings::get(cx).show_chat;
    let transcript = state.store.transcript(&shown);
    let until = |at: Millis| transcript.map_or(0, |t| t.messages.partition_point(|m| m.time.created <= at));
    let message = transcript.and_then(|transcript| {
        let reading = here.message.as_ref().and_then(|id| transcript.position(id));
        let end = here.at.map_or(transcript.messages.len(), until);
        // A step that only runs a tool tells nothing later, so the newest words are what is meant.
        let newest = transcript.messages[..end].iter().rposition(has_words).unwrap_or(end);
        nearest(state, transcript, reading.unwrap_or(newest))
    });
    let mut places = Vec::new();
    if let Some(moment) = here.at {
        let last = transcript.and_then(|t| t.messages[..until(moment)].iter().rev().find_map(|m| said(state, m)));
        let (who, text) = last.unwrap_or_default();
        places.push(Bookmark {
            kind: Kind::Moment,
            place: Place { at: Some(moment), view: here.view.clone(), ..Place::session(shown.clone()) },
            who,
            snippet: shorten(&text),
            at: moment,
            ..base.clone()
        });
    }
    if chat && let Some((message, who, text)) = &message {
        places.push(Bookmark {
            kind: Kind::Message,
            place: Place::message(shown.clone(), message.id.clone()),
            who: who.clone(),
            snippet: shorten(text),
            at: message.time.created,
            ..base.clone()
        });
    }
    if shown != root {
        let agent = state.store.session(&shown).and_then(|session| session.info.agent.as_deref());
        places.push(Bookmark {
            kind: Kind::Agent,
            place: Place::session(shown.clone()),
            who: agent.map(|agent| agent_name(state, agent)).unwrap_or_default(),
            snippet: title_of(state, &shown).unwrap_or_default(),
            ..base.clone()
        });
    }
    places.push(Bookmark { kind: Kind::Session, place: Place::session(root), ..base.clone() });
    if let Some(file) = message.as_ref().and_then(|(message, ..)| file_in(state, message)) {
        places.push(Bookmark {
            kind: Kind::File,
            place: Place { session: Some(shown.clone()), ..Place::file(file.clone()) },
            snippet: file,
            ..base.clone()
        });
    }
    let view = Stage::ALL.iter().find(|(stage, _)| *stage == state.stage).map(|(_, label)| *label);
    if let Some(label) = view {
        places.push(Bookmark {
            kind: Kind::View,
            place: Place { view: Some(view_name(state.stage).to_owned()), ..Place::session(shown) },
            snippet: label.to_owned(),
            ..base
        });
    }
    places
}

/// The bookmarks in a file, and what to tell the user. No bookmarks means the file must not be written over.
fn read(file: &Path) -> (Option<Bookmarks>, Option<String>) {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (Some(Bookmarks::default()), None),
        Err(error) => {
            return (None, Some(format!("Bookmarks could not be read: {error}. New ones are not saved.")));
        }
    };
    let loaded = Bookmarks::load(&String::from_utf8_lossy(&bytes));
    if !loaded.keep_copy {
        return (Some(loaded.bookmarks), None);
    }
    let name = format!("native-bookmarks-{}.json", now() as u64);
    let what = match loaded.skipped {
        None => "The bookmarks file could not be read".to_owned(),
        Some(0) => "The bookmarks come from a newer version".to_owned(),
        Some(1) => "One bookmark could not be read".to_owned(),
        Some(many) => format!("{many} bookmarks could not be read"),
    };
    match std::fs::copy(file, file.with_file_name(&name)) {
        Ok(_) => (Some(loaded.bookmarks), Some(format!("{what}. A copy of the old file was kept as {name}."))),
        Err(error) => (None, Some(format!("{what}, and it could not be copied: {error}. New ones are not saved."))),
    }
}

/// Writes beside the file first, so a crash halfway never leaves half a list.
fn write(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let next = file.with_extension("json.new");
    std::fs::write(&next, text)?;
    std::fs::rename(&next, file)
}

/// Opens every bookmark in the shared picker.
fn open_list(view: &Entity<BookmarkLayer>, window: &mut Window, cx: &mut App) {
    if !view.read(cx).ready {
        return;
    }
    view.update(cx, |layer, cx| {
        layer.close(true, true, window, cx);
        layer.learn(cx);
        layer.check_gone(window, cx);
    });
    let source = List {
        order: view.read(cx).all.groups(),
        view: view.clone(),
        shown: Vec::new(),
        matcher: Matcher::new(Config::DEFAULT),
        told: None,
    };
    let picker = Picker::open(source, "", window, cx);
    let weak = picker.downgrade();
    // The picker keeps Enter for going there, so its other keys are caught before the field sees them.
    let keys = cx.intercept_keystrokes({
        let list = weak.clone();
        move |event, window, cx| {
            let Some(list) = list.upgrade() else { return };
            let key = &event.keystroke;
            if !key.modifiers.secondary(cx) || key.modifiers.alt || !typing_in(&list, window, cx) {
                return;
            }
            let act = match (key.key.as_str(), key.modifiers.shift) {
                ("enter", false) => List::pin,
                ("e", false) => List::edit,
                ("backspace", true) => List::remove,
                ("c", true) => List::copy,
                _ => return,
            };
            cx.stop_propagation();
            act(&list, window, cx);
        }
    });
    view.update(cx, |layer, _| {
        layer.list = Some(weak);
        layer.list_keys = Some(keys);
    });
}

fn typing_in(list: &Entity<Picker<List>>, window: &Window, cx: &App) -> bool {
    list.read(cx).input.read(cx).focus_handle(cx).is_focused(window)
}

enum Told {
    Removed(Bookmark),
    Said(SharedString),
}

struct List {
    view: Entity<BookmarkLayer>,
    /// Fixed while the list is open, so pinning never moves a row away from under the pointer.
    order: Vec<Group>,
    /// The bookmark in each row. None for a section title.
    shown: Vec<Option<u64>>,
    matcher: Matcher,
    told: Option<Told>,
}

impl List {
    fn selected(list: &Entity<Picker<Self>>, cx: &App) -> Option<u64> {
        let picker = list.read(cx);
        picker.source.shown.get(picker.selected()).copied().flatten()
    }

    fn tell(list: &Entity<Picker<Self>>, told: Option<Told>, window: &mut Window, cx: &mut App) {
        list.update(cx, |picker, cx| {
            picker.source.told = told;
            picker.refresh(window, cx);
        });
    }

    fn pin(list: &Entity<Picker<Self>>, window: &mut Window, cx: &mut App) {
        let Some(id) = Self::selected(list, cx) else { return };
        let view = list.read(cx).source.view.clone();
        let text = match view.update(cx, |layer, cx| layer.pin(id, cx)) {
            Pinned::At(number) => format!("Pinned at {ALT}+{number}."),
            Pinned::Off => "Unpinned.".into(),
            Pinned::Full => return,
        };
        Self::tell(list, Some(Told::Said(text.into())), window, cx);
    }

    fn remove(list: &Entity<Picker<Self>>, window: &mut Window, cx: &mut App) {
        let Some(id) = Self::selected(list, cx) else { return };
        let view = list.read(cx).source.view.clone();
        let removed = view.update(cx, |layer, cx| {
            let removed = layer.all.remove(id);
            layer.changed(cx);
            removed
        });
        Self::tell(list, removed.map(Told::Removed), window, cx);
    }

    fn undo(list: &Entity<Picker<Self>>, window: &mut Window, cx: &mut App) {
        let told = list.update(cx, |picker, _| picker.source.told.take());
        let Some(Told::Removed(bookmark)) = told else { return };
        let view = list.read(cx).source.view.clone();
        view.update(cx, |layer, cx| {
            layer.all.restore(bookmark);
            layer.changed(cx);
        });
        Self::tell(list, None, window, cx);
        let input = list.read(cx).input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn copy(list: &Entity<Picker<Self>>, window: &mut Window, cx: &mut App) {
        let layer = list.read(cx).source.view.read(cx);
        let state = layer.reach.state.read(cx);
        let notes = state.active.as_ref().and_then(|root| layer.all.notes(root));
        let text = match notes {
            None => "This session has no bookmarks yet.".to_owned(),
            Some((count, notes)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(notes));
                if count == 1 { "Copied 1 bookmark.".into() } else { format!("Copied {count} bookmarks.") }
            }
        };
        Self::tell(list, Some(Told::Said(text.into())), window, cx);
    }

    /// The note in a small dialog on top, because the picker takes Enter and Escape for itself.
    fn edit(list: &Entity<Picker<Self>>, window: &mut Window, cx: &mut App) {
        let Some(id) = Self::selected(list, cx) else { return };
        let view = list.read(cx).source.view.clone();
        let Some(bookmark) = view.read(cx).all.get(id).cloned() else { return };
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Why did you keep this?").default_value(bookmark.note.clone())
        });
        let line = context(&bookmark);
        let (field, list) = (input.clone(), list.clone());
        window.open_dialog(cx, move |dialog: Dialog, window, cx| {
            let p = Palette::of(cx);
            let (view, written, list) = (view.clone(), field.clone(), list.clone());
            dialog.w(px(CARD)).margin_top(window.viewport_size().height * 0.3).close_button(false).child(
                v_flex()
                    .gap_2()
                    // Passed on, either key would also close the list underneath.
                    .capture_action(|_: &Escape, window, cx| {
                        cx.stop_propagation();
                        window.close_dialog(cx);
                    })
                    .capture_action(move |_: &Enter, window, cx| {
                        cx.stop_propagation();
                        let note = written.read(cx).value();
                        view.update(cx, |layer, cx| {
                            if layer.all.note(id, &note) {
                                layer.changed(cx);
                            }
                        });
                        window.close_dialog(cx);
                        Self::tell(&list, None, window, cx);
                    })
                    .child(div().text_sm().font_medium().child("Note"))
                    .child(div().truncate().text_xs().text_color(p.muted).child(line.clone()))
                    .child(Input::new(&field))
                    .child(div().text_xs().text_color(p.faint).child("Enter saves. Escape leaves it as it was.")),
            )
        });
        window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
    }
}

impl Source for List {
    fn placeholder(&self) -> SharedString {
        "Find a bookmark by its note, title or text".into()
    }

    fn has_preview(&self) -> bool {
        true
    }

    fn rows(&mut self, query: &str, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<Row> {
        let p = Palette::of(cx);
        let layer = self.view.read(cx);
        let time = now();
        // Words, not scattered letters: with whole messages to look through those match nearly everything.
        let pattern = Pattern::new(query, CaseMatching::Ignore, Normalization::Smart, AtomKind::Substring);
        let mut buffer = Vec::new();
        let mut rows = Vec::new();
        self.shown.clear();
        for group in &self.order {
            let mut titled = false;
            for bookmark in group.ids.iter().filter_map(|id| layer.all.get(*id)) {
                let what = thing(bookmark);
                let whole = [&bookmark.note, &bookmark.snippet, &bookmark.session, &bookmark.who, &what]
                    .map(String::as_str)
                    .join("\n");
                if pattern.score(Utf32Str::new(&whole, &mut buffer), &mut self.matcher).is_none() {
                    continue;
                }
                if !titled {
                    titled = true;
                    rows.push(Row { header: true, label: group.title.clone().into(), ..Row::default() });
                    self.shown.push(None);
                }
                let mut marks = |text: &str| {
                    let mut picked = Vec::new();
                    for atom in &pattern.atoms {
                        atom.indices(Utf32Str::new(text, &mut buffer), &mut self.matcher, &mut picked);
                    }
                    ranges(text, &picked)
                };
                let gone = bookmark.place.session.as_ref().is_some_and(|id| layer.gone.contains(id));
                let label = bookmark.title().to_owned();
                let mut detail = if bookmark.note.is_empty() { sentence(&what) } else { context(bookmark) };
                // Under "Pinned" no title says which session it is from.
                if group.root.is_none() && detail != bookmark.session && label != bookmark.session {
                    detail = format!("{} · {detail}", bookmark.session);
                }
                if gone && bookmark.kind == Kind::Session {
                    detail = "This session is gone.".into();
                } else if gone {
                    detail = format!("This session is gone. {detail}");
                }
                let when = ago(bookmark.created, time);
                rows.push(Row {
                    dot: Some(if gone { p.faint } else { color(bookmark.kind, p) }),
                    marks: marks(&label),
                    label: label.into(),
                    detail_marks: marks(&detail),
                    detail: detail.into(),
                    side: match bookmark.pin {
                        Some(number) => format!("{ALT}+{number}").into(),
                        None => when.into(),
                    },
                    ..Row::default()
                });
                self.shown.push(Some(bookmark.id));
            }
        }
        rows
    }

    fn pick(&mut self, ix: usize, second: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(id) = self.shown.get(ix).copied().flatten() else { return };
        let view = self.view.clone();
        // The closing dialog gives the keyboard back first.
        window.defer(cx, move |window, cx| {
            if !second {
                return view.update(cx, |layer, cx| layer.go(id, window, cx));
            }
            view.update(cx, |layer, cx| layer.pin(id, cx));
            open_list(&view, window, cx);
        });
    }

    fn above(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let p = Palette::of(cx);
        let layer = self.view.read(cx);
        if layer.all.is_empty() && self.told.is_none() {
            return None;
        }
        let active = layer.reach.state.read(cx).active.clone();
        let here = active.is_some_and(|root| layer.all.iter().any(|bookmark| bookmark.root.as_ref() == Some(&root)));
        let list = cx.entity();
        let button = |id: &'static str, icon, label: &'static str, tip: String, act: Act| {
            let list = list.clone();
            Button::new(id)
                .ghost()
                .small()
                .icon(Icon::empty().path(icon))
                .label(label)
                .tooltip(tip)
                .on_click(move |_, window, cx| act(&list, window, cx))
        };
        let nothing = layer.all.is_empty();
        let told = self.told.as_ref().map(|told| match told {
            Told::Said(text) => div().truncate().child(text.clone()).into_any_element(),
            Told::Removed(bookmark) => h_flex()
                .min_w_0()
                .gap_1()
                .child(div().truncate().child(format!("Removed \"{}\"", bookmark.title())))
                .child(Button::new("bookmark-list-undo").small().label("Put it back").on_click({
                    let list = list.clone();
                    move |_, window, cx| Self::undo(&list, window, cx)
                }))
                .into_any_element(),
        });
        let copy = "Copy the bookmarks of the open session as a Markdown list";
        Some(
            h_flex()
                .gap_1()
                .child(
                    button(
                        "bookmark-list-pin",
                        "icons/pin.svg",
                        "Pin",
                        format!("Pin or unpin ({MAIN}+Enter)"),
                        Self::pin,
                    )
                    .disabled(nothing),
                )
                .child(
                    button("bookmark-list-note", "icons/pencil.svg", "Edit note", format!("{MAIN}+E"), Self::edit)
                        .disabled(nothing),
                )
                .child(
                    button(
                        "bookmark-list-remove",
                        "icons/bookmark-x.svg",
                        "Remove",
                        format!("{MAIN}+Shift+Backspace"),
                        Self::remove,
                    )
                    .disabled(nothing),
                )
                .child(h_flex().flex_1().min_w_0().justify_end().px_2().text_xs().text_color(p.muted).children(told))
                .child(
                    button(
                        "bookmark-list-copy",
                        "icons/clipboard-list.svg",
                        "Copy as notes",
                        if here {
                            format!("{copy} ({MAIN}+Shift+C)")
                        } else {
                            "This session has no bookmarks yet".into()
                        },
                        Self::copy,
                    )
                    .disabled(!here),
                )
                .into_any_element(),
        )
    }

    fn preview(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let p = Palette::of(cx);
        let layer = self.view.read(cx);
        let bookmark = layer.all.get(self.shown.get(ix).copied().flatten()?)?;
        let gone = bookmark.place.session.as_ref().is_some_and(|id| layer.gone.contains(id));
        let state = layer.reach.state.read(cx);
        let message = bookmark.place.message.as_ref().zip(bookmark.place.session.as_ref());
        let live = message
            .and_then(|(message, session)| state.store.transcript(session)?.get(message))
            .and_then(|message| said(state, message))
            .map(|(_, text)| text);
        let text = live.unwrap_or_else(|| bookmark.snippet.clone());
        let mut facts = vec![sentence(&thing(bookmark)), ago(bookmark.at, now())];
        facts.extend(bookmark.pin.map(|number| format!("{ALT}+{number}")));
        Some(
            v_flex()
                .gap_3()
                .when(!bookmark.note.is_empty(), |view| view.child(div().font_medium().child(bookmark.note.clone())))
                .child(
                    v_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().size(px(7.)).flex_none().rounded_full().bg(color(bookmark.kind, p)))
                                .child(div().min_w_0().truncate().child(facts.join(" · "))),
                        )
                        .child(div().truncate().text_color(p.faint).child(bookmark.session.clone())),
                )
                .when(gone, |view| {
                    view.child(
                        div()
                            .p_2()
                            .rounded(px(7.))
                            .border_1()
                            .border_color(p.line_strong)
                            .text_xs()
                            .text_color(p.amber)
                            .child("This session is gone. Here is what you kept of it."),
                    )
                })
                .when(!text.is_empty(), |view| {
                    view.child(
                        div()
                            .border_t_1()
                            .border_color(p.line)
                            .pt_3()
                            .text_sm()
                            .child(TextView::markdown(ElementId::from(("bookmark-text", bookmark.id as usize)), text)),
                    )
                })
                .into_any_element(),
        )
    }

    fn hint(&self, _: &App) -> SharedString {
        format!("Enter goes there. {MAIN}+Enter pins, {MAIN}+E edits the note, {MAIN}+Shift+Backspace removes.").into()
    }

    fn empty(&self, query: &str) -> SharedString {
        if query.is_empty() {
            return format!("No bookmarks yet. Press {MAIN}+D anywhere in a session to keep your place.").into();
        }
        "No bookmark says that.".into()
    }
}

type Act = fn(&Entity<Picker<List>>, &mut Window, &mut App);

/// "this moment" as a label: "Moment".
fn sentence(what: &str) -> String {
    let bare = what.strip_prefix("this ").or_else(|| what.strip_prefix("the ")).unwrap_or(what);
    let mut letters = bare.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_shrink_and_then_step_aside() {
        assert_eq!(fit(400., 1), Some(Fit::Titles(140.)));
        assert!(matches!(fit(320., 3), Some(Fit::Titles(width)) if width < 65.));
        assert_eq!(fit(200., 5), Some(Fit::Numbers));
        assert_eq!(fit(100., 9), Some(Fit::Count));
        assert_eq!(fit(20., 2), None);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_copied_first() {
        let folder = std::env::temp_dir().join(format!("banyan-bookmarks-{}", now() as u64));
        let file = folder.join("native-bookmarks.json");
        assert_eq!(read(&file), (Some(Bookmarks::default()), None));
        write(&file, "{ half a fi").unwrap();
        let (loaded, problem) = read(&file);
        assert_eq!(loaded, Some(Bookmarks::default()));
        assert!(problem.is_some_and(|text| text.starts_with("The bookmarks file could not be read. A copy")));
        let kept = std::fs::read_dir(&folder).unwrap().flatten().filter(|entry| entry.path() != file);
        let texts: Vec<_> = kept.map(|entry| std::fs::read_to_string(entry.path()).unwrap()).collect();
        assert_eq!(texts, ["{ half a fi"]);
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn labels_read_as_labels() {
        assert_eq!(sentence("this message from Coder"), "Message from Coder");
        assert_eq!(sentence("the code map view"), "Code map view");
        assert_eq!(sentence("session.ts"), "Session.ts");
    }
}
