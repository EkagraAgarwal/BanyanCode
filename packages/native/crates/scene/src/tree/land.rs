//! What the tree stands on, and the small still things around it.

use super::Role;
use super::look::{Detail, Ground, Hue, Look, Season, Species};
use super::shape::Tree;
use super::voxel::{Cube, NX, NZ, OY, Voxels, cell, grass_cube, hash3, inb, share, soil_cube};
use crate::math::Rng;

/// Cubes from the trunk to the shore.
const RADIUS: f32 = 16.0;

/// One column of ground.
struct Column {
    /// Layers below the usual surface.
    drop: i32,
    /// Layers of ground under the top one.
    deep: i32,
    top: Option<Hue>,
    side: Option<Hue>,
}

impl Voxels {
    pub(super) fn land(&mut self, tree: &Tree) {
        let look = tree.look;
        let born = tree.opened - 9.0;
        match (look.species, look.ground) {
            (Species::Bonsai, ground) => self.tray(ground, born),
            (_, Ground::Grass) => self.island(tree),
            (_, ground) => self.shore(ground, born),
        }
        let kinds = [Detail::Rocks, Detail::Mushrooms, Detail::Flowers, Detail::Tufts];
        for kind in kinds.into_iter().filter(|kind| look.has(*kind)) {
            self.scatter(kind, born);
        }
        if look.has(Detail::FallenLeaves) {
            self.fallen_leaves(look);
        }
    }

    fn column(&mut self, x: i32, z: i32, column: &Column, born: f32) {
        let grain = share(hash3(x + 71, 5, z + 31));
        // Tiles of three by three read as laid stone.
        let tile = share(hash3(x.div_euclid(3), 9, z.div_euclid(3)));
        let shade = if column.top == Some(Hue::Stone) { 0.88 + tile * 0.2 } else { 0.94 + grain * 0.12 };
        let mut top = grass_cube(x, z, shade, born);
        top.y -= column.drop as u8;
        top.hue = column.top;
        self.set_cube(top);
        for y in 2..=column.deep.min(OY - 2) + 1 {
            if y <= column.drop + 1 {
                continue;
            }
            let mut below = soil_cube(x, z, y, 0.9 + grain * 0.2, born);
            below.hue = column.side;
            self.set_cube(below);
        }
    }

    fn shore(&mut self, ground: Ground, born: f32) {
        let size = if ground == Ground::Floating { RADIUS * 0.74 } else { RADIUS };
        let around = RADIUS as i32;
        for x in -around..=around {
            for z in -around..=around {
                let angle = (z as f32).atan2(x as f32);
                let away = (x as f32).hypot(z as f32);
                let ragged = (angle * 3.0 + 1.0).sin() * 1.1 + (angle * 5.0).sin() * 0.8;
                let edge = match ground {
                    Ground::Plate => size - 1.6,
                    Ground::Water => size - 0.6,
                    _ => size - 1.5 + ragged * size / RADIUS,
                };
                if away > edge {
                    continue;
                }
                let inner = 1.0 - away / edge;
                let grain = share(hash3(x, 3, z));
                let bowl = |most: f32| (((1.0 - (away / edge).powi(2)) * most) + grain * 1.2 + 0.6) as i32;
                let column = match ground {
                    Ground::Sand => Column { drop: 0, deep: bowl(4.0), top: Some(Hue::Sand), side: Some(Hue::Sand) },
                    Ground::Stone => {
                        Column { drop: 0, deep: bowl(4.0), top: Some(Hue::Stone), side: Some(Hue::StoneDark) }
                    }
                    Ground::Plate => Column { drop: 0, deep: 0, top: Some(Hue::Stone), side: None },
                    Ground::Water => shoreline(away, edge * 0.64 + ragged * 0.7),
                    Ground::Floating | Ground::Grass => {
                        let deep = (inner.powf(0.75) * 7.5 + grain * 1.4) as i32;
                        Column { drop: 0, deep, top: None, side: (deep > 3 && grain < 0.3).then_some(Hue::StoneDark) }
                    }
                };
                self.column(x, z, &column, born);
            }
        }
    }

    /// The pot a bonsai grows in, on four feet.
    fn tray(&mut self, ground: Ground, born: f32) {
        let (wide, deep) = (10i32, 7i32);
        let top = match ground {
            Ground::Grass | Ground::Floating => None,
            Ground::Sand => Some(Hue::Sand),
            Ground::Stone | Ground::Plate => Some(Hue::Stone),
            Ground::Water => Some(Hue::Water),
        };
        for x in -wide..=wide {
            for z in -deep..=deep {
                let corner = (x.abs() - wide + 1).max(0) + (z.abs() - deep + 1).max(0);
                if corner > 1 {
                    continue;
                }
                let rim = x.abs() == wide || z.abs() == deep || (x.abs() == wide - 1 && z.abs() == deep - 1);
                let column = Column { drop: 0, deep: 2, top: if rim { Some(Hue::Tray) } else { top }, side: Some(Hue::Tray) };
                self.column(x, z, &column, born);
                let foot = (wide - 4..wide - 1).contains(&x.abs()) && (deep - 3..deep).contains(&z.abs());
                if foot {
                    let mut cube = soil_cube(x, z, 4, 0.85, born);
                    cube.hue = Some(Hue::Tray);
                    self.set_cube(cube);
                }
            }
        }
    }

    /// Whether this is open ground with nothing on it.
    fn open_ground(&self, x: i32, z: i32) -> bool {
        let (gx, gz) = (x + NX / 2, z + NZ / 2);
        if !inb(gx, OY + 2, gz) || !(OY..OY + 3).all(|y| self.cell_free(gx, y, gz)) {
            return false;
        }
        let slot = self.index[cell(gx, OY - 1, gz)];
        usize::try_from(slot).is_ok_and(|slot| {
            let cube = &self.all[slot];
            cube.role == Role::Grass && !matches!(cube.hue, Some(Hue::Water | Hue::Tray))
        })
    }

    fn scatter(&mut self, kind: Detail, born: f32) {
        let (name, count) = match kind {
            Detail::Rocks => ("rocks", 6),
            Detail::Tufts => ("tufts", 16),
            Detail::Flowers => ("flowers", 11),
            Detail::Mushrooms => ("mushrooms", 6),
            Detail::FallenLeaves => return,
        };
        let mut rng = Rng::from_text(name);
        let mut put = 0;
        // A tray has room for fewer than an island, so give up after a while.
        for _ in 0..count * 8 {
            if put == count {
                return;
            }
            let (angle, away) = (rng.unit() * std::f32::consts::TAU, 5.0 + rng.unit().sqrt() * 9.5);
            let (x, z) = ((angle.cos() * away).round() as i32, (angle.sin() * away).round() as i32);
            if !self.open_ground(x, z) {
                continue;
            }
            put += 1;
            let shade = 0.92 + rng.unit() * 0.16;
            match kind {
                Detail::Rocks => {
                    self.thing(x, 0, z, Hue::Stone, shade, born);
                    if self.open_ground(x + 1, z) {
                        self.thing(x + 1, 0, z, Hue::Stone, shade * 0.92, born);
                    }
                    if put % 2 == 0 && self.open_ground(x, z + 1) {
                        self.thing(x, 0, z + 1, Hue::StoneDark, shade, born);
                        self.thing(x, 1, z, Hue::Stone, shade * 1.05, born);
                    }
                }
                Detail::Mushrooms => {
                    self.thing(x, 0, z, Hue::PaleBark, 1.0, born);
                    self.thing(x, 1, z, Hue::Cap, shade, born);
                }
                Detail::Flowers => {
                    self.thing(x, 0, z, Hue::Tuft, 0.9, born);
                    self.thing(x, 1, z, Hue::Flower, shade, born);
                }
                _ => self.thing(x, 0, z, Hue::Tuft, shade, born),
            }
        }
    }

    fn thing(&mut self, x: i32, up: i32, z: i32, hue: Hue, shade: f32, born: f32) {
        let ground = grass_cube(x, z, shade, born);
        self.set_cube(Cube { y: ground.y + 1 + up as u8, hue: Some(hue), ..ground });
    }

    fn fallen_leaves(&mut self, look: Look) {
        for ix in 0..self.all.len() {
            let cube = self.all[ix];
            let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
            let ground = cube.role == Role::Grass && y == OY - 1 && !matches!(cube.hue, Some(Hue::Water | Hue::Tray));
            let grain = share(hash3(x + 17, y, z + 53));
            if !ground || grain > 0.16 {
                continue;
            }
            let own = grain / 0.16;
            self.all[ix].hue = Some(match look.season {
                Season::Spring if own < 0.5 => Hue::BlossomLight,
                Season::Spring => Hue::Blossom,
                Season::Summer if own < 0.6 => Hue::Tuft,
                _ if own < 0.35 => Hue::Gold,
                _ if own < 0.7 => Hue::Orange,
                _ => Hue::Rust,
            });
        }
    }
}

/// Grass, then a strip of sand, then water one step lower.
fn shoreline(away: f32, land: f32) -> Column {
    if away < land - 1.6 {
        return Column { drop: 0, deep: 2, top: None, side: None };
    }
    if away < land {
        return Column { drop: 0, deep: 2, top: Some(Hue::Sand), side: Some(Hue::Sand) };
    }
    Column { drop: 1, deep: 2, top: Some(Hue::Water), side: Some(Hue::WaterDeep) }
}
