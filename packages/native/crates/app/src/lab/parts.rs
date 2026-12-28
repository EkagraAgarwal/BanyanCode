//! Small pieces of interface the lab views share.

use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Entity, Hsla, SharedString, div, px};

use super::library::{Library, Load, Town};
use crate::theme::Palette;

/// A solid card that floats over a scene. Give it a place with `absolute` and friends.
pub fn card(p: Palette) -> Div {
    v_flex().p_3().gap_2().rounded(px(10.)).border_1().border_color(p.line_strong).bg(p.raised).text_sm()
}

/// One line of text in the middle of an empty view.
pub fn message(p: Palette, text: impl Into<SharedString>) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .text_sm()
        .text_color(p.muted)
        .child(div().max_w(px(460.)).text_center().child(text.into()))
}

/// What to show instead of a view while its files are not there, or None once they are.
pub fn town_message(p: Palette, load: &Load<Town>, library: &Entity<Library>) -> Option<AnyElement> {
    let library = library.clone();
    let build = |label: &'static str| {
        Button::new("lab-build-town")
            .small()
            .label(label)
            .on_click(move |_, _, cx| library.update(cx, |library, cx| library.build_town(cx)))
    };
    Some(match load {
        Load::Ready(_) => return None,
        Load::Idle => message(p, "Waiting for the BanyanCode service.").into_any_element(),
        Load::Loading => message(p, "Reading the code map.").into_any_element(),
        Load::Empty => message(p, "This project has no code map yet. Building it reads every file once.")
            .child(build("Build the code map"))
            .into_any_element(),
        Load::Failed(reason) => {
            message(p, format!("Could not read the code map: {reason}")).child(build("Try again")).into_any_element()
        }
    })
}

/// The same for the git history.
pub fn history_message<T>(p: Palette, load: &Load<T>) -> Option<AnyElement> {
    let text = match load {
        Load::Ready(_) => return None,
        Load::Idle | Load::Loading => "Reading the git history.".to_owned(),
        Load::Empty => "This project has no commits yet.".to_owned(),
        Load::Failed(reason) => {
            format!("Could not read the git history from this machine: {reason}")
        }
    };
    Some(message(p, text).into_any_element())
}

/// A coloured square with its meaning.
pub fn legend(p: Palette, color: Hsla, text: impl Into<SharedString>) -> Div {
    h_flex()
        .gap_2()
        .text_xs()
        .text_color(p.muted)
        .child(div().size(px(9.)).flex_none().rounded(px(2.)).bg(color))
        .child(div().min_w_0().truncate().child(text.into()))
}

/// A label with its value at the other end of the line.
pub fn fact(p: Palette, name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    h_flex()
        .gap_3()
        .justify_between()
        .child(div().text_color(p.muted).child(name.into()))
        .child(div().min_w_0().truncate().font_medium().child(value.into()))
}
