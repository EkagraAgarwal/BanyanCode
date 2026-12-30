//! One symbol in the file panel: what it looks like, who uses it, what it uses.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div, px};

use super::CodeMap;
use super::inspector::{CAP, InspRow, ROW};
use super::symbols::{Symbol, lines};
use crate::theme::Palette;
use crate::words;

impl CodeMap {
    /// Opens a symbol: its file is selected and the map shows only the links of this symbol.
    pub(super) fn open_symbol(&mut self, ix: u32, cx: &mut Context<Self>) {
        let Some(file) = self.symbols.get(ix).map(|symbol| symbol.file) else { return };
        self.select(Some(file), cx);
        self.symbol = Some(ix);
        self.list_symbols = true;
        self.compute_insp();
        self.recompute_steps();
        self.insp_scroll.scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
        self.fly_to(file, cx);
    }

    pub(super) fn symbol_header(&self, ix: u32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (Some(symbol), Some(graph)) = (self.symbols.get(ix), self.graph.as_ref()) else {
            return div().into_any_element();
        };
        let file = &graph.nodes[symbol.file as usize];
        let users = self.symbols.used_by(ix);
        let used = match (users.len(), self.insp_in.len()) {
            (0, _) => "Not used by other code that the map knows.".to_owned(),
            (_, 0) => "Used only inside this file.".to_owned(),
            (_, 1) => "Used in 1 other file.".to_owned(),
            (_, files) => format!("Used in {files} other files."),
        };
        let mono = cx.theme().mono_font_family.clone();
        let question = {
            let whole = super::paths::resolve(&file.path, &self.root);
            let path = super::paths::within(&whole, &self.state.read(cx).directory).unwrap_or(whole);
            format!("@{path} `{}` ", symbol.name)
        };
        let state = self.state.clone();
        v_flex()
            .gap_1()
            .p_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("map-symbol-back")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ArrowLeft)
                            .label(file.name.clone())
                            .tooltip("Back to the file")
                            .on_click(cx.listener(|this, _, _, cx| this.select(this.selected, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("map-insp-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("Close")
                            .accessibility_label("Close inspector")
                            .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
                    ),
            )
            .child(div().text_base().font_semibold().child(symbol.name.clone()))
            .child(div().text_xs().text_color(p.muted).child(format!(
                "{} \u{b7} {}",
                words::capital(&symbol.kind),
                lines(symbol.start, symbol.end)
            )))
            .children(symbol.signature.clone().map(|text| {
                div()
                    .id("map-symbol-signature")
                    .mt_1()
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .rounded(p.corners.small)
                    .bg(p.bg)
                    .font_family(mono)
                    .text_xs()
                    .child(text)
            }))
            .child(div().mt_1().text_xs().text_color(p.muted).child(used))
            .child(
                h_flex().child(
                    Button::new("map-symbol-ask")
                        .small()
                        .label("Ask about it")
                        .tooltip("Ask the agent about this symbol")
                        .on_click(move |_, _, cx| state.update(cx, |state, cx| state.ask_text(&question, cx))),
                ),
            )
            .into_any_element()
    }

    /// The lists under an open symbol.
    pub(super) fn symbol_rows(&self, ix: u32) -> Vec<InspRow> {
        let list = |title: &str, empty: &'static str, found: &[u32]| {
            let mut rows = vec![InspRow::Head(format!("{title} {}", found.len()))];
            if found.is_empty() {
                rows.push(InspRow::Empty(empty));
            }
            rows.extend(found.iter().take(CAP).map(|ix| InspRow::Symbol { ix: *ix, placed: true }));
            if found.len() > CAP {
                rows.push(InspRow::More(format!("and {} more", found.len() - CAP)));
            }
            rows
        };
        let mut rows = list("Used by", "Nothing that the map knows.", self.symbols.used_by(ix));
        rows.extend(list("Uses", "Nothing in this project.", self.symbols.uses(ix)));
        rows
    }

    /// A symbol in a list: its name, then its file when that differs, else how many use it.
    pub(super) fn symbol_row(&self, ix: u32, placed: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (Some(symbol), Some(graph)) = (self.symbols.get(ix), self.graph.as_ref()) else {
            return div().h(px(ROW)).into_any_element();
        };
        let file = &graph.nodes[symbol.file as usize];
        let users = self.symbols.used_by(ix).len();
        let aside: SharedString = match (placed, users) {
            (true, _) => file.name.clone().into(),
            (false, 0) => "".into(),
            (false, users) => users.to_string().into(),
        };
        let mono = cx.theme().mono_font_family.clone();
        Button::new(SharedString::from(format!("map-symbol-{}-{ix}", placed as u8)))
            .ghost()
            .small()
            .w_full()
            .h(px(ROW))
            .tooltip(tip(symbol, &file.path, users))
            .accessibility_label(format!("{}, {} in {}", symbol.name, symbol.kind, file.path))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(Icon::empty().path(mark(&symbol.kind)).xsmall().flex_none().text_color(p.faint))
                    .child(div().flex_1().min_w_0().truncate().font_family(mono).text_xs().child(symbol.name.clone()))
                    .child(div().max_w(px(110.)).flex_none().truncate().text_xs().text_color(p.faint).child(aside)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_symbol(ix, cx)))
            .into_any_element()
    }
}

fn tip(symbol: &Symbol, path: &str, users: usize) -> String {
    let used = match users {
        0 => "not used by other code".to_owned(),
        1 => "used in 1 place".to_owned(),
        users => format!("used in {users} places"),
    };
    format!("{} in {path}, line {}, {used}", words::capital(&symbol.kind), symbol.start)
}

/// The icon for a kind of symbol.
fn mark(kind: &str) -> &'static str {
    match kind {
        "function" | "method" => "icons/square-function.svg",
        "class" => "icons/box.svg",
        "type" => "icons/braces.svg",
        "test" => "icons/flask-conical.svg",
        "route" | "endpoint" => "icons/globe.svg",
        _ => "icons/variable.svg",
    }
}
