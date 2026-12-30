//! The map toolbar: a search field that is always there, the two toggles,
//! and the results that drop from the field while typing.

use gpui_kit::Focusable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Role, SharedString, Window, deferred, div, px};

use super::{CodeMap, FILE_HITS, Hit, LINK_KINDS, MAX_HITS, kind_label};
use crate::theme::Palette;
use crate::words;

impl CodeMap {
    /// Files, then symbols, matching the field, first hit highlighted. A quiet
    /// recompute (when a graph lands) only fills the list.
    pub(super) fn recompute_hits(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        let files = self.graph.as_ref().map_or_else(Vec::new, |graph| graph.search(query.trim(), MAX_HITS));
        let symbols = self.symbols.search(&query, MAX_HITS - files.len().min(FILE_HITS));
        let files = files.into_iter().take(MAX_HITS - symbols.len()).map(|file| Hit { file, symbol: None });
        let symbols =
            symbols.iter().filter_map(|ix| Some(Hit { file: self.symbols.get(*ix)?.file, symbol: Some(*ix) }));
        self.hits = files.chain(symbols).collect();
        self.hit_ix = 0;
        cx.notify();
    }

    /// On each keystroke: show the results and fly to the first match.
    pub(super) fn refreshed_hits(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        self.search_live = !query.trim().is_empty();
        self.recompute_hits(cx);
        self.show_hit(cx);
        cx.notify();
    }

    /// Steps the highlighted result round, flying to it as the arrows move.
    pub(super) fn move_hit(&mut self, by: i32, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let len = self.hits.len() as i32;
        self.hit_ix = (self.hit_ix as i32 + by).rem_euclid(len) as usize;
        self.show_hit(cx);
    }

    /// Selects the highlighted result and flies to it.
    fn show_hit(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(self.hit_ix).copied() else { return };
        match hit.symbol {
            Some(symbol) => self.open_symbol(symbol, cx),
            None => self.inspect_from(hit.file, hit.file, cx),
        }
        self.fly_to(hit.file, cx);
    }

    /// Enter: keep the highlighted file and put the results away.
    pub(super) fn confirm_hit(&mut self, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        self.search_live = false;
        self.show_hit(cx);
    }

    /// A result row was clicked: select it, fly to it, put the results away.
    fn pick_hit(&mut self, at: usize, cx: &mut Context<Self>) {
        self.hit_ix = at;
        self.search_live = false;
        self.show_hit(cx);
    }

    /// Escape in the field: clear the text, put the results away, back to the map.
    pub(super) fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.hits.clear();
        self.hit_ix = 0;
        self.search_live = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Ctrl+F or `/`: put the cursor in the field and show its results again.
    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.read(cx).focus_handle(cx).focus(window, cx);
        let query = self.search_input.read(cx).value().to_string();
        self.search_live = !query.trim().is_empty();
        if self.search_live {
            self.recompute_hits(cx);
        }
        cx.notify();
    }

    /// The Links button: whether faint lines show, and which kinds of links count.
    /// Counts are the links of each kind summed over every pair of files in the graph.
    fn links_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let lines_on = self.lines_on;
        let kinds_on = self.kinds_on;
        let on_count = kinds_on.iter().filter(|enabled| **enabled).count();
        let totals = self.graph.as_ref().map_or([0; 4], |graph| graph.kind_totals);
        Button::new("map-links")
            .ghost()
            .small()
            .label(links_label(kinds_on))
            .selected(lines_on || on_count < 4)
            .dropdown_caret(true)
            .tooltip("Show lines, and choose which kinds of links count")
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                let lines_view = view.clone();
                menu = menu.item(PopupMenuItem::new("Show lines").checked(lines_on).on_click(move |_, _, cx| {
                    lines_view
                        .update(cx, |this, cx| {
                            this.lines_on = !this.lines_on;
                            this.sel_gen += 1;
                            cx.notify();
                        })
                        .ok();
                }));
                menu = menu.separator();
                for (at, kind) in LINK_KINDS.iter().enumerate() {
                    let on = kinds_on[at];
                    let item_view = view.clone();
                    let label = format!("{}  {}", kind_label(*kind), grouped(totals[at]));
                    menu = menu.item(PopupMenuItem::new(label).checked(on).on_click(move |_, _, cx| {
                        item_view.update(cx, |this, cx| this.set_kind(*kind, !on, cx)).ok();
                    }));
                }
                menu
            })
    }

    /// The field, its results, and the break, links and views buttons, in one row.
    pub(super) fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Solid behind both parts, so blocks never show through the words.
        let field = div()
            .relative()
            .w(px(240.))
            .rounded(p.corners.normal)
            .bg(p.bg)
            .child(
                Input::new(&self.search_input)
                    .small()
                    .cleanable(false)
                    .prefix(Icon::new(IconName::Search).small().text_color(p.faint)),
            )
            .when(self.search_live, |field| field.child(deferred(self.results(p, cx))));
        h_flex().flex_wrap().items_start().gap_1().child(field).child(
            h_flex()
                .gap_1()
                .rounded(p.corners.normal)
                .bg(p.bg)
                .child(
                    Button::new("map-break")
                        .ghost()
                        .small()
                        .label("What can break")
                        .selected(self.break_on)
                        .tooltip("Mark changed files and everything that depends on them")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_break(cx))),
                )
                .child(self.links_button(cx))
                .child(self.views_button(cx)),
        )
    }

    /// The matches under the field, the highlighted one lit.
    fn results(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let graph = self.graph.clone();
        let query = self.search_input.read(cx).value().to_string();
        let mut rows = v_flex().p_1().gap_0p5();
        if self.hits.is_empty() {
            rows = rows.child(
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(p.muted)
                    .child(format!("Nothing matches \u{201c}{}\u{201d}.", query.trim())),
            );
        }
        for (at, hit) in self.hits.iter().enumerate() {
            let file = graph.as_ref().and_then(|graph| graph.nodes.get(hit.file as usize));
            let path = file.map_or_else(String::new, |node| node.path.clone());
            let symbol = hit.symbol.and_then(|ix| self.symbols.get(ix));
            let (name, place) = match symbol {
                Some(symbol) => (symbol.name.clone(), format!("{} in {path}", words::capital(&symbol.kind))),
                None => (file.map(|node| node.name.clone()).unwrap_or_default().into(), path),
            };
            let active = at == self.hit_ix;
            let label = if place.is_empty() { name.clone() } else { SharedString::from(format!("{name}, {place}")) };
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("map-hit-{at}")))
                    .role(Role::ListBoxOption)
                    .aria_label(label)
                    .aria_selected(active)
                    .px_2()
                    .py_1()
                    .rounded(p.corners.small)
                    .cursor_pointer()
                    .when(active, |row| row.bg(p.lifted))
                    .child(div().text_sm().font_semibold().truncate().child(name))
                    .child(div().text_xs().text_color(p.faint).truncate().child(place))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.hit_ix != at {
                            this.hit_ix = at;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_hit(at, cx))),
            );
        }
        let room = f32::from(self.bounds.get().size.height);
        div()
            .id("map-results")
            .occlude()
            .absolute()
            .left_0()
            .right_0()
            .top_full()
            .mt_1()
            .max_h(px((room - 56.0).max(120.0)))
            .overflow_y_scroll()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(rows)
    }
}

/// The Links button words for the kinds that are on: all of them plain, one named, the rest counted.
fn links_label(on: [bool; 4]) -> String {
    let count = on.iter().filter(|enabled| **enabled).count();
    match count {
        0 => "Links: none".to_string(),
        4 => "Links".to_string(),
        1 => {
            let kind =
                LINK_KINDS.into_iter().zip(on).find(|(_, enabled)| *enabled).map_or(LINK_KINDS[0], |(kind, _)| kind);
            format!("Links: {}", kind_label(kind))
        }
        _ => format!("Links: {count} kinds"),
    }
}

/// A count with a comma every three digits, as the menu shows them.
fn grouped(count: u32) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_label_names_what_is_on() {
        assert_eq!(links_label([true; 4]), "Links");
        assert_eq!(links_label([true, false, false, false]), "Links: Imports");
        assert_eq!(links_label([false, true, false, false]), "Links: Calls");
        assert_eq!(links_label([false, false, false, true]), "Links: Types and other uses");
        assert_eq!(links_label([true, true, false, false]), "Links: 2 kinds");
        assert_eq!(links_label([true, true, true, false]), "Links: 3 kinds");
        assert_eq!(links_label([false; 4]), "Links: none");
    }

    #[test]
    fn counts_group_by_three() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(42), "42");
        assert_eq!(grouped(620), "620");
        assert_eq!(grouped(4_210), "4,210");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
