//! The bonsai window: the session's tree in a small window that stays in sight while the user works elsewhere.

mod bonsai;
mod face;
mod watch;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window, div, px};

use self::face::Face;
use self::watch::{HEIGHT, STAYS_ON_TOP, WIDTH, Watch};
use super::parts::legend;
use super::{Kit, LabView};
use crate::theme::Palette;

pub const VIEW: LabView = LabView {
    id: "pip",
    name: "Bonsai window",
    about: "A small window with the tree and only what needs you, so you can work in another app and still see how it goes.",
    icon: "icons/picture-in-picture-2.svg",
    open: |kit, window, cx| cx.new(|cx| Page::new(kit, window, cx)).into(),
};

struct Page {
    watch: Entity<Watch>,
    preview: Entity<Face>,
    _subscriptions: Vec<Subscription>,
}

impl Page {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = cx.new(|cx| Watch::new(kit.state, window, cx));
        Self {
            preview: cx.new(|cx| Face::preview(watch.clone(), cx)),
            _subscriptions: vec![
                cx.observe(&watch, |_, _, cx| cx.notify()),
                cx.on_release(|page, cx| page.watch.update(cx, |watch, cx| watch.end(cx))),
            ],
            watch,
        }
    }

    fn follow(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let neediest = self.watch.read(cx).neediest;
        let choice =
            |id: &'static str, label: &'static str, value: bool| {
                Button::new(id).small().label(label).selected(neediest == value).on_click(
                    cx.listener(move |page, _, _, cx| page.watch.update(cx, |watch, cx| watch.follow(value, cx))),
                )
            };
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child("Which session it shows"))
            .child(h_flex().flex_wrap().gap_2().child(choice("pip-active", "The open session", false)).child(choice(
                "pip-neediest",
                "Whichever needs me most",
                true,
            )))
            .child(div().text_xs().text_color(p.muted).child(if neediest {
                "One that waits for you comes first, then one that works."
            } else {
                "Follows the session you open in BanyanCode."
            }))
    }

    fn hiding(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hides = self.watch.read(cx).hides;
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .justify_between()
                    .child(div().text_sm().font_medium().child("Hide it when nothing runs"))
                    .child(Switch::new("pip-hides").checked(hides).on_click(cx.listener(|page, on: &bool, _, cx| {
                        page.watch.update(cx, |watch, cx| watch.hide(*on, cx));
                    }))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child("It comes back when an agent starts. A result you have not seen keeps it open."),
            )
    }

    fn controls(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let watch = self.watch.read(cx);
        let (open, waiting) = (watch.is_open(), watch.is_waiting());
        let trouble = watch.trouble.clone();
        let label = if open { "Bring it to the front" } else { "Open the small window" };
        let marks = [
            (p.lime, "Works now"),
            (p.amber, "Waits for you"),
            (p.coral, "Failed"),
            (p.leaf, "Edit"),
            (p.sky, "Read"),
            (p.bark, "Command"),
        ];
        v_flex()
            .w(px(320.))
            .gap_5()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("pip-show")
                                    .primary()
                                    .small()
                                    .icon(Icon::empty().path("icons/picture-in-picture-2.svg"))
                                    .label(label)
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        page.watch.update(cx, |watch, cx| watch.show(window, cx));
                                    })),
                            )
                            .when(open || waiting, |row| {
                                row.child(Button::new("pip-shut").small().label("Close it").on_click(
                                    cx.listener(|page, _, _, cx| page.watch.update(cx, |watch, cx| watch.close(cx))),
                                ))
                            }),
                    )
                    .child(div().text_xs().text_color(p.muted).child(match (waiting, STAYS_ON_TOP) {
                        (true, _) => "Nothing runs now, so it is out of sight until an agent starts.",
                        (_, true) => "It stays above other windows, those of other apps too.",
                        (_, false) => {
                            "Here the window manager decides what stays on top. Right click the top of the small window to choose it."
                        }
                    }))
                    .children(trouble.map(|text| div().text_xs().text_color(p.coral).child(text))),
            )
            .child(self.follow(p, cx))
            .child(self.hiding(p, cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_medium().child("What the tree says"))
                    .child(div().text_xs().text_color(p.muted).child(
                        "The trunk is the lead agent and every limb is a helper. Each coloured cube is one step. Click one to open that agent.",
                    ))
                    .child(h_flex().flex_wrap().gap_x_3().gap_y_1().children(marks.map(|(color, text)| legend(p, color, text)))),
            )
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        div().size_full().overflow_y_scrollbar().child(
            h_flex()
                .flex_wrap()
                .justify_center()
                .items_start()
                .gap_10()
                .p_6()
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(WIDTH + 2.0))
                                .h(px(HEIGHT + 2.0))
                                .border_1()
                                .border_color(p.line_strong)
                                .child(self.preview.clone()),
                        )
                        .child(
                            div().text_xs().text_color(p.muted).child("Preview in its true size. The buttons work."),
                        ),
                )
                .child(self.controls(p, cx)),
        )
    }
}
