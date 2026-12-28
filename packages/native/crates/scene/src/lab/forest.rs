//! Many small voxel trees on one shared piece of land, in rows by time.
//!
//! One world unit is one cube. The trees are the neighbour saplings of the grove, grown in the open.

use crate::camera::Camera;
use crate::math::{Rng, V2, V3, v2, v3};
use crate::tree::{Role, Tone};

/// Cubes from one tree to the next. The widest crown is nine across, so none ever touch.
const PLOT: f32 = 10.0;
/// Bare ground around the trees.
const EDGE: f32 = 2.0;
/// The strip between two seasons.
const PATH: f32 = 2.0;
/// Below this many pixels a single cube of grass is not worth drawing.
const SMALL: f32 = 2.2;
/// How far a cube reaches, a little over half so no gaps show between them.
const HALF: f32 = 0.535;
const TOP_LIGHT: f32 = 1.18;
/// What the grass and soil belong to.
pub const LAND: u32 = u32::MAX;

/// How a tree looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Crown(Role),
    /// A crown cut flat halfway up.
    Cut,
    /// A dead trunk with coral ends.
    Bare,
    Stump,
}

#[derive(Clone, Debug)]
pub struct Seedling {
    /// Gives every tree its own leaves, the same each time.
    pub seed: i32,
    /// 0 to 1, how large it grew.
    pub size: f32,
    pub form: Form,
    /// Aerial roots around the trunk.
    pub roots: usize,
    /// 0 is fresh, 1 has faded into the background.
    pub haze: f32,
}

pub fn seed(text: &str) -> i32 {
    (Rng::from_text(text).unit() * 900.0) as i32
}

/// One cube face or patch of ground, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Face {
    pub corners: [V2; 4],
    pub tone: Tone,
    /// Index of the tree, or [`LAND`].
    pub tree: u32,
}

/// Where the rows and trees stand. Rows run along x, and the newest has the largest z, nearest to the viewer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Land {
    pub width: f32,
    pub depth: f32,
    /// Middle of each tree, in the order of the rows.
    pub spots: Vec<V2>,
    /// Near and far edge of each row.
    pub rows: Vec<(f32, f32)>,
}

impl Land {
    /// `rows` says how many trees each row holds, newest first. Busy rows fold into several lanes.
    pub fn new(rows: &[usize]) -> Self {
        let count: usize = rows.iter().sum();
        let widest = rows.iter().copied().max().unwrap_or(0);
        let wrap = ((count as f32 * 2.4).sqrt().ceil() as usize).max(5).min(widest.max(1));
        let mut land = Self { width: wrap as f32 * PLOT + EDGE * 2.0, ..Self::default() };
        let mut z = EDGE;
        for &trees in rows.iter().rev() {
            // Older lanes stand behind, so time runs left to right and then towards the viewer.
            let spot = |ix: usize| v2(EDGE + ((ix % wrap) as f32 + 0.5) * PLOT, z + ((ix / wrap) as f32 + 0.5) * PLOT);
            let row: Vec<V2> = (0..trees).map(spot).collect();
            land.spots.splice(0..0, row);
            let end = z + trees.div_ceil(wrap).max(1) as f32 * PLOT;
            land.rows.insert(0, (z, end));
            z = end + PATH;
        }
        land.depth = (z - PATH + EDGE).max(EDGE * 2.0);
        land
    }

    /// Corners to frame, with room for the crowns.
    pub fn corners(&self) -> [V3; 8] {
        let at = |x: f32, z: f32, y: f32| v3(x * self.width, y, z * self.depth);
        [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .iter()
            .flat_map(|&(x, z)| [at(x, z, -3.0), at(x, z, if z < 0.5 { 12.0 } else { 0.0 })])
            .collect::<Vec<_>>()
            .try_into()
            .unwrap_or([v3(0.0, 0.0, 0.0); 8])
    }

    /// The tree whose plot holds this point of the ground.
    pub fn spot_at(&self, ground: V2) -> Option<usize> {
        let near = |spot: &V2| (spot.x - ground.x).abs() < PLOT * 0.45 && (spot.y - ground.y).abs() < PLOT * 0.45;
        self.spots.iter().position(near)
    }

    /// Everything on this land, back to front.
    pub fn draw(&self, trees: &[Seedling], camera: &Camera) -> Vec<Face> {
        let view = View::new(camera);
        let mut faces = Vec::new();
        self.ground(&view, camera.viewport, &mut faces);
        let mut order: Vec<usize> = (0..trees.len().min(self.spots.len())).collect();
        // The camera looks down, so on the ground whatever is lower on screen is nearer.
        let low = |ix: usize| view.at(v3(self.spots[ix].x, 0.0, self.spots[ix].y)).y;
        order.sort_by(|a, b| low(*a).total_cmp(&low(*b)));
        let room = camera.zoom.value * 14.0;
        for ix in order {
            let spot = self.spots[ix];
            let foot = view.at(v3(spot.x, 0.0, spot.y));
            let seen = foot.x > -room
                && foot.y > -room
                && foot.x < camera.viewport.x + room
                && foot.y < camera.viewport.y + room;
            if seen {
                plant(&trees[ix], foot, ix as u32, &view, &mut faces);
            }
        }
        faces
    }

    fn ground(&self, view: &View, viewport: V2, faces: &mut Vec<Face>) {
        let mut push = |corners: [V3; 4], role: Role, light: f32| {
            let tone = Tone { role, light, haze: 0.0 };
            faces.push(Face { corners: corners.map(|corner| view.at(corner)), tone, tree: LAND });
        };
        let (w, d) = (self.width, self.depth);
        let x = if view.sx > 0 { w } else { 0.0 };
        let z = if view.sz > 0 { d } else { 0.0 };
        for (high, low, role) in [(-1.0, -3.0, Role::Soil), (0.0, -1.0, Role::Grass)] {
            push([v3(x, high, 0.0), v3(x, high, d), v3(x, low, d), v3(x, low, 0.0)], role, 0.95 * view.lx);
            push([v3(0.0, high, z), v3(w, high, z), v3(w, low, z), v3(0.0, low, z)], role, 0.95 * view.lz);
        }
        let flat =
            |x0: f32, x1: f32, z0: f32, z1: f32| [v3(x0, 0.0, z0), v3(x1, 0.0, z0), v3(x1, 0.0, z1), v3(x0, 0.0, z1)];
        push(flat(0.0, w, 0.0, d), Role::Grass, 1.0 * TOP_LIGHT);
        if view.ex.length().max(view.ez.length()) > SMALL {
            for light in [0.94, 1.06] {
                for ix in 0..(w * d) as i32 {
                    let (x, z) = (ix % w as i32, ix / w as i32);
                    let grain = hash3(x, 40, z) % 14;
                    if grain != u32::from(light > 1.0) {
                        continue;
                    }
                    let (x, z) = (x as f32, z as f32);
                    let at = view.at(v3(x, 0.0, z));
                    if at.x > -60.0 && at.y > -60.0 && at.x < viewport.x + 60.0 && at.y < viewport.y + 60.0 {
                        push(flat(x, x + 1.0, z, z + 1.0), Role::Grass, light * TOP_LIGHT);
                    }
                }
            }
        }
        for pair in self.rows.windows(2) {
            let middle = (pair[1].1 + pair[0].0) * 0.5;
            push(flat(0.0, w, middle - 0.5, middle + 0.5), Role::Soil, 1.1);
        }
    }
}

/// The land as the camera sees it: which faces look at it and in what light. The same light as in the grove.
struct View {
    origin: V2,
    ex: V2,
    ey: V2,
    ez: V2,
    sx: i32,
    sz: i32,
    lx: f32,
    lz: f32,
}

impl View {
    fn new(camera: &Camera) -> Self {
        let zero = v3(0.0, 0.0, 0.0);
        let origin = camera.project(zero);
        let axis = |point: V3| camera.project(point) - origin;
        let (sin, cos) = camera.yaw.value.sin_cos();
        // From the upper right, in front: `right` and `near` say where a side faces.
        let light = |right: f32, near: f32| 0.78 + 0.25 * (right * 0.8 + near.abs() * 0.6);
        let (ex, ey, ez) = (axis(v3(1.0, 0.0, 0.0)), axis(v3(0.0, 1.0, 0.0)), axis(v3(0.0, 0.0, 1.0)));
        // The camera looks down, so the side of a cube that reaches lower on screen is the one it sees.
        let near = |axis: V2| if axis.y > 0.0 { 1 } else { -1 };
        let (sx, sz) = (near(ex), near(ez));
        Self { origin, ex, ey, ez, sx, sz, lx: light(sx as f32 * cos, sin), lz: light(sz as f32 * sin, cos) }
    }

    fn at(&self, point: V3) -> V2 {
        self.origin + self.ex * point.x + self.ey * point.y + self.ez * point.z
    }
}

fn hash3(x: i32, y: i32, z: i32) -> u32 {
    (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) ^ (z as u32).wrapping_mul(83_492_791)
}

/// The cubes of one tree, asked for one place at a time.
struct Body<'a> {
    tree: &'a Seedling,
    trunk: i32,
    crown: f32,
    middle: f32,
    roots: Vec<(i32, i32)>,
}

impl<'a> Body<'a> {
    fn new(tree: &'a Seedling) -> Self {
        let size = tree.size.clamp(0.0, 1.0);
        let trunk = 2 + (size * 6.0).round() as i32;
        let crown = 1.5 + size * 2.6;
        let away = (crown * 0.78).round().clamp(1.0, 3.0);
        let mut roots: Vec<(i32, i32)> = (0..tree.roots.min(8))
            .map(|ix| {
                let turn = (tree.seed as f32) + ix as f32 * std::f32::consts::TAU * 3.0 / 8.0;
                ((turn.cos() * away).round() as i32, (turn.sin() * away).round() as i32)
            })
            .collect();
        roots.sort_unstable();
        roots.dedup();
        Self { tree, trunk, crown, middle: trunk as f32 + crown * 0.55, roots }
    }

    fn top(&self) -> i32 {
        match self.tree.form {
            Form::Stump => 1,
            Form::Bare => self.trunk + self.crown as i32,
            Form::Cut => self.middle as i32,
            Form::Crown(_) => (self.middle + self.crown).ceil() as i32,
        }
    }

    fn reach(&self) -> i32 {
        self.crown.ceil() as i32
    }

    fn leaves(&self, x: i32, y: i32, z: i32) -> Option<f32> {
        let grain = (hash3(x + self.tree.seed, y + 40, z + self.tree.seed) % 97) as f32 / 97.0;
        let up = (y as f32 - self.middle) * 1.2;
        let inside = ((x * x + z * z) as f32) + up * up < (self.crown * (0.86 + 0.18 * grain)).powi(2);
        // Three tones instead of many, so neighbouring faces can be painted together.
        let grain = (grain * 3.0).floor() / 2.0;
        inside.then(|| 0.72 + 0.3 * ((up / self.crown + 1.0) * 0.5).clamp(0.0, 1.0) + grain * 0.08)
    }

    fn cube(&self, x: i32, y: i32, z: i32) -> Option<(Role, f32)> {
        if y < 0 || y > self.top() {
            return None;
        }
        let core = x == 0 && z == 0;
        match self.tree.form {
            Form::Stump => {
                if x.abs() + z.abs() > 1 {
                    return self.roots.contains(&(x, z)).then_some((Role::Wood, 0.8)).filter(|_| y == 0);
                }
                Some((Role::Wood, if core { 1.12 } else { 0.95 }))
            }
            Form::Bare => {
                if core {
                    return Some(if y == self.top() { (Role::Error, 1.0) } else { (Role::Wood, 0.95) });
                }
                // Three dead branches, each one level apart and a quarter turn on.
                for branch in 0..3 {
                    let level = self.top() - 1 - branch * 2;
                    let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][((self.tree.seed + branch) % 4) as usize];
                    let along = x * dx + z * dz;
                    let long = 1 + self.crown as i32 / 2;
                    if y == level && level > 0 && x * dz == z * dx && (1..=long).contains(&along) {
                        return Some(if along == long { (Role::Error, 0.92) } else { (Role::Wood, 0.88) });
                    }
                }
                (y < 2 && self.roots.contains(&(x, z))).then_some((Role::Wood, 0.8))
            }
            Form::Crown(role) => self.living(x, y, z, core, role),
            Form::Cut => {
                let cut = y == self.top() && core;
                if cut { Some((Role::Wood, 1.12)) } else { self.living(x, y, z, core, Role::Foliage) }
            }
        }
    }

    fn living(&self, x: i32, y: i32, z: i32, core: bool, role: Role) -> Option<(Role, f32)> {
        if let Some(light) = self.leaves(x, y, z) {
            return Some((role, light));
        }
        if core && y < self.trunk {
            return Some((Role::Wood, 0.95));
        }
        let root = (y as f32) < self.middle && self.roots.contains(&(x, z));
        root.then_some((Role::Wood, 0.8))
    }
}

fn plant(tree: &Seedling, foot: V2, ix: u32, view: &View, faces: &mut Vec<Face>) {
    let body = Body::new(tree);
    let (top, reach) = (body.top(), body.reach());
    let side = (reach * 2 + 3) as usize;
    let high = (top + 2) as usize;
    // Every face asks for the cube beside it, so each cube is worked out once and kept.
    let cell =
        |x: i32, y: i32, z: i32| ((y as usize * side) + (x + reach + 1) as usize) * side + (z + reach + 1) as usize;
    let mut cubes = vec![None; side * side * high];
    for y in 0..=top {
        for x in -reach..=reach {
            for z in -reach..=reach {
                cubes[cell(x, y, z)] = body.cube(x, y, z);
            }
        }
    }
    let toward = move |sign: i32| (-reach..=reach).map(move |ix| if sign > 0 { ix } else { -ix });
    let (a, b, c) = (view.ex * HALF, view.ey * HALF, view.ez * HALF);
    for y in 0..=top {
        for x in toward(view.sx) {
            for z in toward(view.sz) {
                let Some((role, shade)) = cubes[cell(x, y, z)] else { continue };
                let centre = foot + view.ex * x as f32 + view.ey * (y as f32 + 0.5) + view.ez * z as f32;
                let mut face = |free: bool, middle: V2, u: V2, v: V2, light: f32| {
                    if free {
                        let corners = [middle - u - v, middle + u - v, middle + u + v, middle - u + v];
                        faces.push(Face {
                            corners,
                            tone: Tone { role, light: shade * light, haze: tree.haze },
                            tree: ix,
                        });
                    }
                };
                face(cubes[cell(x + view.sx, y, z)].is_none(), centre + a * view.sx as f32, b, c, view.lx);
                face(cubes[cell(x, y, z + view.sz)].is_none(), centre + c * view.sz as f32, a, b, view.lz);
                face(cubes[cell(x, y + 1, z)].is_none(), centre + b, a, c, TOP_LIGHT);
            }
        }
    }
}

/// The tree under the pointer. Faces are back to front, so the last one that holds it wins.
pub fn hit(faces: &[Face], at: V2) -> Option<u32> {
    let holds = |face: &&Face| {
        let turns = (0..4).map(|ix| {
            let (a, b) = (face.corners[ix], face.corners[(ix + 1) % 4]);
            (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x)
        });
        let (mut left, mut right) = (false, false);
        turns.for_each(|turn| {
            left |= turn > 0.0;
            right |= turn < 0.0;
        });
        !(left && right)
    };
    faces.iter().rev().filter(|face| face.tree != LAND).find(holds).map(|face| face.tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(land: &Land) -> Camera {
        let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 1.0);
        camera.viewport = v2(1000.0, 700.0);
        camera.yaw.snap(0.4);
        camera.pitch.snap(0.7);
        camera.fit(land.corners(), 40.0);
        camera.step(100.0);
        camera
    }

    fn tree(form: Form, size: f32) -> Seedling {
        Seedling { seed: seed("one"), size, form, roots: 3, haze: 0.0 }
    }

    #[test]
    fn plots_never_overlap_and_stay_on_the_land() {
        for rows in [vec![1], vec![200], vec![3, 0, 41, 7, 1], vec![12; 16]] {
            let land = Land::new(&rows);
            assert_eq!(land.spots.len(), rows.iter().sum::<usize>());
            for (ix, a) in land.spots.iter().enumerate() {
                assert!(a.x > 4.0 && a.x < land.width - 4.0 && a.y > 4.0 && a.y < land.depth - 4.0, "{a:?} {rows:?}");
                let apart = |b: &V2| (a.x - b.x).abs() >= PLOT - 0.01 || (a.y - b.y).abs() >= PLOT - 0.01;
                assert!(land.spots[ix + 1..].iter().all(apart));
                assert_eq!(land.spot_at(*a), Some(ix));
            }
        }
        assert_eq!(Land::new(&[]).spots, []);
    }

    #[test]
    fn no_tree_leaves_its_plot() {
        for step in 0..=10 {
            let tree = tree(Form::Crown(Role::Foliage), step as f32 / 10.0);
            assert!(Body::new(&tree).reach() as f32 <= PLOT * 0.5, "size {step}");
            for x in [-5, 5] {
                assert!((0..20).all(|y| (-5..=5).all(|z| Body::new(&tree).cube(x, y, z).is_none())));
            }
        }
    }

    #[test]
    fn a_larger_session_is_a_taller_and_wider_tree() {
        let count = |size: f32| {
            let tree = tree(Form::Crown(Role::Foliage), size);
            let body = Body::new(&tree);
            let cells = (0..=body.top()).flat_map(|y| (-5..=5).flat_map(move |x| (-5..=5).map(move |z| (x, y, z))));
            (body.top(), cells.filter(|&(x, y, z)| body.cube(x, y, z).is_some()).count())
        };
        let sizes: Vec<_> = [0.0, 0.25, 0.5, 0.75, 1.0].map(count).into();
        assert!(sizes.windows(2).all(|pair| pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1), "{sizes:?}");
    }

    #[test]
    fn pointing_at_a_tree_finds_it() {
        let land = Land::new(&[4, 6]);
        let camera = camera(&land);
        let trees: Vec<_> = (0..10).map(|ix| tree(Form::Crown(Role::Sap), ix as f32 / 10.0)).collect();
        let faces = land.draw(&trees, &camera);
        for (ix, spot) in land.spots.iter().enumerate().take(4) {
            let at = camera.project(v3(spot.x, 1.0, spot.y));
            assert_eq!(hit(&faces, at), Some(ix as u32));
        }
        assert_eq!(hit(&faces, v2(2.0, 2.0)), None);
    }

    #[test]
    fn trees_are_drawn_back_to_front_from_any_side() {
        let land = Land::new(&[5, 5, 5]);
        let mut camera = camera(&land);
        let trees = vec![tree(Form::Crown(Role::Foliage), 0.6); 15];
        for step in 0..8 {
            camera.yaw.snap(step as f32 * 0.8);
            let faces = land.draw(&trees, &camera);
            let mut order: Vec<u32> = faces.iter().map(|face| face.tree).filter(|tree| *tree != LAND).collect();
            order.dedup();
            let low = |ix: &u32| camera.project(v3(land.spots[*ix as usize].x, 0.0, land.spots[*ix as usize].y)).y;
            assert!(order.windows(2).all(|pair| low(&pair[0]) <= low(&pair[1])));
        }
    }

    #[test]
    fn the_newest_row_is_in_front_and_time_runs_to_the_right() {
        let land = Land::new(&[3, 9, 2]);
        let camera = camera(&land);
        let at = |ix: usize| camera.project(v3(land.spots[ix].x, 0.0, land.spots[ix].y));
        assert!(at(0).y > at(3).y && at(3).y > at(12).y);
        assert!(at(0).x < at(1).x && at(1).x < at(2).x);
        assert!(land.rows[0].0 > land.rows[1].1 && land.rows[1].0 > land.rows[2].1);
    }

    #[test]
    fn a_full_forest_stays_small_enough_to_draw() {
        let land = Land::new(&[50; 4]);
        let faces = land.draw(&vec![tree(Form::Crown(Role::Foliage), 1.0); 200], &camera(&land));
        assert!(faces.len() < 80_000, "{}", faces.len());
        let one = Land::new(&[1]);
        assert!(one.draw(&[tree(Form::Stump, 0.0)], &camera(&one)).len() > 20);
    }

    #[test]
    fn states_can_be_told_apart_by_shape() {
        let whole = Body::new(&tree(Form::Crown(Role::Foliage), 0.7)).top();
        assert!(Body::new(&tree(Form::Cut, 0.7)).top() < whole);
        assert!(Body::new(&tree(Form::Stump, 0.7)).top() < 2);
        let bare = tree(Form::Bare, 0.7);
        let body = Body::new(&bare);
        assert!(body.cube(0, body.top(), 0).is_some_and(|(role, _)| role == Role::Error));
    }
}
