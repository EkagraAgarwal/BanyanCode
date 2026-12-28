//! Lines of a transit map through a code base: chains of files in which each one uses the next.

use std::collections::HashSet;

use super::atlas::{Atlas, is_test};

/// Stations on one line.
const LONGEST: usize = 12;
/// A line of two stations says no more than the link itself.
const SHORTEST: usize = 3;
pub const MOST_LINES: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    /// Files on the map.
    pub stations: Vec<u32>,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub name: String,
    /// Indexes into the stations. Each one uses the next.
    pub stops: Vec<u32>,
}

impl Network {
    /// Picks the heaviest chain from an entry point, then the next one that adds the most, and so on.
    pub fn new(atlas: &Atlas) -> Self {
        let count = atlas.files.len();
        let own = |file: u32| !is_test(&atlas.files[file as usize].path);
        let (mut uses, mut used) = (vec![Vec::new(); count], vec![0u32; count]);
        for link in atlas.links.iter().filter(|link| own(link.from) && own(link.to)) {
            uses[link.from as usize].push(link.to);
            used[link.to as usize] += 1;
        }
        let entry: Vec<bool> = (0..count).map(|ix| used[ix] == 0 && !uses[ix].is_empty()).collect();
        let order = order(&uses, &entry);
        let mut place = vec![0; count];
        order.iter().enumerate().for_each(|(ix, file)| place[*file as usize] = ix);
        for (from, uses) in uses.iter_mut().enumerate() {
            uses.retain(|to| place[from] < place[*to as usize]);
        }

        let weight: Vec<f32> = (0..count).map(|ix| (1.0 + (used[ix] + uses[ix].len() as u32) as f32).sqrt()).collect();
        let mut covered = vec![0u32; count];
        let mut started = HashSet::new();
        let mut chains: Vec<Vec<u32>> = Vec::new();
        while chains.len() < MOST_LINES {
            // One stop may be shared for a good change of lines; a chain of shared stops is the same line twice.
            let value = |file: usize| if covered[file] == 0 { weight[file] } else { 0.12 / covered[file] as f32 };
            let starts = |file: u32| {
                let ix = file as usize;
                !started.contains(&file) && covered[ix] == 0 && (entry[ix] || !entry.iter().any(|entry| *entry))
            };
            let Some(chain) = heaviest(&uses, &order, value, starts) else { break };
            let fresh = chain.iter().filter(|file| covered[**file as usize] == 0).count();
            if chain.len() < SHORTEST || fresh < 2 {
                break;
            }
            started.insert(chain[0]);
            chain.iter().for_each(|file| covered[*file as usize] += 1);
            chains.push(chain);
        }

        let mut stations: Vec<u32> = chains.iter().flatten().copied().collect();
        stations.sort_unstable();
        stations.dedup();
        let station = |file: &u32| stations.binary_search(file).unwrap_or(0) as u32;
        let names = names(atlas, &chains);
        let lines = chains
            .iter()
            .zip(names)
            .map(|(chain, name)| Line { name, stops: chain.iter().map(station).collect() })
            .collect();
        Self { stations, lines }
    }

    pub fn station(&self, file: u32) -> Option<u32> {
        self.stations.binary_search(&file).ok().map(|ix| ix as u32)
    }

    /// The lines that stop at each station.
    pub fn lines_at(&self) -> Vec<Vec<u32>> {
        let mut at = vec![Vec::new(); self.stations.len()];
        for (ix, line) in self.lines.iter().enumerate() {
            line.stops.iter().for_each(|stop| at[*stop as usize].push(ix as u32));
        }
        at
    }
}

/// Files so that every link points forward, except those that close a circle. Entry points come first.
fn order(uses: &[Vec<u32>], entry: &[bool]) -> Vec<u32> {
    let count = uses.len() as u32;
    let mut seen = vec![false; uses.len()];
    let mut done = Vec::with_capacity(uses.len());
    let roots = (0..count).filter(|ix| entry[*ix as usize]).chain((0..count).filter(|ix| !entry[*ix as usize]));
    for root in roots {
        if std::mem::replace(&mut seen[root as usize], true) {
            continue;
        }
        let mut work = vec![(root, 0)];
        while let Some((at, step)) = work.pop() {
            let Some(&to) = uses[at as usize].get(step) else {
                done.push(at);
                continue;
            };
            work.push((at, step + 1));
            if !std::mem::replace(&mut seen[to as usize], true) {
                work.push((to, 0));
            }
        }
    }
    done.reverse();
    done
}

/// The chain of at most [`LONGEST`] files with the highest sum. All links must point forward in `order`.
fn heaviest(
    uses: &[Vec<u32>],
    order: &[u32],
    value: impl Fn(usize) -> f32,
    starts: impl Fn(u32) -> bool,
) -> Option<Vec<u32>> {
    // For every file and number of files left: the best sum from here on, and the file after this one.
    let mut best = vec![[(0.0f32, None::<u32>); LONGEST]; uses.len()];
    for &file in order.iter().rev() {
        let ix = file as usize;
        let own = value(ix);
        for left in 0..LONGEST {
            let next = uses[ix]
                .iter()
                .filter(|_| left > 0)
                .map(|to| (best[*to as usize][left - 1].0, *to))
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
            best[ix][left] = (own + next.map_or(0.0, |(sum, _)| sum), next.map(|(_, to)| to));
        }
    }
    let first = (0..uses.len() as u32)
        .filter(|file| starts(*file))
        .max_by(|a, b| best[*a as usize][LONGEST - 1].0.total_cmp(&best[*b as usize][LONGEST - 1].0).then(b.cmp(a)))?;
    let mut chain = vec![first];
    let mut left = LONGEST - 1;
    while let Some(next) = best[*chain.last()? as usize][left].1 {
        chain.push(next);
        left -= 1;
    }
    Some(chain)
}

/// A line is named after its first file, or its folder when the file name says nothing.
fn names(atlas: &Atlas, chains: &[Vec<u32>]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for chain in chains {
        let path = &atlas.files[chain[0] as usize].path;
        let mut parts = path.rsplit('/');
        let stem = stem(parts.next().unwrap_or(path));
        let folder = parts.next().unwrap_or(stem);
        let plain = matches!(stem, "index" | "main" | "mod" | "lib" | "__init__" | "__main__");
        let name = if plain { folder } else { stem };
        let name = if names.iter().any(|known| known == name) { format!("{folder}/{stem}") } else { name.to_owned() };
        names.push(name);
    }
    names
}

/// A file name without its last ending.
pub fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| if stem.is_empty() { name } else { stem })
}

/// The demo project links its files at random. This keeps the links that go down through the layers of an
/// ordinary web service, so the lines read like real ones.
pub fn demo(atlas: &Atlas) -> Atlas {
    let level = |file: u32| {
        let folder = atlas.files[file as usize].path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let layer = match folder {
            "src/lib" => 0,
            "src/db" => 1,
            "src/users" | "src/berths" => 2,
            "src/mail" | "src/notifications" => 3,
            "src/auth" | "src/payments" | "src/search" => 4,
            "src/bookings" | "src/reports" => 5,
            "src/admin" | "src/jobs" => 6,
            "src/http" => 7,
            _ => 8,
        };
        (layer, if layer > 5 { u32::MAX - file } else { file })
    };
    let kept = |from: u32, to: u32| level(from) > level(to) && level(to).0 < 8;
    let links = atlas.links.iter().filter(|link| kept(link.from, link.to)).copied().collect();
    Atlas { links, ..atlas.clone() }
}

#[cfg(test)]
mod tests {
    use super::super::atlas::{AtlasFile, Link};
    use super::*;

    fn atlas(paths: &[&str], links: &[(u32, u32)]) -> Atlas {
        Atlas {
            files: paths.iter().map(|path| AtlasFile { path: (*path).into(), ..Default::default() }).collect(),
            links: links.iter().map(|(from, to)| Link { from: *from, to: *to, weight: 1.0 }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn lines_start_at_entry_points_and_share_what_they_share() {
        let paths = ["cmd/a/main.go", "cmd/b/main.go", "x.go", "y.go", "core.go", "log.go", "x_test.go"];
        let atlas = atlas(&paths, &[(0, 2), (2, 4), (4, 5), (1, 3), (3, 4), (5, 2), (6, 2)]);
        let network = Network::new(&atlas);
        assert_eq!(network.lines.iter().map(|line| line.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(network.station(6), None, "a test is no station");
        let shared = network.station(4).map(|core| network.lines_at()[core as usize].len());
        assert_eq!(shared, Some(2));
    }

    #[test]
    fn demo_lines_follow_real_links() {
        let seed = crate::demo::seed(0.0);
        let raw = Atlas::from_wire(seed.files, seed.nodes, seed.edges);
        for atlas in [demo(&raw), raw] {
            let network = Network::new(&atlas);
            assert!((6..=MOST_LINES).contains(&network.lines.len()), "{}", network.lines.len());
            for line in &network.lines {
                assert!((SHORTEST..=LONGEST).contains(&line.stops.len()));
                for pair in line.stops.windows(2) {
                    let [from, to] = [pair[0], pair[1]].map(|stop| network.stations[stop as usize]);
                    assert!(atlas.links.iter().any(|link| (link.from, link.to) == (from, to)));
                }
            }
            assert_eq!(network, Network::new(&atlas));
        }
    }

    #[test]
    fn nothing_to_draw_is_an_empty_map() {
        assert!(Network::new(&Atlas::default()).lines.is_empty());
        assert!(Network::new(&atlas(&["a.rs", "b.rs"], &[(0, 1)])).lines.is_empty());
    }
}
