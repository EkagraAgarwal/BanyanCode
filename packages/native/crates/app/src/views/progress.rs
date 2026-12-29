//! A thin bar for work already in flight: the sessions list loading and a
//! transcript on its way. It moves only while shown, and stands still
//! (a fixed partial fill) when motion is off.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnimationExt as _, AnyElement, App, div, px, relative};

use crate::settings::Settings;
use crate::theme::Palette;

/// How much of the track the fill covers while it travels.
const FILL: f32 = 0.35;

/// Where the fill sits for one animation step: its left edge and width as
/// shares of the track. The fill sweeps across and back, so the repeat
/// never jumps.
pub fn sweep(delta: f32) -> (f32, f32) {
    let step = delta.clamp(0.0, 1.0);
    let there = if step < 0.5 { step * 2.0 } else { (1.0 - step) * 2.0 };
    (there * (1.0 - FILL), FILL)
}

/// The bar itself. `id` keeps two bars on screen animating apart.
pub fn bar(p: Palette, id: &'static str, cx: &App) -> AnyElement {
    let fill = div().absolute().top_0().h_full().bg(p.lime);
    let fill = if Settings::get(cx).effects.motion {
        let (start, width) = sweep(0.25);
        fill.left(relative(start))
            .w(relative(width))
            .with_animation(id, Animation::new(Duration::from_millis(1400)).repeat(), |this, delta| {
                let (start, width) = sweep(delta);
                this.left(relative(start)).w(relative(width))
            })
            .into_any_element()
    } else {
        // Still: a fixed partial fill, so loading reads the same with motion off.
        fill.left(relative(0.32)).w(relative(FILL)).into_any_element()
    };
    div().relative().w_full().h(px(3.0)).bg(p.line_strong).child(fill).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::sweep;

    #[test]
    fn the_fill_sweeps_across_and_back_inside_the_track() {
        assert_eq!(sweep(0.0), (0.0, 0.35));
        assert_eq!(sweep(0.5), (0.65, 0.35));
        assert_eq!(sweep(1.0), (0.0, 0.35));
        for step in [0.1, 0.25, 0.4, 0.6, 0.75, 0.9] {
            let (start, width) = sweep(step);
            assert!(start >= 0.0 && start + width <= 1.0, "{step}: {start} + {width}");
        }
        assert_eq!(sweep(-1.0), sweep(0.0));
        assert_eq!(sweep(2.0), sweep(1.0));
    }
}
