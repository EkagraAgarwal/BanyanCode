//! First things to try: a short list that ticks itself when the user really does each thing.
//!
//! [`ticks`] compares two looks at the app and says what was done between them.

use std::collections::BTreeSet;

use banyan_client::{Change, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{Icon, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Action, AnyElement, App, Context, Entity, Global, Role, Subscription, WeakEntity, Window, div, px};

use super::{Command, Piece, host, on};
use crate::settings::{Appearance, Settings};
use crate::shell::{NewSession, OpenPalette, OpenSettings, ShowGrove, ShowMap, ShowReview, ToggleSessions};
use crate::state::{AppState, Signal, Stage, now};
use crate::theme::Palette;
use crate::views::{palette, settings};

const ID: &str = "firsts";
/// In `start_seen` while the list is unfolded.
const OPEN: &str = "firsts:open";
const STRIP: f32 = 38.0;
const ROW: f32 = 30.0;
const COLUMN: f32 = 270.0;
const HOW: f32 = 30.0;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[
        Command {
            label: "First things to try",
            about: "Unfolds the list under the app.",
            run: |_, _, cx| fold(false, cx),
        },
        Command {
            label: "Clear the ticks",
            about: "Starts the list of first things to try again.",
            run: |_, _, cx| {
                Settings::change(cx, |s| s.start_seen.retain(|key| key == OPEN || !key.starts_with("firsts:")))
            },
        },
    ],
    begin: Some(begin),
    bar: Some(draw),
    ..Piece::new(ID, "First things to try", "A list under the app that ticks itself as you try things.")
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Agent,
    Map,
    File,
    Write,
    Review,
    Answer,
    Start,
    Other,
    Palette,
    Scheme,
    Panel,
}

impl Item {
    /// What can be done here. A demo has no service, so nothing can be started or answered in it.
    fn offered(demo: bool) -> &'static [Item] {
        use Item::*;
        if demo {
            &[Agent, Map, File, Write, Review, Other, Palette, Scheme, Panel]
        } else {
            &[Start, Agent, Map, File, Write, Answer, Review, Palette, Scheme, Panel]
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Agent => "firsts:agent",
            Self::Map => "firsts:map",
            Self::File => "firsts:file",
            Self::Write => "firsts:write",
            Self::Review => "firsts:review",
            Self::Answer => "firsts:answer",
            Self::Start => "firsts:start",
            Self::Other => "firsts:other",
            Self::Palette => "firsts:palette",
            Self::Scheme => "firsts:scheme",
            Self::Panel => "firsts:panel",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Agent => "Open an agent from the tree",
            Self::Map => "Open the code map",
            Self::File => "Mention a file from the map",
            Self::Write => "Write to an agent",
            Self::Review => "Look at the changes in Review",
            Self::Answer => "Answer an agent",
            Self::Start => "Start a session",
            Self::Other => "Open another session",
            Self::Palette => "Run something from the palette",
            Self::Scheme => "Change the colours",
            Self::Panel => "Hide a panel",
        }
    }

    /// Said once the user picks the item, for what is left to do by hand.
    fn how(self) -> &'static str {
        match self {
            Self::Agent => "Click a limb of the tree, or the name beside it. Its chat opens on the right.",
            Self::Map => "The code map is the second of the views above the tree.",
            Self::File => "Click a block on the map, then press Ask about this file. The file lands in your message.",
            Self::Write => "Write in the message field of the chat and press Enter.",
            Self::Review => "Review is the fourth of the views above the tree.",
            Self::Answer => {
                "When an agent asks for something, a card appears above the message field. Answer it there."
            }
            Self::Start => "Say what you want done in the message field and press Enter.",
            Self::Other => "Click another session in the list on the left, or a small tree beside the big one.",
            Self::Palette => "Type a few letters, pick a line with the arrow keys and press Enter.",
            Self::Scheme => "Pick another scheme or mode under Appearance.",
            Self::Panel => {
                "Press the shortcut, or the buttons at either end of the title bar. The same brings it back."
            }
        }
    }

    fn shortcut(self) -> Option<Box<dyn Action>> {
        Some(match self {
            Self::Agent => Box::new(ShowGrove),
            Self::Map | Self::File => Box::new(ShowMap),
            Self::Review => Box::new(ShowReview),
            Self::Start => Box::new(NewSession),
            Self::Palette => Box::new(OpenPalette),
            Self::Scheme => Box::new(OpenSettings),
            Self::Panel => Box::new(ToggleSessions),
            Self::Write | Self::Answer | Self::Other => return None,
        })
    }

    /// Takes the user to the place, never does the thing for them where doing it is the point.
    fn go(self, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
        match self {
            Self::Agent => state.update(cx, |state, cx| {
                state.focus_on(None, cx);
                state.show(Stage::Grove, cx);
            }),
            Self::Map | Self::File => state.update(cx, |state, cx| state.show(Stage::Map, cx)),
            Self::Review => state.update(cx, |state, cx| state.show(Stage::Review, cx)),
            Self::Start => {
                Settings::change(cx, |s| s.show_chat = true);
                state.update(cx, |state, cx| state.close(cx));
            }
            Self::Write | Self::Answer => Settings::change(cx, |s| s.show_chat = true),
            Self::Other => Settings::change(cx, |s| s.show_sessions = true),
            Self::Palette => palette::open(state.clone(), window, cx),
            Self::Scheme => settings::open(state.clone(), window, cx),
            Self::Panel => {}
        }
    }
}

/// What can be seen of the app at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
struct Look {
    demo: bool,
    stage: Stage,
    /// The open session and when it was created.
    active: Option<(String, Millis)>,
    focused: bool,
    /// Requests and questions waiting for an answer, in any session.
    asks: BTreeSet<String>,
    /// Messages the user sent and files mentioned from elsewhere, counted since the app opened.
    wrote: u32,
    mentioned: u32,
    chosen: Vec<String>,
    colours: (String, Option<Appearance>, usize),
    /// Session list, chat and time bar.
    panels: [bool; 3],
}

/// What was done between two looks. `since` is when the list began to watch.
fn ticks(before: &Look, after: &Look, since: Millis) -> Vec<Item> {
    let hid = before.panels.iter().zip(after.panels).any(|(was, is)| *was && !is);
    let id = |look: &Look| look.active.as_ref().map(|active| active.0.clone());
    let done = |item: &Item| match item {
        Item::Agent => after.focused && !before.focused && after.stage == Stage::Grove,
        Item::Map => after.stage == Stage::Map,
        Item::File => after.mentioned > before.mentioned,
        Item::Write => after.wrote > before.wrote,
        Item::Review => after.stage == Stage::Review,
        Item::Answer => before.asks.difference(&after.asks).next().is_some(),
        // Opening an old session is not starting one.
        Item::Start => before.active.is_none() && after.active.as_ref().is_some_and(|active| active.1 >= since),
        Item::Other => id(before).is_some() && id(after).is_some() && id(before) != id(after),
        Item::Palette => !after.chosen.is_empty() && after.chosen != before.chosen,
        Item::Scheme => after.colours != before.colours,
        Item::Panel => hid,
    };
    Item::offered(after.demo).iter().copied().filter(done).collect()
}

struct Firsts {
    /// Weak, so an old session source can go when the app reopens on another.
    state: WeakEntity<AppState>,
    since: Millis,
    look: Look,
    /// The item the user picked, whose instructions show.
    picked: Option<Item>,
    _subscriptions: Vec<Subscription>,
}

struct Held(Entity<Firsts>);

impl Global for Held {}

fn begin(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    let firsts = cx.new(|cx| Firsts::new(state, cx));
    cx.set_global(Held(firsts));
    // The host may be the one calling.
    cx.defer(host::refresh);
}

fn ticked(item: Item, cx: &App) -> bool {
    Settings::get(cx).start_seen.contains(item.key())
}

fn fold(folded: bool, cx: &mut App) {
    Settings::change(cx, |s| {
        if folded {
            s.start_seen.remove(OPEN);
        } else {
            s.start_seen.insert(OPEN.to_owned());
        }
    });
}

impl Firsts {
    fn new(state: &Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(state, |this, state, signal, cx| {
                let (mut wrote, mut mentioned) = (this.look.wrote, this.look.mentioned);
                match signal {
                    Signal::Ask(_) => mentioned += 1,
                    Signal::Store(Change::Inbox(id)) => {
                        let state = state.read(cx);
                        let sent =
                            state.store.inbox.get(id).is_some_and(|items| items.iter().any(|i| i.kind == "user"));
                        wrote += u32::from(sent && state.shown() == Some(id));
                    }
                    Signal::Store(Change::Permissions | Change::Forms | Change::Sessions)
                    | Signal::Active
                    | Signal::Focus
                    | Signal::Stage => {}
                    _ => return,
                }
                this.watch(wrote, mentioned, cx);
            }),
            cx.observe_global::<Settings>(|this, cx| this.watch(this.look.wrote, this.look.mentioned, cx)),
        ];
        let look = look(state.read(cx), 0, 0, Settings::get(cx));
        Self { state: state.downgrade(), since: now(), look, picked: None, _subscriptions: subscriptions }
    }

    fn watch(&mut self, wrote: u32, mentioned: u32, cx: &mut Context<Self>) {
        let Some(state) = self.state.upgrade() else { return };
        let after = look(state.read(cx), wrote, mentioned, Settings::get(cx));
        let before = std::mem::replace(&mut self.look, after);
        if !on(ID, cx) {
            return;
        }
        let new: Vec<Item> =
            ticks(&before, &self.look, self.since).into_iter().filter(|item| !ticked(*item, cx)).collect();
        if new.is_empty() {
            return;
        }
        if self.picked.is_some_and(|picked| new.contains(&picked)) {
            self.picked = None;
        }
        Settings::change(cx, |s| s.start_seen.extend(new.iter().map(|item| item.key().to_owned())));
    }
}

fn look(state: &AppState, wrote: u32, mentioned: u32, settings: &Settings) -> Look {
    let created = |id: &str| state.store.session(id).map_or(0.0, |session| session.info.time.created);
    let permissions = state.store.permissions.iter().map(|ask| ask.id.clone());
    Look {
        demo: state.demo.is_some(),
        stage: state.stage,
        active: state.active.as_ref().map(|id| (id.to_string(), created(id))),
        focused: state.focus.is_some(),
        asks: permissions.chain(state.store.forms.iter().map(|form| form.id.clone())).collect(),
        wrote,
        mentioned,
        chosen: settings.palette_recent.clone(),
        colours: (
            settings.scheme.clone(),
            Some(settings.appearance),
            settings.dark_colors.len() + settings.light_colors.len(),
        ),
        panels: [settings.show_sessions, settings.show_chat, settings.show_timeline],
    }
}

fn columns(width: f32) -> usize {
    (((width - 24.0) / COLUMN) as usize).max(1)
}

fn tall(items: usize, width: f32, open: bool) -> f32 {
    if open { STRIP + HOW + items.div_ceil(columns(width)) as f32 * ROW } else { STRIP }
}

/// How much of the window the list takes, for whoever is placed above it.
pub fn height(state: &AppState, window: &Window, cx: &App) -> f32 {
    if !on(ID, cx) || cx.try_global::<Held>().is_none() {
        return 0.0;
    }
    let open = Settings::get(cx).start_seen.contains(OPEN);
    tall(Item::offered(state.demo.is_some()).len(), f32::from(window.viewport_size().width), open)
}

fn draw(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let firsts = cx.try_global::<Held>()?.0.clone();
    let p = Palette::of(cx);
    let items = Item::offered(state.read(cx).demo.is_some());
    let open = Settings::get(cx).start_seen.contains(OPEN);
    let width = f32::from(window.viewport_size().width);
    let done = items.iter().filter(|item| ticked(**item, cx)).count();
    let following = items.iter().copied().find(|item| !ticked(*item, cx));
    let picked = firsts.read(cx).picked;
    let pick = |item: Item| {
        let (firsts, state) = (firsts.clone(), state.clone());
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            firsts.update(cx, |firsts, _| firsts.picked = Some(item));
            item.go(&state, window, cx);
            host::refresh(cx);
        }
    };
    let key = |item: Item, window: &Window| {
        item.shortcut().and_then(|action| Kbd::global_binding_for_action(action.as_ref(), window))
    };
    let said = match (picked, following) {
        (Some(item), _) => Some(item.how()),
        (None, None) => Some("That is everything on this list."),
        _ => None,
    };
    let strip = h_flex()
        .h(px(STRIP - 1.0))
        .flex_none()
        .px_3()
        .gap_3()
        .child(div().flex_none().text_sm().font_medium().child("First things to try"))
        .child(div().flex_none().text_sm().text_color(p.muted).child(format!("{done} of {}", items.len())))
        .child(h_flex().flex_1().min_w_0().gap_2().when(!open, |row| {
            match (said, following) {
                (Some(text), _) => row.child(div().min_w_0().truncate().text_sm().text_color(p.muted).child(text)),
                (None, Some(item)) => row
                    .child(Button::new("firsts-next").small().label(item.label()).on_click(pick(item)))
                    .children(key(item, window)),
                _ => row,
            }
        }))
        .child(
            Button::new("firsts-fold")
                .ghost()
                .small()
                .icon(if open { IconName::ChevronDown } else { IconName::ChevronUp })
                .label(if open { "Fold" } else { "Show all" })
                .on_click(move |_, _, cx| fold(open, cx)),
        )
        .child(
            Button::new("firsts-off")
                .ghost()
                .small()
                .icon(IconName::Close)
                .tooltip("Turn this list off. The switch is in Settings, Behaviour.")
                .on_click(|_, _, cx| {
                    Settings::change(cx, |s| {
                        s.start.remove(ID);
                    })
                }),
        );
    let rows = open.then(|| {
        let across = columns(width);
        v_flex().px_3().children(items.chunks(across).map(|chunk| {
            h_flex().h(px(ROW)).children(chunk.iter().map(|&item| {
                let done = ticked(item, cx);
                h_flex()
                    .id(item.key())
                    .role(Role::Button)
                    .aria_label(format!("{}, {}", item.label(), if done { "done" } else { "not done yet" }))
                    .tab_index(0)
                    .w(px((width - 24.0) / across as f32))
                    .h(px(ROW - 2.0))
                    .px_2()
                    .gap_2()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(picked == Some(item), |row| row.bg(p.lifted))
                    .hover(|row| row.bg(p.lifted))
                    .focus_visible(|row| row.bg(p.lifted))
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if done { p.leaf } else { p.line_strong })
                            .when(done, |mark| mark.child(Icon::new(IconName::Check).size(px(12.)).text_color(p.leaf))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(done, |label| label.text_color(p.muted))
                            .child(item.label()),
                    )
                    .children(key(item, window))
                    .on_click(pick(item))
            }))
        }))
    });
    Some(
        v_flex()
            .id("firsts")
            .flex_none()
            .w_full()
            .h(px(tall(items.len(), width, open)))
            .border_t_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_color(p.text)
            .child(strip)
            .children(rows)
            .when(open, |list| {
                let text = said.unwrap_or("Pick one to go there. It ticks itself once you have done it.");
                list.child(
                    h_flex()
                        .h(px(HOW))
                        .px_3()
                        .child(div().px_2().min_w_0().truncate().text_sm().text_color(p.muted).child(text)),
                )
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Look {
        Look { demo: true, active: Some(("a".into(), 5.0)), panels: [true; 3], ..Default::default() }
    }

    #[test]
    fn nothing_ticks_by_itself() {
        assert!(ticks(&start(), &start(), 0.0).is_empty());
        let already = Look { focused: true, chosen: vec!["Actions:Settings".into()], ..start() };
        assert!(ticks(&already, &already, 0.0).is_empty());
    }

    #[test]
    fn each_thing_ticks_when_it_is_done() {
        let done = |after: Look| ticks(&start(), &after, 0.0);
        assert_eq!(done(Look { focused: true, ..start() }), [Item::Agent]);
        assert_eq!(done(Look { stage: Stage::Map, ..start() }), [Item::Map]);
        assert_eq!(done(Look { stage: Stage::Review, ..start() }), [Item::Review]);
        assert_eq!(done(Look { mentioned: 1, ..start() }), [Item::File]);
        assert_eq!(done(Look { wrote: 1, ..start() }), [Item::Write]);
        assert_eq!(done(Look { active: Some(("b".into(), 1.0)), ..start() }), [Item::Other]);
        assert_eq!(done(Look { chosen: vec!["Actions:Settings".into()], ..start() }), [Item::Palette]);
        assert_eq!(done(Look { colours: ("tide".into(), None, 0), ..start() }), [Item::Scheme]);
        assert_eq!(done(Look { panels: [true, false, true], ..start() }), [Item::Panel]);
    }

    #[test]
    fn showing_a_panel_or_picking_an_agent_elsewhere_does_not_count() {
        let hidden = Look { panels: [false; 3], ..start() };
        assert!(ticks(&hidden, &start(), 0.0).is_empty());
        let review = Look { stage: Stage::Fleet, focused: true, ..start() };
        assert!(ticks(&start(), &review, 0.0).is_empty());
    }

    #[test]
    fn a_session_counts_as_started_only_when_it_is_new() {
        let blank = Look { demo: false, active: None, ..start() };
        let opened = |created| Look { active: Some(("b".into(), created)), ..blank.clone() };
        assert_eq!(ticks(&blank, &opened(20.0), 10.0), [Item::Start]);
        assert!(ticks(&blank, &opened(5.0), 10.0).is_empty());
    }

    #[test]
    fn an_answer_counts_only_with_a_service() {
        let asked = Look { demo: false, asks: BTreeSet::from(["one".to_owned()]), ..start() };
        let answered = Look { asks: BTreeSet::new(), ..asked.clone() };
        assert_eq!(ticks(&asked, &answered, 0.0), [Item::Answer]);
        assert!(ticks(&Look { demo: true, ..asked }, &Look { demo: true, ..answered }, 0.0).is_empty());
    }

    #[test]
    fn the_list_grows_with_the_rows_it_needs() {
        assert_eq!(tall(9, 1440.0, false), STRIP);
        assert_eq!(tall(9, 1440.0, true), STRIP + HOW + 2.0 * ROW);
        assert_eq!(tall(10, 900.0, true), STRIP + HOW + 4.0 * ROW);
        for demo in [true, false] {
            assert!((8..=10).contains(&Item::offered(demo).len()));
        }
    }
}
