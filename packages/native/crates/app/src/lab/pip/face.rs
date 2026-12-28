//! What the small window shows. The lab page uses the same view as a preview, so both always agree.

use banyan_client::lab::pip::{Ask, Line, wish};
use banyan_client::{FormInfo, PermissionReply, PermissionRequest};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, Context, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ResizeEdge, Role, SharedString, Subscription, Window, WindowControlArea, canvas, div, px, size,
};
use serde_json::Value;

use super::bonsai::Bonsai;
use super::watch::{LEAST, STAYS_ON_TOP, Watch};
use crate::theme::Palette;

pub struct Face {
    watch: Entity<Watch>,
    bonsai: Entity<Bonsai>,
    floating: bool,
    resizing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Face {
    pub fn preview(watch: Entity<Watch>, cx: &mut Context<Self>) -> Self {
        Self {
            bonsai: cx.new(|cx| Bonsai::new(watch.clone(), cx)),
            floating: false,
            resizing: false,
            _subscriptions: vec![cx.observe(&watch, |_, _, cx| cx.notify())],
            watch,
        }
    }

    pub fn floating(watch: Entity<Watch>, main: AnyWindowHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut face = Self::preview(watch, cx);
        face.floating = true;
        let own = window.window_handle();
        face._subscriptions.push(cx.observe_window_bounds(window, |face, window, cx| {
            let bounds = window.bounds();
            face.watch.update(cx, |watch, _| watch.spot = Some(bounds));
        }));
        // The app quits with its last window, so this one must not outlive the main one.
        face._subscriptions.push(cx.on_window_closed(move |cx, id| {
            if id == main.window_id() {
                own.update(cx, |_, window, _| window.remove_window()).ok();
            }
        }));
        face
    }

    fn head(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let watch = self.watch.read(cx);
        let glance = &watch.glance;
        let dot = if glance.waiting > 0 {
            p.amber
        } else if glance.working > 0 {
            p.lime
        } else if glance.failed {
            p.coral
        } else {
            p.moss
        };
        let title: SharedString =
            if glance.root.is_some() { glance.title.clone() } else { "BanyanCode".to_owned() }.into();
        let root = glance.root.clone();
        let handle = h_flex()
            .id("pip-handle")
            .flex_1()
            .min_w_0()
            .h_full()
            .pl_3()
            .gap_2()
            .child(div().size(px(7.)).flex_none().rounded_full().bg(dot))
            .child(div().min_w_0().truncate().text_sm().font_medium().child(title))
            .when(self.floating, |handle| {
                handle
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .on_mouse_down(MouseButton::Right, |event, window, _| window.show_window_menu(event.position))
            });
        h_flex()
            .h(px(32.))
            .flex_none()
            .pr_1()
            .bg(p.raised)
            .border_b_1()
            .border_color(p.line)
            .child(handle)
            .child(
                Button::new("pip-open")
                    .ghost()
                    .xsmall()
                    .icon(Icon::empty().path("icons/external-link.svg"))
                    .tooltip("Open in BanyanCode")
                    .on_click(cx.listener(move |face, _, _, cx| {
                        let root = root.clone();
                        face.watch.update(cx, |watch, cx| watch.open_in_main(root, cx));
                    })),
            )
            .when(self.floating, |head| {
                head.child(
                    Button::new("pip-close")
                        .ghost()
                        .xsmall()
                        .icon(Icon::empty().path("icons/x.svg"))
                        .tooltip("Close this window")
                        .on_click(cx.listener(|face, _, _, cx| face.watch.update(cx, |watch, cx| watch.close(cx)))),
                )
            })
    }

    fn permission(&self, ask: &PermissionRequest, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sending = self.watch.read(cx).answering.as_ref() == Some(&ask.id);
        let command = ask.metadata.get("command").and_then(Value::as_str);
        let subject = command.map_or_else(|| ask.resources.join("\n"), str::to_owned);
        let button = |name: &'static str, label: &'static str, reply: PermissionReply| {
            let ask = ask.clone();
            Button::new(SharedString::from(format!("{}:{name}", ask.id)))
                .xsmall()
                .label(label)
                .disabled(sending)
                .on_click(cx.listener(move |face, _, _, cx| {
                    face.watch.update(cx, |watch, cx| watch.answer(&ask, reply, cx));
                }))
        };
        v_flex()
            .gap_1p5()
            .child(div().text_sm().font_medium().child(format!("Wants to {}", wish(&ask.action))))
            .when(!subject.is_empty(), |card| {
                // All of it can be read here, because allowing half a command would be a guess.
                card.child(
                    div()
                        .id("pip-subject")
                        .max_h(px(54.))
                        .overflow_y_scroll()
                        .px_1p5()
                        .py_1()
                        .rounded(px(5.))
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.line)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .child(subject),
                )
            })
            .child(
                h_flex()
                    .gap_1p5()
                    .child(button("once", "Allow once", PermissionReply::Once).primary())
                    .child(button("always", "Always", PermissionReply::Always))
                    .child(div().flex_1())
                    .child(button("reject", "Reject", PermissionReply::Reject).danger()),
            )
    }

    fn form(&self, form: &FormInfo, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let question = form
            .fields
            .iter()
            .find(|field| !field.hidden)
            .and_then(|field| field.title.clone())
            .unwrap_or_else(|| form.title.clone());
        let session = form.session.clone();
        v_flex().gap_1p5().child(div().text_sm().font_medium().line_clamp(3).child(question)).child(
            h_flex().child(
                Button::new(SharedString::from(format!("{}:open", form.id)))
                    .primary()
                    .xsmall()
                    .label("Open in BanyanCode")
                    .on_click(cx.listener(move |face, _, _, cx| {
                        let session = session.clone();
                        face.watch.update(cx, |watch, cx| watch.open_in_main(Some(session), cx));
                    })),
            ),
        )
    }

    /// The first thing that waits for the user. One at a time leaves room for the tree.
    fn ask(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let watch = self.watch.read(cx);
        let ask = watch.glance.asks.first()?.clone();
        let more = watch.glance.asks.len() + watch.glance.others - 1;
        let from: SharedString = banyan_client::lab::pip::title(&watch.state.read(cx).store, ask.session()).into();
        let trouble = watch.trouble.clone();
        let body = match &ask {
            Ask::Permission(ask) => self.permission(ask, p, cx).into_any_element(),
            Ask::Form(form) => self.form(form, cx).into_any_element(),
        };
        let card = v_flex()
            .p_2()
            .gap_1()
            .rounded(px(8.))
            .border_1()
            .border_color(p.amber)
            .bg(p.raised)
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().flex_1().min_w_0().truncate().child(from))
                    .when(more > 0, |row| row.child(div().flex_none().child(format!("{more} more")))),
            )
            .child(body)
            .children(trouble.map(|text| div().text_xs().text_color(p.coral).child(text)));
        Some(card.into_any_element())
    }

    /// A clickable line about something the user may not have seen.
    fn line(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let watch = self.watch.read(cx);
        let (session, dot, text, count, ended) = match (watch.news.lines.last(), &watch.glance.elsewhere) {
            (Some(Line { session, title, failed }), _) => {
                let (dot, word) = if *failed { (p.coral, "Failed") } else { (p.moss, "Done") };
                (session.clone(), dot, format!("{word}: {title}"), watch.news.lines.len() - 1, true)
            }
            (None, Some((session, title))) if watch.glance.asks.is_empty() => {
                (session.clone(), p.amber, format!("Needs you: {title}"), watch.glance.others - 1, false)
            }
            _ => return None,
        };
        let target = session.clone();
        let row = h_flex()
            .h(px(26.))
            .rounded(px(6.))
            .bg(p.raised)
            .child(
                h_flex()
                    .id("pip-line")
                    .role(Role::Button)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_2()
                    .gap_2()
                    .rounded(px(6.))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|row| row.bg(p.lifted))
                    .child(div().size(px(6.)).flex_none().rounded_full().bg(dot))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .when(count > 0, |row| row.child(div().text_color(p.muted).child(format!("{count} more"))))
                    .on_click(cx.listener(move |face, _, _, cx| {
                        let target = target.clone();
                        face.watch.update(cx, |watch, cx| watch.open_in_main(Some(target), cx));
                    })),
            )
            .when(ended, |row| {
                row.child(
                    Button::new("pip-seen")
                        .ghost()
                        .xsmall()
                        .icon(Icon::empty().path("icons/check.svg"))
                        .tooltip("I have seen this")
                        .on_click(cx.listener(move |face, _, _, cx| {
                            face.watch.update(cx, |watch, cx| watch.seen(&session, cx));
                        })),
                )
            });
        Some(row.into_any_element())
    }

    fn status(&self, p: Palette, brief: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let watch = self.watch.read(cx);
        let tone = if watch.glance.waiting > 0 { p.amber } else { p.text };
        v_flex()
            .child(div().truncate().text_sm().font_medium().text_color(tone).child(watch.glance.status()))
            .when(!brief && !watch.doing.is_empty(), |text| {
                text.child(div().truncate().text_xs().text_color(p.muted).child(watch.doing.clone()))
            })
    }

    /// A corner to pull. The kind of window that stays on top has no frame of its own to grab.
    fn grip(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (face, resizing) = (cx.entity(), self.resizing);
        div()
            .id("pip-grip")
            .absolute()
            .right_0()
            .bottom_0()
            .size(px(14.))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .child(
                div()
                    .absolute()
                    .right(px(3.))
                    .bottom(px(3.))
                    .size(px(6.))
                    .border_r_2()
                    .border_b_2()
                    .border_color(p.faint),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|face, _: &MouseDownEvent, window, cx| {
                    if STAYS_ON_TOP {
                        face.resizing = true;
                        return cx.notify();
                    }
                    window.start_window_resize(ResizeEdge::BottomRight);
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        if !resizing {
                            return;
                        }
                        window.on_mouse_event(|event: &MouseMoveEvent, _, window, _| {
                            let (width, height) = (event.position.x + px(4.), event.position.y + px(4.));
                            window.resize(size(width.max(px(LEAST.0)), height.max(px(LEAST.1))));
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            face.update(cx, |face, cx| {
                                face.resizing = false;
                                cx.notify();
                            });
                        });
                    },
                )
                .size_0(),
            )
    }
}

impl Render for Face {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let ask = self.ask(p, cx);
        let brief = ask.is_some();
        v_flex()
            .id("pip")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.bg)
            .text_color(p.text)
            .when(self.floating, |face| face.border_1().border_color(p.line_strong))
            .child(self.head(p, cx))
            .child(div().flex_1().min_h_0().child(self.bonsai.clone()))
            .child(
                v_flex()
                    .flex_none()
                    .px_2()
                    .pb_2()
                    .gap_1p5()
                    .child(div().px_1().child(self.status(p, brief, cx)))
                    .children(ask)
                    .children(self.line(p, cx)),
            )
            .when(self.floating, |face| face.child(self.grip(p, cx)))
    }
}
