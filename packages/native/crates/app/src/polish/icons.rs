//! One icon set drawn in code.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use banyan_scene::icon::{Block, Icon, Light, Part};
use gpui_kit::component::h_flex;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, Div, Global, Hsla, Stateful, Window, canvas, div, fill, point, px, size};

use super::Switch;
use crate::paint::{lit, mix};
use crate::state::Stage;
use crate::theme::Palette;

const TABS: Switch = Switch {
    id: "tab-icons",
    label: "Icons on the stage tabs",
    hint: "A block icon beside each tab name. In a narrow window only the icons show.",
};

pub const SWITCHES: &[Switch] = &[TABS];

/// Below this the tab names no longer fit beside their icons, at the normal text size.
const TABS_NEED: f32 = 500.0;

/// A block icon in the colour of the text around it, so it follows hover and selection by itself.
#[derive(IntoElement)]
pub struct BlockIcon {
    icon: Icon,
    size: f32,
    color: bool,
}

impl BlockIcon {
    pub fn new(icon: Icon) -> Self {
        Self { icon, size: 16.0, color: false }
    }

    /// Shows the icon in its own colours instead of the text's.
    pub fn in_color(mut self, color: bool) -> Self {
        self.color = color;
        self
    }
}

impl RenderOnce for BlockIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = Palette::of(cx);
        canvas(|_, _, _| (), move |bounds, _, window, _| self.paint(bounds.origin, p, window))
            .size(px(self.size))
            .flex_none()
    }
}

impl BlockIcon {
    fn paint(&self, origin: gpui_kit::Point<gpui_kit::Pixels>, p: Palette, window: &mut Window) {
        let (scale, around) = (window.scale_factor(), window.text_style().color);
        // Whole screen pixels from here on, so no block is ever half a pixel wide.
        let whole = |at: gpui_kit::Pixels| (f32::from(at) * scale).round();
        let (left, top) = (whole(origin.x), whole(origin.y));
        let at = |device: f32| px(device / scale);
        for block in blocks(self.icon, (self.size * scale).round() as u32).iter() {
            let bounds = Bounds::new(
                point(at(left + block.x as f32), at(top + block.y as f32)),
                size(at(block.w as f32), at(block.h as f32)),
            );
            window.paint_quad(fill(bounds, tone(self.icon, block, self.color, around, &p)));
        }
    }
}

/// The shell repaints with every frame of the moving tree, so a picture is worked out once per size.
fn blocks(icon: Icon, size: u32) -> Rc<[Block]> {
    thread_local! {
        static KNOWN: RefCell<HashMap<(Icon, u32), Rc<[Block]>>> = RefCell::default();
    }
    KNOWN.with_borrow_mut(|known| known.entry((icon, size)).or_insert_with(|| icon.blocks(size).into()).clone())
}

fn tone(icon: Icon, block: &Block, in_color: bool, around: Hsla, p: &Palette) -> Hsla {
    let [body, mark, third] = icon.roles();
    let role = match block.part {
        Part::Body => body,
        Part::Mark => mark,
        Part::Third => third,
    };
    let base = match (role.filter(|_| in_color), block.part) {
        (Some(role), _) => p.role(role),
        // Halfway to the text colour keeps the parts apart, also on something switched off.
        (None, Part::Mark) => mix(around, p.text, 0.6),
        (None, _) => around,
    };
    match (block.light, p.dark) {
        (Light::Flat, _) => base,
        (Light::Lit, true) => lit(base, 1.3),
        (Light::Lit, false) => mix(base, p.bg, 0.35),
        (Light::Shade, true) => mix(base, p.bg, 0.42),
        (Light::Shade, false) => lit(base, 0.62),
    }
}

/// Whether the stage was too narrow for tab names when it was last laid out.
#[derive(Default)]
struct Narrow(bool);

impl Global for Narrow {}

/// Watches the width of the row the tabs sit in.
pub fn tab_room(cx: &App) -> Option<impl IntoElement + use<>> {
    TABS.on(cx).then(|| {
        canvas(
            |bounds, window, cx| {
                let need = TABS_NEED * f32::from(window.rem_size()) / 14.0;
                let narrow = f32::from(bounds.size.width) < need;
                if cx.default_global::<Narrow>().0 != narrow {
                    cx.set_global(Narrow(narrow));
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| (),
        )
        .absolute()
        .size_full()
    })
}

/// What a stage tab shows: its name, or with the switch on its icon as well.
pub fn tab(tab: Stateful<Div>, stage: Stage, label: &'static str, active: bool, cx: &App) -> Stateful<Div> {
    if !TABS.on(cx) {
        return tab.child(label);
    }
    let icon = match stage {
        Stage::Grove => Icon::Grove,
        Stage::Map => Icon::Map,
        Stage::Fleet => Icon::Agents,
        Stage::Review => Icon::Review,
        Stage::Terminal => Icon::Terminal,
    };
    let narrow = cx.try_global::<Narrow>().is_some_and(|narrow| narrow.0);
    tab.child(
        h_flex()
            .gap_1p5()
            .child(BlockIcon::new(icon).in_color(active))
            .when(!narrow, |face| face.child(div().whitespace_nowrap().child(label))),
    )
    .when(narrow, |tab| tab.tooltip(move |window, cx| Tooltip::new(label).build(window, cx)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::settings::Settings;
    use crate::theme::{contrast, effective};

    fn palettes() -> [Palette; 2] {
        [true, false].map(|dark| effective(&Settings::default(), "neutral", dark))
    }

    #[test]
    fn the_flat_part_of_every_icon_stands_out() {
        for p in palettes() {
            for icon in Icon::ALL {
                for color in [false, true] {
                    let blocks = icon.blocks(16);
                    let body = blocks.iter().find(|block| (block.part, block.light) == (Part::Body, Light::Flat));
                    let body = tone(icon, body.expect("every icon has a body"), color, p.muted, &p);
                    assert!(contrast(body, p.raised) >= 2.5, "{icon:?} dark {} in colour {color}", p.dark);
                }
            }
        }
    }

    /// Writes every icon at every size as one picture per mode, to judge the drawings by eye:
    /// `ICON_SHEET=/some/folder cargo test -p banyan-app icon_sheet -- --ignored`
    #[test]
    #[ignore = "writes pictures"]
    fn icon_sheet() -> std::io::Result<()> {
        let folder = std::env::var("ICON_SHEET").map_err(std::io::Error::other)?;
        const SIZES: [u32; 4] = [14, 16, 20, 32];
        const GAP: u32 = 8;
        let row = SIZES.iter().map(|size| size + GAP).sum::<u32>();
        let (width, height) = (GAP + row * 4 + GAP * 2, GAP + Icon::ALL.len() as u32 * (32 + GAP));
        for p in palettes() {
            let byte = |part: f32| (part * 255.0).round() as u8;
            let rgb = |color: Hsla| {
                let color = color.to_rgb();
                [byte(color.r), byte(color.g), byte(color.b)]
            };
            let mut pixels = vec![rgb(p.raised); (width * height) as usize];
            // At rest, under the mouse, selected, switched off.
            let looks = [(p.muted, false), (p.text, false), (p.text, true), (p.faint, false)];
            for (line, icon) in Icon::ALL.into_iter().enumerate() {
                for (column, (around, color)) in looks.into_iter().enumerate() {
                    let mut left = GAP + column as u32 * (row + GAP / 2);
                    for size in SIZES {
                        let top = GAP + line as u32 * (32 + GAP) + (32 - size) / 2;
                        for block in icon.blocks(size) {
                            let paint = rgb(tone(icon, &block, color, around, &p));
                            for y in top + block.y..top + block.y + block.h {
                                let from = (y * width + left + block.x) as usize;
                                pixels[from..from + block.w as usize].fill(paint);
                            }
                        }
                        left += size + GAP;
                    }
                }
            }
            let mut file = format!("P6 {width} {height} 255\n").into_bytes();
            file.extend(pixels.into_iter().flatten());
            let name = if p.dark { "icons-sheet-dark.ppm" } else { "icons-sheet-light.ppm" };
            std::fs::write(Path::new(&folder).join(name), file)?;
        }
        Ok(())
    }
}
