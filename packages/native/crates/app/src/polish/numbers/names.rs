//! Text cut where it still makes sense, with all of it on hover when something was cut.

use std::cell::Cell;
use std::rc::Rc;

use banyan_client::shorten::shorten;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Div, Element, ElementId, Empty, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, ShapedLine, SharedString, Style, TextStyle, Window, px, size,
};

use crate::polish::Switch;

pub const SWITCH: Switch = Switch {
    id: "numbers-names",
    label: "Long names cut well",
    hint: "Names end at a whole word and paths keep the file name. Rest the pointer on a cut name to read all of it.",
};

/// One line of text in `frame`. `id` has to be unique inside the parent.
pub fn fitted(frame: Div, id: impl Into<ElementId>, text: SharedString, cx: &App) -> AnyElement {
    if !SWITCH.on(cx) {
        return frame.truncate().child(text).into_any_element();
    }
    let cut = Rc::new(Cell::new(false));
    let (known, full) = (cut.clone(), text.clone());
    frame
        .id(id)
        .overflow_hidden()
        .whitespace_nowrap()
        // Whether the name was cut is only known once it is laid out, so an uncut one gets an empty tooltip.
        .tooltip(move |window, cx| {
            if !known.get() {
                return cx.new(|_| Empty).into();
            }
            Tooltip::new(full.clone()).max_w(px(420.)).whitespace_normal().build(window, cx)
        })
        .child(Line::new(text, cut))
        .into_any_element()
}

/// The same line without a tooltip, for text that already is one.
pub fn line(text: SharedString, cx: &App) -> AnyElement {
    if !SWITCH.on(cx) {
        return text.into_any_element();
    }
    Line::new(text, Rc::default()).into_any_element()
}

struct Line {
    text: SharedString,
    cut: Rc<Cell<bool>>,
}

/// How the text is drawn, read while its parents' styles apply.
struct Look {
    style: TextStyle,
    size: Pixels,
    height: Pixels,
}

/// The last fit. Measuring a dozen candidates on every frame of a moving tree would add up.
struct Fit {
    text: SharedString,
    style: TextStyle,
    size: Pixels,
    width: Pixels,
    line: ShapedLine,
    cut: bool,
}

impl Line {
    fn new(text: SharedString, cut: Rc<Cell<bool>>) -> Self {
        // One line is shaped as one line; a break inside it is not allowed.
        let text = if text.contains(['\n', '\r']) { text.replace(['\n', '\r'], " ").into() } else { text };
        Self { text, cut }
    }

    fn fit(&self, look: &Look, width: Pixels, window: &Window) -> Fit {
        let shape = |text: SharedString| {
            let run = look.style.to_run(text.len());
            window.text_system().shape_line(text, look.size, &[run], None)
        };
        // Layout rounds to whole pixels, so a name that fits may be a fraction wider than its box.
        let fits = |line: &ShapedLine| line.width() <= width + px(0.5);
        let whole = shape(self.text.clone());
        let short = if fits(&whole) {
            None
        } else {
            shorten(&self.text, |short| {
                short.len() < self.text.len() + '…'.len_utf8() && fits(&shape(short.to_owned().into()))
            })
        };
        Fit {
            text: self.text.clone(),
            style: look.style.clone(),
            size: look.size,
            width,
            cut: short.is_some(),
            line: short.map_or(whole, |short| shape(short.into())),
        }
    }
}

impl Element for Line {
    type RequestLayoutState = Look;
    type PrepaintState = ShapedLine;

    fn id(&self) -> Option<ElementId> {
        Some("line".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Look) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let height = window.pixel_snap(style.line_height.to_pixels(font_size.into(), window.rem_size()));
        let (text, run) = (self.text.clone(), style.to_run(self.text.len()));
        let layout = window.request_measured_layout(Style::default(), move |known, available, window, _| {
            let full =
                window.text_system().shape_line(text.clone(), font_size, std::slice::from_ref(&run), None).width();
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(room) => full.ceil().min(room),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => full.ceil(),
            });
            size(width, height)
        });
        (layout, Look { style, size: font_size, height })
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        look: &mut Look,
        window: &mut Window,
        _: &mut App,
    ) -> ShapedLine {
        let width = bounds.size.width;
        let known =
            |fit: &Fit| fit.text == self.text && fit.width == width && fit.size == look.size && fit.style == look.style;
        let (line, cut) = match id {
            Some(id) => window.with_element_state(id, |last: Option<Fit>, window| {
                let fit = last.filter(known).unwrap_or_else(|| self.fit(look, width, window));
                ((fit.line.clone(), fit.cut), fit)
            }),
            None => {
                let fit = self.fit(look, width, window);
                (fit.line, fit.cut)
            }
        };
        self.cut.set(cut);
        line
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        look: &mut Look,
        line: &mut ShapedLine,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = Some(bounds.size.width);
        if let Err(error) = line.paint(bounds.origin, look.height, look.style.text_align, width, window, cx) {
            tracing::warn!("could not draw a line of text: {error}");
        }
    }
}
