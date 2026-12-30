//! Times the hot functions of this crate on generated input, at a normal and a very large size.
//!
//! `cargo run --release --locked -p banyan-scene --example timings [filter]`
//!
//! The digest covers the whole output, so two versions that print the same digest drew the same picture.
//!
//! Add --budget budgets/scene.json to fail when a budgeted median is over
//! its limit, or when a budgeted bench did not run.

use banyan_scene::camera::Camera;
use banyan_scene::graph::{EdgeInput, FileInput, Graph};
use banyan_scene::math::Rng;
use banyan_scene::timeline::{LaneInput, MarkInput, MarkKind, Timeline};
use banyan_scene::tree::{Growth, LeafInput, LimbInput, RESTING, Role, Shape, Tree, Voxels};
use banyan_scene::{V2, v2, v3};
use std::cell::RefCell;
use std::env;
use std::fmt::{Debug, Write};
use std::hint::black_box;
use std::process;
use std::time::Instant;

#[path = "../../../budgets/budget.rs"]
mod budget;

struct Digest(u64);

impl Write for Digest {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0 = text.bytes().fold(self.0, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));
        Ok(())
    }
}

fn digest(value: &impl Debug) -> u64 {
    let mut digest = Digest(0xcbf2_9ce4_8422_2325);
    write!(digest, "{value:?}").ok();
    digest.0
}

struct Bench {
    filter: String,
    medians: RefCell<Vec<(String, f64)>>,
}

impl Bench {
    fn wants(&self, group: &str) -> bool {
        self.filter.is_empty() || group.contains(&self.filter) || self.filter.contains(group)
    }

    /// `prepare` is not timed; `run` is, `batch` calls at a time so short ones stay measurable.
    fn time<S, T: Debug>(
        &self,
        name: &str,
        runs: usize,
        batch: usize,
        mut prepare: impl FnMut() -> S,
        mut run: impl FnMut(&mut S) -> T,
    ) {
        if !name.contains(&self.filter) {
            return;
        }
        let mut times: Vec<f64> = (0..runs)
            .map(|_| {
                let mut input = prepare();
                let start = Instant::now();
                for _ in 0..batch {
                    black_box(run(&mut input));
                }
                start.elapsed().as_secs_f64() * 1e6 / batch as f64
            })
            .collect();
        times.sort_by(f64::total_cmp);
        self.medians.borrow_mut().push((name.to_string(), times[runs / 2]));
        let output = digest(&run(&mut prepare()));
        println!("{name:<34} min {:>12.2} us   median {:>12.2} us   {output:016x}", times[0], times[runs / 2]);
    }
}

fn below(rng: &mut Rng, limit: usize) -> usize {
    (rng.next_u64() % limit.max(1) as u64) as usize
}

fn repo(count: usize, seed: u64) -> (Vec<FileInput>, Vec<EdgeInput>) {
    let mut rng = Rng::new(seed);
    let files: Vec<FileInput> = (0..count)
        .map(|ix| {
            let package = (ix / 400) % 80;
            let module = (ix / 24) % 17;
            let folder = match ix % 5 {
                0 => format!("packages/pkg{package}/src"),
                1 | 2 => format!("packages/pkg{package}/src/module{module}"),
                _ => format!("packages/pkg{package}/src/module{module}/parts{}", (ix / 7) % 3),
            };
            FileInput {
                path: format!("{folder}/file{ix}.ts"),
                language: "typescript".into(),
                symbols: below(&mut rng, 40) as u32,
                size: 1000.0,
            }
        })
        .collect();
    let mut edges = Vec::new();
    for from in 0..count {
        for _ in 0..3 + below(&mut rng, 3) {
            let to =
                if rng.unit() < 0.7 { (from + 1 + below(&mut rng, 60)) % count } else { below(&mut rng, count) } as u32;
            let weight = 1.0 + below(&mut rng, 5) as f32;
            edges.push(EdgeInput { from: from as u32, to, weight, kinds: [weight as u32, 0, 0, 0] });
        }
    }
    (files, edges)
}

fn graph(bench: &Bench, size: &str, count: usize) {
    if !bench.wants("graph") {
        return;
    }
    let (files, edges) = repo(count, 7);
    let layouts = if count > 15_000 {
        3
    } else if count > 5000 {
        5
    } else {
        12
    };
    bench.time(
        &format!("graph {size} layout"),
        layouts,
        1,
        || Some((files.clone(), edges.clone())),
        |input| {
            let (files, edges) = input.take()?;
            // The rest of a graph is lookup tables, which print in a random order.
            let graph = Graph::layout(files, edges, 2);
            Some((graph.nodes, graph.clusters, graph.edges))
        },
    );
    let graph = Graph::layout(files.clone(), edges, 2);
    let (low, high) = graph.bounds();
    let (low, high) = (v2(low.x, low.y), v2(high.x, high.y));
    let middle = (low + high) * 0.5;
    let window = |share: f32| {
        let half = (high - low) * 0.5 * share;
        (middle - half, middle + half, 1440.0 / (half.x * 2.0))
    };
    for (name, share) in [("all", 1.0), ("half", 0.5), ("close", 0.12), ("closer", 0.03)] {
        let (low, high, zoom) = window(share);
        bench.time(&format!("graph {size} detail {name}"), 60, 2, || (), |()| graph.detail(low, high, zoom, 2592));
    }
    let (low, high, _) = window(1.0);
    bench.time(&format!("graph {size} detail all nodes"), 40, 2, || (), |()| graph.detail(low, high, 4000.0, 3000));
    let mut rng = Rng::new(3);
    let points: Vec<V2> = (0..200).map(|_| v2(rng.range(low.x, high.x), rng.range(low.y, high.y))).collect();
    for (name, reach) in [("near", 0.3), ("far", 5.0)] {
        bench.time(
            &format!("graph {size} hit x200 {name}"),
            30,
            1,
            || (),
            |()| points.iter().map(|at| graph.hit(*at, reach)).collect::<Vec<_>>(),
        );
    }
    // Panning recomputes detail for the new view, at the half window.
    let (pan_low, pan_high, pan_zoom) = window(0.5);
    bench.time(&format!("graph {size} pan"), 30, 2, || (), |()| graph.detail(pan_low, pan_high, pan_zoom, 2592));
    // Hover is one hit test per mouse move, reported per hit.
    let mut pick = 0usize;
    bench.time(
        &format!("graph {size} hover"),
        30,
        20,
        || (),
        |()| {
            let at = points[pick % points.len()];
            pick += 1;
            graph.hit(at, 2.0)
        },
    );
    for query in ["f", "file12", "pkg3mod", "zzz"] {
        bench.time(&format!("graph {size} search {query}"), 30, 1, || (), |()| graph.search(query, 50));
    }
    let known: Vec<String> =
        (0..200).map(|_| format!("/home/me/repo/{}", files[below(&mut rng, count)].path)).collect();
    let missing: Vec<String> = (0..200).map(|ix| format!("/home/me/repo/docs/note{ix}.md")).collect();
    for (name, paths) in [("known", &known), ("missing", &missing)] {
        bench.time(
            &format!("graph {size} index_of x200 {name}"),
            10,
            1,
            || (),
            |()| paths.iter().map(|path| graph.index_of(path)).collect::<Vec<_>>(),
        );
    }
    bench.time(
        &format!("graph {size} dependents x200"),
        20,
        1,
        || (),
        |()| (0..200).map(|ix| graph.dependents((ix * count / 200) as u32, 3)).collect::<Vec<_>>(),
    );
    bench.time(&format!("graph {size} path_between"), 30, 1, || (), |()| graph.path_between(0, count as u32 / 2));
}

const KINDS: [MarkKind; 14] = [
    MarkKind::Prompt,
    MarkKind::Thinking,
    MarkKind::Writing,
    MarkKind::Read,
    MarkKind::Search,
    MarkKind::Edit,
    MarkKind::Shell,
    MarkKind::Verify,
    MarkKind::Web,
    MarkKind::Agent,
    MarkKind::Permission,
    MarkKind::Compaction,
    MarkKind::Error,
    MarkKind::Finished,
];

fn session(count: usize, lanes: usize) -> (Vec<LaneInput>, Vec<MarkInput>, f64) {
    let mut rng = Rng::new(11);
    let zero = 1_700_000_000_000.0;
    let mut now = zero;
    let marks: Vec<MarkInput> = (0..count)
        .map(|ix| {
            now += f64::from(rng.range(10.0, 900.0));
            if ix % 997 == 996 {
                now += 600_000.0;
            }
            let long = f64::from(rng.range(0.0, 9000.0));
            MarkInput {
                lane: below(&mut rng, lanes) as u32,
                kind: KINDS[below(&mut rng, KINDS.len())],
                start: now,
                end: (ix + 30 < count).then_some(if ix % 9 == 0 { now } else { now + long }),
                label: format!("step {ix}"),
                key: format!("key_{ix}"),
                lines_added: below(&mut rng, 40) as u32,
                lines_removed: below(&mut rng, 20) as u32,
                failed: ix % 41 == 0,
            }
        })
        .collect();
    let lanes = (0..lanes)
        .map(|ix| LaneInput {
            id: format!("ses_{ix}"),
            title: format!("Agent {ix}"),
            parent: (ix > 0).then_some(ix as u32 / 4),
            started: zero + ix as f64 * 2000.0,
            ended: None,
        })
        .collect();
    (lanes, marks, now + 5000.0)
}

fn timeline(bench: &Bench, size: &str, count: usize) {
    if !bench.wants("timeline") {
        return;
    }
    let (lanes, marks, now) = session(count, 40);
    let runs = if count > 5000 { 15 } else { 40 };
    bench.time(
        &format!("timeline {size} build"),
        runs,
        1,
        || Some((lanes.clone(), marks.clone())),
        |input| input.take().map(|(lanes, marks)| Timeline::build(lanes, marks, now)),
    );
    let built = Timeline::build(lanes, marks.clone(), now);
    let fresh = MarkInput { start: now, end: None, key: "new".into(), ..marks[0].clone() };
    bench.time(
        &format!("timeline {size} extend"),
        runs,
        1,
        || (built.clone(), Some(fresh.clone())),
        |(known, fresh)| {
            if let Some(fresh) = fresh.take() {
                known.extend(fresh, now);
            }
            (known.end, known.marks.last().cloned(), known.lanes.clone(), known.scale.clone())
        },
    );
    let last = format!("key_{}", count - 1);
    bench.time(
        &format!("timeline {size} finish"),
        runs,
        1,
        || built.clone(),
        |known| {
            known.finish(&last, now, false);
            (known.end, known.lanes.clone(), known.scale.clone())
        },
    );
    bench.time(
        &format!("timeline {size} tick"),
        runs,
        1,
        || built.clone(),
        |known| {
            known.tick(now + 16.0);
            (known.end, known.lanes.clone(), known.scale.clone())
        },
    );
    for (name, x0, x1) in [("all", 0.0, 1.0), ("tenth", 0.6, 0.7), ("close", 0.6, 0.602)] {
        bench.time(&format!("timeline {size} visible {name}"), 60, 1, || (), |()| built.visible(x0, x1, 1400.0));
        bench.time(&format!("timeline {size} ticks {name}"), 60, 4, || (), |()| built.ticks(x0, x1, 1400.0));
    }
    bench.time(&format!("timeline {size} density 200"), 60, 1, || (), |()| built.density(200));
    let mut rng = Rng::new(5);
    let points: Vec<(f32, u32)> = (0..50).map(|_| (rng.unit(), below(&mut rng, 40) as u32)).collect();
    bench.time(
        &format!("timeline {size} hit x50"),
        30,
        1,
        || (),
        |()| points.iter().map(|(x, lane)| built.hit(*x, *lane, 0.004)).collect::<Vec<_>>(),
    );
    bench.time(
        &format!("timeline {size} snap x50"),
        30,
        1,
        || (),
        |()| points.iter().map(|(x, _)| built.snap(*x, 0.004)).collect::<Vec<_>>(),
    );
    bench.time(
        &format!("timeline {size} at x50"),
        30,
        1,
        || (),
        |()| points.iter().map(|(x, _)| built.at(built.scale.to_time(*x))).collect::<Vec<_>>(),
    );
    // Scrubbing snaps the playhead, reads the moment there, and redraws the window.
    bench.time(
        &format!("timeline {size} scrub"),
        30,
        1,
        || (),
        |()| {
            let at = built.snap(0.5, 0.004);
            let moment = built.at(at);
            let bars = built.visible(0.4, 0.6, 1400.0);
            let ticks = built.ticks(0.4, 0.6, 1400.0);
            (at, moment.active.len(), moment.added, bars.len(), ticks.len())
        },
    );
}

fn grove_input(limbs: usize, leaves: usize) -> (Vec<LimbInput>, Vec<LeafInput>) {
    const ROLES: [Role; 7] = [Role::Read, Role::Search, Role::Edit, Role::Shell, Role::Verify, Role::Web, Role::Agent];
    const STATES: [Growth; 5] = [Growth::Growing, Growth::Growing, Growth::Waiting, Growth::Done, Growth::Failed];
    let known = (0..limbs)
        .map(|ix| LimbInput {
            id: format!("ses_{ix}"),
            parent: (ix > 0).then_some(if ix < 12 { 0 } else { ix / 4 }),
            born: ix as f32,
            ended: (STATES[ix % 5] == Growth::Done).then_some(ix as f32 + 8.0),
            state: STATES[ix % 5],
        })
        .collect();
    let calls = (0..leaves)
        .map(|ix| LeafInput {
            key: format!("call_{ix}"),
            limb: (ix * 7) % limbs,
            role: ROLES[ix % 7],
            born: ix as f32 * 90.0 / leaves as f32,
            failed: ix % 40 == 0,
            live: ix + 5 > leaves,
        })
        .collect();
    (known, calls)
}

fn grove(bench: &Bench, size: &str, limbs: usize, leaves: usize) {
    if !bench.wants("tree") {
        return;
    }
    let (limbs, leaves) = grove_input(limbs, leaves);
    let mut tree = Tree::new(0.0);
    bench.time(
        &format!("tree {size} sync new"),
        60,
        1,
        || Tree::new(0.0),
        |tree| {
            tree.sync(&limbs, &leaves);
            tree.clone()
        },
    );
    tree.sync(&limbs, &leaves);
    let mut camera = Camera::new(v3(0.0, 2.2, 0.0), 80.0);
    camera.viewport = v2(1440.0, 900.0);
    camera.yaw.snap(RESTING.0);
    camera.pitch.snap(RESTING.1);
    let picture = |voxels: &mut Voxels, now: f32, motion: bool| {
        let frame = voxels.facets(&tree, Shape::Banyan, now, &camera, motion, 1.0);
        (frame.moving, frame.facets.to_vec())
    };
    bench.time(&format!("tree {size} sync same"), 60, 1, || tree.clone(), |tree| tree.sync(&limbs, &leaves));
    let mut voxels = Voxels::default();
    voxels.sync(&tree, Shape::Banyan);
    bench.time(
        &format!("tree {size} voxels build"),
        25,
        1,
        || (Voxels::default(), tree.clone()),
        |(voxels, tree)| voxels.sync(tree, Shape::Banyan),
    );
    let mut later = leaves.clone();
    if let Some(leaf) = later.last_mut() {
        leaf.born += 0.5;
    }
    let mut changed = tree.clone();
    changed.sync(&limbs, &later);
    let mut flip = false;
    bench.time(
        &format!("tree {size} voxels one new call"),
        25,
        1,
        || (),
        |()| {
            flip = !flip;
            voxels.sync(if flip { &changed } else { &tree }, Shape::Banyan);
        },
    );
    voxels.sync(&tree, Shape::Banyan);
    bench.time(&format!("tree {size} voxels sync same"), 60, 4, || (), |()| voxels.sync(&tree, Shape::Banyan));
    bench.time(&format!("tree {size} extent"), 60, 4, || (), |()| voxels.extent());
    bench.time(
        &format!("tree {size} facets"),
        80,
        2,
        || (),
        |()| {
            let frame = voxels.facets(&tree, Shape::Banyan, 120.0, &camera, true, 1.0);
            (frame.moving, frame.facets.len())
        },
    );
    bench.time(
        &format!("tree {size} facets still"),
        80,
        2,
        || (),
        |()| {
            let frame = voxels.facets(&tree, Shape::Banyan, 120.0, &camera, false, 1.0);
            (frame.moving, frame.facets.len())
        },
    );
    // Scene prep as the app runs it each frame: sync the tree, build the
    // voxels for it, and take one moving frame of facets.
    bench.time(
        &format!("tree {size} prep"),
        30,
        1,
        || (Tree::new(0.0), Voxels::default()),
        |(tree, voxels)| {
            tree.sync(&limbs, &leaves);
            voxels.sync(tree, Shape::Banyan);
            let frame = voxels.facets(tree, Shape::Banyan, 120.0, &camera, true, 1.0);
            (frame.moving, frame.facets.len())
        },
    );
    voxels.sync(&tree, Shape::Banyan);
    bench.time(
        &format!("tree {size} new call prep"),
        40,
        1,
        || (),
        |()| {
            flip = !flip;
            let tree = if flip { &changed } else { &tree };
            voxels.sync(tree, Shape::Banyan);
            let frame = voxels.facets(tree, Shape::Banyan, 120.0, &camera, true, 1.0);
            (frame.moving, frame.facets.len())
        },
    );
    voxels.sync(&tree, Shape::Banyan);
    for (name, now, motion) in [("moving", 40.3, true), ("still", 120.0, false)] {
        println!(
            "{:<34} {:>58} {:016x}",
            format!("tree {size} picture {name}"),
            "",
            digest(&picture(&mut voxels, now, motion))
        );
    }
    let mut other = Camera::new(v3(0.0, 2.2, 0.0), 80.0);
    other.viewport = v2(1440.0, 900.0);
    other.yaw.snap(3.0);
    let mut turn = false;
    bench.time(
        &format!("tree {size} facets turned round"),
        20,
        2,
        || (),
        |()| {
            turn = !turn;
            voxels.facets(&tree, Shape::Banyan, 120.0, if turn { &other } else { &camera }, true, 1.0).facets.len()
        },
    );
    let mut rng = Rng::new(9);
    let points: Vec<V2> = (0..100).map(|_| v2(rng.range(0.0, 1440.0), rng.range(0.0, 900.0))).collect();
    voxels.facets(&tree, Shape::Banyan, 120.0, &camera, false, 1.0);
    bench.time(
        &format!("tree {size} hit x100"),
        20,
        1,
        || (),
        |()| points.iter().map(|at| voxels.hit(*at).copied()).collect::<Vec<_>>(),
    );
    bench.time(
        &format!("tree {size} tags"),
        60,
        10,
        || (),
        |()| tree.tags(120.0, voxels.drawn(), |ix| voxels.shown(ix), |_| 120.0),
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let (budget_path, positional) = match budget::take_budget(&args) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("{error}");
            process::exit(2);
        }
    };
    let budgets = match &budget_path {
        Some(path) => match budget::load(path) {
            Ok(budgets) => Some(budgets),
            Err(error) => {
                eprintln!("{error}");
                process::exit(2);
            }
        },
        None => None,
    };
    let bench = Bench { filter: positional.first().cloned().unwrap_or_default(), medians: RefCell::new(Vec::new()) };
    graph(&bench, "2k", 2000);
    graph(&bench, "5k", 5000);
    graph(&bench, "10k", 10_000);
    graph(&bench, "30k", 30_000);
    timeline(&bench, "1k", 1000);
    timeline(&bench, "50k", 50_000);
    grove(&bench, "6 limbs", 6, 200);
    grove(&bench, "20 limbs", 20, 4000);
    grove(&bench, "40 limbs", 40, 8000);
    if let Some(budgets) = budgets {
        let medians = bench.medians.borrow();
        if !budgets.check(&medians) {
            process::exit(1);
        }
    }
}
