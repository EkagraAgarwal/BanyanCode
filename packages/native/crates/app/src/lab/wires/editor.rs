//! The lower half: one wire as a sentence with its message, or what the wires have sent.

use banyan_client::lab::wires::{Every, Fate, ROUNDS, SLOTS, Wire, tokens, unknown_slots};
use banyan_client::{Id, ModelRef};
use gpui_kit::component::input::{Input, Textarea};

use super::*;

type Act = fn(&mut Wires, u64, &mut Window, &mut Context<Wires>);

/// A choice in one of the sentence's menus.
type Choice = Box<dyn Fn(&mut Wires, &mut Window, &mut Context<Wires>)>;

fn item(label: impl Into<SharedString>, on: bool, view: &WeakEntity<Wires>, choice: Choice) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).checked(on).on_click(move |_, window, cx| {
        view.update(cx, |this, cx| choice(this, window, cx)).ok();
    })
}

fn chip(id: &'static str, label: impl Into<SharedString>) -> Button {
    Button::new(id).small().outline().label(label.into()).dropdown_caret(true).max_w(px(260.))
}

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

impl Wires {
    pub(super) fn typed_message(&mut self, cx: &mut Context<Self>) {
        let text = self.message.read(cx).value().to_string();
        let Some(wire) = self.selected.and_then(|id| self.book.wire_mut(id)) else { return };
        if wire.message != text {
            wire.message = text;
            self.changed(cx);
        }
    }

    pub(super) fn typed_detail(&mut self, cx: &mut Context<Self>) {
        let text = self.detail.read(cx).value().to_string();
        let Some(wire) = self.selected.and_then(|id| self.book.wire(id)) else { return };
        if wire.when.detail().is_some_and(|known| known != text) {
            let (id, when) = (wire.id, When::of(wire.when.kind(), text));
            self.book.set_when(&self.state.read(cx).store, id, when);
            self.changed(cx);
        }
    }

    fn edit(&mut self, id: u64, change: impl FnOnce(&mut Wire), cx: &mut Context<Self>) {
        if let Some(wire) = self.book.wire_mut(id) {
            change(wire);
            self.changed(cx);
        }
    }

    fn sessions(&self, cx: &App) -> Vec<(Id, SharedString)> {
        let store = &self.state.read(cx).store;
        let ids = self.slots.iter().filter_map(|slot| match slot {
            Slot::Session(id) => Some(id),
            Slot::New(_) => None,
        });
        ids.map(|id| (id.clone(), name(store, id).into())).collect()
    }

    /// How far a wire is, in a few words.
    fn progress(&self, wire: &Wire, looped: bool) -> String {
        if wire.held.is_some() {
            return "A message waits for you".into();
        }
        if wire.paused {
            return "Paused".into();
        }
        let rounds = match wire.every {
            Every::Once if wire.fired > 0 => return "Done. It fires once.".into(),
            Every::Once => "Fires once",
            Every::Rounds(_) if wire.spent() => return format!("Done after {} rounds", wire.fired),
            Every::Rounds(most) => {
                return format!("{}Round {} of {most}", if looped { "Loop. " } else { "" }, wire.fired + 1);
            }
            Every::Always => "Fires every time",
        };
        if wire.sources.len() > 1 {
            return format!("{} of {} are done", wire.done.len(), wire.sources.len());
        }
        rounds.into()
    }

    pub(super) fn editor(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(wire) = self.selected.and_then(|id| self.book.wire(id)).cloned() else {
            return self.desk(p, cx);
        };
        let id = wire.id;
        let looped = self.book.loops(&self.state.read(cx).store).contains(&id);
        let tint = self.tint(id, p);
        let button = |name: &'static str, tip: &'static str, sign: &str, act: Act, cx: &mut Context<Self>| {
            Button::new(name)
                .small()
                .ghost()
                .icon(icon(sign))
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| act(this, id, window, cx)))
        };
        let blocked = self.blocked(id, cx);
        let send = Button::new("wire-send")
            .small()
            .label(if wire.held.is_some() { "Send" } else { "Send now" })
            .disabled(blocked.is_some())
            .tooltip(blocked.unwrap_or(if wire.held.is_some() {
                "Send the message that waits (s)"
            } else {
                "Do not wait for the event"
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.send_wire(id, cx)));
        let bar = h_flex()
            .flex_none()
            .px_4()
            .pt_2()
            .gap_1()
            .child(div().size(px(8.)).flex_none().rounded_full().bg(tint).mr_1())
            .child(
                div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(self.progress(&wire, looped)),
            )
            .when(wire.held.is_some(), |bar| {
                bar.child(
                    Button::new("wire-discard")
                        .small()
                        .ghost()
                        .label("Discard")
                        .on_click(cx.listener(move |this, _, _, cx| this.discard(id, cx))),
                )
            })
            .child(if wire.held.is_some() { send.primary() } else { send })
            .when(wire.fired > 0, |bar| {
                bar.child(button(
                    "wire-rearm",
                    "Start over: wait for the event again",
                    "rotate-ccw",
                    |this, id, _, cx| {
                        this.withdraw(id, cx);
                        this.book.rearm(id, now());
                        this.changed(cx);
                    },
                    cx,
                ))
            })
            .child(button(
                "wire-pause",
                if wire.paused { "Go on" } else { "Pause" },
                if wire.paused { "play" } else { "pause" },
                |this, id, _, cx| this.edit(id, |wire| wire.paused = !wire.paused, cx),
                cx,
            ))
            .child(button(
                "wire-remove",
                "Remove this wire",
                "trash",
                |this, id, window, cx| this.remove(id, window, cx),
                cx,
            ))
            .child(button("wire-close", "Close", "x", |this, _, window, cx| this.select(None, window, cx), cx));
        v_flex()
            .size_full()
            .child(bar)
            .child(
                v_flex()
                    .id("wire-editor")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pt_2()
                    .pb_3()
                    .gap_3()
                    .child(self.sentence(&wire, looped, p, cx))
                    .child(self.words(&wire, p, cx)),
            )
            .into_any_element()
    }

    fn sentence(&self, wire: &Wire, looped: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let id = wire.id;
        let view = cx.entity().downgrade();
        let sessions = self.sessions(cx);
        let store = &self.state.read(cx).store;
        let word = |text: &'static str| div().flex_none().text_sm().text_color(p.muted).child(text);

        let (menu_view, known, sources, agents) = (view.clone(), sessions.clone(), wire.sources.clone(), wire.agents);
        let who =
            chip("wire-who", wire.subject(store)).tooltip("Who to wait for. Pick several to wait for all of them.");
        let who = who.dropdown_menu(move |mut menu, _, _| {
            for (session, label) in &known {
                let (on, session) = (sources.contains(session), session.clone());
                menu = menu.item(item(
                    label.clone(),
                    on,
                    &menu_view,
                    Box::new(move |this, _, cx| {
                        this.book.toggle_source(&this.state.read(cx).store, id, &session);
                        this.changed(cx);
                    }),
                ));
            }
            let toggle: Choice = Box::new(move |this, _, cx| this.edit(id, |wire| wire.agents = !wire.agents, cx));
            menu.separator().item(item("Also count their subagents", agents, &menu_view, toggle)).scrollable(true)
        });

        let (menu_view, kind) = (view.clone(), wire.when.kind());
        let event = chip("wire-event", When::ALL[kind]).dropdown_menu(move |menu, _, _| {
            When::ALL.into_iter().enumerate().fold(menu, |menu, (ix, label)| {
                let choice: Choice = Box::new(move |this, window, cx| {
                    this.book.set_when(&this.state.read(cx).store, id, When::of(ix, String::new()));
                    this.changed(cx);
                    this.select(Some(id), window, cx);
                });
                menu.item(item(label, ix == kind, &menu_view, choice).icon(icon(ICONS[ix])))
            })
        });

        let (menu_view, itself) = (view.clone(), wire.itself);
        let how = chip("wire-how", if itself { "send it by itself to" } else { "hold a message for" })
            .when(itself, |chip| chip.text_color(p.lime).border_color(p.lime))
            .dropdown_menu(move |menu, _, _| {
                let set = |on: bool| -> Choice { Box::new(move |this, _, cx| this.edit(id, |w| w.itself = on, cx)) };
                menu.item(item("Hold for me", !itself, &menu_view, set(false))).item(item(
                    "Send by itself",
                    itself,
                    &menu_view,
                    set(true),
                ))
            });

        let to = match &wire.target {
            Target::Session { id } => name(store, id),
            Target::New { directory, .. } => format!("a new session in {}", folder(directory)),
        };
        let (menu_view, target) = (view.clone(), wire.target.clone());
        let ends: Vec<(SharedString, Target)> = sessions
            .into_iter()
            .filter(|(session, _)| !wire.sources.contains(session))
            .map(|(session, label)| (label, Target::Session { id: session }))
            .chain(self.slots.iter().filter_map(|slot| match slot {
                Slot::New(directory) => Some((
                    format!("New session in {}", folder(directory)).into(),
                    Target::New { directory: directory.clone(), model: None },
                )),
                Slot::Session(_) => None,
            }))
            .collect();
        let whom = chip("wire-whom", to).dropdown_menu(move |mut menu, _, _| {
            for (label, end) in &ends {
                let (on, end) = (*end == target, end.clone());
                menu = menu.item(item(
                    label.clone(),
                    on,
                    &menu_view,
                    Box::new(move |this, _, cx| {
                        let end = end.clone();
                        this.edit(id, |wire| wire.target = end, cx);
                    }),
                ));
            }
            menu.scrollable(true)
        });

        let (menu_view, now_every) = (view.clone(), wire.every);
        let mut choices = vec![(Every::Once, "once".to_owned())];
        choices.extend([2, ROUNDS, 5, 10].map(|rounds| (Every::Rounds(rounds), format!("for {rounds} rounds"))));
        if !looped {
            choices.push((Every::Always, "every time".to_owned()));
        }
        let label = choices.iter().find(|(every, _)| *every == wire.every).map(|(_, label)| label.clone());
        let label = label.unwrap_or_else(|| "for some rounds".into());
        let often = chip("wire-often", label)
            .tooltip(if looped { "These wires form a loop, so it needs an end" } else { "How often it may fire" })
            .dropdown_menu(move |menu, _, _| {
                choices.iter().cloned().fold(menu, |menu, (every, label)| {
                    let choice: Choice = Box::new(move |this, _, cx| this.edit(id, |wire| wire.every = every, cx));
                    menu.item(item(label, every == now_every, &menu_view, choice))
                })
            });

        let (menu_view, most) = (view.clone(), wire.per_hour);
        let cap = chip("wire-cap", format!("at most {most} an hour")).dropdown_menu(move |menu, _, _| {
            [1, 3, 6, 12, 30].into_iter().fold(menu, |menu, count| {
                let choice: Choice = Box::new(move |this, _, cx| this.edit(id, |wire| wire.per_hour = count, cx));
                menu.item(item(format!("at most {count} an hour"), count == most, &menu_view, choice))
            })
        });

        let model = match &wire.target {
            Target::New { model, .. } => {
                let current = model.clone();
                let label = current
                    .as_ref()
                    .map(|model| store.model(model).map_or_else(|| model.label(), |known| known.name.clone()));
                let models: Vec<(SharedString, ModelRef)> = store
                    .models
                    .iter()
                    .filter(|model| model.enabled)
                    .map(|model| {
                        let end = ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: None };
                        (model.name.clone().into(), end)
                    })
                    .collect();
                let set = move |to: Option<ModelRef>| -> Choice {
                    Box::new(move |this, _, cx| {
                        let to = to.clone();
                        this.edit(
                            id,
                            |wire| {
                                if let Target::New { model, .. } = &mut wire.target {
                                    *model = to;
                                }
                            },
                            cx,
                        );
                    })
                };
                let menu_view = view.clone();
                Some(chip("wire-model", label.unwrap_or_else(|| "the usual model".into())).dropdown_menu(
                    move |menu, _, _| {
                        let first = item("The usual model", current.is_none(), &menu_view, set(None));
                        let menu = models.iter().fold(menu.item(first).separator(), |menu, (label, model)| {
                            let on = current.as_ref() == Some(model);
                            menu.item(item(label.clone(), on, &menu_view, set(Some(model.clone()))))
                        });
                        menu.scrollable(true)
                    },
                ))
            }
            Target::Session { .. } => None,
        };

        h_flex()
            .flex_wrap()
            .gap_x_2()
            .gap_y_2()
            .child(word("When"))
            .child(who)
            .child(event)
            .when(wire.when.detail().is_some(), |row| {
                row.child(
                    div().w(px(190.)).child(Input::new(&self.detail).small().aria_label("What the event must contain")),
                )
            })
            .child(how)
            .child(whom)
            .when_some(model, |row, model| row.child(word("with")).child(model))
            .child(often)
            .when(wire.every != Every::Once, |row| row.child(cap))
    }

    fn words(&self, wire: &Wire, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let heading = |text: SharedString| div().text_xs().text_color(p.muted).child(text);
        let view = cx.entity().downgrade();
        let slots = Button::new("wire-slot")
            .xsmall()
            .ghost()
            .label("Insert")
            .dropdown_caret(true)
            .tooltip("Words the wire fills in when it fires")
            .dropdown_menu(move |menu, _, _| {
                SLOTS.iter().fold(menu, |menu, (slot, about)| {
                    let choice: Choice = Box::new(move |this, window, cx| {
                        this.message.update(cx, |input, cx| input.insert(*slot, window, cx));
                        this.typed_message(cx);
                    });
                    menu.item(item(format!("{slot}   {about}"), false, &view, choice))
                })
            });
        let unknown = unknown_slots(&wire.message);
        let (text, size) = &self.preview;
        let title = match &wire.held {
            Some(held) => format!("{} This waits for you, about {size} tokens", held.why),
            None => format!("What it would send right now, about {size} tokens"),
        };
        let column = || v_flex().flex_1().min_w(px(220.)).gap_1();
        h_flex()
            .flex_wrap()
            .items_start()
            .gap_3()
            .child(
                column()
                    .child(h_flex().h(px(22.)).justify_between().child(heading("Message".into())).child(slots))
                    .child(
                        div()
                            .h(px(168.))
                            .child(Textarea::new(&self.message).h(px(168.)).aria_label("The message of this wire")),
                    )
                    .when(!unknown.is_empty(), |column| {
                        let text = format!("Nothing fills {}. It is sent as typed.", unknown.join(", "));
                        column.child(div().text_xs().text_color(p.amber).child(text))
                    }),
            )
            .child(
                column()
                    .child(h_flex().h(px(22.)).child(div().min_w_0().truncate().child(heading(title.into()))))
                    .child(
                        div()
                            .id("wire-preview")
                            .h(px(168.))
                            .overflow_y_scroll()
                            .px_3()
                            .py_2()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if wire.held.is_some() { p.amber } else { p.line })
                            .bg(p.raised)
                            .text_sm()
                            .child(text.clone()),
                    ),
            )
    }

    /// Without a wire picked: what waits, what went out, or how to begin.
    pub(super) fn desk(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.book.wires.is_empty() && self.book.log.is_empty() {
            return self.welcome(p, cx).into_any_element();
        }
        let held: Vec<AnyElement> = self
            .book
            .held()
            .map(|(wire, held)| {
                let id = wire.id;
                let to = match &wire.target {
                    Target::Session { id } => name(&self.state.read(cx).store, id),
                    Target::New { directory, .. } => format!("a new session in {}", folder(directory)),
                };
                h_flex()
                    .id(SharedString::from(format!("held-{id}")))
                    .px_4()
                    .py_2()
                    .gap_3()
                    .border_b_1()
                    .border_color(p.line)
                    .bg(p.lifted)
                    .cursor_pointer()
                    .hover(|row| row.bg(p.line))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(Some(id), window, cx)))
                    .child(div().w(px(3.)).h(px(30.)).flex_none().rounded_full().bg(p.amber))
                    .child(
                        v_flex().flex_1().min_w_0().child(div().text_sm().truncate().child(held.why.clone())).child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .truncate()
                                .child(format!("For {to}, about {} tokens", tokens(&held.text))),
                        ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("held-send-{id}")))
                            .small()
                            .primary()
                            .label("Send")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.send_wire(id, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let rows = self.book.log.iter().enumerate().map(|(ix, entry)| {
            let (sign, word, color) = match entry.fate {
                Fate::Held => ("pause", "Held", p.amber),
                Fate::Sent => ("send", "Sent", p.leaf),
                Fate::Discarded => ("x", "Discarded", p.faint),
                Fate::Stopped => ("circle-x", "Stopped", p.coral),
            };
            let wire = self.book.wire(entry.wire).map(|wire| wire.id);
            h_flex()
                .id(("wire-log", ix))
                .px_4()
                .py(px(6.))
                .gap_3()
                .when(wire.is_some(), |row| row.cursor_pointer().hover(|row| row.bg(p.lifted)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if wire.is_some() {
                        this.select(wire, window, cx);
                    }
                }))
                .child(icon(sign).xsmall().flex_none().text_color(color))
                .child(div().w(px(64.)).flex_none().text_xs().text_color(color).child(word))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().truncate().child(format!("{} to {}", entry.from, entry.to)))
                        .child(div().text_xs().text_color(p.muted).truncate().child(entry.why.clone())),
                )
                .child(div().flex_none().text_xs().text_color(p.faint).child(ago(entry.at)))
                .into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        let empty = rows.is_empty();
        let count = self.book.wires.len();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .child(div().flex_none().text_sm().font_semibold().child("Deliveries"))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.faint).child(format!(
                        "{count} {}. Arrows move, w starts a wire, n steps through them.",
                        if count == 1 { "wire" } else { "wires" }
                    ))),
            )
            .child(v_flex().id("wire-desk").flex_1().min_h_0().overflow_y_scroll().children(held).children(rows).when(
                empty,
                |desk| {
                    desk.child(
                        div()
                            .px_4()
                            .py_2()
                            .text_sm()
                            .text_color(p.muted)
                            .child("Nothing has gone out yet. Pick a wire to see what it would send."),
                    )
                },
            ))
            .into_any_element()
    }

    fn welcome(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards: Vec<AnyElement> = Template::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, template)| {
                let (label, about, sign, _) = template.words();
                h_flex()
                    .id(("wire-template", ix))
                    .flex_1()
                    .min_w(px(230.))
                    .items_start()
                    .gap_3()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.raised)
                    .cursor_pointer()
                    .hover(|card| card.bg(p.lifted).border_color(p.line_strong))
                    .on_click(cx.listener(move |this, _, _, cx| this.begin(template, cx)))
                    .child(icon(sign).small().flex_none().mt(px(2.)).text_color(p.muted))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(label))
                            .child(div().text_xs().text_color(p.muted).child(about)),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("wire-welcome")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().font_semibold().child("Connect two agents"))
                    .child(div().text_sm().text_color(p.muted).child(
                        "Drag from the right socket of one agent to another agent. The message waits for you unless you let the wire send by itself.",
                    )),
            )
            .child(h_flex().flex_wrap().gap_2().children(cards))
    }
}
