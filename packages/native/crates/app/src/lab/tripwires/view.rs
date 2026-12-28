//! How the tripwires look: taut lines over the last hour, a sentence to fill in, and the log.

use std::time::Instant;

use banyan_client::lab::tripwires::{self as wires, Condition, Crossing, Detail, Slot, Starter, Wire};
use banyan_client::{Id, Millis};
use banyan_scene::math::v2;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, SharedString, Stateful, WeakEntity, Window, canvas, div, px, relative,
};

use super::{Entry, Tripwires, title};
use crate::paint::{Shapes, mix};
use crate::state::{AppState, now};
use crate::theme::Palette;
use crate::words;

const HOUR: f64 = 3_600_000.0;
const MINUTE: f64 = 60_000.0;
const ROW: f32 = 38.0;
/// How long a crossed wire swings, in seconds.
const SWING: f32 = 1.5;
const TRIED: usize = 5;
const MOST_NAMES: usize = 14;

/// Each agent keeps its colour while the app runs. Amber and coral stay free for trouble.
fn agent_color(state: &AppState, id: &str, p: Palette) -> Hsla {
    match state.store.sessions.get_index_of(id).unwrap_or(0) % 7 {
        0 => p.sky,
        1 => p.violet,
        2 => p.leaf,
        3 => p.lime,
        4 => p.bark,
        5 => mix(p.violet, p.sky, 0.5),
        _ => mix(p.leaf, p.text, 0.45),
    }
}

fn ago(at: Millis, now: Millis) -> String {
    match ((now - at) / MINUTE).max(0.0) as u64 {
        0 => format!("{}s ago", ((now - at) / 1_000.0).max(0.0) as u64),
        minutes @ 1..60 => format!("{minutes} min ago"),
        minutes @ 60..1_440 => format!("{} h ago", minutes / 60),
        minutes => format!("{} d ago", minutes / 1_440),
    }
}

fn fold(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The project's name for the sentence, also when only its id is known.
fn project_name(state: &AppState, id: &str) -> SharedString {
    if let Some(project) = state.store.projects.iter().find(|project| project.id == id) {
        return project.label().to_owned().into();
    }
    let session = state.store.sessions.values().find(|session| session.info.project == id);
    session.map_or("another project", |session| fold(&session.info.location.directory)).to_owned().into()
}

fn scope(wire: &Wire, state: &AppState) -> Option<SharedString> {
    match (&wire.session, &wire.project) {
        (Some(session), _) => Some(title(state, session)),
        (None, Some(project)) => Some(project_name(state, project)),
        _ => None,
    }
}

fn heading(text: &'static str, p: Palette) -> Div {
    div().text_xs().font_semibold().text_color(p.muted).child(text)
}

fn card(p: Palette) -> Div {
    v_flex().w_full().rounded(px(10.)).border_1().border_color(p.line).bg(p.raised)
}

fn mono(cx: &App) -> Div {
    div().font_family(cx.theme().mono_font_family.clone()).text_size(px(12.))
}

/// A quiet button that reads as part of the sentence.
fn slot(id: &'static str, label: impl Into<SharedString>) -> Button {
    Button::new(id).outline().small().label(label).dropdown_caret(true)
}

/// A mark on a wire: filled when it was a crossing, hollow when it lies before the wire was set.
struct Mark {
    key: SharedString,
    at: f32,
    color: Hsla,
    told: bool,
    hint: SharedString,
}

impl Tripwires {
    fn title_row(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w_full()
            .gap_3()
            .items_start()
            .child(
                v_flex().flex_1().min_w_0().child(div().text_lg().font_semibold().child("Tripwires")).child(
                    div()
                        .text_sm()
                        .text_color(p.muted)
                        .child("Lines your agents should not cross. You hear it the moment one does."),
                ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        Button::new("wires-more")
                            .ghost()
                            .small()
                            .icon(IconName::Ellipsis)
                            .tooltip("Copy or paste tripwires")
                            .dropdown_menu({
                                let (view, none) = (cx.entity().downgrade(), self.wires.is_empty());
                                move |menu, _, _| {
                                    let (copy, paste) = (view.clone(), view.clone());
                                    menu.item(PopupMenuItem::new("Copy all as text").disabled(none).on_click(
                                        move |_, _, cx| {
                                            copy.update(cx, |this, cx| this.copy(cx)).ok();
                                        },
                                    ))
                                    .item(
                                        PopupMenuItem::new("Add from clipboard").on_click(move |_, _, cx| {
                                            paste.update(cx, |this, cx| this.paste(cx)).ok();
                                        }),
                                    )
                                }
                            }),
                    )
                    .child(Button::new("wire-new").primary().small().icon(IconName::Plus).label("New wire").on_click(
                        cx.listener(|this, _, window, cx| {
                            let wire = Wire { project: this.here(cx), ..Wire::on(Condition::all().remove(0)) };
                            this.edit(wire, true, window, cx);
                        }),
                    )),
            )
    }

    /// The project that is open, which a new wire most likely is about.
    fn here(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let session = state.active.as_ref().and_then(|id| state.store.session(id))?;
        Some(session.info.project.clone()).filter(|project| !project.is_empty())
    }

    fn marks(&self, wire: &Wire, found: &[Crossing], moment: Millis, p: Palette, cx: &App) -> Vec<Mark> {
        let state = self.state.read(cx);
        let mark = |crossing: &Crossing, told: bool| {
            let at = 1.0 - ((moment - crossing.at) / HOUR) as f32;
            (0.0..=1.0).contains(&at).then(|| Mark {
                key: crossing.key.clone().into(),
                at,
                color: agent_color(state, &crossing.session, p),
                told,
                hint: format!(
                    "{}, {}. {}{}",
                    title(state, &crossing.session),
                    ago(crossing.at, moment),
                    crossing.what,
                    if told { "" } else { " (before this wire was set)" }
                )
                .into(),
            })
        };
        let past = found.iter().filter(|crossing| !self.told.contains(&crossing.key));
        let told =
            self.log.iter().map(|entry| &entry.crossing).filter(|crossing| crossing.wire == wire.id && wire.id > 0);
        past.filter_map(|crossing| mark(crossing, false))
            .chain(told.filter_map(|crossing| mark(crossing, true)))
            .collect()
    }

    /// The wire itself: a line between two posts, plucked where it was just crossed.
    fn line(&self, wire: &Wire, marks: Vec<Mark>, p: Palette, moment: Millis, view: &WeakEntity<Self>) -> Div {
        let new = self.log.iter().any(|entry| entry.crossing.wire == wire.id && !entry.seen);
        let calm = if !wire.on {
            p.line
        } else if new {
            p.amber
        } else {
            p.faint
        };
        let swing = self.plucked.get(&wire.id).and_then(|(seen, at)| {
            let age = seen.as_ref()?.elapsed().as_secs_f32();
            (age < SWING).then_some((age, (1.0 - ((moment - at) / HOUR) as f32).clamp(0.02, 0.98)))
        });
        let drawing = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (width, middle) = (f32::from(bounds.size.width), f32::from(bounds.size.height) * 0.5);
                let mut shapes = Shapes::new(bounds.origin, p);
                let (color, thick, peak) = match swing {
                    Some((age, at)) => {
                        let left = (1.0 - age / SWING).max(0.0);
                        let bend = 11.0 * left * left * (age * 34.0).cos();
                        (mix(calm, p.coral, left), 1.4 + left * 1.4, v2(at * width, middle + bend))
                    }
                    None => (calm, 1.4, v2(width * 0.5, middle)),
                };
                shapes.line(v2(0.0, middle), peak, thick, color);
                shapes.line(peak, v2(width, middle), thick, color);
                for post in [1.0, width - 1.0] {
                    shapes.line(v2(post, middle - 6.0), v2(post, middle + 6.0), 2.0, p.line_strong);
                }
                shapes.paint(window);
            },
        )
        .absolute()
        .size_full();
        let marks = marks.into_iter().map(|mark| {
            let (view, key, told, hint) = (view.clone(), mark.key.clone(), mark.told, mark.hint);
            let picked = self.picked.as_deref() == Some(&*mark.key);
            div()
                .id(SharedString::from(format!("mark-{}", mark.key)))
                .absolute()
                .left(relative(mark.at))
                .ml(px(-7.))
                .top_0()
                .h_full()
                .w(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .map(|slot| {
                    if !told {
                        return slot
                            .child(div().size(px(8.)).rounded_full().border_1().border_color(mark.color).bg(p.raised));
                    }
                    slot.cursor_pointer()
                        .child(
                            div()
                                .w(px(if picked { 6. } else { 4. }))
                                .h(px(if picked { 24. } else { 18. }))
                                .rounded(px(2.))
                                .bg(mark.color)
                                .hover(|mark| mark.h(px(24.))),
                        )
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                if this.picked.as_deref() != Some(&*key) {
                                    this.pick(&key, cx);
                                }
                            })
                            .ok();
                        })
                })
        });
        div().relative().flex_1().min_w_0().h_full().child(drawing).children(marks)
    }

    fn strip(&self, moment: Millis, narrow: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let label = px(if narrow { 168. } else { 252. });
        let rows: Vec<AnyElement> = self
            .wires
            .iter()
            .map(|wire| {
                let past = self.past.get(&wire.id).map(Vec::as_slice).unwrap_or_default();
                let line = self.line(wire, self.marks(wire, past, moment, p, cx), p, moment, &view);
                let (id, edited) = (wire.id, wire.clone());
                let place = scope(wire, self.state.read(cx)).unwrap_or_else(|| "Any agent, any project".into());
                let open = self.draft.as_ref().is_some_and(|draft| !draft.new && draft.wire.id == id);
                h_flex()
                    .h(px(ROW + 6.))
                    .w_full()
                    .gap_3()
                    .px_3()
                    .child(
                        Switch::new(("wire-on", id))
                            .small()
                            .checked(wire.on)
                            .tooltip(if wire.on { "Pause this wire" } else { "Watch again" })
                            .accessibility_label(wire.label())
                            .on_click(cx.listener(move |this, &on, _, cx| this.switch(id, on, cx))),
                    )
                    .child(
                        v_flex()
                            .id(("wire", id))
                            .w(label)
                            .flex_none()
                            .px_2()
                            .py_0p5()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .tab_index(0)
                            .role(gpui_kit::Role::Button)
                            .aria_label(format!("Edit: {}", wire.label()))
                            .focus_visible(|row| row.bg(p.lifted))
                            .when(open, |row| row.bg(p.lifted))
                            .hover(|row| row.bg(p.lifted))
                            .tooltip(|window, cx| Tooltip::new("Edit this wire").build(window, cx))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.edit(edited.clone(), false, window, cx)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(if wire.on { p.text } else { p.faint })
                                    .child(wire.label()),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(div().truncate().child(place))
                                    .when(wire.stop, |row| {
                                        row.child(div().flex_none().text_color(p.coral).child("· stops the agent"))
                                    }),
                            ),
                    )
                    .child(line)
                    .into_any_element()
            })
            .collect();
        let times = if narrow { ["60 min", "30 min", "Now"] } else { ["60 min ago", "30 min ago", "Now"] };
        let times = if self.state.read(cx).is_live() { times } else { [times[0], times[1], "Then"] };
        card(p).py_2().children(rows).child(
            h_flex()
                .px_3()
                .pt_1()
                .gap_3()
                .text_xs()
                .text_color(p.faint)
                .child(div().w(px(28.)).flex_none())
                .child(
                    h_flex()
                        .w(label)
                        .flex_none()
                        .px_2()
                        .gap_2()
                        .child(div().size(px(8.)).rounded_full().border_1().border_color(p.faint))
                        .child("Before it was set"),
                )
                .child(h_flex().flex_1().justify_between().children(times)),
        )
    }

    fn who_menu(&self, cx: &App) -> Vec<(SharedString, Id)> {
        let state = self.state.read(cx);
        let mut ids: Vec<Id> = state.family();
        let mut sessions: Vec<_> = state.store.sessions.values().filter(|session| session.run.is_live()).collect();
        sessions.sort_by(|a, b| b.last_activity.total_cmp(&a.last_activity));
        ids.extend(sessions.iter().map(|session| session.info.id.clone()));
        ids.extend(state.store.roots().iter().map(|session| session.info.id.clone()));
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        ids.into_iter().take(MOST_NAMES).map(|id| (title(state, &id), id)).collect()
    }

    fn editor(&self, moment: Millis, narrow: bool, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.draft.as_ref()?;
        let wire = &draft.wire;
        let state = self.state.read(cx);
        let view = cx.entity().downgrade();
        let word = |text: &'static str| div().text_sm().text_color(p.muted).child(text);
        let turn = |view: &WeakEntity<Self>, label: SharedString, on: bool, change: Box<dyn Fn(&mut Wire)>| {
            let view = view.clone();
            PopupMenuItem::new(label).checked(on).on_click(move |_, window, cx| {
                view.update(cx, |this, cx| this.turn(window, cx, |wire| change(wire))).ok();
            })
        };

        let names = self.who_menu(cx);
        let who = wire.session.as_ref().map_or_else(|| "any agent".into(), |id| title(state, id));
        let (chosen, menu_view) = (wire.session.clone(), view.clone());
        let who = slot("slot-who", who).max_w(px(240.)).dropdown_menu(move |menu: PopupMenu, _, _| {
            let any = turn(&menu_view, "any agent".into(), chosen.is_none(), Box::new(|wire| wire.session = None));
            let menu =
                menu.scrollable(true).max_h(px(360.)).item(any).separator().label("One session and its subagents");
            names.iter().fold(menu, |menu, (name, id)| {
                let (on, id) = (chosen.as_ref() == Some(id), id.clone());
                menu.item(turn(&menu_view, name.clone(), on, Box::new(move |wire| wire.session = Some(id.clone()))))
            })
        });

        let place = wire.session.is_none().then(|| {
            let label = wire.project.as_ref().map_or_else(|| "any project".into(), |id| project_name(state, id));
            let projects: Vec<(SharedString, String)> = state
                .store
                .projects
                .iter()
                .map(|project| (project.label().to_owned().into(), project.id.clone()))
                .collect();
            let (chosen, menu_view) = (wire.project.clone(), view.clone());
            slot("slot-place", label).dropdown_menu(move |menu: PopupMenu, _, _| {
                let any =
                    turn(&menu_view, "any project".into(), chosen.is_none(), Box::new(|wire| wire.project = None));
                let menu = menu.scrollable(true).max_h(px(360.)).item(any).separator();
                projects.iter().fold(menu, |menu, (name, id)| {
                    let (on, id) = (chosen.as_ref() == Some(id), id.clone());
                    menu.item(turn(&menu_view, name.clone(), on, Box::new(move |wire| wire.project = Some(id.clone()))))
                })
            })
        });

        let (chosen, menu_view) = (wire.when.clone(), view.clone());
        let what = slot("slot-what", wire.when.verb()).dropdown_menu(move |menu: PopupMenu, _, _| {
            Condition::all().into_iter().fold(menu.scrollable(true).max_h(px(420.)), |menu, when| {
                let on = when.same_kind(&chosen);
                let next = if on { chosen.clone() } else { when.clone() };
                menu.item(turn(&menu_view, when.choice().into(), on, Box::new(move |wire| wire.when = next.clone())))
            })
        });
        let open = match wire.when.slot() {
            Slot::None => Vec::new(),
            Slot::Dollars => vec![
                word("$").into_any_element(),
                div().w(px(76.)).child(Input::new(&self.value).small().aria_label("Amount")).into_any_element(),
            ],
            Slot::Count(unit) => vec![
                div().w(px(76.)).child(Input::new(&self.value).small().aria_label(unit)).into_any_element(),
                word(unit).into_any_element(),
            ],
            _ => {
                vec![div().w(px(240.)).child(Input::new(&self.value).small().aria_label("Pattern")).into_any_element()]
            }
        };
        let except = (wire.when.exempts() != Slot::None).then(|| {
            h_flex()
                .gap_2()
                .child(word("except"))
                .child(div().w(px(200.)).child(Input::new(&self.except).small().aria_label("Exceptions")))
        });

        let suggests = wire.message.is_some();
        let (menu_view, default) = (view.clone(), wire.when.default_message());
        let then = slot("slot-then", if suggests { "suggest a message" } else { "tell me" }).dropdown_menu(
            move |menu: PopupMenu, _, _| {
                menu.item(turn(&menu_view, "tell me".into(), !suggests, Box::new(|wire| wire.message = None))).item({
                    let view = menu_view.clone();
                    PopupMenuItem::new("suggest a message").checked(suggests).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            if this.message.read(cx).value().trim().is_empty() {
                                this.message.update(cx, |input, cx| input.set_value(default, window, cx));
                            }
                            let text = this.message.read(cx).value().to_string();
                            this.turn(window, cx, |wire| wire.message = Some(text));
                        })
                        .ok();
                    })
                })
            },
        );

        let line = |children: Vec<AnyElement>| h_flex().flex_wrap().gap_x_2().gap_y_2().children(children);
        let mut first = vec![word("When").into_any_element(), who.into_any_element()];
        if let Some(place) = place {
            first.extend([word("in").into_any_element(), place.into_any_element()]);
        } else {
            first.push(word("or its subagent").into_any_element());
        }
        first.push(what.into_any_element());
        first.extend(open);
        first.extend(except.map(IntoElement::into_any_element));
        let mut second = vec![word("then").into_any_element(), then.into_any_element()];
        if suggests {
            second.push(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .child(Input::new(&self.message).small().aria_label("Message to suggest"))
                    .into_any_element(),
            );
        }

        let stop = h_flex()
            .gap_3()
            .items_start()
            .pt_3()
            .border_t_1()
            .border_color(p.line)
            .child(
                Switch::new("wire-stop")
                    .small()
                    .checked(wire.stop)
                    .color(p.coral)
                    .accessibility_label("Also stop the agent")
                    .on_click(cx.listener(|this, &on, window, cx| this.turn(window, cx, |wire| wire.stop = on))),
            )
            .child(v_flex().flex_1().min_w_0().child(div().text_sm().child("Also stop the agent")).child(
                div().text_xs().text_color(p.muted).child(if wire.stop {
                    "The agent stops at once, before you have looked. What it already did stays done."
                } else {
                    "Off: the agent goes on until you decide."
                }),
            ));

        let id = wire.id;
        let buttons = h_flex()
            .gap_2()
            .child(
                Button::new("wire-set")
                    .primary()
                    .small()
                    .label(if draft.new { "Set wire" } else { "Save" })
                    .disabled(draft.problem.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.set_wire(window, cx))),
            )
            .child(Button::new("wire-cancel").ghost().small().label("Cancel").on_click(cx.listener(
                |this, _, window, cx| {
                    this.draft = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                },
            )))
            .child(div().flex_1())
            .when(!draft.new, |row| {
                row.child(
                    Button::new("wire-remove")
                        .ghost()
                        .small()
                        .icon(IconName::Delete)
                        .label("Remove wire")
                        .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
                )
            });

        let heading = if draft.new { "New wire" } else { "Edit wire" };
        Some(
            card(p)
                .border_color(p.line_strong)
                .child(
                    v_flex()
                        .p_4()
                        .gap_3()
                        .child(self::heading(heading, p))
                        .child(line(first))
                        .child(line(second))
                        .children(wire.when.limits().map(|limits| div().text_xs().text_color(p.muted).child(limits)))
                        .child(stop),
                )
                .child(self.trial(moment, narrow, p, cx))
                .child(div().px_4().py_3().border_t_1().border_color(p.line).child(buttons))
                .into_any_element(),
        )
    }

    /// What the draft would have done so far, or what it still needs.
    fn trial(&self, moment: Millis, narrow: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let panel = v_flex().px_4().py_3().gap_2().border_t_1().border_color(p.line).bg(p.bg);
        let Some(draft) = &self.draft else { return panel };
        if let Some(problem) = draft.problem {
            return panel.child(div().text_sm().text_color(p.muted).child(problem));
        }
        let Some(found) = &draft.tried else {
            return panel.child(div().text_sm().text_color(p.muted).child("Trying it on past work"));
        };
        let state = self.state.read(cx);
        let view = cx.entity().downgrade();
        let times = match found.len() {
            0 => "Would not have fired".to_owned(),
            1 => "Would have fired once".to_owned(),
            2 => "Would have fired twice".to_owned(),
            count => format!("Would have fired {count} times"),
        };
        let trial = Wire { id: 0, on: true, ..draft.wire.clone() };
        let marks = self.marks(&trial, found, moment, p, cx);
        let shown = found.iter().rev().take(TRIED).map(|crossing| {
            let session = crossing.session.clone();
            let color = agent_color(state, &session, p);
            h_flex()
                .id(SharedString::from(format!("tried-{}", crossing.key)))
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .tab_index(0)
                .role(gpui_kit::Role::Button)
                .focus_visible(|row| row.bg(p.lifted))
                .hover(|row| row.bg(p.lifted))
                .tooltip(|window, cx| Tooltip::new("Open this agent").build(window, cx))
                .text_sm()
                .child(div().size(px(8.)).flex_none().rounded_full().border_1().border_color(color))
                .child(div().flex_1().min_w_0().truncate().child(crossing.what.clone()))
                .when(!narrow, |row| {
                    row.child(
                        div().max_w(px(180.)).truncate().text_xs().text_color(p.muted).child(title(state, &session)),
                    )
                })
                .child(
                    div()
                        .w(px(72.))
                        .flex_none()
                        .text_right()
                        .text_xs()
                        .text_color(p.muted)
                        .child(ago(crossing.at, moment)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.open_agent(&session, cx)))
        });
        let more = found.len().saturating_sub(TRIED);
        panel
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .child(div().text_sm().font_semibold().child(times))
                    .child(div().text_sm().text_color(p.muted).child(format!(
                        "in {} loaded calls of {} agents.",
                        self.tape.calls(),
                        self.tape.agents()
                    )))
                    .child(div().text_sm().text_color(p.muted).child(wires::verdict(found.len(), self.tape.agents()))),
            )
            .when(!found.is_empty(), |panel| {
                panel
                    .child(h_flex().h(px(28.)).w_full().child(self.line(&trial, marks, p, moment, &view)))
                    .child(v_flex().children(shown))
                    .when(more > 0, |panel| {
                        panel.child(div().px_2().text_xs().text_color(p.muted).child(format!("{more} older")))
                    })
            })
    }

    fn entry(&self, entry: &Entry, moment: Millis, narrow: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let crossing = &entry.crossing;
        let state = self.state.read(cx);
        let open = self.picked.as_deref() == Some(&*crossing.key);
        let color = agent_color(state, &crossing.session, p);
        let name = title(state, &crossing.session);
        let live = state.store.session(&crossing.session).is_some_and(|session| session.run.is_live());
        let key = crossing.key.clone();
        let row = h_flex()
            .id(SharedString::from(format!("crossing-{key}")))
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .cursor_pointer()
            .tab_index(0)
            .role(gpui_kit::Role::Button)
            .aria_label(format!("{name}: {}", crossing.what))
            .focus_visible(|row| row.bg(p.lifted))
            .hover(|row| row.bg(p.lifted))
            .child(div().w(px(4.)).h(px(32.)).flex_none().rounded(px(2.)).bg(color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .when(!entry.seen, |text| text.font_semibold())
                            .when(entry.outcome.is_some(), |text| text.text_color(p.muted))
                            .child(crossing.what.clone()),
                    )
                    .child(div().truncate().text_xs().text_color(p.muted).child(format!(
                        "{name} · {} · {}",
                        ago(crossing.at, moment),
                        entry.label
                    ))),
            )
            .children(entry.outcome.clone().filter(|_| !narrow || open).map(|outcome| {
                div()
                    .flex_none()
                    .max_w(px(220.))
                    .truncate()
                    .text_xs()
                    .text_color(if entry.stopped { p.coral } else { p.muted })
                    .child(outcome)
            }))
            .when(!entry.seen, |row| row.child(div().size(px(7.)).flex_none().rounded_full().bg(p.amber)))
            .child(
                Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .xsmall()
                    .text_color(p.faint),
            )
            .on_click(cx.listener({
                let key = key.clone();
                move |this, _, _, cx| this.pick(&key, cx)
            }));
        let body =
            open.then(|| {
                let act = |name: &'static str, label: &'static str| {
                    Button::new(SharedString::from(format!("{name}-{key}"))).small().label(label)
                };
                let known = self.wires.iter().any(|wire| wire.id == crossing.wire);
                let can_loosen = known && entry.outcome.is_none();
                let session = crossing.session.clone();
                let (send, stop, fine, loosen) = (key.clone(), key.clone(), key.clone(), key.clone());
                v_flex()
                    .px_3()
                    .pl(px(28.))
                    .pb_3()
                    .gap_2()
                    .children(crossing.detail.as_ref().map(|found| detail(&key, found, p, cx)))
                    .children(entry.message.clone().filter(|_| entry.outcome.is_none()).map(|message| {
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(p.line)
                            .text_sm()
                            .child(div().text_xs().text_color(p.muted).child("Suggested message"))
                            .child(message)
                    }))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .when(entry.message.is_some() && entry.outcome.is_none(), |row| {
                                row.child(
                                    act("send", "Send message")
                                        .primary()
                                        .on_click(cx.listener(move |this, _, _, cx| this.send(&send, cx))),
                                )
                            })
                            .when(live, |row| {
                                row.child(act("stop", "Stop agent").outline().on_click(
                                    cx.listener(move |this, _, window, cx| this.ask_to_stop(&stop, window, cx)),
                                ))
                            })
                            .child(
                                act("open", "Open")
                                    .outline()
                                    .tooltip("Show this agent in the chat")
                                    .on_click(cx.listener(move |this, _, _, cx| this.open_agent(&session, cx))),
                            )
                            .when(entry.outcome.is_none(), |row| {
                                row.child(act("fine", "Fine this time").ghost().on_click(
                                    cx.listener(move |this, _, _, cx| this.settle(&fine, "Fine this time", cx)),
                                ))
                            })
                            .when(can_loosen, |row| {
                                row.child(
                                    act("loosen", "Loosen the wire")
                                        .ghost()
                                        .tooltip(match crossing.about {
                                            wires::About::Path => "Let this file through from now on",
                                            wires::About::Command => "Let this command through from now on",
                                            wires::About::Host => "Allow this host from now on",
                                            wires::About::Total => "Raise the limit",
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| this.loosen(&loosen, cx))),
                                )
                            }),
                    )
            });
        v_flex().w_full().when(open, |entry| entry.bg(p.raised)).child(row).children(body).into_any_element()
    }

    fn crossings(&self, moment: Millis, narrow: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let shown: Vec<&Entry> = self.log.iter().filter(|entry| entry.crossing.at <= moment).collect();
        let new = shown.iter().filter(|entry| !entry.seen).count();
        let head = h_flex()
            .gap_2()
            .child(heading("Crossings", p))
            .when(!shown.is_empty(), |row| {
                row.child(div().text_xs().text_color(p.muted).child(shown.len().to_string()))
            })
            .child(div().flex_1())
            .when(new > 0, |row| {
                row.child(Button::new("all-seen").ghost().xsmall().label(format!("Mark {new} as seen")).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.log.iter_mut().for_each(|entry| entry.seen = true);
                        cx.notify();
                    }),
                ))
            });
        if shown.is_empty() {
            let text = "Nothing has crossed a wire since you opened the app. New crossings show here with the change or command.";
            return v_flex()
                .gap_2()
                .child(head)
                .child(div().text_sm().text_color(p.muted).child(text))
                .into_any_element();
        }
        let last = shown.len() - 1;
        let rows: Vec<AnyElement> = shown
            .into_iter()
            .enumerate()
            .map(|(ix, entry)| {
                div()
                    .when(ix < last, |row| row.border_b_1().border_color(p.line))
                    .child(self.entry(entry, moment, narrow, p, cx))
                    .into_any_element()
            })
            .collect();
        v_flex().gap_2().child(head).child(card(p).bg(p.bg).overflow_hidden().children(rows)).into_any_element()
    }

    fn ideas(
        &self,
        id: &'static str,
        text: &'static str,
        list: &[Starter],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if list.is_empty() {
            return None;
        }
        let rows = list.iter().enumerate().map(|(ix, starter)| {
            let (tried, added) = (starter.wire.clone(), starter.wire.clone());
            h_flex()
                .gap_3()
                .px_3()
                .py_2()
                .when(ix > 0, |row| row.border_t_1().border_color(p.line))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_sm().child(starter.wire.label()))
                        .child(div().text_xs().text_color(p.muted).child(starter.why.clone())),
                )
                .child(div().flex_none().text_xs().text_color(p.muted).child(match starter.times {
                    0 => "Not so far".to_owned(),
                    1 => "1 time".to_owned(),
                    times => format!("{times} times"),
                }))
                .child(
                    Button::new((id, ix))
                        .ghost()
                        .small()
                        .label("Look")
                        .tooltip("Try it on past work and change it")
                        .on_click(cx.listener(move |this, _, window, cx| this.edit(tried.clone(), true, window, cx))),
                )
                .child(
                    Button::new((id, ix + 100))
                        .outline()
                        .small()
                        .label("Watch it")
                        .on_click(cx.listener(move |this, _, _, cx| this.put(added.clone(), cx))),
                )
        });
        let rows: Vec<_> = rows.collect();
        Some(v_flex().gap_2().child(heading(text, p)).child(card(p).bg(p.bg).children(rows)).into_any_element())
    }

    fn empty(&self, p: Palette) -> impl IntoElement {
        card(p)
            .p_4()
            .gap_1()
            .child(div().text_sm().font_semibold().child("No wires yet"))
            .child(div().text_sm().text_color(p.muted).child(
                "Pick a line below or write your own. Each one is first played over the work your agents already did, so you see whether it would speak up too often. Nothing is stopped or sent unless you say so.",
            ))
    }
}

fn detail(key: &str, found: &Detail, p: Palette, cx: &App) -> Stateful<Div> {
    let box_of = |id: String| {
        mono(cx)
            .id(SharedString::from(id))
            .max_h(px(220.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(p.line)
            .bg(p.bg)
            .py_1()
    };
    match found {
        Detail::Command(command) => box_of(format!("command-{key}")).px_3().child(command.to_string()),
        Detail::Diff(diff) => box_of(format!("diff-{key}")).children(diff.lines().map(|line| {
            let tint = match line.as_bytes().first() {
                Some(b'+') => Some(p.added),
                Some(b'-') => Some(p.removed),
                _ => None,
            };
            div().px_3().min_h(px(17.)).when_some(tint, |row, tint| row.bg(tint)).child(line.to_owned())
        })),
    }
}

impl Render for Tripwires {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.drawn = true;
        let moves = Self::moves(cx);
        // A wire swings when the user first sees it, not when it was crossed behind a closed panel.
        self.plucked
            .retain(|_, (seen, _)| moves && seen.get_or_insert_with(Instant::now).elapsed().as_secs_f32() < SWING);
        if !self.plucked.is_empty() {
            window.request_animation_frame();
        }
        let (moment, live) = (self.state.read(cx).moment().min(now()), self.state.read(cx).is_live());
        let narrow = window.viewport_size().width < px(1_100.);
        let body = v_flex()
            .w_full()
            .max_w(px(980.))
            .mx_auto()
            .p_5()
            .gap_5()
            .child(self.title_row(p, cx))
            .children(self.trouble.clone().map(|text| div().text_sm().text_color(p.coral).child(text)))
            .when(!live, |body| {
                let at = words::duration(now() - moment);
                body.child(
                    div()
                        .text_sm()
                        .text_color(p.amber)
                        .child(format!("You are looking at {at} ago. Wires still watch what happens now.")),
                )
            })
            .map(|body| match self.wires.is_empty() {
                true if self.draft.is_none() => body.child(self.empty(p)),
                true => body,
                false => body.child(self.strip(moment, narrow, p, cx)),
            })
            .children(self.editor(moment, narrow, p, cx))
            .when(!self.wires.is_empty(), |body| body.child(self.crossings(moment, narrow, p, cx)))
            .children(self.ideas("found", "From what your agents did", &self.starters, p, cx))
            .children(self.ideas("common", "Lines that suit most projects", &self.presets, p, cx));
        div()
            .id("tripwires")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .bg(Palette::sheer(p.bg, cx))
            .text_color(p.text)
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.draft.take().is_some() {
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .child(body)
    }
}
