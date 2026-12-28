//! How to read the tree and the code map: what each shape and colour stands for.
//!
//! The swatches use the same palette roles as the views, so the user's own colours stay right. The
//! statements follow `views/grove.rs`, `views/map` and the scene crate's tree. Change them together.

use std::collections::HashSet;

use banyan_client::{RunState, ToolKind};
use banyan_scene::math::{V2, v2};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Global, Hsla, Window, canvas, div, px};

use super::{Command, Piece, firsts, hints, host};
use crate::paint::{Shapes, lit, mix};
use crate::settings::Settings;
use crate::state::{AppState, Stage};
use crate::theme::Palette;

/// In `start_seen` while the legend is folded away.
const CLOSED: &str = "legend:closed";
const WIDTH: f32 = 272.0;
const SAMPLE: (f32, f32) = (46.0, 40.0);
/// The title bar and the row of views.
const ABOVE: f32 = 92.0;
/// What the map's own "What can break" counts take from the same corner.
const COUNTS: f32 = 146.0;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "How to read the tree and the map",
        about: "What each colour and shape stands for, beside the picture.",
        run: show,
    }],
    bar: Some(draw),
    ..Piece::new("legend", "Legend", "What the colours and shapes of the tree and the code map mean.")
});

/// The user opened the legend by hand, so it shows even where it covers much of a small view.
#[derive(Default)]
struct Asked(bool);

impl Global for Asked {}

fn show(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    if lines(state.read(cx).stage).is_none() {
        state.update(cx, |state, cx| state.show(Stage::Grove, cx));
    }
    unfold(cx);
}

fn unfold(cx: &mut App) {
    if hints::showing(cx) {
        hints::dismiss(cx);
    }
    cx.set_global(Asked(true));
    Settings::change(cx, |s| {
        s.start_seen.remove(CLOSED);
    });
    host::refresh(cx);
}

fn close(cx: &mut App) {
    cx.set_global(Asked(false));
    Settings::change(cx, |s| {
        s.start_seen.insert(CLOSED.to_owned());
    });
}

/// One cube of a sample: its place in the grid and its colour.
type Cube = ((i32, i32, i32), Hsla);

struct Line {
    sample: fn(&Palette) -> Vec<Cube>,
    text: &'static str,
}

struct Legend {
    title: &'static str,
    lines: &'static [Line],
}

fn lines(stage: Stage) -> Option<&'static Legend> {
    match stage {
        Stage::Grove => Some(&TREE),
        Stage::Map => Some(&MAP),
        Stage::Fleet | Stage::Review | Stage::Terminal => None,
    }
}

const TREE: Legend = Legend {
    title: "How to read the tree",
    lines: &[
        Line { sample: trunk, text: "The trunk is the lead agent, the one you talk to." },
        Line { sample: limb, text: "A limb is a subagent. Click it to read its chat." },
        Line { sample: step, text: "A coloured cube in the leaves is one step. Point at it to see what it did." },
        Line { sample: root, text: "A root that reaches down from a limb: that subagent is done." },
        Line {
            sample: other,
            text: "A small tree is another session. Its leaves take the \"Working now\" colour while it works. Click it to open it.",
        },
    ],
};

const MAP: Legend = Legend {
    title: "How to read the map",
    lines: &[
        Line {
            sample: plate,
            text: "A plate is a folder, a block is a file. Their quiet colour only tells folders apart.",
        },
        Line { sample: height, text: "Taller: more files use it. Wider: more functions and types in it." },
        Line { sample: touched, text: "Lit up with a ring around it: an agent read or edited it a few seconds ago." },
        Line { sample: roof, text: "A cube of this colour on top: an agent changed the file in this session." },
        Line { sample: floating, text: "A small cube with a name: an agent, above the file it last touched." },
    ],
};

/// Leaves around a point, a little darker at the bottom like the tree's own.
fn leaves(p: &Palette, (x, y, z): (i32, i32, i32)) -> Vec<Cube> {
    let around = |dx: i32, dy: i32, dz: i32| dx.abs() + dz.abs() + (dy - 1).abs() * 2 <= 2 || (dy == 0 && dx * dz == 0);
    let mut cubes = Vec::new();
    for (dx, dy, dz) in grid(-1..=1, 0..=1, -1..=1) {
        if around(dx, dy, dz) {
            cubes.push(((x + dx, y + dy, z + dz), lit(p.foliage, 0.88 + dy as f32 * 0.14)));
        }
    }
    cubes
}

fn grid(
    x: std::ops::RangeInclusive<i32>,
    y: std::ops::RangeInclusive<i32>,
    z: std::ops::RangeInclusive<i32>,
) -> impl Iterator<Item = (i32, i32, i32)> {
    x.flat_map(move |x| {
        let z = z.clone();
        y.clone().flat_map(move |y| z.clone().map(move |z| (x, y, z)))
    })
}

fn wood(p: &Palette, places: &[(i32, i32, i32)]) -> Vec<Cube> {
    places.iter().map(|&at| (at, p.wood)).collect()
}

fn trunk(p: &Palette) -> Vec<Cube> {
    let mut cubes: Vec<Cube> = grid(-2..=2, -1..=-1, -2..=2).map(|at| (at, p.grass)).collect();
    cubes.extend(wood(p, &[(0, 0, 0), (0, 1, 0), (0, 2, 0), (0, 3, 0), (1, 0, 0), (-1, 0, 0), (0, 0, 1), (0, 0, -1)]));
    cubes
}

fn limb(p: &Palette) -> Vec<Cube> {
    let mut cubes = wood(p, &[(0, 0, 0), (0, 1, 0), (0, 2, 0), (0, 3, 0), (0, 4, 0), (1, 2, 0), (2, 3, 0), (3, 3, 0)]);
    cubes.extend(leaves(p, (4, 4, 0)));
    cubes
}

fn step(p: &Palette) -> Vec<Cube> {
    let mut cubes = leaves(p, (0, 0, 0));
    cubes.push(((1, 1, -1), p.tool(ToolKind::Read)));
    cubes.push(((0, 2, 0), p.tool(ToolKind::Edit)));
    cubes
}

fn root(p: &Palette) -> Vec<Cube> {
    let mut cubes = wood(p, &[(0, 3, 0), (1, 3, 0), (2, 3, 0), (3, 3, 0), (3, 2, 0), (3, 1, 0), (3, 0, 0)]);
    cubes.extend(leaves(p, (4, 4, 0)));
    cubes.extend(grid(2..=4, -1..=-1, -1..=1).map(|at| (at, p.grass)));
    cubes
}

fn other(p: &Palette) -> Vec<Cube> {
    let mut cubes: Vec<Cube> = grid(-1..=1, -1..=-1, -1..=1).map(|at| (at, p.grass)).collect();
    cubes.extend(wood(p, &[(0, 0, 0), (0, 1, 0)]));
    cubes.extend(leaves(p, (0, 2, 0)));
    // Far away things fade into the window, as they do in the grove.
    cubes.iter_mut().for_each(|cube| cube.1 = mix(cube.1, p.bg, 0.45));
    cubes
}

/// A folder's plate and the quiet colour of its files.
fn ground(p: &Palette) -> (Vec<Cube>, Hsla) {
    let folder = mix(p.leaf, p.line_strong, 0.62);
    (grid(0..=4, -1..=-1, -2..=2).map(|at| (at, mix(p.bg, folder, 0.45))).collect(), folder)
}

fn plate(p: &Palette) -> Vec<Cube> {
    let (mut cubes, folder) = ground(p);
    cubes.extend([(1, 0, -1), (3, 0, -1), (1, 0, 1), (3, 0, 1)].map(|at| (at, folder)));
    cubes
}

fn height(p: &Palette) -> Vec<Cube> {
    let (mut cubes, folder) = ground(p);
    cubes.push(((0, 0, 0), folder));
    cubes.extend(grid(3..=3, 0..=3, 0..=0).map(|at| (at, if at.1 % 2 == 0 { folder } else { lit(folder, 0.9) })));
    cubes
}

fn touched(p: &Palette) -> Vec<Cube> {
    let (mut cubes, _) = ground(p);
    let color = p.tool(ToolKind::Read);
    let ring = |at: (i32, i32, i32)| (at.0 - 2).abs().max(at.2.abs()) == 2;
    cubes.iter_mut().filter(|cube| ring(cube.0)).for_each(|cube| cube.1 = mix(color, p.bg, 0.35));
    cubes.push(((2, 0, 0), color));
    cubes.push(((2, 1, 0), lit(color, 0.93)));
    cubes
}

fn roof(p: &Palette) -> Vec<Cube> {
    let (mut cubes, folder) = ground(p);
    cubes.push(((2, 0, 0), folder));
    cubes.push(((2, 1, 0), lit(folder, 0.9)));
    cubes.push(((2, 2, 0), p.leaf));
    cubes
}

fn floating(p: &Palette) -> Vec<Cube> {
    let (mut cubes, folder) = ground(p);
    cubes.push(((2, 0, 0), folder));
    cubes.push(((2, 3, 0), p.lime));
    cubes
}

/// The faces of a few cubes seen from the tree's usual corner, back to front, fitted into a box.
fn faces(cubes: &[Cube], (width, height): (f32, f32), pitch: f32) -> Vec<([V2; 4], Hsla)> {
    let (sin, cos) = 0.62f32.sin_cos();
    let (tilt, up) = pitch.sin_cos();
    let axes = [v2(cos, sin * tilt), v2(0.0, -up), v2(sin, -cos * tilt)];
    let place = |(x, y, z): (f32, f32, f32)| axes[0] * x + axes[1] * y + axes[2] * z;
    let filled: HashSet<(i32, i32, i32)> = cubes.iter().map(|cube| cube.0).collect();
    let mut order: Vec<&Cube> = cubes.iter().collect();
    order.sort_by_key(|((x, y, z), _)| (*y, *x, -*z));
    let mut drawn = Vec::new();
    for ((x, y, z), color) in order {
        let at = |dx: f32, dy: f32, dz: f32| place((*x as f32 + dx, *y as f32 + dy, *z as f32 + dz));
        // Half a cube and a hair, so no line of background shows between neighbours.
        let h = 0.52;
        let sides = [
            ((x + 1, *y, *z), 1.03, [at(h, -h, -h), at(h, h, -h), at(h, h, h), at(h, -h, h)]),
            ((*x, *y, z - 1), 0.79, [at(-h, -h, -h), at(h, -h, -h), at(h, h, -h), at(-h, h, -h)]),
            ((*x, y + 1, *z), 1.18, [at(-h, h, -h), at(h, h, -h), at(h, h, h), at(-h, h, h)]),
        ];
        let open = sides.into_iter().filter(|(next, ..)| !filled.contains(next));
        drawn.extend(open.map(|(_, light, corners)| (corners, lit(*color, light))));
    }
    let points = || drawn.iter().flat_map(|(corners, _)| corners);
    let low = points().fold(v2(f32::MAX, f32::MAX), |low, at| v2(low.x.min(at.x), low.y.min(at.y)));
    let high = points().fold(v2(f32::MIN, f32::MIN), |high, at| v2(high.x.max(at.x), high.y.max(at.y)));
    let size = high - low;
    // One cube never grows past this, so all samples look cut from the same tree.
    let scale = (width / size.x.max(0.01)).min(height / size.y.max(0.01)).min(8.0);
    let corner = v2(width, height) * 0.5 - (low + high) * 0.5 * scale;
    drawn.iter_mut().for_each(|(corners, _)| *corners = corners.map(|at| corner + at * scale));
    drawn
}

fn sample(line: &Line, p: Palette, pitch: f32) -> impl IntoElement + use<> {
    let shapes = faces(&(line.sample)(&p), SAMPLE, pitch);
    div().w(px(SAMPLE.0)).h(px(SAMPLE.1)).flex_none().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut painted = Shapes::new(bounds.origin, p);
                shapes.iter().for_each(|(corners, color)| painted.face(*corners, *color));
                painted.paint(window);
            },
        )
        .size_full(),
    )
}

/// Colours in two columns under a heading.
fn swatches(title: &'static str, round: bool, colors: &[(Hsla, &'static str)]) -> impl IntoElement + use<> {
    let one = |&(color, text): &(Hsla, &'static str)| {
        h_flex()
            .w(px((WIDTH - 26.0) / 2.0))
            .gap_1p5()
            .child(div().size(px(9.)).flex_none().rounded(px(if round { 5. } else { 2. })).bg(color))
            .child(div().min_w_0().truncate().child(text))
    };
    v_flex()
        .gap_0p5()
        .text_xs()
        .child(div().font_medium().child(title))
        .child(h_flex().flex_wrap().gap_y_0p5().children(colors.iter().map(one)))
}

fn colours(stage: Stage, p: Palette) -> Vec<AnyElement> {
    let tool = |kind: ToolKind, text| (p.tool(kind), text);
    if stage == Stage::Map {
        let lit = [tool(ToolKind::Read, "Reading"), tool(ToolKind::Edit, "Editing")];
        return vec![swatches("What an agent does to a file", false, &lit).into_any_element()];
    }
    let steps = [
        tool(ToolKind::Read, "Reading"),
        tool(ToolKind::Search, "Searching"),
        tool(ToolKind::Edit, "Edits"),
        tool(ToolKind::Shell, "Commands"),
        tool(ToolKind::Verify, "Checks"),
        tool(ToolKind::Web, "Web"),
        tool(ToolKind::Agent, "Handing work on"),
        (p.coral, "Failed step"),
    ];
    let runs = [
        (p.run(RunState::Working), "Working now"),
        (p.amber, "Needs you"),
        (p.run(RunState::Idle), "Finished"),
        (p.run(RunState::Failed), "Failed"),
    ];
    vec![
        swatches("Cubes in the leaves", false, &steps).into_any_element(),
        swatches("The dot beside a name", true, &runs).into_any_element(),
    ]
}

/// Whether the legend can lie open without taking the view from the user.
fn fits(width: f32, height: f32, hint: bool) -> bool {
    let beside = if hint { hints::WIDTH + 12.0 } else { 0.0 };
    width >= WIDTH + 24.0 + beside.max(160.0) && height >= 430.0
}

/// A bar without height: it only tells where the app ends, and the legend hangs above it.
fn draw(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let stage = state.read(cx).stage;
    let legend = lines(stage)?;
    let p = Palette::of(cx);
    let settings = Settings::get(cx);
    let size = window.viewport_size();
    let (left, width) = hints::stage_area(f32::from(size.width), settings);
    let under = hints::below_stage(settings) + firsts::height(state.read(cx), window, cx);
    let tall = f32::from(size.height) - ABOVE - under;
    let asked = cx.try_global::<Asked>().is_some_and(|asked| asked.0);
    let open = !settings.start_seen.contains(CLOSED) && (asked || fits(width, tall, hints::showing(cx)));
    let foot = under + if stage == Stage::Map { COUNTS } else { 0.0 } + 12.0;
    let hung = div().absolute().left(px(left + 12.0)).bottom(px(foot)).text_color(p.text).occlude();
    let hung = if open {
        let pitch = if stage == Stage::Map { 0.55 } else { 0.3 };
        let head = if stage == Stage::Map { 52.0 } else { 12.0 };
        let most = (tall - (foot - under) - head).max(120.0);
        hung.w(px(WIDTH.min(width - 24.0))).child(
            v_flex()
                .id("legend")
                .max_h(px(most))
                .overflow_y_scroll()
                .gap_2()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(p.line_strong)
                .bg(p.raised)
                .child(
                    h_flex().child(div().flex_1().min_w_0().text_sm().font_semibold().child(legend.title)).child(
                        Button::new("legend-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronDown)
                            .tooltip("Fold the legend away")
                            .on_click(|_, _, cx| close(cx)),
                    ),
                )
                .children(legend.lines.iter().map(|line| {
                    h_flex()
                        .gap_2()
                        .child(sample(line, p, pitch))
                        .child(div().flex_1().min_w_0().text_xs().child(line.text))
                }))
                .children(colours(stage, p)),
        )
    } else {
        hung.child(
            Button::new("legend-open")
                .small()
                .icon(IconName::ChevronUp)
                .label("Legend")
                .tooltip(legend.title)
                .on_click(|_, _, cx| unfold(cx)),
        )
    };
    Some(div().relative().flex_none().w_full().h(px(0.)).child(hung).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Scheme;

    #[test]
    fn samples_stay_in_their_box_in_every_view() {
        let p = Scheme::find("neutral").palette(true);
        for legend in [&TREE, &MAP] {
            for line in legend.lines {
                let drawn = faces(&(line.sample)(&p), SAMPLE, 0.4);
                assert!(!drawn.is_empty(), "{}", line.text);
                for at in drawn.iter().flat_map(|face| face.0) {
                    assert!((-0.1..=SAMPLE.0 + 0.1).contains(&at.x), "{}", line.text);
                    assert!((-0.1..=SAMPLE.1 + 0.1).contains(&at.y), "{}", line.text);
                }
            }
        }
    }

    #[test]
    fn hidden_sides_are_not_drawn() {
        let color = Scheme::find("neutral").palette(true).leaf;
        assert_eq!(faces(&[((0, 0, 0), color)], SAMPLE, 0.3).len(), 3);
        assert_eq!(faces(&[((0, 0, 0), color), ((1, 0, 0), color)], SAMPLE, 0.3).len(), 5);
    }

    #[test]
    fn it_gives_way_in_a_small_view() {
        assert!(fits(750.0, 650.0, true));
        assert!(!fits(280.0, 650.0, false));
        assert!(!fits(500.0, 650.0, true));
        assert!(!fits(750.0, 300.0, false));
    }

    #[test]
    fn only_the_tree_and_the_map_need_one() {
        let known: Vec<_> = Stage::ALL.into_iter().filter(|(stage, _)| lines(*stage).is_some()).collect();
        assert_eq!(known, [(Stage::Grove, "Grove"), (Stage::Map, "Code map")]);
    }
}
