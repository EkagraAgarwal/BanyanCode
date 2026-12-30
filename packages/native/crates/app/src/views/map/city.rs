//! Files as blocks on the plate of their folder, seen from above.
//!
//! The layout is flat. Its x and y become the ground here, and height is free to mean something.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use banyan_client::Millis;
use banyan_scene::Camera;
use banyan_scene::graph::Graph;
use banyan_scene::math::{V2, V3, v2, v3};
use gpui_kit::{Hsla, Window};

use super::{
    Block, CodeMap, DOT, Edge, Label, LabelKind, OverlayPicture, PAN_MARGIN, PLATE_THICK, SIDE, SUB_TOP, ScenePicture,
    TOUCH_MS, agent_color, arc_step, batch_shapes, cached_width, cluster_color, cut_to, district_anchor, over_blocks,
    plates, step_color, text_width,
};
use crate::paint::{Shapes, lit, mix};
use crate::theme::Palette;

#[derive(Clone, Copy)]
pub enum Shape {
    Face([V2; 4], Hsla),
    Line(V2, V2, f32, Hsla),
}

/// Collects shapes in painting order for one camera.
pub struct City {
    origin: V2,
    /// One world unit along each axis, in pixels.
    axes: [V2; 3],
    /// Which sides of a block look at the camera, along x and z.
    near: V2,
    /// Light on those sides.
    light: V2,
    pub shapes: Vec<Shape>,
}

const TOP: f32 = 1.14;

impl City {
    pub fn new(camera: &Camera) -> Self {
        let zero = v3(0.0, 0.0, 0.0);
        let origin = camera.project(zero);
        let axis = |point: V3| camera.project(point) - origin;
        let (sin, cos) = camera.yaw.value.sin_cos();
        let away = |point: V3| camera.depth(point) - camera.depth(zero);
        let near = v2(-away(v3(1.0, 0.0, 0.0)).signum(), -away(v3(0.0, 0.0, 1.0)).signum());
        // Light comes from the left of the screen, so turning the map shades it smoothly.
        let shade = |right: f32| 0.82 - 0.14 * right;
        Self {
            origin,
            axes: [axis(v3(1.0, 0.0, 0.0)), axis(v3(0.0, 1.0, 0.0)), axis(v3(0.0, 0.0, 1.0))],
            near,
            light: v2(shade(near.x * cos), shade(near.y * sin)),
            shapes: Vec::new(),
        }
    }

    /// Where a point `height` above the ground lands on screen.
    pub fn at(&self, ground: V2, height: f32) -> V2 {
        self.origin + self.axes[0] * ground.x + self.axes[1] * height + self.axes[2] * ground.y
    }

    /// The two sides of an upright box that face the camera, along x and along z.
    fn walls(&self, middle: V2, half: V2, (low, high): (f32, f32)) -> [[V2; 4]; 2] {
        let x = middle.x + self.near.x * half.x;
        let y = middle.y + self.near.y * half.y;
        let (left, right) = (middle - half, middle + half);
        let wall = |a: V2, b: V2| [self.at(a, high), self.at(b, high), self.at(b, low), self.at(a, low)];
        [wall(v2(x, left.y), v2(x, right.y)), wall(v2(left.x, y), v2(right.x, y))]
    }

    fn lid(&self, middle: V2, half: V2, height: f32) -> [V2; 4] {
        let corners = [v2(-1.0, -1.0), v2(1.0, -1.0), v2(1.0, 1.0), v2(-1.0, 1.0)];
        corners.map(|corner| self.at(middle + v2(corner.x * half.x, corner.y * half.y), height))
    }

    fn sides(&mut self, middle: V2, half: V2, span: (f32, f32), color: Hsla) {
        let [along_x, along_z] = self.walls(middle, half, span);
        self.shapes.push(Shape::Face(along_x, lit(color, self.light.x)));
        self.shapes.push(Shape::Face(along_z, lit(color, self.light.y)));
    }

    fn top(&mut self, middle: V2, half: V2, height: f32, color: Hsla) {
        let corners = self.lid(middle, half, height);
        self.shapes.push(Shape::Face(corners, color));
    }

    /// The faces of a tower standing on `bottom`, `height` tall.
    pub fn faces_at(&self, middle: V2, half: f32, bottom: f32, height: f32) -> [[V2; 4]; 3] {
        let half = v2(half, half);
        let [along_x, along_z] = self.walls(middle, half, (bottom, bottom + height));
        [along_x, along_z, self.lid(middle, half, bottom + height)]
    }

    /// One block for the whole stack: floors share a colour, so floor seams
    /// would only cost faces. The last colour is the roof, for a changed file.
    pub fn tower(&mut self, middle: V2, half: f32, bottom: f32, floors: &[Hsla]) {
        if let (Some(side), Some(top)) = (floors.first(), floors.last()) {
            self.tower_h(middle, half, bottom, bottom + floors.len() as f32 * half * 2.0, *side, *top);
        }
    }

    /// A tower of floors, each its own colour, with a roof on top. The height
    /// is stretched or squeezed to fit what the camera asks for.
    pub fn stack_h(&mut self, middle: V2, half: f32, bottom: f32, height: f32, floors: &[Hsla], roof: Hsla) {
        let half = v2(half, half);
        let step = height / floors.len().max(1) as f32;
        for (at, color) in floors.iter().enumerate() {
            let low = bottom + at as f32 * step;
            self.sides(middle, half, (low, low + step), *color);
        }
        self.top(middle, half, bottom + height, lit(roof, TOP));
    }

    /// Windows on the two sides facing the camera, some of them lit. `seed`
    /// varies the pattern per file; about half the windows are lit.
    pub fn windows(&mut self, middle: V2, half: f32, height: f32, floors: usize, seed: u32, shades: [Hsla; 2]) {
        if floors == 0 || height <= 0.0 {
            return;
        }
        let walls = self.walls(middle, v2(half, half), (0.0, height));
        let at = |wall: [V2; 4], u: f32, v: f32| {
            let top = wall[0].lerp(wall[1], u);
            let low = wall[3].lerp(wall[2], u);
            top.lerp(low, v)
        };
        for (face, wall) in walls.iter().enumerate() {
            for floor in 0..floors {
                let v0 = floor as f32 / floors as f32;
                let v1 = (floor + 1) as f32 / floors as f32;
                for col in 0..2 {
                    let hash = seed
                        ^ (floor as u32).wrapping_mul(0x9e37_79b9)
                        ^ ((face * 2 + col) as u32).wrapping_mul(0x85eb_ca6b);
                    let mixed = hash ^ (hash >> 13);
                    if mixed % 100 >= 55 {
                        continue;
                    }
                    let shade = shades[(mixed >> 8) as usize % 2];
                    let u0 = 0.24 + col as f32 * 0.28;
                    let (va, vb) = (v0 + (v1 - v0) * 0.32, v0 + (v1 - v0) * 0.68);
                    self.shapes.push(Shape::Face(
                        [at(*wall, u0, va), at(*wall, u0 + 0.18, va), at(*wall, u0 + 0.18, vb), at(*wall, u0, vb)],
                        shade,
                    ));
                }
            }
        }
    }

    /// A block of a given height, for busy files drawn taller at rest.
    pub fn tower_h(&mut self, middle: V2, half: f32, bottom: f32, top_at: f32, side: Hsla, top: Hsla) {
        let half = v2(half, half);
        self.sides(middle, half, (bottom, top_at), side);
        self.top(middle, half, top_at, lit(top, TOP));
    }

    /// A flat tile: the roof of a block too short to show its sides.
    pub fn tile(&mut self, middle: V2, half: f32, height: f32, color: Hsla) {
        self.top(middle, v2(half, half), height, lit(color, TOP));
    }

    /// A rectangular plate under a district, its top a little above the ground.
    pub fn rect_plate(&mut self, low: V2, high: V2, thick: f32, color: Hsla) {
        let (middle, half) = ((low + high) * 0.5, (high - low) * 0.5);
        self.sides(middle, half, (-thick, 0.0), color);
        self.top(middle, half, 0.0, color);
    }

    /// A flat rectangle lying on a plate, for a folder inside a district.
    pub fn flat_rect(&mut self, low: V2, high: V2, height: f32, color: Hsla) {
        let (middle, half) = ((low + high) * 0.5, (high - low) * 0.5);
        self.top(middle, half, height, color);
    }

    /// A square plate, its top level with the ground.
    pub fn plate(&mut self, middle: V2, radius: f32, thick: f32, color: Hsla) {
        self.rect_plate(
            v2(middle.x - radius, middle.y - radius),
            v2(middle.x + radius, middle.y + radius),
            thick,
            color,
        );
    }

    /// The outline of a square lying on the ground.
    pub fn outline(&mut self, middle: V2, half: f32, width: f32, color: Hsla) {
        self.outline_at(middle, half, width, color, 0.0);
    }

    /// The outline of a square at a height, for blocks standing on a plate.
    pub fn outline_at(&mut self, middle: V2, half: f32, width: f32, color: Hsla, height: f32) {
        let corners = [v2(-half, -half), v2(half, -half), v2(half, half), v2(-half, half)];
        let corners = corners.map(|corner| self.at(middle + corner, height));
        (0..4).for_each(|ix| self.shapes.push(Shape::Line(corners[ix], corners[(ix + 1) % 4], width, color)));
    }
}

/// Whether a point is on a face, whichever way its corners run.
pub fn inside(face: &[V2; 4], at: V2) -> bool {
    let turns = [0, 1, 2, 3].map(|ix| {
        let (a, b) = (face[ix], face[(ix + 1) % 4]);
        (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x)
    });
    turns.iter().all(|turn| *turn >= 0.0) || turns.iter().all(|turn| *turn <= 0.0)
}

pub fn paint(shapes: &[Shape], into: &mut Shapes) {
    for shape in shapes {
        match shape {
            Shape::Face(corners, color) => into.face(*corners, *color),
            Shape::Line(from, to, width, color) => into.line(*from, *to, *width, *color),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sides_that_face_the_camera_are_drawn() {
        for step in 0..12 {
            let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 30.0);
            camera.yaw.snap(step as f32 * 0.55 + 0.1);
            camera.pitch.snap(0.7);
            let mut city = City::new(&camera);
            city.tower(v2(0.0, 0.0), 1.0, 0.0, &[gpui_kit::white()]);
            // A side facing the camera is nearer than the middle of the block.
            // Screen height cannot say this: one near side can sit above the
            // middle on screen while still facing the camera. Depth can.
            let centre = camera.depth(v3(0.0, 0.0, 0.0));
            for shape in &city.shapes[..2] {
                let Shape::Face(corners, _) = shape else { panic!("a tower is made of faces") };
                let lower = (corners[2] + corners[3]) * 0.5;
                let ground = camera.ground(lower);
                assert!(camera.depth(ground) < centre, "turned {step}: {ground:?}");
            }
        }
    }
}

/// Which label candidates fit without covering one already placed, in the
/// order given. A candidate is a centre and a collision width; its box is as
/// tall as a line of text. `reserved` boxes (the corner buttons) block first.
fn place_labels(cands: &[(V2, f32)], reserved: &[(V2, f32)]) -> Vec<usize> {
    let mut taken: Vec<(V2, f32)> = reserved.to_vec();
    let mut kept = Vec::new();
    for (at_ix, (at, wide)) in cands.iter().enumerate() {
        let clear = taken.iter().all(|(other, other_wide)| {
            (other.x - at.x).abs() > (other_wide + wide) * 0.5 || (other.y - at.y).abs() > 17.0
        });
        if clear {
            taken.push((*at, *wide));
            kept.push(at_ix);
        }
    }
    kept
}

/// How many lines "What can break" draws at most.
const ARCS: usize = 40;
/// Lines drawn each way from one file.
const LINKS: usize = 300;

/// Past this many links the lines draw thinner.
const CROWD: usize = 20;

impl CodeMap {
    /// Builds the scene picture. Called only when its key changed, so an idle
    /// or merely hovered map reuses the paths built here at no cost.
    pub(super) fn build_scene(&mut self, p: &Palette, reduced: bool, window: &Window, moment: Millis) {
        self.scene_reduced = reduced;
        let Some(graph) = self.graph.clone() else {
            self.scene = Rc::default();
            return;
        };
        let detail = self.compute_detail(&graph);
        let mut city = City::new(&self.built_cam);
        let zoom = self.built_cam.zoom.value;
        let ground = |ix: u32| {
            let at = graph.nodes[ix as usize].at;
            v2(at.x, at.y)
        };
        let size = self.built_cam.viewport;
        let asking = self.selected.is_some() || self.break_on;

        // District plates carry the resting picture: one flat felt plate each,
        // a fifth folder colour and the rest night, with folder plates inside
        // once zoomed in enough. Plates with no involved file dim further.
        for cluster in plates(&graph, &self.built_cam) {
            let middle = v2(cluster.center.x, cluster.center.y);
            let at = city.at(middle, 0.0);
            let reach = cluster.radius * zoom + 40.0;
            if at.x < -reach || at.y < -reach || at.x > size.x + reach || at.y > size.y + reach {
                continue;
            }
            let folder = cluster_color(p, cluster);
            let dim = asking && !cluster.members.iter().any(|ix| self.steps.contains_key(ix));
            let plate = mix(folder, p.bg, if dim { 0.90 } else { 0.78 });
            if cluster.flat {
                let low = v2(middle.x - cluster.half.x, middle.y - cluster.half.y);
                let high = v2(middle.x + cluster.half.x, middle.y + cluster.half.y);
                city.rect_plate(low, high, PLATE_THICK, plate);
                for sub in &cluster.subs {
                    let wide = (sub.high.x - sub.low.x) * zoom;
                    if wide > 26.0 {
                        city.flat_rect(sub.low, sub.high, SUB_TOP, mix(folder, p.bg, if dim { 0.82 } else { 0.66 }));
                    }
                }
            } else {
                let radius = cluster.radius * zoom;
                if radius < 2.0 {
                    continue;
                }
                city.plate(middle, cluster.radius, (cluster.radius * 0.08).min(9.0 / zoom), plate);
            }
        }

        // The faint import lines, before the blocks: the strongest links,
        // culled to what the view can show.
        if self.lines_on && !asking {
            let edge_color = mix(p.muted, p.bg, 0.25).opacity(0.55);
            for edge in &self.faint_edges {
                let (a, b) = (city.at(ground(edge.from), 0.0), city.at(ground(edge.to), 0.0));
                let margin = 90.0;
                let seen =
                    |pt: V2| pt.x >= -margin && pt.y >= -margin && pt.x <= size.x + margin && pt.y <= size.y + margin;
                if seen(a) || seen(b) {
                    city.shapes.push(Shape::Line(a, b, 1.0, edge_color));
                }
            }
        }

        let hit = self.search_live.then(|| self.hits.get(self.hit_ix).map(|hit| hit.file)).flatten();
        let named = self.selected.into_iter().chain(hit).chain(self.path.iter().copied());
        let mut drawn: Vec<u32> = detail.nodes.clone();
        let mut known: HashSet<u32> = drawn.iter().copied().collect();
        drawn.extend(named.filter(|ix| known.insert(*ix)));
        // Far to near depends only on the turn, so the order is reused while panning.
        let yaw_bits = self.built_cam.yaw.value.to_bits();
        if self.depth_key != Some((self.graph_gen, yaw_bits)) {
            self.depth_key = Some((self.graph_gen, yaw_bits));
            let mut order: Vec<u32> = (0..graph.nodes.len() as u32).collect();
            order.sort_by(|a, b| {
                self.built_cam
                    .depth(graph.nodes[*b as usize].at)
                    .total_cmp(&self.built_cam.depth(graph.nodes[*a as usize].at))
            });
            self.depth_order = Rc::new(order);
        }
        let mut shown = vec![false; graph.nodes.len()];
        for ix in drawn.iter() {
            shown[*ix as usize] = true;
        }
        let drawn: Vec<u32> = self.depth_order.iter().copied().filter(|ix| shown[*ix as usize]).collect();

        let half = |ix: u32| graph.nodes[ix as usize].radius * SIDE * 0.5;
        let height = |ix: u32| half(ix) * 2.0 * self.floors_at(ix) as f32;
        let pitch_sin = self.built_cam.pitch.value.sin().abs();
        let touched: HashSet<u32> = self
            .touches
            .iter()
            .filter(|touch| touch.at <= moment && moment - touch.at < TOUCH_MS)
            .map(|touch| touch.node)
            .collect();
        let mut blocks: Vec<Block> = Vec::with_capacity(drawn.len());
        for ix in &drawn {
            let floors = self.floors_at(*ix);
            // A changed file wears its change as a roof slab at rest.
            let roofed = self.edited.contains(ix) && !asking;
            let (middle, half) = (ground(*ix), half(*ix));
            let block_h = self.drawn_height(floors, roofed, half) * self.rise.as_ref().map_or(1.0, |rise| rise.of(*ix));
            // While turning or zooming, only plates (above) and blocks taller
            // than one floor or at least about 5 px wide are drawn; the full
            // picture returns when the camera rests.
            if reduced && floors <= 1 && half * 2.0 * zoom < 5.0 && !roofed {
                continue;
            }
            let (floor_colors, roof) = self.block_colors(p, &graph, *ix, floors);
            // A block too small on screen to show its sides reads as a flat tile instead.
            if block_h * zoom * pitch_sin >= 2.0 && (half * 2.0 * zoom >= 6.0 || floors >= 3) {
                city.stack_h(middle, half, 0.0, block_h, &floor_colors, roof);
                if touched.contains(ix) {
                    city.windows(
                        middle,
                        half,
                        block_h,
                        floors,
                        ix.wrapping_mul(0x9e37_79b9).wrapping_add(1),
                        [p.amber, lit(p.amber, 1.35)],
                    );
                }
            } else {
                city.tile(middle, half, 0.0, floor_colors.first().copied().unwrap_or(roof));
            }
            if Some(*ix) == self.selected {
                city.outline(middle, half + 0.16, 2.2, p.accent);
            } else if Some(*ix) == hit {
                city.outline(middle, half + 0.16, 2.2, p.sky);
            }
            let (foot, roof_at) = (city.at(middle, 0.0), city.at(middle, block_h));
            let faces = city.faces_at(middle, half, 0.0, block_h);
            blocks.push(Block { ix: *ix, foot, roof: roof_at, half: half * zoom, faces });
        }

        // Edges over the blocks, by mode. In break mode only edges crossing one
        // step boundary, and only the strongest. A selection's own lines grow
        // out from it, so they are part of the overlay.
        if self.break_on {
            let mut arcs: Vec<(f32, Edge, u8)> = detail
                .edges
                .iter()
                .filter_map(|at| {
                    let edge = graph.edges[*at as usize];
                    if !edge.matches(self.mask_now()) {
                        return None;
                    }
                    let step =
                        arc_step(self.steps.get(&edge.from).copied()?, self.steps.get(&edge.to).copied()?, true)?;
                    Some((edge.weight, edge, step))
                })
                .collect();
            arcs.sort_by(|a, b| b.0.total_cmp(&a.0));
            // The colours already say what is in reach. More lines than this hide the blocks.
            arcs.truncate(ARCS);
            for (_, edge, step) in arcs {
                city.shapes.push(Shape::Line(
                    city.at(ground(edge.from), height(edge.from) * 0.55),
                    city.at(ground(edge.to), height(edge.to) * 0.55),
                    1.4,
                    step_color(p, step).opacity(0.8),
                ));
            }
        }

        // Names wait until the blocks they stand on have stopped moving.
        let labels = match self.rise {
            Some(_) => Vec::new(),
            None => self.name(&city, &graph, hit, &blocks, window),
        };
        let batches = batch_shapes(
            std::mem::take(&mut city.shapes),
            v2(-PAN_MARGIN, -PAN_MARGIN),
            self.built_cam.viewport + v2(PAN_MARGIN, PAN_MARGIN),
        );
        city.shapes = batches.into_iter().flatten().collect();
        let bounds = self.bounds.get();
        // The paths are clipped to the view: margin shapes only ever show in a
        // shifted repaint, which paints the geometry, not these paths.
        let mut shapes = Shapes::new(bounds);
        paint(&city.shapes, &mut shapes);
        let paths = shapes.build_paths();
        self.scene = Rc::new(ScenePicture { paths: Rc::new(paths), shapes: Rc::new(city.shapes), blocks, labels });
    }

    /// Floor and roof colours for one block. Calm folder tints at rest, full
    /// strength for files the session changed or read, flat role colours when
    /// the map is asking about something. Step colours override the fill.
    fn block_colors(&self, p: &Palette, graph: &Graph, ix: u32, floors: usize) -> (Vec<Hsla>, Hsla) {
        let node = &graph.nodes[ix as usize];
        let folder = cluster_color(p, &graph.clusters[node.cluster as usize]);
        let flat = |color: Hsla| (vec![color; floors.max(1)], mix(color, p.bg, 0.18));
        let calm = |from: f32, to: f32, roof_mix: f32| {
            let low = mix(folder, p.bg, from);
            let high = mix(folder, p.bg, to);
            let colors = (0..floors.max(1))
                .map(|f| {
                    let t = if floors > 1 { f as f32 / (floors - 1) as f32 } else { 0.0 };
                    mix(low, high, t)
                })
                .collect();
            (colors, mix(folder, p.bg, roof_mix))
        };
        if self.break_on {
            if self.break_seeds.contains(&ix) {
                return flat(p.text);
            }
            if let Some(dist) = self.break_dist.get(&ix) {
                return flat(step_color(p, *dist));
            }
            return calm(0.72, 0.86, 0.78);
        }
        if let Some(sel) = self.selected {
            if ix == sel {
                return flat(p.accent);
            }
            if !self.steps.contains_key(&ix) {
                return calm(0.72, 0.86, 0.78);
            }
            if self.path.contains(&ix) {
                return flat(p.amber);
            }
            let imported = self.insp_out.iter().any(|(target, _)| *target == ix);
            return flat(if imported { p.sky } else { p.violet });
        }
        if self.edited.contains(&ix) {
            return flat(p.coral);
        }
        if self.read.contains(&ix) {
            return calm(0.0, 0.30, 0.22);
        }
        calm(0.55, 0.78, 0.60)
    }

    /// The lines of the selection, grown `reach` of the way out: what it
    /// imports in sky, what imports it in violet, and the path it was reached
    /// by in amber over both. With nothing selected, the hovered file shows
    /// its own lines, thinner.
    fn link_lines(&mut self, city: &mut City, graph: &Graph, p: &Palette, reach: f32) {
        if self.break_on {
            return;
        }
        let hover = self.hover.as_ref().map(|hover| hover.ix).filter(|_| self.selected.is_none());
        if let Some(hover) = hover
            && self.hover_links.as_ref().is_none_or(|links| links.0 != hover)
        {
            let linked = self.edges_now().iter().filter_map(|edge| match hover {
                ix if edge.from == ix => Some((edge.to, true)),
                ix if edge.to == ix => Some((edge.from, false)),
                _ => None,
            });
            self.hover_links = Some((hover, linked.take(LINKS).collect()));
        }
        let foot = |city: &City, ix: u32| {
            let node = &graph.nodes[ix as usize];
            city.at(v2(node.at.x, node.at.y), node.radius * SIDE * self.floors_at(ix) as f32 * 0.35)
        };
        let ray = |city: &mut City, from: u32, to: u32, width: f32, color: Hsla| {
            let (a, b) = (foot(city, from), foot(city, to));
            city.shapes.push(Shape::Line(a, a + (b - a) * reach, width, color));
        };
        if let Some(sel) = self.selected {
            // Many lines at full weight turn into a solid fan, so a crowd draws thin.
            let count = self.insp_in.len() + self.insp_out.len();
            let (width, strength) = if count > CROWD { (1.1, 0.6) } else { (1.8, 0.95) };
            // Strongest first, so a file used everywhere keeps the lines that matter.
            for (ix, _) in self.insp_in.iter().take(LINKS).rev() {
                ray(city, sel, *ix, width, p.violet.opacity(strength));
            }
            for (ix, _) in self.insp_out.iter().take(LINKS).rev() {
                ray(city, sel, *ix, width, p.sky.opacity(strength));
            }
            for pair in self.path.windows(2) {
                ray(city, pair[0], pair[1], 2.4, p.amber.opacity(0.95));
            }
            return;
        }
        let Some(hover) = hover else { return };
        for (ix, imported) in self.hover_links.iter().flat_map(|links| &links.1) {
            let color = if *imported { p.sky } else { p.violet };
            let (a, b) = (foot(city, hover), foot(city, *ix));
            city.shapes.push(Shape::Line(a, b, 1.2, color.opacity(0.7)));
        }
    }

    /// Builds the overlay: the links, the hovered block lit with its name, and
    /// agents. Cheap, and the only picture a hover rebuilds.
    pub(super) fn build_overlay(&mut self, p: &Palette, reach: f32, route: Option<f32>, window: &Window) {
        let mut city = City::new(&self.built_cam);
        let zoom = self.built_cam.zoom.value;
        let Some(graph) = self.graph.clone() else {
            self.overlay = Rc::default();
            return;
        };
        match route {
            Some(hops) => self.route_lines(&mut city, &graph, p, hops),
            None => self.link_lines(&mut city, &graph, p, reach),
        }
        let ground = |ix: u32| {
            let at = graph.nodes[ix as usize].at;
            v2(at.x, at.y)
        };
        let half = |ix: u32| graph.nodes[ix as usize].radius * SIDE * 0.5;
        let asking = self.selected.is_some() || self.break_on;
        let mut cache: HashMap<(String, bool), f32> = HashMap::new();
        let mut labels =
            route.map(|hops| self.route_names(&city, &graph, hops, &mut cache, window)).unwrap_or_default();
        if let Some(over) = self.over()
            && let Some(node) = graph.nodes.get(over as usize)
        {
            let middle = ground(over);
            let half = half(over);
            let roofed = self.edited.contains(&over) && !asking;
            let h = self.drawn_height(self.floors_at(over), roofed, half);
            let base = mix(cluster_color(p, &graph.clusters[node.cluster as usize]), p.bg, 0.55);
            // Lighten the block and outline its roof, where the eye is looking.
            city.tower_h(middle, half, 0.0, h, lit(base, 1.30), lit(base, 1.30));
            city.outline_at(middle, half + 2.0 / zoom, 1.8, p.text, h);
            if self.break_on && self.break_seeds.contains(&over) {
                city.outline_at(middle, half + 5.0 / zoom, 1.8, p.amber, h);
            }
            let at = city.at(middle, h) - v2(0.0, half * zoom * 0.7 + 10.0);
            let text = cut_to(window, &mut cache, &node.name, true, 240.0);
            let wide = cached_width(window, &mut cache, &text, true);
            labels.push(Label { at, text: text.into(), wide, kind: LabelKind::Backed });
        }
        let alone = route.and(self.pointed.as_ref()).map(|pointed| pointed.slot);
        for agent in self.agents.iter().filter(|agent| alone.is_none_or(|slot| slot == agent.slot)) {
            let size = 5.0 / zoom;
            let at = v2(agent.at.x, agent.at.z);
            city.tower(at, size, agent.at.y + size * 2.0, &[agent_color(*p, agent.slot)]);
            let mut label = city.at(at, agent.at.y + size * 5.0) - v2(0.0, 12.0);
            let view = self.built_cam.viewport;
            let wide = text_width(window, &agent.name, true);
            if label.x > 0.0 && label.x < view.x {
                let side = (wide + DOT) * 0.5 + 4.0;
                label.x = label.x.min(view.x - side).max(side);
            }
            let covers = |label: V2, other: &Label| {
                (other.at.y - label.y).abs() < 17.0 && (other.at.x - label.x).abs() < (other.wide + wide) * 0.5 + DOT
            };
            while labels.iter().chain(self.scene.labels.iter()).any(|other| covers(label, other)) {
                label.y -= 17.0;
            }
            labels.push(Label { at: label, text: agent.name.clone(), wide, kind: LabelKind::Agent(agent.slot) });
        }
        self.overlay = Rc::new(OverlayPicture { shapes: city.shapes, labels });
    }

    /// Names to draw, in priority order: the selection and the search hit,
    /// changed files, involved files, then folder names.
    /// At rest only changed and read files are named. The collision solver
    /// (`place_labels`) drops whatever would cover a name already placed.
    fn name(&self, city: &City, graph: &Graph, hit: Option<u32>, blocks: &[Block], window: &Window) -> Vec<Label> {
        let size = self.built_cam.viewport;
        let mut cache: HashMap<(String, bool), f32> = HashMap::new();
        struct Cand {
            at: V2,
            wide: f32,
            text_w: f32,
            text: String,
            kind: LabelKind,
        }
        let mut cands: Vec<Cand> = Vec::new();
        // The top band belongs to the search field and its buttons.
        let inside = |at: V2, wide: f32| {
            let side = wide * 0.5 + 4.0;
            at.x > side && at.x < size.x - side && at.y > 54.0 && at.y < size.y - 32.0
        };
        let block_of: HashMap<u32, &Block> = blocks.iter().map(|block| (block.ix, block)).collect();
        let roof = |ix: u32| block_of.get(&ix).map(|block| block.roof - v2(0.0, block.half * 0.7 + 10.0));
        let mut file_cand = |cands: &mut Vec<Cand>, ix: u32, kind: LabelKind| {
            let Some(at) = roof(ix) else { return };
            let text = cut_to(window, &mut cache, &graph.nodes[ix as usize].name, false, 240.0);
            let text_w = cached_width(window, &mut cache, &text, false);
            let wide = text_w + 14.0;
            if inside(at, wide) {
                cands.push(Cand { at, wide, text_w, text, kind });
            }
        };
        // The selection and a differing search hit come first.
        let mut prio: Vec<u32> = Vec::new();
        if let Some(sel) = self.selected {
            prio.push(sel);
        }
        if let Some(hit) = hit
            && Some(hit) != self.selected
        {
            prio.push(hit);
        }
        for ix in &prio {
            file_cand(&mut cands, *ix, LabelKind::File);
        }
        let asking = self.selected.is_some() || self.break_on;
        // Changed files first, then the rest of what is involved (or, at rest,
        // what was read), then the busiest blocks left.
        let order = |ixs: &[u32]| {
            let mut list: Vec<u32> = ixs.to_vec();
            list.sort_by_key(|ix| {
                let node = &graph.nodes[*ix as usize];
                (!self.edited.contains(ix), std::cmp::Reverse(node.degree_in), node.name.clone())
            });
            list
        };
        let mut shown = 0usize;
        if asking {
            let involved: Vec<u32> = self.steps.keys().copied().filter(|ix| !prio.contains(ix)).collect();
            for ix in order(&involved) {
                if shown >= 12 {
                    break;
                }
                let before = cands.len();
                file_cand(&mut cands, ix, LabelKind::File);
                shown += usize::from(cands.len() > before);
            }
        } else {
            let mut rest: Vec<u32> = self.edited.iter().copied().collect();
            rest.extend(self.read.iter().copied().filter(|ix| !self.edited.contains(ix)));
            for ix in order(&rest) {
                if shown >= 24 {
                    break;
                }
                let before = cands.len();
                file_cand(&mut cands, ix, LabelKind::File);
                shown += usize::from(cands.len() > before);
            }
        }
        // Folder names sit on the free strip at a plate's near edge, with no
        // box, and only where no block is under them.
        let centre = size * 0.5;
        let near = self.built_cam.ground(centre + v2(0.0, 1.0)) - self.built_cam.ground(centre);
        let near = v2(near.x, near.z).normalized();
        let mut by_district: HashMap<u32, Vec<&Block>> = HashMap::new();
        for block in blocks {
            by_district.entry(graph.nodes[block.ix as usize].cluster).or_default().push(block);
        }
        let district_at = |cluster: &banyan_scene::graph::Cluster, text_w: f32| {
            if cluster.flat {
                district_anchor(&self.built_cam, city, cluster, text_w)
            } else if cluster.radius * self.built_cam.zoom.value >= 30.0 {
                let edge = v2(cluster.center.x, cluster.center.y) + near * (cluster.radius * 1.12);
                Some(city.at(edge, 0.0) + v2(0.0, 14.0))
            } else {
                None
            }
        };
        let mut folders: Vec<(usize, &banyan_scene::graph::Cluster)> = graph.clusters.iter().enumerate().collect();
        folders.sort_by_key(|(_, cluster)| std::cmp::Reverse(cluster.members.len()));
        for (ix, cluster) in folders {
            let text = cut_to(window, &mut cache, &cluster.label, true, 240.0);
            let text_w = cached_width(window, &mut cache, &text, true);
            let Some(at) = district_at(cluster, text_w) else { continue };
            let own = by_district.get(&(ix as u32));
            let over = own.is_some_and(|own| over_blocks(at, text_w, own));
            let kind = if over { LabelKind::Backed } else { LabelKind::Folder };
            let wide = match kind {
                LabelKind::Folder => text_w + 4.0,
                _ => text_w + 14.0,
            };
            if inside(at, wide) {
                cands.push(Cand { at, wide, text_w, text, kind });
            }
        }

        // The corner buttons have no ground of their own.
        let reserved = [(v2(100.0, 22.0), 200.0), (v2(size.x - 36.0, size.y - 22.0), 72.0)];
        let kept = place_labels(&cands.iter().map(|cand| (cand.at, cand.wide)).collect::<Vec<_>>(), &reserved);
        kept.into_iter()
            .map(|at| {
                let cand = &cands[at];
                Label { at: cand.at, text: cand.text.clone().into(), wide: cand.text_w, kind: cand.kind }
            })
            .collect()
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn a_lower_priority_name_never_covers_a_higher_one() {
        // The second candidate sits on the first; the third is clear of both.
        let cands = [(v2(100.0, 50.0), 60.0), (v2(110.0, 52.0), 60.0), (v2(300.0, 50.0), 60.0)];
        assert_eq!(place_labels(&cands, &[]), vec![0, 2]);
    }

    #[test]
    fn names_clear_of_each_other_all_stay() {
        let cands = [(v2(0.0, 0.0), 40.0), (v2(100.0, 0.0), 40.0), (v2(50.0, 40.0), 40.0)];
        assert_eq!(place_labels(&cands, &[]), vec![0, 1, 2]);
    }

    #[test]
    fn a_reserved_box_blocks_what_sits_on_it() {
        let cands = [(v2(100.0, 22.0), 50.0), (v2(400.0, 22.0), 50.0)];
        let reserved = [(v2(100.0, 22.0), 200.0)];
        assert_eq!(place_labels(&cands, &reserved), vec![1]);
    }
}
