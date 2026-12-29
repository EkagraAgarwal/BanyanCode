//! A spatial grid for layouts that build a new one for every pass.

pub type Key = (i32, i32, i32);

const NONE: u32 = u32::MAX;

/// Items by grid cell: an open table of cells, each the head of a list threaded through `items`.
/// Refilling it reuses its memory, which a map of vectors cannot.
#[derive(Default)]
pub struct Cells {
    slots: Vec<(Key, u32)>,
    items: Vec<(u32, u32)>,
}

impl Cells {
    /// Empties the grid and makes room for `count` items.
    pub fn clear(&mut self, count: usize) {
        let wanted = (count * 2).next_power_of_two().max(16);
        self.slots.clear();
        self.slots.resize(wanted, ((0, 0, 0), NONE));
        self.items.clear();
    }

    /// Holds these items instead. A cell lists its items in the order given.
    pub fn fill(&mut self, items: impl DoubleEndedIterator<Item = (Key, u32)> + ExactSizeIterator) {
        self.clear(items.len());
        for (key, item) in items.rev() {
            self.push(key, item);
        }
    }

    /// Adds one item in front of its cell. No more may be added than `clear` made room for.
    pub fn push(&mut self, key: Key, item: u32) {
        let slot = self.find(key);
        self.items.push((item, self.slots[slot].1));
        self.slots[slot] = (key, self.items.len() as u32 - 1);
    }

    pub fn at(&self, key: Key) -> impl Iterator<Item = u32> + '_ {
        let mut next = if self.slots.is_empty() { NONE } else { self.slots[self.find(key)].1 };
        std::iter::from_fn(move || {
            let (item, after) = *self.items.get(next as usize)?;
            next = after;
            Some(item)
        })
    }

    /// Where the cell is, or the free slot it would take.
    fn find(&self, (x, y, z): Key) -> usize {
        let mixed = (x as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (y as u32 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
            ^ (z as u32 as u64).wrapping_mul(0x1656_67b1_9e37_79f9);
        let mask = self.slots.len() - 1;
        let mut slot = (mixed ^ (mixed >> 32)) as usize & mask;
        while self.slots[slot].1 != NONE && self.slots[slot].0 != (x, y, z) {
            slot = (slot + 1) & mask;
        }
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Rng;
    use std::collections::HashMap;

    #[test]
    fn cells_hold_what_a_map_of_vectors_holds() {
        let mut cells = Cells::default();
        assert_eq!(cells.at((0, 0, 0)).count(), 0);
        for seed in 0..30 {
            let mut rng = Rng::new(seed);
            let mut near = |limit: f32| rng.range(-limit, limit) as i32;
            let spread = if seed % 2 == 0 { 6.0 } else { 1_000_000.0 };
            let items: Vec<(Key, u32)> =
                (0..seed as u32 * 40).map(|ix| ((near(spread), near(spread), near(2.0)), ix)).collect();
            cells.fill(items.iter().copied());
            let mut known: HashMap<Key, Vec<u32>> = HashMap::new();
            for (key, item) in &items {
                known.entry(*key).or_default().push(*item);
            }
            for (key, members) in &known {
                assert_eq!(cells.at(*key).collect::<Vec<_>>(), *members);
                let beside = (key.0 + 1, key.1, key.2);
                assert_eq!(cells.at(beside).count(), known.get(&beside).map_or(0, Vec::len));
            }
        }
    }
}
