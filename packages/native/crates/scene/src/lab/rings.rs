//! A trunk cut across, on a grid of square cells: one ring per turn, the oldest in the middle.

use std::f32::consts::TAU;

use crate::math::{V2, v2};

/// Cells of plain wood in the very middle.
const PITH: f32 = 2.0;
/// Cells of bark around the last ring.
const BARK: f32 = 1.6;
/// The dark line that ends every ring.
const LINE: f32 = 1.0;
/// A single step never makes a ring thicker than this, so short sessions stay modest.
const THICKEST: f32 = 2.6;

/// What one step leaves in its ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A step, coloured by the app with this key.
    Kind(u8),
    /// It failed.
    Scar,
    /// The user had to answer, so nothing grew.
    Gap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// Wood that stands for nothing: the middle, and turns without steps.
    Wood,
    /// The dark line between two turns.
    Line,
    Bark,
    Mark(Mark),
}

#[derive(Clone, Debug, Default)]
pub struct Ring {
    /// How much was done, in the unit the thickness shows.
    pub work: f32,
    pub marks: Vec<Mark>,
}

/// Cells next to each other in one row that look the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    pub x: i32,
    pub y: i32,
    pub len: i32,
    pub ring: Option<usize>,
    pub cell: Cell,
    /// -1, 0 or 1: a touch darker or lighter, so the cells show.
    pub grain: i8,
}

/// Cells of thickness per unit of work, so that the largest of these trunks has about `radius` cells.
pub fn scale(trunks: &[Vec<Ring>], radius: f32) -> f32 {
    let fits = |rings: &Vec<Ring>| {
        let work: f32 = rings.iter().map(|ring| ring.work).sum();
        // Every ring keeps a line and one cell, however little was done in it.
        let room = (radius - PITH - BARK - rings.len() as f32 * LINE).max(rings.len() as f32);
        if work > 0.0 { room / work } else { f32::INFINITY }
    };
    let most = trunks.iter().flatten().map(|ring| ring.work / ring.marks.len().max(1) as f32).fold(0.0, f32::max);
    let modest = if most > 0.0 { THICKEST / most } else { 1.0 };
    trunks.iter().map(fits).fold(modest, f32::min)
}

/// One trunk with the outer edge of every ring.
#[derive(Clone, Debug, Default)]
pub struct Trunk {
    edges: Vec<f32>,
    wobble: [f32; 3],
}

impl Trunk {
    pub fn new(rings: &[Ring], scale: f32, seed: f32) -> Self {
        let mut at = PITH;
        let edges = rings
            .iter()
            .map(|ring| {
                at += (ring.work * scale).max(1.0) + LINE;
                at
            })
            .collect();
        Self { edges, wobble: [seed * TAU, seed * 17.0, seed * 31.0] }
    }

    /// Distance from the middle to the outside of the bark, in cells.
    pub fn radius(&self) -> f32 {
        // The wobble carries the bark a little beyond a perfect circle.
        (self.edges.last().copied().unwrap_or(PITH) + BARK) * 1.035
    }

    /// Distance and direction of a place, the direction clockwise from the top, 0 to 1. No trunk is quite round.
    fn polar(&self, at: V2) -> (f32, f32) {
        let turn = (at.x.atan2(-at.y) / TAU).rem_euclid(1.0);
        let angle = turn * TAU;
        let bend = (angle * 2.0 + self.wobble[0]).sin() * 0.016
            + (angle * 3.0 + self.wobble[1]).sin() * 0.011
            + (angle * 5.0 + self.wobble[2]).sin() * 0.006;
        (at.length() * (1.0 + bend), turn)
    }

    /// The ring at a place measured in cells from the middle.
    pub fn ring_at(&self, at: V2) -> Option<usize> {
        let (away, _) = self.polar(at);
        if away < PITH {
            return None;
        }
        self.edges.iter().position(|edge| away < *edge)
    }

    fn cell(&self, rings: &[Ring], x: i32, y: i32) -> Option<(Option<usize>, Cell)> {
        let (away, turn) = self.polar(v2(x as f32, y as f32));
        if away < PITH {
            return Some((None, Cell::Wood));
        }
        let Some(ix) = self.edges.iter().position(|edge| away < *edge) else {
            let last = self.edges.last().copied().unwrap_or(PITH);
            return (away < last + BARK).then_some((None, Cell::Bark));
        };
        if away >= self.edges[ix] - LINE {
            return Some((Some(ix), Cell::Line));
        }
        let marks = &rings.get(ix)?.marks;
        let share = 1.0 / marks.len().max(1) as f32;
        // In a narrow ring a short scar could fall between two cells, so it reaches at least one cell far.
        let wide = (0.75 / (TAU * away)).max(share * 0.5);
        let special = marks.iter().enumerate().find(|(step, mark)| {
            let off = (turn - (*step as f32 + 0.5) * share).abs();
            !matches!(mark, Mark::Kind(_)) && off.min(1.0 - off) <= wide
        });
        let mark = special.map(|(_, mark)| *mark).or_else(|| marks.get((turn / share) as usize).copied());
        Some((Some(ix), mark.map_or(Cell::Wood, Cell::Mark)))
    }

    /// All cells, row by row. Gaps are left out. `rings` must be the ones the trunk was made from.
    pub fn runs(&self, rings: &[Ring]) -> Vec<Run> {
        let reach = self.radius().ceil() as i32;
        let mut runs: Vec<Run> = Vec::new();
        for y in -reach..=reach {
            for x in -reach..=reach {
                let Some((ring, cell)) = self.cell(rings, x, y) else { continue };
                if cell == Cell::Mark(Mark::Gap) {
                    continue;
                }
                let grain = match (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) {
                    hash if hash % 7 == 0 => 1,
                    hash if hash % 7 == 1 => -1,
                    _ => 0,
                };
                match runs.last_mut() {
                    Some(run)
                        if run.y == y
                            && run.x + run.len == x
                            && (run.ring, run.cell, run.grain) == (ring, cell, grain) =>
                    {
                        run.len += 1;
                    }
                    _ => runs.push(Run { x, y, len: 1, ring, cell, grain }),
                }
            }
        }
        runs
    }
}

/// Where each trunk goes, and how many pixels one cell takes on all of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub cell: f32,
    pub middles: Vec<V2>,
}

/// Lays the first trunk large on the left (or on top) and the others beside it, as big as they fit.
///
/// `label` is the size of the text under every trunk but the first.
pub fn table(radii: &[f32], room: V2, label: V2) -> Table {
    let sizes = (1..=28).rev().map(|half| half as f32 * 0.5);
    let mut best = Table::default();
    for cell in sizes {
        best = [true, false].into_iter().find_map(|beside| place(radii, cell, room, label, beside)).unwrap_or_default();
        if !best.middles.is_empty() {
            break;
        }
    }
    best
}

fn place(radii: &[f32], cell: f32, room: V2, label: V2, beside: bool) -> Option<Table> {
    const SPACE: f32 = 18.0;
    let (first, rest) = radii.split_first()?;
    let main = first * 2.0 * cell;
    if main > room.x || main > room.y {
        return None;
    }
    if rest.is_empty() {
        return Some(Table { cell, middles: vec![room * 0.5] });
    }
    let (from, wide) = if beside { (0.0, room.x - main - SPACE * 2.0) } else { (main + SPACE, room.x) };
    let mut rows: Vec<(f32, f32, Vec<(f32, f32)>)> = Vec::new();
    for radius in rest {
        let size = radius * 2.0 * cell;
        let width = size.max(label.x);
        if width > wide {
            return None;
        }
        match rows.last_mut() {
            Some(row) if row.0 + SPACE + width <= wide => {
                row.2.push((row.0 + SPACE + width * 0.5, size));
                row.0 += SPACE + width;
                row.1 = row.1.max(size);
            }
            _ => rows.push((width, size, vec![(width * 0.5, size)])),
        }
    }
    let high = rows.iter().map(|row| row.1 + label.y).sum::<f32>() + SPACE * (rows.len() - 1) as f32;
    if from + high > room.y {
        return None;
    }
    let widest = rows.iter().map(|row| row.0).fold(0.0, f32::max);
    // Whatever is left over goes around the whole group, so it sits in the middle.
    let (left, top, first) = if beside {
        let margin = (room.x - main - SPACE * 2.0 - widest) * 0.5;
        (margin + main + SPACE * 2.0, (room.y - high) * 0.5, v2(margin + main * 0.5, room.y * 0.5))
    } else {
        let margin = (room.y - from - high) * 0.5;
        ((room.x - widest) * 0.5, margin + from, v2(room.x * 0.5, margin + main * 0.5))
    };
    let mut middles = vec![first];
    let mut y = top;
    for (_, tall, trunks) in rows {
        middles.extend(trunks.iter().map(|(x, _)| v2(left + x, y + tall * 0.5)));
        y += tall + label.y + SPACE;
    }
    Some(Table { cell, middles })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(marks: &[Mark]) -> Ring {
        Ring { work: marks.len() as f32, marks: marks.to_vec() }
    }

    fn session() -> Vec<Ring> {
        let step = Mark::Kind(1);
        vec![ring(&[step; 4]), ring(&[]), ring(&[step, Mark::Scar, step, step]), ring(&[step, Mark::Gap, step])]
    }

    fn cells(trunk: &Trunk, rings: &[Ring], want: impl Fn(&Run) -> bool) -> i32 {
        trunk.runs(rings).iter().filter(|run| want(run)).map(|run| run.len).sum()
    }

    #[test]
    fn rings_are_as_thick_as_their_work_and_fit_the_radius() {
        let rings = session();
        let scale = scale(&[rings.clone()], 30.0);
        let trunk = Trunk::new(&rings, scale, 0.3);
        assert!(trunk.radius() <= 33.0, "{}", trunk.radius());
        let thick: Vec<f32> =
            (0..4).map(|ix| trunk.edges[ix] - if ix == 0 { PITH } else { trunk.edges[ix - 1] } - LINE).collect();
        assert!((thick[0] - thick[2]).abs() < 0.01 && thick[0] > thick[3] && thick[1] >= 0.99);
        assert!((thick[0] / thick[3] - 4.0 / 3.0).abs() < 0.01);
    }

    #[test]
    fn many_turns_still_have_a_ring_each() {
        let rings: Vec<Ring> = (0..70).map(|ix| ring(&vec![Mark::Kind(0); ix % 9])).collect();
        let trunk = Trunk::new(&rings, scale(&[rings.clone()], 45.0), 0.1);
        let runs = trunk.runs(&rings);
        assert!((0..70).all(|ix| runs.iter().any(|run| run.ring == Some(ix) && run.cell != Cell::Line)));
    }

    #[test]
    fn a_scar_shows_even_among_hundreds_of_steps() {
        let mut marks = vec![Mark::Kind(0); 400];
        marks[123] = Mark::Scar;
        let rings = vec![ring(&marks)];
        let trunk = Trunk::new(&rings, scale(&[rings.clone()], 20.0), 0.0);
        assert!(cells(&trunk, &rings, |run| run.cell == Cell::Mark(Mark::Scar)) >= 5);
    }

    #[test]
    fn a_gap_leaves_cells_out_and_pointing_finds_the_ring() {
        let rings = session();
        let trunk = Trunk::new(&rings, 3.0, 0.7);
        let whole: Vec<Ring> =
            rings.iter().map(|ring| Ring { work: ring.work, marks: vec![Mark::Kind(1); ring.marks.len()] }).collect();
        assert!(cells(&trunk, &rings, |_| true) < cells(&trunk, &whole, |_| true));
        for run in trunk.runs(&rings) {
            assert_eq!(trunk.ring_at(v2(run.x as f32, run.y as f32)), run.ring);
        }
    }

    #[test]
    fn trunks_on_the_table_do_not_overlap() {
        let label = v2(120.0, 34.0);
        for room in [v2(1100.0, 760.0), v2(560.0, 480.0), v2(420.0, 800.0)] {
            for others in [0, 1, 4, 12] {
                let radii: Vec<f32> = std::iter::once(46.0).chain((0..others).map(|ix| 6.0 + ix as f32)).collect();
                let table = table(&radii, room, label);
                assert_eq!(table.middles.len(), radii.len(), "{room:?} {others}");
                for (ix, (a, r)) in table.middles.iter().zip(&radii).enumerate() {
                    let half = r * table.cell;
                    assert!(
                        a.x - half > -0.5
                            && a.y - half > -0.5
                            && a.x + half < room.x + 0.5
                            && a.y + half < room.y + 0.5
                    );
                    for (b, other) in table.middles.iter().zip(&radii).skip(ix + 1) {
                        assert!(a.distance(*b) >= half + other * table.cell - 0.5);
                    }
                }
            }
        }
    }
}
