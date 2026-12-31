//! A small picture of one agent's tree, for its row on the Agents page.
//!
//! The Grove draws thousands of faces every frame it moves. A row never moves, so its tree is
//! drawn once into pixels on a background thread and shown as an ordinary picture.

use std::collections::HashMap;
use std::sync::Arc;

use banyan_client::Id;
use banyan_scene::Camera;
use banyan_scene::anim::Follow;
use banyan_scene::math::{V2, v2, v3};
use banyan_scene::tree::{Facet, Growth, LeafInput, LimbInput, Role, Shape, Tone, Tree, Voxels};
use gpui_kit::{Context, RenderImage, Rgba, Task};
use image::{Frame, Rgba as Pixel, RgbaImage};

use crate::theme::{SceneColours, scene_row};

/// The picture's size on the page.
pub const SIZE: (f32, f32) = (52.0, 58.0);
/// Pixels for each unit of size. Two is sharp on every common display scale.
const DENSITY: usize = 2;
/// Points looked at along each side of a pixel, which smooths the edges.
const SAMPLES: usize = 3;
/// Leaves beyond this add nothing at this size.
const MOST_LEAVES: usize = 48;

/// All that decides how a portrait looks. An equal look is never drawn again.
#[derive(Clone, PartialEq)]
pub struct Look {
    pub tree: Whose,
    pub state: Growth,
    pub leaves: Vec<(Role, bool)>,
    pub colours: SceneColours,
    /// In blossom, as when its work is done.
    pub bloom: bool,
}

/// Whose tree it is, which decides its size and shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Whose {
    /// The large tree with the pond, seen after this many quarter turns.
    Lead(u8),
    /// A smaller tree. Each place in the family has its own shape.
    Agent(u8),
}

#[derive(Default)]
pub struct Portraits {
    drawn: HashMap<Id, (Look, Arc<RenderImage>)>,
    drawing: HashMap<Id, (Look, Task<()>)>,
}

impl Portraits {
    /// The newest picture there is. A changed look is drawn in the background and replaces it.
    pub fn of(&mut self, id: &Id, mut look: Look, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if look.leaves.len() > MOST_LEAVES {
            look.leaves = look.leaves.split_off(look.leaves.len() - MOST_LEAVES);
        }
        let shown = self.drawn.get(id);
        let known = shown.is_some_and(|(known, _)| *known == look);
        // One at a time for each agent. The next frame asks again when the look moved on meanwhile.
        if !known && !self.drawing.contains_key(id) {
            let (target, wanted) = (id.clone(), look.clone());
            let task = cx.spawn(async move |portraits, cx| {
                let picture = cx.background_executor().spawn(async move { draw(&wanted, SIZE) }).await;
                portraits
                    .update(cx, |portraits, cx| {
                        let Some((look, _)) = portraits.drawing.remove(&target) else { return };
                        let picture = Arc::new(RenderImage::new(vec![Frame::new(picture)]));
                        if let Some((_, old)) = portraits.drawn.insert(target, (look, picture)) {
                            cx.drop_image(old, None);
                        }
                        cx.notify();
                    })
                    .ok();
            });
            self.drawing.insert(id.clone(), (look, task));
        }
        shown.map(|(_, picture)| picture.clone())
    }

    /// Lets go of the pictures of agents that are no longer in the open session.
    pub fn keep(&mut self, ids: &[Id], cx: &mut Context<Self>) {
        self.drawing.retain(|id, _| ids.contains(id));
        let gone: Vec<Id> = self.drawn.keys().filter(|id| !ids.contains(id)).cloned().collect();
        for id in gone {
            if let Some((_, picture)) = self.drawn.remove(&id) {
                cx.drop_image(picture, None);
            }
        }
    }
}

struct Face {
    corners: [V2; 4],
    colour: [f32; 3],
}

/// A whole tree with its agents at one moment.
#[derive(Clone, PartialEq)]
pub struct Scene {
    pub limbs: Vec<LimbInput>,
    pub leaves: Vec<LeafInput>,
    pub shape: Shape,
    pub colours: SceneColours,
    pub bloom: bool,
    /// The moment to draw, and one by which everything has grown, which decides the scale.
    pub now: f32,
    pub whole: f32,
}

pub fn draw_scene(scene: &Scene, size: (f32, f32)) -> RgbaImage {
    let mut tree = Tree::new(-1000.0);
    tree.sync(&scene.limbs, &scene.leaves);
    tree.bloom(scene.bloom.then_some(-900.0));
    let mut voxels = Voxels::default();
    voxels.sync(&tree, scene.shape);
    let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 80.0);
    camera.viewport = v2(400.0, 400.0);
    let mut faces = |now: f32| -> Vec<Face> {
        let frame = voxels.facets(&tree, scene.shape, now, &camera, false, 1.0);
        let face = |facet: &Facet| Face { corners: facet.corners, colour: colour(&scene.colours, &facet.tone) };
        frame.facets.iter().map(face).collect()
    };
    let edges = edges(&faces(scene.whole));
    pixels(size, |room| fitted(faces(scene.now), edges, room))
}

/// The tree in the byte order the renderer wants: blue, green, red, alpha.
pub fn draw(look: &Look, size: (f32, f32)) -> RgbaImage {
    let faces = faces(look);
    let edges = edges(&faces);
    pixels(size, |room| fitted(faces, edges, room))
}

fn pixels(size: (f32, f32), faces: impl FnOnce(V2) -> Vec<Face>) -> RgbaImage {
    let (wide, high) = (size.0 as usize * DENSITY, size.1 as usize * DENSITY);
    let faces = faces(v2((wide * SAMPLES) as f32, (high * SAMPLES) as f32));
    let mut fine: Vec<Option<[f32; 3]>> = vec![None; wide * SAMPLES * high * SAMPLES];
    for face in &faces {
        fill(face, wide * SAMPLES, high * SAMPLES, &mut fine);
    }
    let parts = (SAMPLES * SAMPLES) as f32;
    RgbaImage::from_fn(wide as u32, high as u32, |x, y| {
        let (mut sum, mut hits) = ([0.0_f32; 3], 0.0_f32);
        for row in 0..SAMPLES {
            for column in 0..SAMPLES {
                let at = (y as usize * SAMPLES + row) * wide * SAMPLES + x as usize * SAMPLES + column;
                if let Some(colour) = fine[at] {
                    hits += 1.0;
                    for (total, part) in sum.iter_mut().zip(colour) {
                        *total += part;
                    }
                }
            }
        }
        if hits == 0.0 {
            return Pixel([0; 4]);
        }
        let byte = |total: f32| (total / hits * 255.0).round().clamp(0.0, 255.0) as u8;
        Pixel([byte(sum[2]), byte(sum[1]), byte(sum[0]), (hits / parts * 255.0).round() as u8])
    })
}

/// Back to front, so later faces cover earlier ones.
fn faces(look: &Look) -> Vec<Face> {
    let limb =
        |id: &str, parent, state| LimbInput { id: id.to_owned(), parent, born: -1000.0, ended: Some(-900.0), state };
    // A subagent's tree has its own shape, which needs a lead beside it. Only its own cubes are kept.
    let (own, turns) = match look.tree {
        Whose::Lead(turns) => (0, turns),
        Whose::Agent(place) => (u16::from(place.max(1)), 0),
    };
    let mut limbs = vec![limb("lead", None, Growth::Resting)];
    limbs.extend((1..=own).map(|_| limb("agent", Some(0), Growth::Resting)));
    limbs[own as usize].state = look.state;
    let leaves: Vec<LeafInput> = look
        .leaves
        .iter()
        .enumerate()
        .map(|(ix, (role, failed))| LeafInput {
            key: format!("{ix}"),
            limb: usize::from(own),
            role: *role,
            born: -900.0,
            failed: *failed,
            live: false,
        })
        .collect();
    let mut tree = Tree::new(-1000.0);
    tree.sync(&limbs, &leaves);
    tree.bloom(look.bloom.then_some(-900.0));
    let mut voxels = Voxels::default();
    voxels.sync(&tree, Shape::Banyan);
    let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 80.0);
    camera.yaw = Follow::at(camera.yaw.value + f32::from(turns) * std::f32::consts::FRAC_PI_2);
    camera.viewport = v2(400.0, 400.0);
    let frame = voxels.facets(&tree, Shape::Banyan, 0.0, &camera, false, 1.0);
    let kept = || frame.facets.iter().filter(|facet| facet.island && (own == 0 || facet.limb == own));
    let top = |facet: &Facet| facet.corners.iter().fold(f32::MAX, |top, corner| top.min(corner.y));
    // The tick or cross over an agent's tree would take half of the picture, and words beside it say the same.
    let crown = kept().filter(|facet| matches!(facet.tone.role, Role::Wood | Role::Foliage)).map(top);
    let crown = crown.fold(f32::MAX, f32::min);
    kept()
        .filter(|facet| top(facet) >= crown || matches!(facet.tone.role, Role::Wood | Role::Foliage))
        .map(|facet| Face { corners: facet.corners, colour: colour(&look.colours, &facet.tone) })
        .collect()
}

fn colour(colours: &SceneColours, tone: &Tone) -> [f32; 3] {
    let pick = if tone.role == Role::Flower { 0 } else { tone.pick.min(2) as usize };
    let colour: Rgba = colours.tones[scene_row(tone.role, tone.pick)][pick][tone.face.min(2) as usize].into();
    [colour.r, colour.g, colour.b].map(|part| (part * tone.glow).min(1.0))
}

/// The least and most a corner of these faces reaches.
fn edges(faces: &[Face]) -> (V2, V2) {
    let corners = faces.iter().flat_map(|face| face.corners);
    corners.fold((v2(f32::MAX, f32::MAX), v2(f32::MIN, f32::MIN)), |(least, most), at| {
        (v2(least.x.min(at.x), least.y.min(at.y)), v2(most.x.max(at.x), most.y.max(at.y)))
    })
}

/// Scales the faces so that what lies between the edges fills the picture, standing on its lower edge.
fn fitted(mut faces: Vec<Face>, (least, most): (V2, V2), room: V2) -> Vec<Face> {
    let size = most - least;
    if !(size.x > 0.0 && size.y > 0.0) {
        return Vec::new();
    }
    let scale = (room.x / size.x).min(room.y / size.y);
    let shift = v2((room.x - size.x * scale) * 0.5, room.y - size.y * scale);
    for face in &mut faces {
        face.corners = face.corners.map(|corner| (corner - least) * scale + shift);
    }
    faces
}

/// Colours every point whose centre lies in a face, whichever way its corners turn.
fn fill(face: &Face, wide: usize, high: usize, into: &mut [Option<[f32; 3]>]) {
    let [a, b, c, d] = face.corners;
    let top = a.y.min(b.y).min(c.y).min(d.y).floor().max(0.0) as usize;
    let bottom = (a.y.max(b.y).max(c.y).max(d.y).ceil().max(0.0) as usize).min(high);
    for y in top..bottom {
        let line = y as f32 + 0.5;
        // Where the line crosses the outline. A convex face is crossed twice.
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for (from, to) in [(a, b), (b, c), (c, d), (d, a)] {
            if (from.y <= line) != (to.y <= line) {
                let x = from.x + (line - from.y) / (to.y - from.y) * (to.x - from.x);
                left = left.min(x);
                right = right.max(x);
            }
        }
        if left > right {
            continue;
        }
        let first = (left - 0.5).ceil().max(0.0) as usize;
        let last = ((right + 0.5).floor().max(0.0) as usize).min(wide);
        if first < last {
            into[y * wide + first..y * wide + last].fill(Some(face.colour));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(tree: Whose, state: Growth) -> Look {
        let leaves = vec![(Role::Read, false), (Role::Edit, false), (Role::Shell, true)];
        Look { tree, state, leaves, colours: SceneColours::deep_forest(), bloom: false }
    }

    #[test]
    fn a_tree_in_blossom_keeps_its_place_and_gains_pale_flowers() {
        let bare = look(Whose::Lead(0), Growth::Resting);
        let pale = |picture: &RgbaImage| picture.pixels().filter(|pixel| pixel[2] > 230 && pixel[0] > 150).count();
        let (before, after) = (draw(&bare, SIZE), draw(&Look { bloom: true, ..bare }, SIZE));
        assert!(pale(&after) > pale(&before) + 20, "{} {}", pale(&before), pale(&after));
        // Most of the picture is the same tree in the same place.
        let same = before.pixels().zip(after.pixels()).filter(|(before, after)| before == after).count();
        assert!(same > before.pixels().count() * 7 / 10, "{same}");
    }

    #[test]
    fn a_portrait_fills_its_frame_and_leaves_the_corners_clear() {
        for lead in [Whose::Lead(0), Whose::Lead(1), Whose::Agent(1), Whose::Agent(3)] {
            let picture = draw(&look(lead, Growth::Growing), SIZE);
            assert_eq!(picture.dimensions(), (104, 116));
            assert_eq!(picture.get_pixel(0, 0)[3], 0, "{lead:?}");
            let drawn = picture.pixels().filter(|pixel| pixel[3] > 128).count();
            assert!(drawn > 104 * 116 / 4, "{lead:?}: {drawn}");
            let columns: Vec<u32> =
                picture.enumerate_pixels().filter(|(.., pixel)| pixel[3] > 128).map(|(x, ..)| x).collect();
            let rows = picture.enumerate_pixels().filter(|(.., pixel)| pixel[3] > 128).map(|(_, y, _)| y);
            let wide = columns.iter().max().zip(columns.iter().min()).map_or(0, |(most, least)| most - least);
            let high = rows.clone().max().zip(rows.min()).map_or(0, |(most, least)| most - least);
            assert!(wide > 98 || high > 110, "{lead:?}: {wide} by {high}");
        }
    }

    #[test]
    fn a_failed_agent_looks_different() {
        let agent = |state| draw(&look(Whose::Agent(1), state), SIZE);
        assert_ne!(agent(Growth::Growing), agent(Growth::Failed));
    }

    #[test]
    fn turns_and_places_give_different_trees() {
        let trees = [Whose::Lead(0), Whose::Lead(1), Whose::Agent(1), Whose::Agent(2), Whose::Agent(3)];
        let drawn: Vec<RgbaImage> = trees.iter().map(|tree| draw(&look(*tree, Growth::Resting), SIZE)).collect();
        for (ix, one) in drawn.iter().enumerate() {
            assert!(!drawn[..ix].contains(one), "{:?}", trees[ix]);
        }
    }
}
