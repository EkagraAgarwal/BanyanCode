//! The head of a code block in running text: its language and a copy button, above the code and never over it.

use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::h_flex;
use gpui_kit::component::text::TextViewStyle;
use gpui_kit::prelude::*;
use gpui_kit::{SharedString, StyleRefinement, div, px};

use crate::theme::Palette;

/// Text with room for the head in its code blocks.
pub fn style(p: Palette) -> TextViewStyle {
    TextViewStyle::default()
        // The kit draws header cells in the hint colour, which reads as disabled.
        .table_head(StyleRefinement::default().text_color(p.text))
        .code_block(StyleRefinement::default().pt(px(34.)))
}

/// `at` is where the block starts in the text, which tells it from the others.
pub fn head(at: usize, lang: Option<SharedString>, code: SharedString, p: Palette) -> impl IntoElement + use<> {
    h_flex()
        .gap_1()
        .children(lang.filter(|lang| !lang.is_empty()).map(|lang| div().text_xs().text_color(p.faint).child(lang)))
        .child(Clipboard::new(("copy-code", at)).value(code))
}
