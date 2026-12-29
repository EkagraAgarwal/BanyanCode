//! Jump keys: a letter on every control on screen. Typing it clicks that control.

use banyan_scene::jump::{Area, Typed, aim, labels, order, place, same, typed};
use banyan_scene::{V2, v2};
use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, Bounds, Context, ElementId, FontWeight, Global, KeyBinding, KeystrokeEvent,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, Subscription,
    WeakEntity, Window, actions, anchored, deferred, div, point, px,
};

use super::Feature;
use crate::marks::{self, Kind, Mark};
use crate::theme::Palette;

actions!(banyan_find, [JumpKeys, JumpToField]);

pub const FEATURE: Feature = Feature {
    id: "jump",
    label: "Jump keys",
    line: "Shows a letter on every button, row and field. Type it to click there, or hold shift for its menu. With ' instead of ; only fields get one.",
    action: || Box::new(JumpKeys),
    keys,
    make: |_, window, cx| {
        let view = cx.new(|cx| Jump::new(window, cx));
        cx.set_global(Current { view: view.downgrade(), window: window.window_handle() });
        view.into()
    },
    // An open dialog is not inside the window's root element, so the actions are heard app-wide instead.
    listen: |root, _: &AnyView| root,
};

/// Over dialogs, menus and notifications.
const TOP: usize = 10_000;
/// Smaller remains of a control are not worth a tag.
const LEAST: f32 = 6.0;

struct Current {
    view: WeakEntity<Jump>,
    window: AnyWindowHandle,
}

impl Global for Current {}

fn keys(cx: &mut App) {
    let (jump, field) = if cfg!(target_os = "macos") { ("cmd-;", "cmd-'") } else { ("ctrl-;", "ctrl-'") };
    cx.bind_keys([KeyBinding::new(jump, JumpKeys, None), KeyBinding::new(field, JumpToField, None)]);
    cx.on_action(|_: &JumpKeys, cx| start(Kind::Click, cx));
    cx.on_action(|_: &JumpToField, cx| start(Kind::Field, cx));
}

fn start(kind: Kind, cx: &mut App) {
    let Some(current) = cx.try_global::<Current>() else { return };
    let (view, window) = (current.view.clone(), current.window);
    // The window is busy with the key press until this one is over.
    cx.defer(move |cx| {
        window.update(cx, |_, window, cx| view.update(cx, |this, cx| this.start(kind, window, cx)).ok()).ok();
    });
}

/// A control that can be reached with the mouse.
#[derive(Clone)]
struct Spot {
    path: Vec<ElementId>,
    inner: bool,
    area: Area,
    click: V2,
}

struct Tag {
    spot: Spot,
    label: String,
    at: V2,
    size: V2,
}

#[derive(Default)]
struct Jump {
    /// Empty while closed and until the controls have been found.
    tags: Vec<Tag>,
    typed: String,
    /// The last letter came with shift.
    menu: bool,
    keys: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Jump {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_window_bounds(window, |this, _, cx| this.close(cx)),
            cx.observe_window_activation(window, |this, _, cx| this.close(cx)),
        ];
        Self { _subscriptions: subscriptions, ..Self::default() }
    }

    fn start(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        let (view, handle) = (cx.weak_entity(), window.window_handle());
        // Focus stays where it is: letters are taken before anything else sees them.
        self.keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == handle {
                view.update(cx, |this, cx| this.key(event, window, cx)).ok();
            }
        }));
        let view = cx.weak_entity();
        marks::look(window, move |found, window, cx| {
            view.update(cx, |this, cx| this.show(kind, found, window, cx)).ok();
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.keys.take().is_none() {
            return;
        }
        self.tags.clear();
        self.typed.clear();
        cx.notify();
    }

    fn show(&mut self, kind: Kind, found: Vec<Mark>, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.is_none() {
            return;
        }
        let found = found.into_iter().filter(|mark| kind == Kind::Click || mark.kind == kind).collect();
        let mut spots = reachable(found, window);
        if spots.is_empty() {
            self.close(cx);
            let text = if kind == Kind::Field { "No text field is showing." } else { "Nothing to click here." };
            window.push_notification(Notification::info(text), cx);
            return;
        }
        if kind == Kind::Field && spots.len() == 1 {
            self.close(cx);
            click(spots.remove(0).click, MouseButton::Left, window, cx);
            return;
        }
        let areas: Vec<Area> = spots.iter().map(|spot| spot.area).collect();
        let names = labels(spots.len());
        let scale = window.rem_size() / px(16.);
        let sizes: Vec<V2> = names.iter().map(|name| v2(8.0 + 9.0 * name.len() as f32, 17.0) * scale).collect();
        let places = place(&areas, &sizes, whole(window));
        self.tags = spots
            .into_iter()
            .zip(names)
            .zip(places.into_iter().zip(sizes))
            .map(|((spot, label), (at, size))| Tag { spot, label, at, size })
            .collect();
        cx.notify();
        // Someone quick has typed already.
        if !self.typed.is_empty() {
            self.decide(window, cx);
        }
    }

    fn key(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, held) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        if matches!(key, "shift" | "control" | "alt" | "platform" | "function") {
            return;
        }
        if held.control || held.alt || held.platform || held.function {
            self.close(cx);
            // The shortcut that opened the tags closes them. Any other does what it always does.
            if matches!(key, ";" | "'") {
                cx.stop_propagation();
            }
            return;
        }
        cx.stop_propagation();
        if key == "backspace" && self.typed.pop().is_some() {
            cx.notify();
            return;
        }
        let mut letters = key.chars();
        let (Some(letter), None) = (letters.next(), letters.next()) else {
            self.close(cx);
            return;
        };
        self.typed.extend(letter.to_lowercase());
        self.menu = held.shift;
        if !self.tags.is_empty() {
            self.decide(window, cx);
        }
    }

    fn decide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self.tags.iter().map(|tag| tag.label.clone()).collect();
        let ix = match typed(&names, &self.typed) {
            Typed::Hit(ix) => ix,
            Typed::More => return cx.notify(),
            Typed::None => return self.close(cx),
        };
        let spot = self.tags[ix].spot.clone();
        let button = if self.menu { MouseButton::Right } else { MouseButton::Left };
        self.close(cx);
        // Agents keep writing while the tags are up, so what is there is looked up again before the click.
        marks::look(window, move |found, window, cx| {
            let found = found.into_iter().filter(|mark| mark.path == spot.path).collect();
            let now = reachable(found, window);
            let areas: Vec<Area> = now.iter().map(|spot| spot.area).collect();
            let Some(ix) = same(&spot.area, &areas, !spot.path.is_empty()) else {
                window.push_notification(Notification::info("That moved away. Try again."), cx);
                return;
            };
            click(now[ix].click, button, window, cx);
        });
    }
}

fn whole(window: &Window) -> V2 {
    let size = window.viewport_size();
    v2(size.width.into(), size.height.into())
}

fn area(bounds: Bounds<Pixels>) -> Area {
    let (at, size) = (bounds.origin, bounds.size);
    Area::new(at.x.into(), at.y.into(), size.width.into(), size.height.into())
}

fn at(point_: V2) -> Point<Pixels> {
    point(px(point_.x), px(point_.y))
}

/// The controls the mouse could click now, in the order they get their labels. Leaves out what is scrolled away or behind a dialog.
fn reachable(found: Vec<Mark>, window: &Window) -> Vec<Spot> {
    let screen = Bounds { origin: Point::default(), size: window.viewport_size() };
    let found: Vec<(Mark, Area)> = found
        .into_iter()
        .filter_map(|mark| {
            let shown = area(mark.hitbox.bounds.intersect(&mark.hitbox.content_mask.bounds).intersect(&screen));
            (shown.size.x >= LEAST && shown.size.y >= LEAST).then_some((mark, shown))
        })
        .collect();
    let areas: Vec<Area> = found.iter().map(|(_, shown)| *shown).collect();
    let mut spots: Vec<Spot> = found
        .into_iter()
        .filter_map(|(mark, shown)| {
            let click = aim(&shown, &areas, |spot| mark.hitbox.is_hovered_at(at(spot), window))?;
            Some(Spot { path: mark.path, inner: mark.inner, area: shown, click })
        })
        .collect();
    let areas: Vec<Area> = spots.iter().map(|spot| spot.area).collect();
    let inner: Vec<bool> = spots.iter().map(|spot| spot.inner).collect();
    let mut rank = vec![0; spots.len()];
    for (place, ix) in order(&areas, &inner).into_iter().enumerate() {
        rank[ix] = place;
    }
    let mut rank = rank.into_iter();
    spots.sort_by_cached_key(|_| rank.next());
    spots
}

/// What the window sees when the mouse goes there, clicks and comes back.
fn click(spot: V2, button: MouseButton, window: &mut Window, cx: &mut App) {
    let (position, before) = (at(spot), window.mouse_position());
    let modifiers = Modifiers::default();
    let go = |position| PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers });
    window.dispatch_event(go(position), cx);
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
        cx,
    );
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
    window.dispatch_event(go(before), cx);
}

impl Render for Jump {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.tags.is_empty() {
            return div().into_any_element();
        }
        let p = Palette::of(cx);
        let screen = window.viewport_size();
        let typed = self.typed.len();
        let tags = self.tags.iter().map(|tag| {
            let on = tag.label.starts_with(&self.typed);
            let (done, rest) = if on { tag.label.split_at(typed) } else { ("", tag.label.as_str()) };
            div()
                .absolute()
                .left(px(tag.at.x))
                .top(px(tag.at.y))
                .w(px(tag.size.x))
                .h(px(tag.size.y))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .border_1()
                .border_color(p.bg)
                .bg(p.accent)
                .text_color(p.bg)
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .when(!on, |tag| tag.opacity(0.2))
                .when(!done.is_empty(), |tag| tag.child(div().opacity(0.45).child(done.to_uppercase())))
                .child(rest.to_uppercase())
        });
        deferred(
            anchored().position(Point::default()).child(
                div()
                    .id("jump-keys")
                    .w(screen.width)
                    .h(screen.height)
                    .occlude()
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close(cx);
                    }))
                    .on_scroll(cx.listener(|this, _, _, cx| this.close(cx)))
                    .children(tags),
            ),
        )
        .with_priority(TOP)
        .into_any_element()
    }
}
