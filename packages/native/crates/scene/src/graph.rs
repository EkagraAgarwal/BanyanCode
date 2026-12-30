//! Repository map layout and queries.
//!
//! Files are clustered by folder, clusters are laid out with a Barnes-Hut
//! force relaxation plus hard circle separation, and files are then packed
//! inside their cluster. Everything is deterministic for the same input and
//! near O(n log n): neighbour searches go through spatial grids, not
//! all-pairs scans (except inside tiny clusters, where that is cheaper).

use crate::cells::{Cells, Key};
use crate::math::{Rng, V2, V3, v2, v3};
use std::collections::{BTreeMap, HashMap, VecDeque};

#[derive(Clone, Debug, PartialEq)]
pub struct FileInput {
    pub path: String,
    pub language: String,
    pub symbols: u32,
    pub size: f32,
}

/// Bit for each link kind in a kind mask, in the order imports, calls, tests, then other uses.
/// The app maps its link kinds onto these positions; this crate stays free of the client types.
pub const KIND_IMPORT: u8 = 1 << 0;
pub const KIND_CALL: u8 = 1 << 1;
pub const KIND_TEST: u8 = 1 << 2;
pub const KIND_REFERENCE: u8 = 1 << 3;
/// Every kind counted.
pub const ALL_KINDS: u8 = KIND_IMPORT | KIND_CALL | KIND_TEST | KIND_REFERENCE;

/// Edge between files by index, already merged; `weight` counts the symbol edges it stands for.
/// `kinds` holds the same edges split by kind, in the order above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeInput {
    pub from: u32,
    pub to: u32,
    pub weight: f32,
    pub kinds: [u32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub path: String,
    pub name: String,
    pub language: String,
    pub cluster: u32,
    pub radius: f32,
    pub at: V3,
    pub degree_in: u32,
    pub degree_out: u32,
}

/// One folder inside a district, as the rectangle its files were packed into.
#[derive(Clone, Debug, PartialEq)]
pub struct SubRect {
    pub path: String,
    /// Low corner in ground coordinates (x, y-as-ground).
    pub low: V2,
    pub high: V2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    pub path: String,
    pub label: String,
    pub center: V3,
    pub radius: f32,
    /// Half extents of a flat district plate. Round clusters use (radius, radius).
    pub half: V2,
    /// Whether this cluster is a flat rectangular district rather than a round folder cluster.
    pub flat: bool,
    pub subs: Vec<SubRect>,
    pub depth: u32,
    pub members: Vec<u32>,
    /// Stable hue slot 0..7 by top folder.
    pub hue: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    pub weight: f32,
    /// Crosses clusters.
    pub bridge: bool,
    /// Links between the two files split by kind, in the order imports, calls, tests, other uses.
    pub kinds: [u32; 4],
}

impl Edge {
    /// Whether any of the link kinds in `mask` joins these two files.
    pub fn matches(&self, mask: u8) -> bool {
        self.kinds.iter().enumerate().any(|(ix, count)| *count > 0 && mask & (1 << ix) != 0)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    pub nodes: Vec<u32>,
    pub edges: Vec<u32>,
    pub node_labels: Vec<u32>,
    pub cluster_labels: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub clusters: Vec<Cluster>,
    pub edges: Vec<Edge>,
    /// Links of each kind across the whole graph, summed over every edge.
    pub kind_totals: [u32; 4],
    /// Neighbours as (file, is incoming, edge index), so a kind mask can be checked without a lookup.
    adj: Vec<Vec<(u32, bool, u32)>>,
    /// Incoming neighbours as (file, edge index).
    in_adj: Vec<Vec<(u32, u32)>>,
    path_map: HashMap<String, u32>,
    path_map_lower: HashMap<String, u32>,
    lower_paths: Vec<String>,
    /// Files by name in small letters, for paths that lost their first folders.
    by_name: HashMap<String, Vec<u32>>,
    grid: FlatGrid,
    grid_cell: f32,
    edge_order: Vec<u32>,
    /// Every file, the busiest first, and where each one stands in that order.
    node_order: Vec<u32>,
    node_rank: Vec<u32>,
    cluster_order: Vec<u32>,
    median_radius: f32,
    max_radius: f32,
    box_bounds: (V3, V3),
}

/// Items by cell, sorted, so the cells of a view can be walked without asking for the empty ones.
#[derive(Clone, Debug, PartialEq)]
struct FlatGrid {
    /// Cells that hold something and where their items start in `items`.
    cells: Vec<((i32, i32), u32)>,
    items: Vec<u32>,
}

impl FlatGrid {
    fn new(keys: impl Iterator<Item = (i32, i32)>) -> Self {
        let mut placed: Vec<((i32, i32), u32)> = keys.zip(0u32..).collect();
        placed.sort_unstable();
        let mut cells: Vec<((i32, i32), u32)> = Vec::new();
        for (start, (key, _)) in placed.iter().enumerate() {
            if cells.last().is_none_or(|(known, _)| known != key) {
                cells.push((*key, start as u32));
            }
        }
        Self { cells, items: placed.into_iter().map(|(_, item)| item).collect() }
    }

    /// The items of every cell from `low` to `high`, both included, a cell at a time.
    fn within(&self, low: (i32, i32), high: (i32, i32)) -> impl Iterator<Item = &[u32]> {
        let after = |key: (i32, i32)| self.cells.partition_point(|(known, _)| *known < key);
        let mut ix = after(low);
        std::iter::from_fn(move || {
            loop {
                let ((x, y), start) = *self.cells.get(ix)?;
                if x > high.0 || low.1 > high.1 {
                    return None;
                }
                if y < low.1 {
                    ix = after((x, low.1));
                } else if y > high.1 {
                    ix = after((x + 1, low.1));
                } else {
                    ix += 1;
                    let end = self.cells.get(ix).map_or(self.items.len(), |(_, end)| *end as usize);
                    return Some(&self.items[start as usize..end]);
                }
            }
        })
    }
}

/// The place of every item of an order.
fn rank_of(order: &[u32]) -> Vec<u32> {
    let mut rank = vec![0; order.len()];
    for (place, ix) in order.iter().enumerate() {
        rank[*ix as usize] = place as u32;
    }
    rank
}

const GOLDEN: f32 = 2.3999632;

type SearchKey = (u8, usize, usize, usize, u32, u32);

fn normalize(path: &str) -> String {
    let mut out = path.replace('\\', "/");
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// Without the "./" that some tools write in front.
fn from_here(path: &str) -> &str {
    path.trim_start_matches("./")
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => String::new(),
        Some(ix) => path[..ix].to_string(),
    }
}

fn last_component(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(ix) => &trimmed[ix + 1..],
        None => trimmed,
    }
}

fn components(path: &str) -> Vec<&str> {
    path.split('/').filter(|part| !part.is_empty()).collect()
}

fn depth_of(path: &str) -> u32 {
    components(path).len() as u32
}

fn label_of(path: &str) -> String {
    let label = last_component(path);
    if label.is_empty() { "Project folder".to_string() } else { label.to_string() }
}

fn hue_of(top: &str) -> u8 {
    (Rng::from_text(top).next_u64() % 8) as u8
}

fn radius_for(symbols: u32) -> f32 {
    (0.05 + 0.04 * (symbols as f32).sqrt()).clamp(0.05, 0.32)
}

fn sanitize_weight(weight: f32) -> f32 {
    if weight.is_finite() { weight.max(0.0) } else { 1.0 }
}

fn cell_of(value: f32, cell: f32) -> i32 {
    // Not `floor`: on x86-64 without SSE4.1 that is a library call, and a layout does millions of these.
    let scaled = (value / cell).clamp(-1_000_000.0, 1_000_000.0);
    let cut = scaled as i32;
    cut - i32::from(scaled < cut as f32)
}

fn cell_at(pos: V3, cell: f32, three_d: bool) -> Key {
    (cell_of(pos.x, cell), cell_of(pos.y, cell), if three_d { cell_of(pos.z, cell) } else { 0 })
}

fn mix(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8cc9);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    x
}

/// A deterministic direction on the sphere, for breaking ties when two
/// centres coincide and for offsets in 3D searches.
fn sphere_dir(seed: u64) -> V3 {
    let h = mix(seed ^ 0x9e37_79b9_7f4a_7c15);
    let z = ((h >> 11) as f32 / (1u64 << 53) as f32) * 2.0 - 1.0;
    let theta = (h % 3600) as f32 / 3600.0 * std::f32::consts::TAU;
    let ring = (1.0 - z * z).max(0.0).sqrt();
    v3(theta.cos() * ring, theta.sin() * ring, z)
}

fn pair_dir(a: usize, b: usize, three_d: bool) -> V3 {
    if three_d {
        return sphere_dir((a as u64).wrapping_mul(1_000_003) ^ (b as u64).wrapping_mul(9176));
    }
    let h = mix((a as u64) << 32 | b as u64);
    let angle = (h % 4096) as f32 / 4096.0 * std::f32::consts::TAU;
    v3(angle.cos(), angle.sin(), 0.0)
}

fn clamp_inside(pos: V3, max_dist: f32) -> V3 {
    let len = pos.length();
    if len <= max_dist || len <= f32::EPSILON {
        return pos;
    }
    pos * (max_dist / len)
}

fn finite_or(pos: V3, fallback: V3) -> V3 {
    if pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite() { pos } else { fallback }
}
struct Folder {
    path: String,
    children: Vec<usize>,
    direct: Vec<u32>,
}

#[derive(Clone)]
struct RawCluster {
    path: String,
    members: Vec<u32>,
}

/// Bottom-up folder clustering: a folder's own files plus whatever its
/// children merged up form a cluster when there are at least three of them;
/// fewer than three keep travelling up to the parent. Big subtrees have
/// already split into their children by the time they get here, which is
/// what split-by-subfolder means for a folder over 120 files.
fn process_folder(folders: &[Folder], ix: usize, out: &mut Vec<RawCluster>) -> Vec<u32> {
    let mut leftover = folders[ix].direct.clone();
    let mut children = folders[ix].children.clone();
    children.sort_by(|a, b| folders[*a].path.cmp(&folders[*b].path));
    for child in children {
        leftover.extend(process_folder(folders, child, out));
    }
    if ix == 0 {
        if !leftover.is_empty() {
            out.push(RawCluster { path: String::new(), members: leftover });
        }
        return Vec::new();
    }
    if leftover.len() < 3 {
        return leftover;
    }
    out.push(RawCluster { path: folders[ix].path.clone(), members: leftover });
    Vec::new()
}

fn build_clusters(files: &[FileInput]) -> Vec<RawCluster> {
    let mut folders: Vec<Folder> = vec![Folder { path: String::new(), children: Vec::new(), direct: Vec::new() }];
    let mut by_path: HashMap<String, usize> = HashMap::new();
    by_path.insert(String::new(), 0);
    for (file_ix, file) in files.iter().enumerate() {
        let norm = normalize(&file.path);
        let mut parent = 0usize;
        for (slash, _) in norm.match_indices('/') {
            let prefix = &norm[..slash];
            if prefix.is_empty() {
                parent = 0;
                continue;
            }
            let child = match by_path.get(prefix) {
                Some(&found) => found,
                None => {
                    let fresh = folders.len();
                    by_path.insert(prefix.to_string(), fresh);
                    folders.push(Folder { path: prefix.to_string(), children: Vec::new(), direct: Vec::new() });
                    folders[parent].children.push(fresh);
                    fresh
                }
            };
            parent = child;
        }
        folders[parent].direct.push(file_ix as u32);
    }
    let mut raw = Vec::new();
    process_folder(&folders, 0, &mut raw);
    for cluster in raw.iter_mut() {
        cluster.members.sort_unstable();
    }
    raw
}

/// The first `depth` folders of a path, or the whole path when it is shallower.
fn prefix_of(path: &str, depth: usize) -> String {
    components(path).into_iter().take(depth).collect::<Vec<_>>().join("/")
}

/// Enough districts to read on one screen: about 24 for a thousand files,
/// about 41 for seven thousand, never more than 44.
fn district_target(files: usize) -> usize {
    (((files as f32).sqrt() * 0.5) as usize).clamp(24, 44)
}

/// Groups folder clusters into districts by a shared folder prefix, then
/// merges districts that hold only a handful of files into their parent, so
/// a large repository reads as a few dozen blocks instead of hundreds of dots.
fn district_groups(raw: Vec<RawCluster>, total: usize) -> Vec<RawCluster> {
    let target = district_target(total);
    if raw.len() <= target {
        return raw;
    }
    // Split by top folder first, then go as deep inside each top folder as
    // that folder's share of the district budget allows. One big top folder
    // (a whole monorepo under `packages/`) must not become a single plate.
    let mut tops: BTreeMap<String, Vec<RawCluster>> = BTreeMap::new();
    for cluster in raw {
        let top = components(&cluster.path).first().copied().unwrap_or("").to_string();
        tops.entry(top).or_default().push(cluster);
    }
    let mut groups: BTreeMap<String, Vec<RawCluster>> = BTreeMap::new();
    for (top, clusters) in tops {
        if top.is_empty() {
            groups.insert(String::new(), clusters);
            continue;
        }
        let inside: usize = clusters.iter().map(|cluster| cluster.members.len()).sum();
        let share = ((target as f32 * inside as f32 / total.max(1) as f32).round() as usize).max(1);
        let mut depth = 1usize;
        for candidate in 2..=8usize {
            let mut keys: std::collections::HashSet<String> = std::collections::HashSet::new();
            for cluster in &clusters {
                keys.insert(prefix_of(&cluster.path, candidate));
            }
            if keys.len() <= share {
                depth = candidate;
            } else {
                break;
            }
        }
        for cluster in clusters {
            groups.entry(prefix_of(&cluster.path, depth)).or_default().push(cluster);
        }
    }
    let size = |clusters: &[RawCluster]| clusters.iter().map(|cluster| cluster.members.len()).sum::<usize>();
    // Keep splitting the district with the most files into its child folders,
    // until there are enough districts and none holds more than about 6% of
    // the files. One top folder must never become a single plate.
    let tiny_split = (total / 300).max(6);
    loop {
        if groups.len() >= 45 {
            break;
        }
        let pick = groups
            .iter()
            .max_by(|a, b| size(a.1).cmp(&size(b.1)).then_with(|| b.0.cmp(a.0)))
            .map(|(path, clusters)| (path.clone(), (*clusters).clone()));
        let Some((path, clusters)) = pick else { break };
        if groups.len() >= 25 && size(&clusters) * 100 <= total * 6 {
            break;
        }
        let depth = components(&path).len();
        let mut children: BTreeMap<String, Vec<RawCluster>> = BTreeMap::new();
        for cluster in &clusters {
            let key = if components(&cluster.path).len() > depth {
                prefix_of(&cluster.path, depth + 1)
            } else {
                path.clone()
            };
            children.entry(key).or_default().push(cluster.clone());
        }
        // Child folders too small for a plate stay in their parent district.
        let keys: Vec<String> = children.keys().cloned().collect();
        for key in keys {
            if key == path {
                continue;
            }
            if size(&children[&key]) < tiny_split {
                let rest = children.remove(&key).unwrap_or_default();
                children.entry(path.clone()).or_default().extend(rest);
            }
        }
        if children.len() < 2 {
            // Nothing peels off: walk down when every file sits under one child folder.
            let only = children.keys().next().cloned().unwrap_or_default();
            if only == path {
                break;
            }
            groups.remove(&path);
            groups.entry(only).or_default().extend(clusters);
            continue;
        }
        groups.remove(&path);
        for (child, members) in children {
            groups.entry(child).or_default().extend(members);
        }
    }
    // Tiny districts join their parent, so no plate is left with a few files.
    let tiny = (total / target / 14).max(6);
    loop {
        let pick = groups
            .iter()
            .filter(|(path, clusters)| !path.is_empty() && size(clusters) < tiny)
            .min_by(|a, b| size(a.1).cmp(&size(b.1)).then_with(|| a.0.cmp(b.0)));
        let Some((path, clusters)) = pick.map(|(path, clusters)| (path.clone(), (*clusters).clone())) else { break };
        groups.remove(&path);
        let parent = parent_of(&path);
        groups.entry(parent).or_default().extend(clusters);
    }
    // A shallow repository can still have too many top folders; merge the smallest upward.
    while groups.len() > target {
        let pick = groups
            .iter()
            .filter(|(path, _)| !path.is_empty())
            .min_by(|a, b| size(a.1).cmp(&size(b.1)).then_with(|| a.0.cmp(b.0)));
        let Some((path, clusters)) = pick.map(|(path, clusters)| (path.clone(), (*clusters).clone())) else { break };
        groups.remove(&path);
        let parent = parent_of(&path);
        groups.entry(parent).or_default().extend(clusters);
    }
    groups
        .into_iter()
        .map(|(path, clusters)| {
            let mut members: Vec<u32> = clusters.into_iter().flat_map(|cluster| cluster.members).collect();
            members.sort_unstable();
            RawCluster { path, members }
        })
        .collect()
}

/// The short distinctive tail of a district path: "core/src" for a deep
/// district, just "session-ui" for a district one folder under the root.
fn district_label(path: &str) -> String {
    let parts = components(path);
    match parts.len() {
        0 => "root".to_string(),
        1 | 2 => parts[parts.len() - 1].to_string(),
        _ => format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]),
    }
}

/// Packs every district into a tidy rectangle (files in rows inside their
/// folder rows) and shelves the rectangles into one wide city. Plain shelf
/// packing, no relaxation: the layout is O(n log n) and never overlaps.
/// How wide a block is drawn, in radii. Matches the app's SIDE.
const DRAWN_SIDE: f32 = 1.45;
/// A block side as a share of its cell, so plate shows between blocks.
const BLOCK_SHARE: f32 = 0.70;

fn place_rect_districts(nodes: &mut [Node], clusters: &mut [Cluster], aspect: f32) {
    if nodes.is_empty() || clusters.is_empty() {
        return;
    }
    let mut radii: Vec<f32> = nodes.iter().map(|node| node.radius).collect();
    radii.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_r = radii[radii.len() / 2];
    let cell = |r: f32| DRAWN_SIDE * r / BLOCK_SHARE;
    let median_cell = cell(median_r);
    let gutter = median_cell * 1.15;
    let pad = median_cell * 0.85;

    // One area per district, from the cells its files need plus the plate margin.
    let mut areas: Vec<f32> = Vec::with_capacity(clusters.len());
    for cluster in clusters.iter() {
        let cells: f32 = cluster
            .members
            .iter()
            .map(|m| {
                let c = cell(nodes[*m as usize].radius);
                c * c
            })
            .sum();
        let inner = (cells * 1.65).sqrt() + 2.0 * pad + gutter;
        areas.push(inner * inner);
    }
    // A squarified treemap over the city rectangle: districts stay close to
    // square, and the rectangle ratio is chosen so the city's projection
    // fills a wide window.
    let total_area: f32 = areas.iter().sum();
    let city_w = (total_area * aspect.clamp(0.2, 4.0)).sqrt().max(1.0);
    let city_h = (total_area / city_w).max(1.0);
    let rects = squarify(city_w, city_h, &areas);

    // Hues first, busiest neighbourhoods first, so touching districts never
    // share one (or a near-identical green or red).
    let rect_of = |ix: usize| -> (V2, V2) {
        let (rx, ry, rw, rh) = rects[ix];
        let size = v2((rw - gutter).max(median_cell), (rh - gutter).max(median_cell));
        (v2(rx + (rw - size.x) * 0.5, ry + (rh - size.y) * 0.5), size)
    };
    let neighbours = |a: usize, b: usize| -> bool {
        let (oa, sa) = rect_of(a);
        let (ob, sb) = rect_of(b);
        (oa.x + sa.x * 0.5 - (ob.x + sb.x * 0.5)).abs() < (sa.x + sb.x) * 0.68 + gutter * 3.4
            && (oa.y + sa.y * 0.5 - (ob.y + sb.y * 0.5)).abs() < (sa.y + sb.y) * 0.68 + gutter * 3.4
    };
    let mut hue_order: Vec<usize> = (0..clusters.len()).collect();
    hue_order
        .sort_by_key(|ix| std::cmp::Reverse((0..clusters.len()).filter(|j| *j != *ix && neighbours(*ix, *j)).count()));
    let mut assigned = vec![0u8; clusters.len()];
    let mut done = vec![false; clusters.len()];
    for ix in hue_order {
        let mut hue = 0u8;
        'slots: for cand in 0..8u8 {
            for j in 0..clusters.len() {
                if done[j] && neighbours(ix, j) {
                    let other = assigned[j];
                    if other == cand || matches!((other.min(cand), other.max(cand)), (0, 5) | (4, 5) | (4, 7)) {
                        continue 'slots;
                    }
                }
            }
            hue = cand;
            break;
        }
        assigned[ix] = hue;
        done[ix] = true;
    }

    // Read districts in the order they are met scanning the city, so hues are
    // handed out in packing order.
    let mut order: Vec<usize> = (0..clusters.len()).collect();
    order.sort_by(|a, b| {
        let (ra, rb) = (rects[*a], rects[*b]);
        ra.1.partial_cmp(&rb.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| ra.0.partial_cmp(&rb.0).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.cmp(b))
    });
    for (slotix, ix) in order.iter().enumerate() {
        let (rx, ry, rw, rh) = rects[*ix];
        let outer = v2((rw - gutter).max(median_cell), (rh - gutter).max(median_cell));
        let outer_origin = v2(rx + (rw - outer.x) * 0.5, ry + (rh - outer.y) * 0.5);
        let inner = v2((outer.x - 2.0 * pad).max(median_cell), (outer.y - 2.0 * pad).max(median_cell));

        // Files on a tidy grid grouped by subfolder, inside the district rect.
        let mut by_folder: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for member in &clusters[*ix].members {
            by_folder.entry(parent_of(&nodes[*member as usize].path)).or_default().push(*member);
        }
        let pack = |pitch_scale: f32| -> (Vec<(u32, V2)>, Vec<SubRect>, f32, f32) {
            // One shelf pass in folder order. A folder starts a new row only
            // when the row is already mostly full, so small folders share rows
            // instead of wasting them; each folder keeps its bounding box.
            let mut local: Vec<(u32, V2)> = Vec::new();
            let mut boxes: BTreeMap<String, (f32, f32, f32, f32)> = BTreeMap::new();
            let (mut x, mut row_y, mut row_h, mut used_w) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for (folder, mut members) in by_folder.clone() {
                members.sort_by(|a, b| {
                    let deg = |m: &u32| nodes[*m as usize].degree_in + nodes[*m as usize].degree_out;
                    deg(b).cmp(&deg(a)).then_with(|| nodes[*a as usize].path.cmp(&nodes[*b as usize].path))
                });
                if x > inner.x * 0.85 {
                    used_w = used_w.max(x);
                    x = 0.0;
                    row_y += row_h * 1.08;
                    row_h = 0.0;
                }
                for member in &members {
                    let p = cell(nodes[*member as usize].radius) * pitch_scale;
                    if x > 0.0 && x + p > inner.x {
                        used_w = used_w.max(x);
                        x = 0.0;
                        row_y += row_h * 1.08;
                        row_h = 0.0;
                    }
                    let at = v2(x + p * 0.5, row_y + p * 0.5);
                    local.push((*member, at));
                    let bounds = boxes.entry(folder.clone()).or_insert((
                        at.x - p * 0.5,
                        at.y - p * 0.5,
                        at.x + p * 0.5,
                        at.y + p * 0.5,
                    ));
                    bounds.0 = bounds.0.min(at.x - p * 0.5);
                    bounds.1 = bounds.1.min(at.y - p * 0.5);
                    bounds.2 = bounds.2.max(at.x + p * 0.5);
                    bounds.3 = bounds.3.max(at.y + p * 0.5);
                    x += p;
                    row_h = row_h.max(p);
                }
            }
            used_w = used_w.max(x);
            let subs = boxes
                .into_iter()
                .map(|(path, (lx, ly, hx, hy))| SubRect { path, low: v2(lx, ly), high: v2(hx, hy) })
                .collect();
            (local, subs, used_w, row_y + row_h)
        };
        let mut packed = pack(1.0);
        if packed.3 > inner.y {
            packed = pack(0.85);
        }
        if packed.3 > inner.y {
            packed = pack(0.72);
        }
        let (mut local, mut subs, used_w, used_h) = packed;
        // Last resort for a stubborn rectangle: squeeze the grid into it.
        let sx = if used_w > inner.x && used_w > 0.0 { inner.x / used_w } else { 1.0 };
        let sy = if used_h > inner.y && used_h > 0.0 { inner.y / used_h } else { 1.0 };
        if sx < 1.0 || sy < 1.0 {
            for (_, at) in local.iter_mut() {
                *at = v2(at.x * sx, at.y * sy);
            }
            for sub in subs.iter_mut() {
                sub.low = v2(sub.low.x * sx, sub.low.y * sy);
                sub.high = v2(sub.high.x * sx, sub.high.y * sy);
            }
        }
        // The plate is sized from its content, plus a strip for its name, centred in the treemap rect.
        let strip = median_cell * 0.6;
        let size = v2((used_w * sx + 2.0 * pad).min(outer.x), (used_h * sy + 2.0 * pad + strip).min(outer.y));
        let origin = outer_origin + (outer - size) * 0.5;

        let hue = assigned[*ix];
        let _ = slotix;
        let cluster = &mut clusters[*ix];
        cluster.center = v3(origin.x + size.x * 0.5, origin.y + size.y * 0.5, 0.0);
        cluster.half = v2(size.x * 0.5, size.y * 0.5);
        cluster.radius = cluster.half.length();
        cluster.flat = true;
        cluster.hue = hue;
        cluster.subs = subs
            .into_iter()
            .map(|sub| SubRect {
                path: sub.path.clone(),
                low: origin + v2(pad, pad) + sub.low,
                high: origin + v2(pad, pad) + sub.high,
            })
            .collect();
        for (member, at) in &local {
            nodes[*member as usize].at = v3(origin.x + pad + at.x, origin.y + pad + at.y, 0.0);
        }
    }
}

/// Squarified treemap: one (x, y, width, height) per area, in input order,
/// tiling the rectangle while keeping every piece close to square.
fn squarify(width: f32, height: f32, areas: &[f32]) -> Vec<(f32, f32, f32, f32)> {
    let mut out = vec![(0.0f32, 0.0f32, 0.0f32, 0.0f32); areas.len()];
    let total: f32 = areas.iter().sum();
    if total <= 0.0 || width <= 0.0 || height <= 0.0 {
        return out;
    }
    let scale = width * height / total;
    let mut order: Vec<usize> = (0..areas.len()).collect();
    order.sort_by(|a, b| areas[*b].total_cmp(&areas[*a]).then_with(|| a.cmp(b)));
    let worst = |row: &[(usize, f32)], side: f32| -> f32 {
        let sum: f32 = row.iter().map(|entry| entry.1).sum();
        if sum <= 0.0 || side <= 0.0 {
            return f32::INFINITY;
        }
        row.iter()
            .map(|entry| {
                let a = entry.1.max(f32::MIN_POSITIVE);
                (side * side * a / (sum * sum)).max(sum * sum / (side * side * a))
            })
            .fold(0.0, f32::max)
    };
    let (mut x, mut y, mut w, mut h) = (0.0f32, 0.0f32, width, height);
    let mut row: Vec<(usize, f32)> = Vec::new();
    fn layout_row(
        row: &mut Vec<(usize, f32)>,
        out: &mut [(f32, f32, f32, f32)],
        x: &mut f32,
        y: &mut f32,
        w: &mut f32,
        h: &mut f32,
    ) {
        let sum: f32 = row.iter().map(|entry| entry.1).sum();
        if sum <= 0.0 {
            row.clear();
            return;
        }
        if *w >= *h {
            let sw = sum / *h;
            let mut cy = *y;
            for (ix, a) in row.drain(..) {
                let hh = a / sw;
                out[ix] = (*x, cy, sw, hh);
                cy += hh;
            }
            *x += sw;
            *w -= sw;
        } else {
            let sh = sum / *w;
            let mut cx = *x;
            for (ix, a) in row.drain(..) {
                let ww = a / sh;
                out[ix] = (cx, *y, ww, sh);
                cx += ww;
            }
            *y += sh;
            *h -= sh;
        }
    }
    for ix in order {
        let a = (areas[ix] * scale).max(f32::MIN_POSITIVE);
        if row.is_empty() {
            row.push((ix, a));
            continue;
        }
        let side = w.min(h);
        let mut grown = row.clone();
        grown.push((ix, a));
        if worst(&row, side) < worst(&grown, side) {
            layout_row(&mut row, &mut out, &mut x, &mut y, &mut w, &mut h);
            row.push((ix, a));
        } else {
            row.push((ix, a));
        }
    }
    layout_row(&mut row, &mut out, &mut x, &mut y, &mut w, &mut h);
    out
}

fn clean_edges(edges: Vec<EdgeInput>, n: usize) -> Vec<EdgeInput> {
    let bound = n as u32;
    let mut valid: Vec<EdgeInput> = edges
        .into_iter()
        .filter(|edge| edge.from < bound && edge.to < bound && edge.from != edge.to)
        .map(|edge| EdgeInput {
            from: edge.from,
            to: edge.to,
            weight: sanitize_weight(edge.weight),
            kinds: edge.kinds,
        })
        .collect();
    valid.sort_by_key(|edge| (edge.from, edge.to));
    let mut merged: Vec<EdgeInput> = Vec::with_capacity(valid.len());
    for edge in valid {
        match merged.last_mut() {
            Some(last) if last.from == edge.from && last.to == edge.to => {
                let sum = last.weight + edge.weight;
                last.weight = if sum.is_finite() { sum } else { f32::MAX };
                for (total, add) in last.kinds.iter_mut().zip(edge.kinds) {
                    *total = total.saturating_add(add);
                }
            }
            _ => merged.push(edge),
        }
    }
    merged
}
struct ClusterSpring {
    a: u32,
    b: u32,
    rest: f32,
    k: f32,
}

fn build_cluster_springs(paths: &[String], radii: &[f32], bridges: &[(u32, u32, f32)]) -> Vec<ClusterSpring> {
    let mut springs = Vec::with_capacity(bridges.len() + paths.len());
    for &(a, b, weight) in bridges {
        let norm = weight / (weight + 2.0);
        springs.push(ClusterSpring {
            a,
            b,
            rest: (radii[a as usize] + radii[b as usize]) * (1.38 - 0.28 * norm),
            k: 0.055 * (0.45 + 0.55 * norm),
        });
    }
    // Siblings share a parent folder; chain them in path order so a wide
    // family costs O(n) springs, not O(n^2).
    let mut groups: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (ix, path) in paths.iter().enumerate() {
        groups.entry(parent_of(path)).or_default().push(ix as u32);
    }
    for members in groups.values_mut() {
        members.sort_by(|a, b| paths[*a as usize].replace('/', "\u{0}").cmp(&paths[*b as usize].replace('/', "\u{0}")));
        for pair in members.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            springs.push(ClusterSpring { a, b, rest: (radii[a as usize] + radii[b as usize]) * 1.45, k: 0.028 });
        }
    }
    // Nearest ancestor cluster: keeps a split family in one neighbourhood.
    let by_path: HashMap<&str, u32> = paths.iter().enumerate().map(|(ix, path)| (path.as_str(), ix as u32)).collect();
    for (ix, path) in paths.iter().enumerate() {
        let mut ancestor = parent_of(path);
        loop {
            match by_path.get(ancestor.as_str()) {
                Some(&other) if other != ix as u32 => {
                    springs.push(ClusterSpring {
                        a: ix as u32,
                        b: other,
                        rest: (radii[ix] + radii[other as usize]) * 1.45,
                        k: 0.022,
                    });
                    break;
                }
                _ => {
                    if ancestor.is_empty() {
                        break;
                    }
                    ancestor = parent_of(&ancestor);
                }
            }
        }
    }
    springs
}

fn initial_cluster_positions(paths: &[String], radii: &[f32], three_d: bool) -> Vec<V3> {
    let count = paths.len();
    let mut positions = vec![V3::default(); count];
    if count == 0 {
        return positions;
    }
    let pack: Vec<f32> = radii.iter().map(|r| r * 1.05 + 0.02).collect();
    let total_area: f32 = pack.iter().map(|r| std::f32::consts::PI * r * r).sum();
    let max_dia = pack.iter().fold(0.0f32, |m, r| m.max(2.0 * r));
    let target = (total_area * 1.25).sqrt().max(max_dia * 1.05);
    let mut order: Vec<u32> = (0..count as u32).collect();
    order.sort_by_cached_key(|ix| paths[*ix as usize].replace('/', "\u{0}"));
    let (mut cursor_x, mut row_y, mut row_h, mut max_x) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for ix in order.iter() {
        let rp = pack[*ix as usize];
        let dia = 2.0 * rp;
        if cursor_x > 0.0 && cursor_x + dia > target {
            cursor_x = 0.0;
            row_y += row_h;
            row_h = 0.0;
        }
        positions[*ix as usize] = v3(cursor_x + rp, row_y + rp, 0.0);
        cursor_x += dia;
        row_h = row_h.max(dia);
        max_x = max_x.max(cursor_x);
    }
    let total_h = row_y + row_h;
    for pos in positions.iter_mut() {
        *pos = *pos - v3(max_x * 0.5, total_h * 0.5, 0.0);
    }
    if three_d && count > 1 {
        let shell = (total_area / (3.0 * std::f32::consts::PI)).sqrt().max(max_dia);
        let mut rng = Rng::new(0x51ab_9f3c);
        for ix in order.iter() {
            let jitter = (rng.unit() * 2.0 - 1.0) * shell * 0.55;
            let dir = v3(positions[*ix as usize].x, positions[*ix as usize].y, jitter);
            positions[*ix as usize] = if dir.length() <= f32::EPSILON {
                sphere_dir(*ix as u64 ^ 0x51ab) * shell
            } else {
                dir.normalized() * shell
            };
        }
    }
    positions
}
struct BhNode {
    center: V3,
    half: f32,
    mass: f32,
    com: V3,
    child: [i32; 8],
    body: i32,
    extra: Vec<u32>,
}

fn octant(pos: V3, center: V3) -> usize {
    usize::from(pos.x >= center.x) | usize::from(pos.y >= center.y) << 1 | usize::from(pos.z >= center.z) << 2
}

fn ensure_child(arena: &mut Vec<BhNode>, parent: usize, slot: usize, pos_sign: V3) -> usize {
    if arena[parent].child[slot] >= 0 {
        return arena[parent].child[slot] as usize;
    }
    let (center, half) = {
        let node = &arena[parent];
        let offset = node.half * 0.5;
        (
            v3(
                node.center.x + offset * pos_sign.x,
                node.center.y + offset * pos_sign.y,
                node.center.z + offset * pos_sign.z,
            ),
            node.half * 0.5,
        )
    };
    let fresh = arena.len();
    arena.push(BhNode { center, half, mass: 0.0, com: center, child: [-1; 8], body: -2, extra: Vec::new() });
    arena[parent].child[slot] = fresh as i32;
    fresh
}

fn child_sign(slot: usize) -> V3 {
    v3(
        if slot & 1 == 0 { -1.0 } else { 1.0 },
        if slot & 2 == 0 { -1.0 } else { 1.0 },
        if slot & 4 == 0 { -1.0 } else { 1.0 },
    )
}

fn bh_insert(arena: &mut Vec<BhNode>, node_ix: usize, body: u32, positions: &[V3], masses: &[f32], depth: u32) {
    {
        let node = &mut arena[node_ix];
        let mass = masses[body as usize];
        node.com = if node.mass <= 0.0 {
            positions[body as usize]
        } else {
            (node.com * node.mass + positions[body as usize] * mass) / (node.mass + mass)
        };
        node.mass += mass;
    }
    if arena[node_ix].body == -2 {
        arena[node_ix].body = body as i32;
        return;
    }
    if arena[node_ix].body >= 0 {
        let existing = arena[node_ix].body as u32;
        if depth >= 24 || positions[existing as usize] == positions[body as usize] {
            arena[node_ix].extra.push(body);
            return;
        }
        arena[node_ix].body = -1;
        let slot = octant(positions[existing as usize], arena[node_ix].center);
        let sign = child_sign(slot);
        let child = ensure_child(arena, node_ix, slot, sign);
        arena[child].mass = masses[existing as usize];
        arena[child].com = positions[existing as usize];
        arena[child].body = existing as i32;
    }
    let slot = octant(positions[body as usize], arena[node_ix].center);
    let sign = child_sign(slot);
    let child = ensure_child(arena, node_ix, slot, sign);
    bh_insert(arena, child, body, positions, masses, depth + 1);
}

fn build_bh(positions: &[V3], masses: &[f32], typical: f32) -> Vec<BhNode> {
    let mut arena = Vec::with_capacity(positions.len() * 2 + 1);
    if positions.is_empty() {
        return arena;
    }
    let (mut lo, mut hi) = (positions[0], positions[0]);
    for pos in positions.iter().skip(1) {
        lo = v3(lo.x.min(pos.x), lo.y.min(pos.y), lo.z.min(pos.z));
        hi = v3(hi.x.max(pos.x), hi.y.max(pos.y), hi.z.max(pos.z));
    }
    let center = (lo + hi) * 0.5;
    let half = ((hi.x - lo.x).max(hi.y - lo.y).max(hi.z - lo.z) * 0.5 + typical).max(0.01);
    arena.push(BhNode { center, half, mass: 0.0, com: center, child: [-1; 8], body: -2, extra: Vec::new() });
    for (ix, _) in positions.iter().enumerate() {
        bh_insert(&mut arena, 0, ix as u32, positions, masses, 0);
    }
    arena
}

struct BhTree<'a> {
    nodes: &'a [BhNode],
    positions: &'a [V3],
    masses: &'a [f32],
    theta2: f32,
    coef: f32,
    soft2: f32,
}

impl BhTree<'_> {
    fn repel(&self, out: &mut V3, from: V3, to: V3, mass: f32, self_ix: u32, other_ix: u32) {
        let delta = to - from;
        let dist = delta.length();
        if dist <= f32::EPSILON {
            *out += pair_dir(self_ix as usize, other_ix as usize, true) * self.coef * mass / self.soft2;
            return;
        }
        let mag = self.coef * mass / (dist * dist + self.soft2);
        *out = *out - delta * (mag / dist);
    }
}

fn bh_force(tree: &BhTree, node_ix: usize, pos: V3, self_ix: u32, out: &mut V3) {
    let node = &tree.nodes[node_ix];
    let (mass, com, half, body, children) = (node.mass, node.com, node.half, node.body, node.child);
    if mass <= 0.0 {
        return;
    }
    if body >= 0 {
        let first = body as u32;
        if first != self_ix {
            tree.repel(out, pos, tree.positions[first as usize], tree.masses[first as usize], self_ix, first);
        }
        for extra in tree.nodes[node_ix].extra.iter() {
            if *extra != self_ix {
                tree.repel(out, pos, tree.positions[*extra as usize], tree.masses[*extra as usize], self_ix, *extra);
            }
        }
        return;
    }
    if body == -1 {
        let delta = com - pos;
        let dist2 = delta.dot(delta);
        let size = half * 2.0;
        let contains = (pos.x - tree.nodes[node_ix].center.x).abs() <= half
            && (pos.y - tree.nodes[node_ix].center.y).abs() <= half
            && (pos.z - tree.nodes[node_ix].center.z).abs() <= half;
        if !contains && dist2 > f32::EPSILON && size * size < tree.theta2 * dist2 {
            tree.repel(out, pos, com, mass, self_ix, self_ix);
            return;
        }
        for child in children.iter() {
            if *child >= 0 {
                bh_force(tree, *child as usize, pos, self_ix, out);
            }
        }
    }
}
fn centroid(positions: &[V3]) -> V3 {
    if positions.is_empty() {
        return V3::default();
    }
    positions.iter().fold(V3::default(), |sum, pos| sum + *pos) / positions.len() as f32
}

/// Hard circle separation on a multi-cell grid: every disc is inserted into
/// each cell it touches, so overlapping pairs always share a cell however
/// different their radii are.
fn separate_clusters(positions: &mut [V3], radii: &[f32], three_d: bool, cell: f32, max_sweeps: usize, expand: bool) {
    let count = positions.len();
    if count < 2 || max_sweeps == 0 {
        return;
    }
    let cell = if cell.is_finite() && cell > 0.0 { cell } else { 1.0 };
    // Fast path for similarly sized clusters: one centre entry per disc in
    // cells of the largest diameter, so overlapping pairs are always in
    // neighbouring cells. Wildly different radii fall back to the
    // multi-cell grid below, where a huge disc does not force a huge cell
    // on everyone else.
    let max_r = radii.iter().fold(0.0f32, |m, r| m.max(*r));
    if max_r <= 2.5 * (cell * 0.5) {
        let grid_cell = (2.0 * max_r).max(0.05);
        let mut grid = Cells::default();
        for _sweep in 0..max_sweeps {
            grid.fill(positions.iter().enumerate().map(|(ix, pos)| (cell_at(*pos, grid_cell, three_d), ix as u32)));
            let mut max_overlap = 0.0f32;
            for i in 0..count {
                let (cx, cy, cz) = cell_at(positions[i], grid_cell, three_d);
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        let z_range: &[i32] = if three_d { &[-1, 0, 1] } else { &[0] };
                        for dz in z_range {
                            for j in grid.at((cx + dx, cy + dy, cz + dz)) {
                                let j = j as usize;
                                if j > i {
                                    max_overlap = max_overlap.max(push_apart(positions, i, j, radii, three_d));
                                }
                            }
                        }
                    }
                }
            }
            if max_overlap <= 1e-4 {
                break;
            }
            if expand {
                let centre = centroid(positions);
                let factor = (1.0 + (max_overlap / (cell * 0.5)) * 0.5).clamp(1.001, 1.03);
                for pos in positions.iter_mut() {
                    *pos = centre + (*pos - centre) * factor;
                }
            }
        }
        return;
    }
    // A disc covers a box of cells. Flat ones would lie in the same layers around zero, so they share one layer
    // here, but the lowest layer a pair would have met in still decides which pair is pushed apart first.
    let span = |value: f32, r: f32| cell_of(value - r, cell)..=cell_of(value + r, cell);
    let lowest: Vec<i32> = radii.iter().map(|r| if three_d { 0 } else { cell_of(-r, cell) }).collect();
    let mut stamp = vec![0u32; count];
    let mut near: Vec<(i32, u32)> = Vec::new();
    let (mut grid, mut entries): (Cells, Vec<(Key, u32)>) = Default::default();
    for sweep in 0..max_sweeps {
        entries.clear();
        for (ix, (pos, r)) in positions.iter().zip(radii).enumerate() {
            for cx in span(pos.x, *r) {
                for cy in span(pos.y, *r) {
                    let layers = if three_d { span(pos.z, *r) } else { 0..=0 };
                    entries.extend(layers.map(|cz| ((cx, cy, cz), ix as u32)));
                }
            }
        }
        // Filled front to back, so each cell lists its highest index first.
        grid.clear(entries.len());
        entries.iter().for_each(|(key, ix)| grid.push(*key, *ix));
        let mut max_overlap = 0.0f32;
        for i in 0..count {
            let mark = sweep as u32 * count as u32 + i as u32 + 1;
            if mark == u32::MAX {
                stamp.iter_mut().for_each(|v| *v = 0);
            }
            let (pos_i, r_i) = (positions[i], radii[i]);
            for cx in span(pos_i.x, r_i) {
                for cy in span(pos_i.y, r_i) {
                    for cz in if three_d { span(pos_i.z, r_i) } else { 0..=0 } {
                        near.clear();
                        for j in grid.at((cx, cy, cz)).take_while(|j| *j as usize > i) {
                            if stamp[j as usize] != mark {
                                stamp[j as usize] = mark;
                                near.push((lowest[i].max(lowest[j as usize]), j));
                            }
                        }
                        near.sort_unstable();
                        for &(_, j) in &near {
                            let j = j as usize;
                            let delta = positions[j] - positions[i];
                            let min_dist = radii[i] + radii[j];
                            let dist = delta.length();
                            if dist >= min_dist {
                                continue;
                            }
                            max_overlap = max_overlap.max(min_dist - dist);
                            let dir = if dist <= f32::EPSILON { pair_dir(i, j, three_d) } else { delta / dist };
                            let push = (min_dist - dist) * 0.5 + min_dist * 0.001 + 1e-5;
                            positions[i] = positions[i] - dir * push;
                            positions[j] += dir * push;
                        }
                    }
                }
            }
        }
        if max_overlap <= 1e-4 {
            break;
        }
        if expand {
            let centre = centroid(positions);
            let factor = (1.0 + (max_overlap / (cell * 0.5)) * 0.5).clamp(1.001, 1.03);
            for pos in positions.iter_mut() {
                *pos = centre + (*pos - centre) * factor;
            }
        }
    }
}

fn layout_clusters(paths: &[String], radii: &[f32], springs: &[ClusterSpring], three_d: bool) -> Vec<V3> {
    let count = paths.len();
    let mut positions = initial_cluster_positions(paths, radii, three_d);
    if count < 2 {
        return positions;
    }
    let mut sorted = radii.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted[count / 2].max(0.01);
    let typical = 2.0 * median;
    let cell = typical.max(0.05);
    let masses: Vec<f32> = radii.iter().map(|r| (r / median).powi(2).clamp(0.25, 10.0)).collect();
    let iterations = if count <= 250 {
        120
    } else if count <= 1200 {
        70
    } else if count <= 3500 {
        55
    } else {
        24
    };
    let theta = if count > 3500 {
        0.9
    } else if count > 250 {
        0.8
    } else {
        0.7
    };
    let coef = 0.06 * typical.powi(3);
    let soft2 = (0.4 * typical).powi(2);
    let shell = if three_d {
        let area: f32 = radii
            .iter()
            .map(|r| {
                let rp = r * 1.05 + 0.02;
                std::f32::consts::PI * rp * rp
            })
            .sum();
        (area / (3.0 * std::f32::consts::PI)).sqrt().max(typical)
    } else {
        0.0
    };
    let mut velocity = vec![V3::default(); count];
    for iter in 0..iterations {
        let centre = centroid(&positions);
        let arena = build_bh(&positions, &masses, typical);
        let tree = BhTree { nodes: &arena, positions: &positions, masses: &masses, theta2: theta * theta, coef, soft2 };
        let mut force = vec![V3::default(); count];
        for i in 0..count {
            bh_force(&tree, 0, positions[i], i as u32, &mut force[i]);
        }
        for spring in springs {
            let (a, b) = (spring.a as usize, spring.b as usize);
            let delta = positions[b] - positions[a];
            let dist = delta.length();
            if dist <= f32::EPSILON {
                continue;
            }
            let mag = spring.k * (dist - spring.rest);
            force[a] += delta * (mag / dist);
            force[b] = force[b] - delta * (mag / dist);
        }
        for i in 0..count {
            let rel = positions[i] - centre;
            force[i] = force[i] - rel * 0.015;
            if three_d {
                let len = rel.length();
                if len > f32::EPSILON {
                    force[i] += (rel / len) * (shell - len) * 0.04;
                }
            }
        }
        let frac = iter as f32 / (iterations - 1).max(1) as f32;
        let max_step = typical * (0.5 - 0.35 * frac);
        for i in 0..count {
            velocity[i] = velocity[i] * 0.55 + force[i];
            let len = velocity[i].length();
            if len > max_step && len > f32::EPSILON {
                velocity[i] = velocity[i] * (max_step / len);
            }
            positions[i] = finite_or(positions[i] + velocity[i], centre);
        }
        // Separate every step, while overlaps are still small and local:
        // untangling a jammed packing at the end is far slower.
        separate_clusters(&mut positions, radii, three_d, cell, 1, false);
    }
    let centre = centroid(&positions);
    for pos in positions.iter_mut() {
        *pos = *pos - centre;
    }
    separate_clusters(&mut positions, radii, three_d, cell, 120, true);
    let centre = centroid(&positions);
    for pos in positions.iter_mut() {
        *pos = *pos - centre;
    }
    positions
}
fn push_apart(positions: &mut [V3], i: usize, j: usize, radii: &[f32], three_d: bool) -> f32 {
    let delta = positions[j] - positions[i];
    let min_dist = radii[i] + radii[j];
    if delta.dot(delta) >= min_dist * min_dist {
        return 0.0;
    }
    let dist = delta.length();
    let dir = if dist <= f32::EPSILON { pair_dir(i, j, three_d) } else { delta / dist };
    let push = (min_dist - dist) * 0.5 + min_dist * 0.001 + 1e-5;
    positions[i] = positions[i] - dir * push;
    positions[j] += dir * push;
    min_dist - dist
}

fn separate_nodes(positions: &mut [V3], radii: &[f32], three_d: bool, cluster_radius: f32, max_sweeps: usize) {
    let count = positions.len();
    if count < 2 || max_sweeps == 0 {
        return;
    }
    let max_r = radii.iter().fold(0.0f32, |m, r| m.max(*r));
    let cell = (2.0 * max_r).max(0.05);
    let use_grid = count > 56;
    let mut grid = Cells::default();
    for _sweep in 0..max_sweeps {
        if use_grid {
            grid.fill(positions.iter().enumerate().map(|(ix, pos)| (cell_at(*pos, cell, three_d), ix as u32)));
        }
        let mut max_overlap = 0.0f32;
        if use_grid {
            for i in 0..count {
                let (cx, cy, cz) = cell_at(positions[i], cell, three_d);
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        let z_range: &[i32] = if three_d { &[-1, 0, 1] } else { &[0] };
                        for dz in z_range {
                            for j in grid.at((cx + dx, cy + dy, cz + dz)) {
                                let j = j as usize;
                                if j > i {
                                    max_overlap = max_overlap.max(push_apart(positions, i, j, radii, three_d));
                                }
                            }
                        }
                    }
                }
            }
        } else {
            for i in 0..count {
                for j in (i + 1)..count {
                    max_overlap = max_overlap.max(push_apart(positions, i, j, radii, three_d));
                }
            }
        }
        for i in 0..count {
            positions[i] = clamp_inside(positions[i], (cluster_radius - radii[i]).max(0.0));
        }
        if max_overlap <= 0.0005 {
            break;
        }
    }
}

struct PlacedCheck<'a> {
    positions: &'a [V3],
    radii: &'a [f32],
    placed: usize,
    grid: Option<&'a Cells>,
    cell: f32,
    three_d: bool,
}

impl PlacedCheck<'_> {
    fn overlaps(&self, cand: V3, cand_r: f32) -> bool {
        let hits = |j: usize| {
            let min_dist = (cand_r + self.radii[j]) * 1.005 + 0.002;
            (cand - self.positions[j]).dot(cand - self.positions[j]) < min_dist * min_dist
        };
        let Some(grid) = self.grid else { return (0..self.placed).any(hits) };
        let (cx, cy, cz) = cell_at(cand, self.cell, self.three_d);
        let z_cells = if self.three_d { -1..=1 } else { 0..=0 };
        (-1..=1).any(|dx| {
            (-1..=1).any(|dy| z_cells.clone().any(|dz| grid.at((cx + dx, cy + dy, cz + dz)).any(|j| hits(j as usize))))
        })
    }
}

fn sphere_anchor(ix: usize, count: usize) -> V3 {
    if count <= 1 {
        return sphere_dir(ix as u64);
    }
    let y = 1.0 - 2.0 * ((ix as f32 + 0.5) / count as f32);
    let ring = (1.0 - y * y).max(0.0).sqrt();
    let theta = ix as f32 * GOLDEN;
    v3(theta.cos() * ring, theta.sin() * ring, y)
}
fn place_cluster_nodes(
    order: &[u32],
    radii_by_global: &[f32],
    cluster_radius: f32,
    three_d: bool,
    intra_edges: &[(u32, u32, f32)],
) -> Vec<V3> {
    let count = order.len();
    let radii: Vec<f32> = order.iter().map(|ix| radii_by_global[*ix as usize]).collect();
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![V3::default()];
    }
    let avg_r = radii.iter().sum::<f32>() / count as f32;
    let max_r = radii.iter().fold(0.0f32, |m, r| m.max(*r));
    // Phyllotaxis (2D) or volume spiral (3D) start, hubs first so they land
    // near the middle. Cumulative area/volume puts each node on its ring.
    // Big clusters start sparser: a tight spiral cannot be untangled by a
    // short local relaxation once hundreds of nodes are involved.
    let anchor_factor = if count <= 60 {
        1.18
    } else if count >= 200 {
        1.36
    } else {
        1.18 + 0.18 * ((count - 60) as f32 / 140.0)
    };
    let mut anchors = vec![V3::default(); count];
    let mut cumulative = 0.0f32;
    for (ix, r) in radii.iter().enumerate() {
        let eff = r * 1.10 + 0.006;
        if three_d {
            let dist = cumulative.cbrt() * anchor_factor;
            anchors[ix] = sphere_anchor(ix, count) * dist;
            cumulative += eff * eff * eff;
        } else {
            let dist = cumulative.sqrt() * anchor_factor;
            let angle = ix as f32 * GOLDEN;
            anchors[ix] = v3(angle.cos() * dist, angle.sin() * dist, 0.0);
            cumulative += eff * eff;
        }
    }
    // Greedy sequential packing: take the anchor unless it overlaps a node
    // already placed, in which case walk a golden spiral around it.
    let mut positions = anchors.clone();
    let cell = (2.0 * max_r).max(0.05);
    let use_grid = count > 56;
    let mut grid = Cells::default();
    if use_grid {
        grid.clear(count);
    }
    let trial_limit = if count > 1000 { 160 } else { 320 };
    for ix in 0..count {
        let ri = radii[ix];
        let cand = clamp_inside(anchors[ix], (cluster_radius - ri).max(0.0));
        let probe = PlacedCheck {
            positions: &positions,
            radii: &radii,
            placed: ix,
            grid: if use_grid { Some(&grid) } else { None },
            cell,
            three_d,
        };
        let mut chosen = cand;
        if probe.overlaps(cand, ri) {
            let step = (ri + avg_r) * 0.55;
            for t in 1..=trial_limit {
                let offset_dist = step * (t as f32).sqrt();
                let offset = if three_d {
                    sphere_dir((t as u64).wrapping_mul(0x9e37_79b9) ^ ix as u64) * offset_dist
                } else {
                    let angle = t as f32 * GOLDEN + ix as f32 * 0.7;
                    v3(angle.cos() * offset_dist, angle.sin() * offset_dist, 0.0)
                };
                let trial = cand + offset;
                if trial.length() + ri > cluster_radius {
                    continue;
                }
                if !probe.overlaps(trial, ri) {
                    chosen = trial;
                    break;
                }
            }
        }
        positions[ix] = chosen;
        if use_grid {
            grid.push(cell_at(chosen, cell, three_d), ix as u32);
        }
    }
    // Short relaxation: pull connected nodes together and back toward their
    // even anchor, then let hard separation have the last word.
    let iterations = if count <= 8 {
        36
    } else if count <= 160 {
        26
    } else {
        14
    };
    // Bigger clusters stay closer to their even anchors: springs alone
    // would tangle a long chain of pulls into a knot separation cannot undo.
    let spring_scale = if count > 160 {
        0.6
    } else if count > 60 {
        0.75
    } else {
        1.0
    };
    let anchor_k = if count > 60 { 0.07 } else { 0.045 };
    let mut disp = vec![V3::default(); count];
    for iter in 0..iterations {
        for slot in disp.iter_mut() {
            *slot = V3::default();
        }
        for &(a_raw, b_raw, weight) in intra_edges {
            let (a, b) = (a_raw as usize, b_raw as usize);
            let delta = positions[b] - positions[a];
            let dist = delta.length();
            let rest = (radii[a] + radii[b]) * 2.1;
            if dist <= rest || dist <= f32::EPSILON {
                continue;
            }
            let wnorm = weight / (weight + 2.0);
            let mag = ((dist - rest) * (0.05 + 0.10 * wnorm) * spring_scale).min((radii[a] + radii[b]) * 0.8);
            disp[a] += delta * (mag / dist);
            disp[b] = disp[b] - delta * (mag / dist);
        }
        for i in 0..count {
            disp[i] += (anchors[i] - positions[i]) * anchor_k;
        }
        for i in 0..count {
            let max_step = 0.45 * radii[i] + 0.30 * avg_r;
            let step = disp[i];
            let len = step.length();
            positions[i] += if len > max_step && len > f32::EPSILON { step * (max_step / len) } else { step };
            positions[i] = clamp_inside(positions[i], (cluster_radius - radii[i]).max(0.0));
        }
        let (sweeps, bound) = if iter + 1 == iterations {
            // The last separation may borrow a little extra room; the caller
            // grows the cluster radius to fit and re-separates clusters.
            (if count > 60 { 120 } else { 40 }, cluster_radius * 1.12)
        } else {
            (1, cluster_radius)
        };
        separate_nodes(&mut positions, &radii, three_d, bound, sweeps);
    }
    positions
}
impl Graph {
    /// Deterministic for the same input. `dimensions` is 2 or 3 (3 spreads
    /// clusters on a gentle shell and nodes in balls).
    pub fn layout(files: Vec<FileInput>, edges: Vec<EdgeInput>, dimensions: u8) -> Graph {
        Self::layout_framed(files, edges, dimensions, 1.0)
    }

    /// Like `layout`, with the flat city's width-to-height ratio. The app
    /// picks it so the city, seen at the resting angle, fills its window.
    pub fn layout_framed(files: Vec<FileInput>, edges: Vec<EdgeInput>, dimensions: u8, aspect: f32) -> Graph {
        let three_d = dimensions == 3;
        let n = files.len();
        let radii: Vec<f32> = files.iter().map(|file| radius_for(file.symbols)).collect();
        // Large flat maps pack into rectangular districts; anything smaller keeps the round layout.
        let flat_layout = !three_d && n >= 800;
        let raw_clusters = build_clusters(&files);
        let raw_clusters = if flat_layout { district_groups(raw_clusters, n) } else { raw_clusters };
        let cluster_count = raw_clusters.len();
        let mut node_cluster = vec![0u32; n];
        let mut clusters: Vec<Cluster> = Vec::with_capacity(cluster_count);
        for (cix, raw) in raw_clusters.iter().enumerate() {
            for member in raw.members.iter() {
                node_cluster[*member as usize] = cix as u32;
            }
            let mut top = components(&raw.path).first().map(|part| part.to_string()).unwrap_or_default();
            if top.is_empty()
                && let Some(first) = raw.members.first()
            {
                top = components(&normalize(&files[*first as usize].path))
                    .first()
                    .map(|part| part.to_string())
                    .unwrap_or_default();
            }
            clusters.push(Cluster {
                path: raw.path.clone(),
                label: if flat_layout { district_label(&raw.path) } else { label_of(&raw.path) },
                center: V3::default(),
                radius: 0.0,
                half: V2::default(),
                flat: false,
                subs: Vec::new(),
                depth: depth_of(&raw.path),
                members: raw.members.clone(),
                hue: hue_of(&top),
            });
        }
        let mut cluster_radii = vec![0.0f32; cluster_count];
        for (cix, cluster) in clusters.iter().enumerate() {
            if cluster.members.len() == 1 {
                cluster_radii[cix] = radii[cluster.members[0] as usize];
                continue;
            }
            let max_r = cluster.members.iter().fold(0.0f32, |m, member| m.max(radii[*member as usize]));
            // Larger clusters get a roomier disc (see place_cluster_nodes).
            let members = cluster.members.len() as f32;
            let grow = ((members - 60.0) / 140.0).clamp(0.0, 1.0);
            cluster_radii[cix] = if three_d {
                let sum: f32 = cluster
                    .members
                    .iter()
                    .map(|member| {
                        let eff = radii[*member as usize] * 1.10 + 0.006;
                        eff * eff * eff
                    })
                    .sum();
                (sum / (0.52 - 0.14 * grow)).cbrt() + 0.02
            } else {
                let sum: f32 = cluster
                    .members
                    .iter()
                    .map(|member| {
                        let eff = radii[*member as usize] * 1.10 + 0.006;
                        eff * eff
                    })
                    .sum();
                let avg = cluster.members.iter().map(|member| radii[*member as usize]).sum::<f32>()
                    / cluster.members.len() as f32;
                (sum / (0.70 - 0.20 * grow)).sqrt() + avg * 0.25
            }
            .max(max_r);
        }
        let cleaned = clean_edges(edges, n);
        // Degrees and positions always use every link, so switching kinds never moves the city.
        let mut degree_in = vec![0u32; n];
        let mut degree_out = vec![0u32; n];
        let mut adj: Vec<Vec<(u32, bool, u32)>> = vec![Vec::new(); n];
        let mut out_adj: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut out_weights: Vec<Vec<f32>> = vec![Vec::new(); n];
        let mut in_adj: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n];
        let mut graph_edges: Vec<Edge> = Vec::with_capacity(cleaned.len());
        let mut kind_totals = [0u32; 4];
        for (at, edge) in cleaned.iter().enumerate() {
            let at = at as u32;
            degree_out[edge.from as usize] += 1;
            degree_in[edge.to as usize] += 1;
            out_adj[edge.from as usize].push(edge.to);
            out_weights[edge.from as usize].push(edge.weight);
            in_adj[edge.to as usize].push((edge.from, at));
            adj[edge.from as usize].push((edge.to, false, at));
            adj[edge.to as usize].push((edge.from, true, at));
            for (total, count) in kind_totals.iter_mut().zip(edge.kinds) {
                *total = total.saturating_add(count);
            }
            graph_edges.push(Edge {
                from: edge.from,
                to: edge.to,
                weight: edge.weight,
                bridge: node_cluster[edge.from as usize] != node_cluster[edge.to as usize],
                kinds: edge.kinds,
            });
        }
        for list in adj.iter_mut() {
            list.sort_by_key(|entry| (entry.0, entry.1));
        }
        let mut nodes: Vec<Node> = Vec::with_capacity(n);
        for (ix, file) in files.iter().enumerate() {
            nodes.push(Node {
                path: file.path.clone(),
                name: last_component(&normalize(&file.path)).to_string(),
                language: file.language.clone(),
                cluster: node_cluster[ix],
                radius: radii[ix],
                at: V3::default(),
                degree_in: degree_in[ix],
                degree_out: degree_out[ix],
            });
        }
        if flat_layout {
            place_rect_districts(&mut nodes, &mut clusters, aspect);
        } else {
            let mut pairs: Vec<(u32, u32, f32)> = Vec::new();
            for edge in graph_edges.iter() {
                if edge.bridge {
                    let (a, b) = (node_cluster[edge.from as usize], node_cluster[edge.to as usize]);
                    pairs.push(if a < b { (a, b, edge.weight) } else { (b, a, edge.weight) });
                }
            }
            pairs.sort_by_key(|pair| (pair.0, pair.1));
            let mut bridges: Vec<(u32, u32, f32)> = Vec::with_capacity(pairs.len());
            for pair in pairs {
                match bridges.last_mut() {
                    Some(last) if last.0 == pair.0 && last.1 == pair.1 => {
                        let sum = last.2 + pair.2;
                        last.2 = if sum.is_finite() { sum } else { f32::MAX };
                    }
                    _ => bridges.push(pair),
                }
            }
            let paths: Vec<String> = clusters.iter().map(|c| c.path.clone()).collect();
            let springs = build_cluster_springs(&paths, &cluster_radii, &bridges);
            let cluster_positions = layout_clusters(&paths, &cluster_radii, &springs, three_d);
            for (cix, cluster) in clusters.iter_mut().enumerate() {
                cluster.center = cluster_positions[cix];
                cluster.radius = cluster_radii[cix];
                cluster.half = v2(cluster_radii[cix], cluster_radii[cix]);
            }
            let mut local_of = vec![u32::MAX; n];
            for cix in 0..cluster_count {
                let mut order = clusters[cix].members.clone();
                order.sort_by(|a, b| {
                    let deg = |ix: &u32| degree_in[*ix as usize] + degree_out[*ix as usize];
                    deg(b)
                        .cmp(&deg(a))
                        .then_with(|| {
                            radii[*b as usize].partial_cmp(&radii[*a as usize]).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| files[*a as usize].path.cmp(&files[*b as usize].path))
                        .then_with(|| a.cmp(b))
                });
                for (local_ix, member) in order.iter().enumerate() {
                    local_of[*member as usize] = local_ix as u32;
                }
                let mut intra: Vec<(u32, u32, f32)> = Vec::new();
                for (local_ix, member) in order.iter().enumerate() {
                    let from = *member as usize;
                    for (slot, succ) in out_adj[from].iter().enumerate() {
                        if node_cluster[*succ as usize] == cix as u32 {
                            intra.push((local_ix as u32, local_of[*succ as usize], out_weights[from][slot]));
                        }
                    }
                }
                let local_positions = place_cluster_nodes(&order, &radii, cluster_radii[cix], three_d, &intra);
                let center = clusters[cix].center;
                for (slot, member) in order.iter().enumerate() {
                    nodes[*member as usize].at = finite_or(center + local_positions[slot], center);
                }
                for member in order.iter() {
                    local_of[*member as usize] = u32::MAX;
                }
            }
            // Safety net: if node separation borrowed extra room in any
            // cluster, grow that cluster's radius to fit its nodes and push
            // clusters apart again, carrying their nodes with them.
            let mut expanded = false;
            let mut centres: Vec<V3> = clusters.iter().map(|cluster| cluster.center).collect();
            let mut final_radii: Vec<f32> = Vec::with_capacity(cluster_count);
            for cluster in clusters.iter_mut() {
                let mut extent = cluster.radius;
                for member in cluster.members.iter() {
                    let node = &nodes[*member as usize];
                    extent = extent.max(node.at.distance(cluster.center) + node.radius);
                }
                if extent > cluster.radius {
                    cluster.radius = extent;
                    cluster.half = v2(extent, extent);
                    expanded = true;
                }
                final_radii.push(cluster.radius);
            }
            if expanded && cluster_count > 1 {
                let mut sorted = final_radii.clone();
                sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let median = sorted[cluster_count / 2].max(0.01);
                let before = centres.clone();
                separate_clusters(&mut centres, &final_radii, three_d, 2.0 * median, 120, true);
                for cix in 0..cluster_count {
                    let delta = centres[cix] - before[cix];
                    if delta.length() <= f32::EPSILON {
                        continue;
                    }
                    clusters[cix].center = centres[cix];
                    for member in clusters[cix].members.clone().iter() {
                        nodes[*member as usize].at += delta;
                    }
                }
            }
        }
        let (mut lo, mut hi) = (V3::default(), V3::default());
        if let Some(first) = nodes.first() {
            let first_rz = if three_d { first.radius } else { 0.0 };
            lo = v3(first.at.x - first.radius, first.at.y - first.radius, first.at.z - first_rz);
            hi = v3(first.at.x + first.radius, first.at.y + first.radius, first.at.z + first_rz);
            for node in nodes.iter().skip(1) {
                let rz = if three_d { node.radius } else { 0.0 };
                lo.x = lo.x.min(node.at.x - node.radius);
                lo.y = lo.y.min(node.at.y - node.radius);
                lo.z = lo.z.min(node.at.z - rz);
                hi.x = hi.x.max(node.at.x + node.radius);
                hi.y = hi.y.max(node.at.y + node.radius);
                hi.z = hi.z.max(node.at.z + rz);
            }
        }
        let normalized_paths: Vec<String> = files.iter().map(|file| normalize(&file.path)).collect();
        let lower_paths: Vec<String> = normalized_paths.iter().map(|path| path.to_lowercase()).collect();
        let mut path_map: HashMap<String, u32> = HashMap::new();
        let mut path_map_lower: HashMap<String, u32> = HashMap::new();
        for (ix, path) in normalized_paths.iter().enumerate() {
            path_map.entry(from_here(path).to_owned()).or_insert(ix as u32);
        }
        for (ix, path) in lower_paths.iter().enumerate() {
            path_map_lower.entry(from_here(path).to_owned()).or_insert(ix as u32);
        }
        let mut by_name: HashMap<String, Vec<u32>> = HashMap::new();
        for (ix, path) in lower_paths.iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or_default();
            match by_name.get_mut(name) {
                Some(same) => same.push(ix as u32),
                None => drop(by_name.insert(name.to_owned(), vec![ix as u32])),
            }
        }
        let grid_cell = if n == 0 {
            1.0
        } else {
            let width = hi.x - lo.x;
            let height = hi.y - lo.y;
            let area = width * height;
            let spacing = if area > 0.0 { (area / n as f32).sqrt() } else { width.max(height) / (n as f32).sqrt() };
            let spacing = if spacing.is_finite() && spacing > 0.0 { spacing } else { 0.5 };
            (spacing * 1.5).clamp(0.34, 2.0)
        };
        let grid =
            FlatGrid::new(nodes.iter().map(|node| (cell_of(node.at.x, grid_cell), cell_of(node.at.y, grid_cell))));
        let mut edge_order: Vec<u32> = (0..graph_edges.len() as u32).collect();
        edge_order.sort_by(|a, b| {
            let (ea, eb) = (&graph_edges[*a as usize], &graph_edges[*b as usize]);
            eb.weight
                .partial_cmp(&ea.weight)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| (ea.from, ea.to).cmp(&(eb.from, eb.to)))
                .then_with(|| a.cmp(b))
        });
        let mut node_order: Vec<u32> = (0..n as u32).collect();
        node_order.sort_unstable_by(|a, b| {
            let (na, nb) = (&nodes[*a as usize], &nodes[*b as usize]);
            (nb.degree_in + nb.degree_out)
                .cmp(&(na.degree_in + na.degree_out))
                .then_with(|| nb.radius.partial_cmp(&na.radius).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.cmp(b))
        });
        let mut cluster_order: Vec<u32> = (0..cluster_count as u32).collect();
        cluster_order.sort_by(|a, b| {
            clusters[*b as usize]
                .members
                .len()
                .cmp(&clusters[*a as usize].members.len())
                .then_with(|| clusters[*a as usize].path.cmp(&clusters[*b as usize].path))
                .then_with(|| a.cmp(b))
        });
        let median_radius = if n == 0 {
            0.1
        } else {
            let mut sorted_radii = radii.clone();
            sorted_radii.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            sorted_radii[n / 2]
        };
        let max_radius = radii.iter().fold(0.0f32, |m, r| m.max(*r));
        Graph {
            nodes,
            clusters,
            edges: graph_edges,
            kind_totals,
            adj,
            in_adj,
            path_map,
            path_map_lower,
            lower_paths,
            by_name,
            grid,
            grid_cell,
            edge_order,
            node_rank: rank_of(&node_order),
            node_order,
            cluster_order,
            median_radius,
            max_radius,
            box_bounds: (lo, hi),
        }
    }

    fn lookup_suffixes(text: &str, map: &HashMap<String, u32>) -> Option<u32> {
        let whole_name_only = !is_absolute(text) && text.contains('/');
        let mut starts = vec![0usize];
        for (slash, _) in text.match_indices('/') {
            starts.push(slash);
            starts.push(slash + 1);
        }
        starts.sort_unstable();
        starts.dedup();
        for start in starts {
            let suffix = &text[start..];
            if !suffix.is_empty()
                && !(whole_name_only && !suffix.trim_start_matches('/').contains('/'))
                && let Some(found) = map.get(suffix)
            {
                return Some(*found);
            }
        }
        None
    }

    /// Accepts either separator and absolute paths ending with a known path.
    pub fn index_of(&self, path: &str) -> Option<u32> {
        let norm = normalize(path);
        let norm = from_here(&norm);
        if norm.is_empty() {
            return None;
        }
        if let Some(found) = Self::lookup_suffixes(norm, &self.path_map) {
            return Some(found);
        }
        let lower = norm.to_lowercase();
        if let Some(found) = Self::lookup_suffixes(&lower, &self.path_map_lower) {
            return Some(found);
        }
        // Last resort for a truncated relative path: the known path that
        // ends with it, shortest first. It has the same name, so only files
        // of that name are read.
        let needle = format!("/{lower}");
        let same_name = self.by_name.get(lower.rsplit('/').next().unwrap_or_default())?;
        same_name
            .iter()
            .filter(|ix| self.lower_paths[**ix as usize].ends_with(&needle))
            .min_by_key(|ix| (self.lower_paths[**ix as usize].len(), **ix))
            .copied()
    }

    pub fn neighbours(&self, ix: u32) -> impl Iterator<Item = (u32, bool)> {
        self.adj
            .get(ix as usize)
            .into_iter()
            .flat_map(|list| list.iter().map(|(next, incoming, _)| (*next, *incoming)))
    }

    /// The edges that count under `mask`: those with at least one link of a kind in the mask.
    pub fn edges_for(&self, mask: u8) -> Vec<Edge> {
        self.edges.iter().copied().filter(|edge| edge.matches(mask)).collect()
    }

    /// Files that depend on `ix` through links of the kinds in `mask`, by hop distance up to `hops`.
    pub fn dependents_for(&self, ix: u32, hops: u8, mask: u8) -> Vec<(u32, u8)> {
        if ix as usize >= self.nodes.len() || hops == 0 {
            return Vec::new();
        }
        let mut visited = vec![false; self.nodes.len()];
        visited[ix as usize] = true;
        let mut queue: VecDeque<(u32, u8)> = VecDeque::new();
        queue.push_back((ix, 0));
        let mut out: Vec<(u32, u8)> = Vec::new();
        while let Some((node, dist)) = queue.pop_front() {
            if dist >= hops {
                continue;
            }
            for (pred, at) in self.in_adj[node as usize].iter() {
                if !visited[*pred as usize] && self.edges[*at as usize].matches(mask) {
                    visited[*pred as usize] = true;
                    out.push((*pred, dist + 1));
                    queue.push_back((*pred, dist + 1));
                }
            }
        }
        out.sort_by_key(|entry| (entry.1, entry.0));
        out
    }

    /// Files that depend on `ix`, by hop distance up to `hops`.
    pub fn dependents(&self, ix: u32, hops: u8) -> Vec<(u32, u8)> {
        self.dependents_for(ix, hops, ALL_KINDS)
    }

    /// Shortest dependency path between two files through links of the kinds in `mask`, either direction.
    pub fn path_between_for(&self, a: u32, b: u32, mask: u8) -> Option<Vec<u32>> {
        let count = self.nodes.len();
        if a as usize >= count || b as usize >= count {
            return None;
        }
        if a == b {
            return Some(vec![a]);
        }
        let mut parent = vec![u32::MAX; count];
        let mut queue: VecDeque<u32> = VecDeque::new();
        parent[a as usize] = a;
        queue.push_back(a);
        while let Some(node) = queue.pop_front() {
            if node == b {
                break;
            }
            for (next, _, at) in self.adj[node as usize].iter() {
                if parent[*next as usize] == u32::MAX && self.edges[*at as usize].matches(mask) {
                    parent[*next as usize] = node;
                    queue.push_back(*next);
                }
            }
        }
        if parent[b as usize] == u32::MAX {
            return None;
        }
        let mut path = vec![b];
        let mut cursor = b;
        while cursor != a {
            cursor = parent[cursor as usize];
            path.push(cursor);
        }
        path.reverse();
        Some(path)
    }

    /// Shortest dependency path between two files, either direction.
    pub fn path_between(&self, a: u32, b: u32) -> Option<Vec<u32>> {
        self.path_between_for(a, b, ALL_KINDS)
    }

    /// Nearest node to a flat point within `reach`, using the spatial grid.
    pub fn hit(&self, at: V2, reach: f32) -> Option<u32> {
        if self.nodes.is_empty() || reach.is_nan() || at.x.is_nan() || at.y.is_nan() {
            return None;
        }
        let reach = reach.max(0.0);
        let mut best: Option<(f32, u32)> = None;
        let consider = |ix: u32, best: &mut Option<(f32, u32)>| {
            let node = &self.nodes[ix as usize];
            let dx = node.at.x - at.x;
            let dy = node.at.y - at.y;
            let dist2 = dx * dx + dy * dy;
            if dist2 > reach * reach {
                return;
            }
            let better = match *best {
                None => true,
                Some((best_dist2, best_ix)) => dist2 < best_dist2 || (dist2 == best_dist2 && ix < best_ix),
            };
            if better {
                *best = Some((dist2, ix));
            }
        };
        let cell = |x: f32, y: f32| (cell_of(x, self.grid_cell), cell_of(y, self.grid_cell));
        for members in self.grid.within(cell(at.x - reach, at.y - reach), cell(at.x + reach, at.y + reach)) {
            for ix in members {
                consider(*ix, &mut best);
            }
        }
        best.map(|entry| entry.1)
    }

    pub fn bounds(&self) -> (V3, V3) {
        self.box_bounds
    }

    /// Subsequence match over paths, best first; file-name matches rank
    /// above folder matches.
    pub fn search(&self, query: &str, limit: usize) -> Vec<u32> {
        if limit == 0 || query.is_empty() {
            return Vec::new();
        }
        let pattern: Vec<char> = query.to_lowercase().chars().collect();
        if pattern.is_empty() {
            return Vec::new();
        }
        let mut matches: Vec<(SearchKey, u32)> = Vec::new();
        for (ix, node) in self.nodes.iter().enumerate() {
            let lower = &self.lower_paths[ix];
            let name = last_component(lower);
            let tier_score = match subsequence(&pattern, name) {
                Some((start, span)) => Some((0u8, start, span)),
                None => subsequence(&pattern, lower).map(|(start, span)| (1u8, start, span)),
            };
            if let Some((tier, start, span)) = tier_score {
                let degree = node.degree_in + node.degree_out;
                matches.push(((tier, span, start, lower.len(), u32::MAX - degree, ix as u32), ix as u32));
            }
        }
        // Only the best are shown, so the rest need no order.
        if matches.len() > limit {
            matches.select_nth_unstable(limit);
            matches.truncate(limit);
        }
        matches.sort_unstable();
        matches.into_iter().map(|entry| entry.1).collect()
    }

    /// What to draw at a zoom level, within `budget` items in total. Files in
    /// view are always listed (the busiest first when over budget); callers
    /// draw far-out files as flat tiles instead of dropping them.
    pub fn detail(&self, view_low: V2, view_high: V2, pixels_per_unit: f32, budget: usize) -> Detail {
        if budget == 0
            || (self.nodes.is_empty() && self.clusters.is_empty())
            || !view_low.x.is_finite()
            || !view_low.y.is_finite()
            || !view_high.x.is_finite()
            || !view_high.y.is_finite()
        {
            return Detail::default();
        }
        let low = v2(view_low.x.min(view_high.x), view_low.y.min(view_high.y));
        let high = v2(view_low.x.max(view_high.x), view_low.y.max(view_high.y));
        let ppu = if pixels_per_unit.is_finite() && pixels_per_unit > 0.0 { pixels_per_unit } else { 1.0 };
        let screen_w = (((high.x - low.x) as f64) * f64::from(ppu)).clamp(0.0, 200_000.0);
        let screen_h = (((high.y - low.y) as f64) * f64::from(ppu)).clamp(0.0, 200_000.0);
        let expand = self.max_radius;
        let cell = |x: f32, y: f32| (cell_of(x, self.grid_cell), cell_of(y, self.grid_cell));
        let (first, last) = (cell(low.x - expand, low.y - expand), cell(high.x + expand, high.y + expand));
        let in_view_count: usize = self.grid.within(first, last).map(<[u32]>::len).sum();
        let diameter_px = 2.0 * f64::from(self.median_radius) * f64::from(ppu);
        let spacing_px =
            if in_view_count == 0 { f64::INFINITY } else { (screen_w * screen_h / in_view_count as f64).sqrt() };
        let zoomed_out = in_view_count > 0 && !self.clusters.is_empty() && (diameter_px < 6.0 || spacing_px < 12.0);
        // Places in `node_order`, so picking the busiest compares plain numbers.
        // Files are drawn at every zoom now, flat tiles when tiny, so the
        // candidate set never empties out just because the view is wide.
        let mut candidates: Vec<u32> = Vec::new();
        {
            let shows = |ix: &u32| {
                let node = &self.nodes[*ix as usize];
                node.at.x >= low.x - node.radius
                    && node.at.x <= high.x + node.radius
                    && node.at.y >= low.y - node.radius
                    && node.at.y <= high.y + node.radius
            };
            for members in self.grid.within(first, last) {
                candidates.extend(members.iter().filter(|ix| shows(ix)).map(|ix| self.node_rank[*ix as usize]));
            }
        }
        let cell_px = 14.0f64.max((screen_w / 320.0).ceil()).max((screen_h / 320.0).ceil());
        let grid_w = if screen_w <= 0.0 { 1 } else { ((screen_w / cell_px).ceil() as usize).clamp(1, 320) };
        let grid_h = if screen_h <= 0.0 { 1 } else { ((screen_h / cell_px).ceil() as usize).clamp(1, 320) };
        let mut occupied = vec![false; grid_w * grid_h];
        let screen_of = |at: V3| (f64::from(at.x - low.x) * f64::from(ppu), f64::from(high.y - at.y) * f64::from(ppu));
        let mut try_label = |sx: f64, sy: f64, width: f64| {
            place_label(&mut occupied, grid_w, grid_h, cell_px, screen_w, screen_h, sx, sy, width)
        };
        let node_cap = (budget / 2).max(1);
        if candidates.len() > node_cap {
            candidates.select_nth_unstable(node_cap - 1);
            candidates.truncate(node_cap);
        }
        candidates.sort_unstable();
        let selected: Vec<u32> = candidates.into_iter().map(|rank| self.node_order[rank as usize]).collect();
        let mut selected_set = vec![false; self.nodes.len()];
        for ix in selected.iter() {
            selected_set[*ix as usize] = true;
        }
        let remaining = budget.saturating_sub(selected.len());
        // Links are shown only on request or up close, so a few thousand is plenty here.
        let edge_cap_initial = (remaining * 2 / 3).min(1024);
        // Walking the busiest-first edge order finds the inner edges already ranked, with no sort.
        let mut inner: Vec<u32> = Vec::new();
        for eix in self.edge_order.iter() {
            let edge = &self.edges[*eix as usize];
            if selected_set[edge.from as usize] && selected_set[edge.to as usize] {
                inner.push(*eix);
            }
        }
        let mut inner = inner.into_iter();
        let mut edges: Vec<u32> = inner.by_ref().take(edge_cap_initial).collect();
        // Labels share what is left after nodes and the first edges: the
        // busiest files get labelled first, then cluster names, then the
        // remaining files. Phasing it this way keeps either kind of label
        // from starving the other when the budget is tight.
        let label_budget = budget.saturating_sub(selected.len() + edges.len());
        // Zoomed right out, district names come first; file names would only pile up.
        let first_node_labels =
            if zoomed_out { 0 } else { (label_budget * 2 / 3).max(if label_budget > 0 { 1 } else { 0 }) };
        let mut node_labels: Vec<u32> = Vec::new();
        let mut node_cursor = 0usize;
        while node_cursor < selected.len() && node_cursor < 2048 && node_labels.len() < first_node_labels {
            let ix = selected[node_cursor];
            node_cursor += 1;
            let node = &self.nodes[ix as usize];
            let (sx, sy) = screen_of(node.at);
            let width = node.name.chars().count() as f64 * 7.0;
            if try_label(sx, sy, width) {
                node_labels.push(ix);
            }
        }
        let mut cluster_labels: Vec<u32> = Vec::new();
        let cluster_cap = label_budget.saturating_sub(node_labels.len());
        for cix in self.cluster_order.iter() {
            if cluster_labels.len() >= cluster_cap {
                break;
            }
            let cluster = &self.clusters[*cix as usize];
            if cluster.center.x < low.x
                || cluster.center.x > high.x
                || cluster.center.y < low.y
                || cluster.center.y > high.y
            {
                continue;
            }
            let (sx, sy) = screen_of(cluster.center);
            let width = cluster.label.chars().count() as f64 * 7.0;
            if try_label(sx, sy, width) {
                cluster_labels.push(*cix);
            }
        }
        while node_cursor < selected.len()
            && node_cursor < if zoomed_out { 256 } else { 4096 }
            && selected.len() + edges.len() + node_labels.len() + cluster_labels.len() < budget
        {
            let ix = selected[node_cursor];
            node_cursor += 1;
            let node = &self.nodes[ix as usize];
            let (sx, sy) = screen_of(node.at);
            let width = node.name.chars().count() as f64 * 7.0;
            if try_label(sx, sy, width) {
                node_labels.push(ix);
            }
        }
        let taken = selected.len() + edges.len() + node_labels.len() + cluster_labels.len();
        let room = budget.saturating_sub(taken).min(2048usize.saturating_sub(edges.len()));
        edges.extend(inner.take(room));
        Detail { nodes: selected, edges, node_labels, cluster_labels }
    }
}

/// Greedy subsequence match: returns (first matched char index, span).
fn subsequence(pattern: &[char], text: &str) -> Option<(usize, usize)> {
    // Most paths are plain ASCII, where a byte is a character and nothing has to be decoded.
    if text.is_ascii() {
        let (mut next, mut first) = (0usize, None);
        for wanted in pattern {
            let wanted = u8::try_from(*wanted).ok()?;
            next += text.as_bytes()[next..].iter().position(|byte| *byte == wanted)? + 1;
            first = first.or(Some(next - 1));
        }
        return first.map(|first| (first, next - 1 - first));
    }
    subsequence_of_chars(pattern, text)
}

fn subsequence_of_chars(pattern: &[char], text: &str) -> Option<(usize, usize)> {
    let mut need = 0usize;
    let mut first = 0usize;
    let mut last = 0usize;
    for (ix, ch) in text.chars().enumerate() {
        if need < pattern.len() && ch == pattern[need] {
            if need == 0 {
                first = ix;
            }
            last = ix;
            need += 1;
        }
    }
    if need == pattern.len() { Some((first, last - first)) } else { None }
}

/// Reserves a label rectangle on a coarse occupancy grid. The reserved
/// rectangle is the union of the plausible anchors (above, below, centred,
/// to the right), so the drawn label cannot overlap another under any of
/// those conventions. Returns false when it would overlap or leave the
/// screen.
#[allow(clippy::too_many_arguments)]
fn place_label(
    occupied: &mut [bool],
    grid_w: usize,
    grid_h: usize,
    cell_px: f64,
    screen_w: f64,
    screen_h: f64,
    sx: f64,
    sy: f64,
    width: f64,
) -> bool {
    let (x0, x1) = ((sx - width * 0.5).max(0.0), (sx + width).min(screen_w));
    let (y0, y1) = ((sy - 14.0).max(0.0), (sy + 14.0).min(screen_h));
    if x1 <= x0 || y1 <= y0 || width <= 0.0 {
        return false;
    }
    let cx0 = ((x0 / cell_px).floor() as i64).clamp(0, grid_w as i64 - 1) as usize;
    let cx1 = ((x1 / cell_px).floor() as i64).clamp(0, grid_w as i64 - 1) as usize;
    let cy0 = ((y0 / cell_px).floor() as i64).clamp(0, grid_h as i64 - 1) as usize;
    let cy1 = ((y1 / cell_px).floor() as i64).clamp(0, grid_h as i64 - 1) as usize;
    for cy in cy0..=cy1 {
        for cx in cx0..=cx1 {
            if occupied[cy * grid_w + cx] {
                return false;
            }
        }
    }
    for cy in cy0..=cy1 {
        for cx in cx0..=cx1 {
            occupied[cy * grid_w + cx] = true;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_matches_like_any_other_text() {
        let mut rng = Rng::new(2);
        let letters: Vec<char> = "ab/.é ".chars().collect();
        let mut found = 0;
        for _ in 0..20_000 {
            let mut word = |most: u64, letters: &[char]| -> String {
                (0..rng.next_u64() % most).map(|_| letters[rng.next_u64() as usize % letters.len()]).collect()
            };
            let (text, pattern) = (word(12, &letters[..4]), word(4, &letters));
            let pattern: Vec<char> = format!("{pattern}a").chars().collect();
            let known = subsequence(&pattern, &text);
            assert_eq!(known, subsequence_of_chars(&pattern, &text), "{pattern:?} in {text}");
            found += usize::from(known.is_some());
        }
        assert!(found > 1000);
    }

    /// One sweep of the separation as it reads on paper: every disc in every cell and layer it touches.
    fn plain_sweep(positions: &mut [V3], radii: &[f32], three_d: bool, cell: f32) {
        let span = |value: f32, r: f32| cell_of(value - r, cell)..=cell_of(value + r, cell);
        let layers = |pos: V3, r: f32| span(if three_d { pos.z } else { 0.0 }, r);
        let mut grid: HashMap<Key, Vec<usize>> = HashMap::new();
        for (ix, pos) in positions.iter().enumerate() {
            for cx in span(pos.x, radii[ix]) {
                for cy in span(pos.y, radii[ix]) {
                    for cz in layers(*pos, radii[ix]) {
                        grid.entry((cx, cy, cz)).or_default().push(ix);
                    }
                }
            }
        }
        for i in 0..positions.len() {
            let from = positions[i];
            let mut met = vec![false; positions.len()];
            for cx in span(from.x, radii[i]) {
                for cy in span(from.y, radii[i]) {
                    for cz in layers(from, radii[i]) {
                        for &j in grid.get(&(cx, cy, cz)).into_iter().flatten() {
                            if j > i && !std::mem::replace(&mut met[j], true) {
                                push_apart_far(positions, i, j, radii, three_d);
                            }
                        }
                    }
                }
            }
        }
    }

    fn push_apart_far(positions: &mut [V3], i: usize, j: usize, radii: &[f32], three_d: bool) {
        let delta = positions[j] - positions[i];
        let (dist, min_dist) = (delta.length(), radii[i] + radii[j]);
        if dist >= min_dist {
            return;
        }
        let dir = if dist <= f32::EPSILON { pair_dir(i, j, three_d) } else { delta / dist };
        let push = (min_dist - dist) * 0.5 + min_dist * 0.001 + 1e-5;
        positions[i] = positions[i] - dir * push;
        positions[j] += dir * push;
    }

    #[test]
    fn separation_pushes_the_same_pairs_in_the_same_order() {
        for seed in 0..12 {
            let mut rng = Rng::new(seed);
            let three_d = seed % 3 == 2;
            let radii: Vec<f32> =
                (0..90).map(|ix| if ix % 15 == 0 { rng.range(2.0, 5.0) } else { rng.range(0.1, 0.6) }).collect();
            let deep = if three_d { 4.0 } else { 0.0 };
            let mut plain: Vec<V3> =
                radii.iter().map(|_| v3(rng.range(-6.0, 6.0), rng.range(-6.0, 6.0), rng.range(-deep, deep))).collect();
            plain[7] = plain[8];
            let mut fast = plain.clone();
            for _ in 0..4 {
                plain_sweep(&mut plain, &radii, three_d, 0.8);
                separate_clusters(&mut fast, &radii, three_d, 0.8, 1, false);
                assert_eq!(fast, plain, "seed {seed}");
            }
        }
    }

    #[test]
    fn cells_without_floor_are_the_same_cells() {
        let mut rng = Rng::new(4);
        let odd = [0.0, -0.0, 1e30, -1e30, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.34, -0.34];
        for value in (0..100_000).map(|_| rng.range(-900.0, 900.0)).chain(odd) {
            for cell in [0.05, 0.34, 1.0, 7.3] {
                let plain = (value / cell).floor().clamp(-1_000_000.0, 1_000_000.0) as i32;
                assert_eq!(cell_of(value, cell), plain, "{value} in cells of {cell}");
            }
        }
    }
}
