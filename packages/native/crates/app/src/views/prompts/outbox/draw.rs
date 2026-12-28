//! How the list looks.

use std::sync::Arc;

use banyan_client::InboxItem;
use banyan_client::api::Delivery;
use banyan_client::prompts::Size;
use banyan_client::prompts::outbox::{self as logic, Item, Place};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, Window, div, px};

use super::super::kit;
use super::{Loaded, View};
use crate::theme::Palette;

/// Enough of a prompt for the three lines a card shows.
const PREVIEW: usize = 420;

#[derive(Clone)]
struct Dragged {
    id: u64,
    text: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        div()
            .max_w(px(280.))
            .px_2()
            .py_1()
            .rounded(px(6.))
            .border_1()
            .border_color(p.lime)
            .bg(p.raised)
            .text_sm()
            .text_color(p.text)
            .truncate()
            .child(self.text.clone())
    }
}

fn clipped(text: &str) -> String {
    match text.char_indices().nth(PREVIEW) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

impl View {
    fn card(&self, ix: usize, place: Option<usize>, item: &Item, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = item.id;
        let locked = self.sending.is_some();
        let editing = self.editing.as_ref().filter(|editing| editing.id == id);
        let last = ix + 1 == self.list.items().len();
        let dragged = Dragged { id, text: item.text.chars().take(60).collect::<String>().replace('\n', " ").into() };
        let mark = div()
            .id(("grip", id as usize))
            .flex_none()
            .w(px(18.))
            .cursor_grab()
            .text_sm()
            .text_color(if place == Some(1) { p.lime } else { p.faint })
            .hover(|mark| mark.text_color(p.text))
            .tooltip(|window, cx| Tooltip::new("Drag to move").build(window, cx))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .child(match place {
                Some(place) => place.to_string().into_any_element(),
                None => Icon::new(IconName::Pause).xsmall().mt(px(3.)).into_any_element(),
            });
        let icon = |name: &'static str, icon: IconName, tip: &'static str| {
            Button::new((name, id as usize)).ghost().xsmall().icon(icon).tooltip(tip).disabled(locked)
        };
        let body = match editing {
            Some(editing) => div()
                .flex_1()
                .min_w_0()
                .h(px(132.))
                .child(Textarea::new(&editing.input).h_full().aria_label("Prompt"))
                .into_any_element(),
            None => div()
                .id(("prompt", id as usize))
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(if item.held { p.muted } else { p.text })
                .when(!locked, |text| {
                    text.cursor_text().on_click(cx.listener(move |this, _, window, cx| this.edit(id, window, cx)))
                })
                .line_clamp(3)
                .child(clipped(&item.text))
                .into_any_element(),
        };
        let actions = h_flex()
            .flex_wrap()
            .pl(px(24.))
            .gap(px(2.))
            .child(div().flex_1().min_w(px(60.)).truncate().text_xs().text_color(p.muted).child(if item.held {
                "Held back".to_owned()
            } else {
                Size::of(&item.text).label()
            }))
            .child(icon("up", IconName::ArrowUp, "Move up").disabled(locked || ix == 0).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.list.step(id, false);
                    this.save(cx);
                },
            )))
            .child(icon("down", IconName::ArrowDown, "Move down").disabled(locked || last).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.list.step(id, true);
                    this.save(cx);
                },
            )))
            .child(icon("copy", IconName::Copy, "Duplicate").on_click(cx.listener(move |this, _, _, cx| {
                this.list.duplicate(id);
                this.save(cx);
            })))
            .child({
                let held = item.held;
                let (name, tip) = if held {
                    (IconName::Play, "Stop holding it back")
                } else {
                    (IconName::Pause, "Hold it back: it stays here when the others are sent")
                };
                icon("hold", name, tip).on_click(cx.listener(move |this, _, _, cx| {
                    this.list.hold(id, !held);
                    this.save(cx);
                }))
            })
            .child(
                icon("remove", IconName::Close, "Remove")
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
            )
            .child(
                Button::new(("edit", id as usize))
                    .ghost()
                    .xsmall()
                    .label(if editing.is_some() { "Done" } else { "Edit" })
                    .disabled(locked)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.editing.as_ref().is_some_and(|editing| editing.id == id) {
                            this.close_editor();
                            return this.save(cx);
                        }
                        this.edit(id, window, cx);
                    })),
            );
        kit::card(p)
            .drag_over::<Dragged>(move |card, _, _, _| card.border_color(p.lime))
            .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                this.list.take_place(dragged.id, id);
                this.save(cx);
            }))
            .child(h_flex().items_start().gap(px(6.)).child(mark).child(body))
            .child(actions)
            .into_any_element()
    }

    fn server_card(&self, ix: usize, item: &InboxItem, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (session, id) = (item.session.clone(), item.id.clone());
        let steered = item.delivery != "queue";
        let files = item.payload.get("files").and_then(|files| files.as_array()).map_or(0, Vec::len);
        let text: Arc<str> = item.text().into();
        let press = |name: &'static str, label: &'static str, tip: &'static str| {
            Button::new((name, ix)).ghost().xsmall().label(label).tooltip(tip)
        };
        let targets = || (session.clone(), id.clone());
        kit::card(p)
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .when(steered, |row| row.child(kit::tag("Goes next", p.lime, p)))
                    .child(div().flex_1().min_w_0().text_sm().line_clamp(2).child(clipped(&text))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(2.))
                    .when(!steered, |row| {
                        let (session, id) = targets();
                        row.child(
                            press(
                                "steer",
                                "Send now instead",
                                "The agent reads it before its next step, ahead of the others",
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(api) = &this.state.read(cx).api else { return };
                                let request = api.set_delivery(&session, &id, Delivery::Steer);
                                this.on_server("send it now", cx, request, |_, _| {});
                            })),
                        )
                    })
                    .child({
                        let (session, id) = targets();
                        let tip = if files > 0 {
                            "Off the server and back into the list above. Its attached files are not kept."
                        } else {
                            "Off the server and back to the top of the list above"
                        };
                        press("back", "Take back", tip).on_click(cx.listener(move |this, _, _, cx| {
                            let Some(api) = &this.state.read(cx).api else { return };
                            let request = api.cancel_inbox(&session, &id);
                            let (key, text) = (this.key.clone(), text.clone());
                            this.on_server("take it back", cx, request, move |this, cx| {
                                this.change(&key, cx, move |list| {
                                    list.put(0, &text, false);
                                });
                            });
                        }))
                    })
                    .child({
                        let (session, id) = targets();
                        press("cancel", "Cancel", "Off the server, and not kept").on_click(cx.listener(
                            move |this, _, _, cx| {
                                let Some(api) = &this.state.read(cx).api else { return };
                                let request = api.cancel_inbox(&session, &id);
                                this.on_server("cancel it", cx, request, |_, _| {});
                            },
                        ))
                    }),
            )
            .into_any_element()
    }

    /// The buttons that send, and in words what each of them does now.
    fn sending(&self, place: Place, demo: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let ready = self.list.ready().count();
        let batch = self.list.batch(&state.store.commands);
        let count = batch.texts.len();
        let busy = self.sending.is_some();
        let label = match (count, batch.command.is_some()) {
            (1, false) => "Queue it on the server".to_owned(),
            (_, false) => format!("Queue all {count} on the server"),
            _ => format!("Queue the first {count} on the server"),
        };
        let mut words = vec![logic::about_sending(place).to_owned()];
        if demo {
            words.push("Queue: the demo has no server to keep prompts. In a real session it hands them over in this order and the agent gets one after the other.".into());
        } else if count > 0 {
            words.push(logic::about_queueing(count, place));
        }
        if let Some(name) = &batch.command {
            words.push(format!(
                "/{name} is a command. The server runs commands at once and cannot keep one waiting, so send it when its turn comes."
            ));
        }
        v_flex()
            .gap_1()
            .child(
                kit::bar()
                    .child(
                        Button::new("send-first")
                            .primary()
                            .small()
                            .label("Send the first")
                            .disabled(busy || ready == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.send_first(cx))),
                    )
                    .when(count > 0, |bar| {
                        bar.child(
                            Button::new("queue-all")
                                .outline()
                                .small()
                                .label(label)
                                .disabled(busy || demo || place.fresh || state.api.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.queue_all(cx))),
                        )
                    }),
            )
            .children(words.into_iter().map(|line| kit::small(line, p)))
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let demo = state.demo.is_some();
        let waits: Vec<InboxItem> = self.waits(state).into_iter().cloned().collect();
        let place = Place { fresh: state.shown().is_none(), live: self.live, waiting: waits.len() };
        let title = state.shown().and_then(|id| state.store.session(id)).and_then(|s| s.info.title.clone());
        let whose = match (title, place.fresh) {
            (Some(title), _) => format!("For \"{title}\""),
            (None, true) => "For the next new session in this folder".to_owned(),
            (None, false) => "For the open session".to_owned(),
        };
        let blank = self.desk.read(cx).text(cx).trim().is_empty();
        let ready = self.loaded == Loaded::Yes;
        let some = self.list.ready().next().is_some();

        let top = kit::bar()
            .child(
                Button::new("add-draft")
                    .outline()
                    .small()
                    .label("Add the draft")
                    .tooltip("Move the draft below into this list. Nothing is sent.")
                    .disabled(blank || !ready)
                    .on_click(cx.listener(|this, _, window, cx| this.add_draft(window, cx))),
            )
            .child(div().flex_1().min_w(px(80.)).truncate().text_xs().text_color(p.muted).child(whose));

        let calm = self.done.filter(|_| some && self.sending.is_none()).map(|run| {
            h_flex()
                .flex_wrap()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(p.lime)
                .bg(p.lifted)
                .child(div().flex_1().min_w(px(120.)).text_sm().child(logic::finished(run)))
                .child(
                    Button::new("send-after")
                        .primary()
                        .small()
                        .label("Send it")
                        .on_click(cx.listener(|this, _, _, cx| this.send_first(cx))),
                )
                .child(Button::new("not-now").ghost().small().label("Not now").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.done = None;
                        cx.notify();
                    },
                )))
        });

        let progress = self.sending.map(|(done, total)| {
            let text = if total == 1 { "Sending".to_owned() } else { format!("Queued {done} of {total}") };
            kit::small(text, p)
        });
        let note = self.note.as_ref().map(|(text, failed)| {
            div().text_sm().text_color(if *failed { p.coral } else { p.muted }).child(text.clone())
        });
        let gone = self.gone.as_ref().map(|gone| {
            let words: String = gone.item.text.chars().take(80).collect();
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(format!(
                    "{}: {}",
                    gone.what,
                    words.replace('\n', " ")
                )))
                .child(
                    Button::new("put-back")
                        .ghost()
                        .xsmall()
                        .label("Put it back")
                        .on_click(cx.listener(|this, _, _, cx| this.put_back(cx))),
                )
        });

        let mut place_of = 0;
        let items: Vec<(Option<usize>, Item)> = self
            .list
            .items()
            .iter()
            .map(|item| {
                let place = (!item.held).then(|| {
                    place_of += 1;
                    place_of
                });
                (place, item.clone())
            })
            .collect();
        let cards: Vec<_> =
            items.iter().enumerate().map(|(ix, (place, item))| self.card(ix, *place, item, p, cx)).collect();
        let empty = match &self.loaded {
            Loaded::Reading => None,
            Loaded::Failed(error) => Some(
                kit::empty(format!("The list could not be read, so it was left as it is: {error}"), p)
                    .into_any_element(),
            ),
            Loaded::Yes if cards.is_empty() => Some(
                v_flex()
                    .py_4()
                    .gap_2()
                    .items_center()
                    .child(kit::empty(
                        "Nothing is lined up. Write the next prompt below and add it here. It waits until you send it.",
                        p,
                    ))
                    .when(demo, |page| {
                        page.child(Button::new("samples").outline().small().label("Add three examples").on_click(
                            cx.listener(|this, _, _, cx| {
                                for (text, held) in logic::SAMPLES {
                                    let end = this.list.items().len();
                                    this.list.put(end, text, held);
                                }
                                this.save(cx);
                            }),
                        ))
                    })
                    .into_any_element(),
            ),
            Loaded::Yes => None,
        };
        let sending = (ready && !cards.is_empty()).then(|| self.sending(place, demo, p, cx));
        let server = (!waits.is_empty() || (demo && !cards.is_empty())).then(|| {
            let cards: Vec<_> = waits.iter().enumerate().map(|(ix, item)| self.server_card(ix, item, p, cx)).collect();
            v_flex()
                .pt_2()
                .gap_2()
                .child(kit::heading("Waiting on the server"))
                .child(kit::small(
                    if demo && cards.is_empty() {
                        "Queued prompts show here in a real session. Each can be sent at once, taken back into the list or cancelled."
                    } else {
                        logic::about_waiting(place.live)
                    },
                    p,
                ))
                .children(cards)
        });
        kit::page("outbox")
            .pt_2()
            .child(top)
            .children(calm)
            .children(sending)
            .children(note)
            .children(progress)
            .children(gone)
            .children(cards)
            .children(empty)
            .children(server)
    }
}
