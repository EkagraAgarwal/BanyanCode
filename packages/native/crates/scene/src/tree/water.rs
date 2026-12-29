//! The main island water: pond, sand rim, stream and waterfall.
//!
//! All water lives here, apart from the tempo. The caller asks which
//! water cells exist and how fast they flow. Flow is a phase in the
//! facets, never a rebuild: the static scene stands while water tones
//! shift. A larger waterfall will replace main_cells later without
//! touching that arrangement.

use super::voxel::h3;

/// Pond centre in cells from the main island centre.
pub(super) const POND: (f32, f32) = (2.6, 9.2);
/// Lowest cell of the waterfall.
pub(super) const FALL_BOTTOM: i32 = -9;
/// Tone shifts per second while time is alive.
pub(super) const FLOW_SPEED: f32 = 3.5;

/// The main island water cells, in main-island cell coordinates with
/// the grass top at y = -1: water first, then the sand rim.
pub(super) struct MainWater {
    pub water: Vec<(i32, i32, i32)>,
    pub sand: Vec<(i32, i32, i32)>,
}

/// Works out the pond, its rim, the stream and the fall. The closure
/// says whether a cell is part of the island top.
pub(super) fn main_cells(island: impl Fn(i32, i32) -> bool) -> MainWater {
    let mut water = Vec::new();
    let mut sand = Vec::new();
    let (pcx, pcz) = POND;
    for x in -6..=6 {
        for z in -6..=6 {
            let wx = (pcx + x as f32).round() as i32;
            let wz = (pcz + z as f32).round() as i32;
            if !island(wx, wz) {
                continue;
            }
            let dd = (x as f32).hypot(z as f32) + (h3(x * 7 + 2, 41, z * 7 - 3) - 0.5) * 1.3;
            if dd <= 3.2 {
                water.push((wx, -1, wz));
            } else if dd <= 4.3 {
                sand.push((wx, -1, wz));
            }
        }
    }
    // The stream leaves the pond toward the edge; where the island ends,
    // the water falls in two columns.
    let (dx, dz) = (1.62f32.cos(), 1.62f32.sin());
    let mut t = 2.0f32;
    while t <= 11.0 {
        let wx = (pcx + dx * t).round() as i32;
        let wz = (pcz + dz * t).round() as i32;
        if island(wx, wz) {
            water.push((wx, -1, wz));
        } else {
            let side = ((-dz).round() as i32, dx.round() as i32);
            for (cx, cz) in [(wx, wz), (wx + side.0, wz + side.1)] {
                let mut y = -1;
                while y >= FALL_BOTTOM {
                    water.push((cx, y, cz));
                    y -= 1;
                }
            }
            break;
        }
        t += 0.3;
    }
    MainWater { water, sand }
}

/// The flow phase at this moment: 0, 1 or 2. Still when time is not alive.
pub(super) fn flow_phase(now: f32, alive: bool) -> u8 {
    if !alive {
        return 0;
    }
    ((now.max(0.0) * FLOW_SPEED).floor() as i64).rem_euclid(3) as u8
}
