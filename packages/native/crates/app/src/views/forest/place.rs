//! Where every session's island stands, and where that is on the screen.
//!
//! Rows run into the distance, the newest in front. Every row is a fixed share smaller than the one before it, so
//! moving one row on looks the same wherever you are, and thousands of sessions fit between here and the horizon.

use banyan_client::Millis;
use banyan_scene::math::{V2, v2};

/// How much larger a row is than the one behind it.
const RATIO: f32 = 1.5;
/// The front row's islands and the space each one has, in pixels.
pub const ISLAND: V2 = V2 { x: 184.0, y: 180.0 };
const CELL: f32 = 250.0;
/// Room under an island for its name.
const NAME: f32 = 34.0;
const TOP: f32 = 92.0;
const FOOT: f32 = 96.0;
/// Rows further back than this are over the horizon.
pub const FAR: f32 = 8.0;
/// Rows this far in front have left the screen.
pub const NEAR: f32 = -1.4;
const DAY: f64 = 86_400_000.0;

/// How many islands stand side by side in a window this wide.
pub fn columns(wide: f32) -> usize {
    (((wide - 220.0) / CELL).floor() as usize).clamp(2, 9)
}

/// One island's place: its row, and how many cells it is from the middle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub row: f32,
    pub across: f32,
}

/// One stretch of time: its name and the row it starts at.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    pub name: String,
    pub row: usize,
    pub count: usize,
}

/// Gives every session a spot, in the order given, newest first. A new stretch of time starts a new row.
pub fn arrange(updated: &[Millis], now: Millis, offset: Millis, columns: usize) -> (Vec<Spot>, Vec<Stretch>) {
    let mut stretches: Vec<Stretch> = Vec::new();
    let names: Vec<String> = updated.iter().map(|at| stretch(*at, now, offset)).collect();
    let mut spots = Vec::with_capacity(updated.len());
    let mut row = 0;
    for same in names.chunk_by(|a, b| a == b) {
        stretches.push(Stretch { name: same[0].clone(), row, count: same.len() });
        for line in (0..same.len()).collect::<Vec<_>>().chunks(columns.max(1)) {
            // Every other row steps aside, so an island looks out between the two in front of it.
            let aside = if line.len() < columns { 0.0 } else { [-0.22, 0.22][row % 2] };
            let middle = (line.len() - 1) as f32 * 0.5;
            spots.extend((0..line.len()).map(|ix| Spot { row: row as f32, across: ix as f32 - middle + aside }));
            row += 1;
        }
    }
    (spots, stretches)
}

/// "Today", "Yesterday", "This week", "Last week", then months.
fn stretch(at: Millis, now: Millis, offset: Millis) -> String {
    let day = |at: Millis| ((at + offset) / DAY).floor();
    match day(now) - day(at) {
        days if days < 1.0 => "Today".to_owned(),
        days if days < 2.0 => "Yesterday".to_owned(),
        days if days < 7.0 => "This week".to_owned(),
        days if days < 14.0 => "Last week".to_owned(),
        _ => {
            let (year, month) = month_of(day(at) as i64);
            let name = MONTHS[month];
            if month_of(day(now) as i64).0 == year { name.to_owned() } else { format!("{name} {year}") }
        }
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The year and the month, from 0, of a day counted from 1970.
fn month_of(day: i64) -> (i64, usize) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let shifted = (5 * doy + 2) / 153;
    let month = (shifted + 2) % 12;
    (yoe + era * 400 + i64::from(month < 2), month as usize)
}

/// Looks along the rows from just in front of row `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    pub at: f32,
    pub room: V2,
}

/// An island on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    /// The middle of its lower edge.
    pub foot: V2,
    pub scale: f32,
    /// How clear it is: the distance and the very front are faint.
    pub clear: f32,
    /// The width it and its name have before the next island's begin.
    pub space: f32,
}

impl Eye {
    /// How high on the screen a stretch of time that starts at this row begins, and how clear its line is.
    pub fn begins(&self, row: usize) -> Option<(f32, f32)> {
        let seen = self.see(Spot { row: row as f32 - 0.46, across: 0.0 })?;
        Some((seen.foot.y, seen.clear))
    }

    pub fn see(&self, spot: Spot) -> Option<Seen> {
        let deep = spot.row - self.at;
        if !(NEAR..FAR).contains(&deep) {
            return None;
        }
        let scale = RATIO.powf(-deep);
        // The front row fits short windows too.
        let fall = (self.room.y - TOP - FOOT).max(180.0);
        // Rows narrow more slowly than their islands shrink, which keeps the distance readable.
        let spread = scale.powf(0.62);
        let fits = (fall * (1.0 - 1.0 / RATIO) / (ISLAND.y + NAME)).min(1.0);
        let near = ((deep - NEAR) / -NEAR).clamp(0.0, 1.0);
        let far = ((FAR - deep) / (FAR - 1.0)).clamp(0.0, 1.0);
        Some(Seen {
            foot: v2(self.room.x * 0.5 + spot.across * CELL * spread, TOP + fall * scale),
            scale: scale * fits,
            clear: if deep < 0.0 { near } else { far.powf(1.3) },
            space: CELL * spread,
        })
    }
}

/// How large a tree stands on an island after this much work, from 0.6 to 1.
pub fn stature(tokens: f64) -> f32 {
    let t = ((tokens.max(1.0).log10() - 4.0) / 3.0).clamp(0.0, 1.0);
    0.6 + 0.4 * t as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Millis = 1_798_675_200_000.0; // 2026-12-31 00:00 UTC

    fn eye(at: f32) -> Eye {
        Eye { at, room: v2(1440.0, 860.0) }
    }

    #[test]
    fn months_and_years_are_right() {
        assert_eq!(month_of(0), (1970, 0));
        assert_eq!(month_of(-1), (1969, 11));
        assert_eq!(month_of((NOW / DAY) as i64), (2026, 11));
        assert_eq!(month_of((NOW / DAY) as i64 + 1), (2027, 0));
        assert_eq!(month_of(19_782), (2024, 1)); // 2024-02-29
    }

    #[test]
    fn a_new_stretch_of_time_starts_a_new_row() {
        let updated = [0.1, 0.2, 0.3, 1.2, 3.0, 40.0, 400.0].map(|days| NOW + DAY * 0.5 - days * DAY);
        let (spots, stretches) = arrange(&updated, NOW + DAY * 0.5, 0.0, 2);
        let names: Vec<_> = stretches.iter().map(|stretch| (stretch.name.as_str(), stretch.row)).collect();
        assert_eq!(names, [("Today", 0), ("Yesterday", 2), ("This week", 3), ("November", 4), ("November 2025", 5)]);
        assert_eq!(spots.iter().map(|spot| spot.row).collect::<Vec<_>>(), [0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(arrange(&[], NOW, 0.0, 4), (Vec::new(), Vec::new()));
    }

    #[test]
    fn one_row_on_looks_the_same_everywhere() {
        let spot = |row| Spot { row, across: 1.0 };
        let (a, b) = (eye(0.0).see(spot(2.0)).unwrap(), eye(7.0).see(spot(9.0)).unwrap());
        assert!(a.foot.distance(b.foot) < 0.01 && (a.scale - b.scale).abs() < 1e-5);
    }

    #[test]
    fn far_rows_are_higher_smaller_and_fainter_and_end() {
        let rows: Vec<Seen> = (0..8).filter_map(|row| eye(0.0).see(Spot { row: row as f32, across: 0.0 })).collect();
        assert_eq!(rows.len(), 8);
        for pair in rows.windows(2) {
            assert!(pair[1].foot.y < pair[0].foot.y && pair[1].scale < pair[0].scale);
        }
        // The two rows in front are both quite clear.
        assert_eq!((rows[0].clear, rows[1].clear), (1.0, 1.0));
        assert!(rows[1..].windows(2).all(|pair| pair[1].clear < pair[0].clear));
        assert_eq!(eye(0.0).see(Spot { row: 9.0, across: 0.0 }), None);
        assert_eq!(eye(5.0).see(Spot { row: 3.0, across: 0.0 }), None);
    }

    #[test]
    fn a_row_stands_clear_of_the_names_behind_it() {
        // The tops of the front islands stay below the feet of the row behind.
        for (pair, high) in (0..5).flat_map(|pair| [(pair, 540.0), (pair, 860.0), (pair, 1300.0)]) {
            let eye = Eye { at: 0.0, room: v2(1200.0, high) };
            let near = eye.see(Spot { row: pair as f32, across: 0.0 }).unwrap();
            let far = eye.see(Spot { row: pair as f32 + 1.0, across: 0.0 }).unwrap();
            assert!(near.foot.y - ISLAND.y * near.scale > far.foot.y, "{pair} at {high}");
        }
    }

    #[test]
    fn more_work_grows_a_larger_tree() {
        assert_eq!(stature(0.0), 0.6);
        assert!(stature(100_000.0) > stature(20_000.0));
        assert_eq!(stature(1e9), 1.0);
    }
}
