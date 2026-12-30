use banyan_scene::graph::{ALL_KINDS, EdgeInput, FileInput, Graph, KIND_CALL, KIND_IMPORT};
use banyan_scene::math::{Rng, v2};

fn file(path: &str, symbols: u32) -> FileInput {
    FileInput { path: path.to_string(), language: "rs".to_string(), symbols, size: symbols as f32 }
}

fn edge(from: u32, to: u32, weight: f32) -> EdgeInput {
    EdgeInput { from, to, weight, kinds: [1, 0, 0, 0] }
}

fn kind_edge(from: u32, to: u32, kinds: [u32; 4]) -> EdgeInput {
    let weight = kinds.iter().sum::<u32>() as f32;
    EdgeInput { from, to, weight, kinds }
}

fn repo_180() -> (Vec<FileInput>, Vec<EdgeInput>) {
    let tops = ["apps", "libs", "tools", "docs", "tests", "vendor"];
    let mut files = Vec::new();
    for i in 0..180u32 {
        let top = tops[(i / 30) as usize];
        let sub = (i % 30) / 10;
        files.push(file(&format!("{top}/sub{sub}/file{i:03}.rs"), (i * 7) % 20));
    }
    let mut edges = Vec::new();
    let mut rng = Rng::new(42);
    for _ in 0..420 {
        let a = (rng.unit() * 180.0) as u32;
        let b = if rng.unit() < 0.7 {
            let base = (a / 10) * 10;
            base + (rng.unit() * 10.0) as u32
        } else {
            (rng.unit() * 180.0) as u32
        };
        if a != b {
            edges.push(edge(a, b, 1.0 + rng.unit() * 3.0));
        }
    }
    for i in 0..179u32 {
        edges.push(edge(i, i + 1, 1.0));
    }
    (files, edges)
}

fn assert_finite(graph: &Graph) {
    for node in graph.nodes.iter() {
        assert!(node.at.x.is_finite() && node.at.y.is_finite() && node.at.z.is_finite());
        assert!(node.radius.is_finite());
    }
    for cluster in graph.clusters.iter() {
        assert!(cluster.center.x.is_finite());
        assert!(cluster.center.y.is_finite());
        assert!(cluster.center.z.is_finite());
        assert!(cluster.radius.is_finite());
        assert!(cluster.hue < 8);
    }
    for edge in graph.edges.iter() {
        assert!(edge.weight.is_finite());
    }
}

fn worst_node_ratio(graph: &Graph) -> f32 {
    let mut worst = f32::INFINITY;
    for i in 0..graph.nodes.len() {
        for j in (i + 1)..graph.nodes.len() {
            let a = &graph.nodes[i];
            let b = &graph.nodes[j];
            let ratio = a.at.distance(b.at) / (a.radius + b.radius);
            worst = worst.min(ratio);
        }
    }
    worst
}

fn assert_clusters_disjoint(graph: &Graph) {
    for i in 0..graph.clusters.len() {
        for j in (i + 1)..graph.clusters.len() {
            let a = &graph.clusters[i];
            let b = &graph.clusters[j];
            if a.flat && b.flat {
                // Rectangular districts: separated on at least one axis.
                let apart_x = (a.center.x - b.center.x).abs() >= a.half.x + b.half.x - 1e-3;
                let apart_y = (a.center.y - b.center.y).abs() >= a.half.y + b.half.y - 1e-3;
                assert!(apart_x || apart_y, "districts {} and {} overlap", a.path, b.path);
                continue;
            }
            let dist = a.center.distance(b.center);
            assert!(
                dist >= a.radius + b.radius - 1e-3,
                "clusters {} and {} overlap: dist {dist} radii {} + {}",
                a.path,
                b.path,
                a.radius,
                b.radius
            );
        }
    }
}
#[test]
fn district_merging_packs_a_large_repo_into_readable_blocks() {
    // 2400 files in 400 small folders under twelve top folders.
    let mut files = Vec::new();
    let mut ix = 0u32;
    for top in 0..12 {
        for mid in 0..10 {
            for leaf in 0..4 {
                for i in 0..5 {
                    files.push(file(&format!("top{top}/mid{mid}/leaf{leaf}/f{i}.rs"), 2 + (ix % 9)));
                    ix += 1;
                }
            }
        }
    }
    let total = files.len() as u32;
    let mut edges = Vec::new();
    for i in 0..total - 1 {
        if i % 97 != 0 {
            edges.push(edge(i, i + 1, 1.0));
        }
    }
    let graph = Graph::layout(files, edges, 2);
    assert_finite(&graph);
    assert_eq!(graph.nodes.len(), 2400);
    // Hundreds of folders become a few dozen districts, all rectangular.
    assert!(graph.clusters.len() <= 44, "expected at most 44 districts, got {}", graph.clusters.len());
    assert!(graph.clusters.iter().all(|cluster| cluster.flat), "districts are rectangular");
    assert!(graph.clusters.iter().all(|cluster| !cluster.subs.is_empty()), "folders keep inner plates");
    assert_clusters_disjoint(&graph);
    // Plates stay close to square, and touching districts never share a hue
    // (or a near-identical one: the two greens and the two reds).
    for cluster in &graph.clusters {
        let ratio = (2.0 * cluster.half.x) / (2.0 * cluster.half.y);
        assert!((0.45..2.2).contains(&ratio), "district {} ratio {ratio}", cluster.path);
    }
    for i in 0..graph.clusters.len() {
        for j in (i + 1)..graph.clusters.len() {
            let (a, b) = (&graph.clusters[i], &graph.clusters[j]);
            let touching = (a.center.x - b.center.x).abs() < a.half.x + b.half.x + 1.2
                && (a.center.y - b.center.y).abs() < a.half.y + b.half.y + 1.2;
            if touching {
                let similar = matches!((a.hue.min(b.hue), a.hue.max(b.hue)), (0, 5) | (4, 5) | (4, 7));
                assert!(!(a.hue == b.hue || similar), "neighbours {} and {} share hue {}", a.path, b.path, a.hue);
            }
        }
    }
    // Files inside a district never overlap: rectangles are packed with a gap.
    for node in &graph.nodes {
        let cluster = &graph.clusters[node.cluster as usize];
        assert!(
            node.at.x - node.radius >= cluster.center.x - cluster.half.x - 1e-4
                && node.at.x + node.radius <= cluster.center.x + cluster.half.x + 1e-4
                && node.at.y - node.radius >= cluster.center.y - cluster.half.y - 1e-4
                && node.at.y + node.radius <= cluster.center.y + cluster.half.y + 1e-4,
            "node {} at {:?} r {} escapes its district {} centre {:?} half {:?}",
            node.name,
            node.at,
            node.radius,
            cluster.path,
            cluster.center,
            cluster.half
        );
    }
    let ratio = worst_node_ratio(&graph);
    let mut worst_pair = (0u32, 0u32);
    let mut worst_seen = f32::INFINITY;
    for i in 0..graph.nodes.len() {
        for j in (i + 1)..graph.nodes.len() {
            let (a, b) = (&graph.nodes[i], &graph.nodes[j]);
            let seen = a.at.distance(b.at) / (a.radius + b.radius);
            if seen < worst_seen {
                worst_seen = seen;
                worst_pair = (i as u32, j as u32);
            }
        }
    }
    let (wa, wb) = (&graph.nodes[worst_pair.0 as usize], &graph.nodes[worst_pair.1 as usize]);
    // Drawn blocks are narrower than their layout circles, and a squeezed
    // district packs at 85% pitch, so 0.80 of the circle sum still leaves streets.
    assert!(
        ratio >= 0.80,
        "worst node ratio {ratio}: {:?} in {} half {:?} near {:?} in {} half {:?}",
        wa.path,
        graph.clusters[wa.cluster as usize].path,
        graph.clusters[wa.cluster as usize].half,
        wb.path,
        graph.clusters[wb.cluster as usize].path,
        graph.clusters[wb.cluster as usize].half
    );
    let (lo, hi) = graph.bounds();
    let aspect = (hi.x - lo.x) / (hi.y - lo.y).max(1e-4);
    // The default frame is a square city; the app frames it wider for its window.
    assert!((0.75..1.35).contains(&aspect), "city aspect {aspect}");
}

#[test]
fn deterministic_spacing_and_aspect() {
    let (files, edges) = repo_180();
    let first = Graph::layout(files.clone(), edges.clone(), 2);
    let second = Graph::layout(files, edges, 2);
    assert_eq!(first, second);
    assert_finite(&first);
    assert_eq!(first.nodes.len(), 180);
    let ratio = worst_node_ratio(&first);
    assert!(ratio >= 0.95, "worst node spacing ratio {ratio}");
    assert_clusters_disjoint(&first);
    for node in first.nodes.iter() {
        assert!((0.05..=0.32).contains(&node.radius));
    }
    let (lo, hi) = first.bounds();
    let aspect = (hi.x - lo.x) / (hi.y - lo.y);
    assert!((0.6..=1.8).contains(&aspect), "bounds aspect {aspect} from {lo:?} to {hi:?}");
}

#[test]
fn folders_cluster_and_connected_clusters_sit_closer() {
    let mut files = Vec::new();
    for folder in ["a", "b", "c", "d"] {
        for i in 0..12u32 {
            files.push(file(&format!("{folder}/file{i}.rs"), 5));
        }
    }
    let mut edges = Vec::new();
    for base in [0u32, 12, 24, 36] {
        for i in 0..11u32 {
            edges.push(edge(base + i, base + i + 1, 2.0));
        }
    }
    for i in 0..12u32 {
        edges.push(edge(i, 12 + i, 5.0));
    }
    let graph = Graph::layout(files, edges, 2);
    assert_finite(&graph);
    assert!(worst_node_ratio(&graph) >= 0.95);
    assert_clusters_disjoint(&graph);

    let folder_of = |ix: usize| graph.nodes[ix].path.split('/').next().unwrap_or("");
    let (mut same_sum, mut same_n) = (0.0f32, 0usize);
    let (mut diff_sum, mut diff_n) = (0.0f32, 0usize);
    for i in 0..graph.nodes.len() {
        for j in (i + 1)..graph.nodes.len() {
            let dist = graph.nodes[i].at.distance(graph.nodes[j].at);
            if folder_of(i) == folder_of(j) {
                same_sum += dist;
                same_n += 1;
            } else {
                diff_sum += dist;
                diff_n += 1;
            }
        }
    }
    let same = same_sum / same_n as f32;
    let diff = diff_sum / diff_n as f32;
    assert!(same < diff, "same-folder {same} vs other {diff}");

    let center = |name: &str| {
        graph
            .clusters
            .iter()
            .find(|cluster| cluster.path == name)
            .map(|cluster| cluster.center)
            .unwrap_or_else(|| panic!("cluster {name} missing"))
    };
    let connected = center("a").distance(center("b"));
    let unconnected =
        [center("c").distance(center("d")), center("a").distance(center("c")), center("b").distance(center("d"))];
    let avg_unconnected = unconnected.iter().sum::<f32>() / unconnected.len() as f32;
    assert!(connected < avg_unconnected, "connected clusters {connected} vs unconnected average {avg_unconnected}");
    assert!(connected < unconnected[0], "connected {connected} vs c-d {}", unconnected[0]);
}

#[test]
fn three_dimensional_layout_is_spread_and_disjoint() {
    let mut files = Vec::new();
    for folder in ["a", "b", "c", "d"] {
        for i in 0..12u32 {
            files.push(file(&format!("{folder}/file{i}.rs"), 5));
        }
    }
    let mut edges = Vec::new();
    for i in 0..47u32 {
        edges.push(edge(i, i + 1, 1.0));
    }
    let graph = Graph::layout(files, edges, 3);
    assert_finite(&graph);
    assert!(worst_node_ratio(&graph) >= 0.95);
    assert_clusters_disjoint(&graph);
    let (lo, hi) = graph.bounds();
    assert!(hi.z - lo.z > 0.5, "z spread {}", hi.z - lo.z);
}
fn hand_graph() -> Graph {
    let files = vec![
        file("src/main.rs", 10),
        file("src/lib.rs", 8),
        file("src/util/helpers.rs", 5),
        file("docs/guide.md", 2),
        file("tests/test_main.rs", 6),
        file("src/core.rs", 4),
        file("core/notes.rs", 3),
    ];
    let edges = vec![edge(0, 1, 3.0), edge(0, 2, 2.0), edge(1, 2, 1.0), edge(4, 0, 4.0)];
    Graph::layout(files, edges, 2)
}

#[test]
fn queries_on_a_hand_made_graph() {
    let graph = hand_graph();
    assert_finite(&graph);

    assert_eq!(graph.index_of("src/main.rs"), Some(0));
    assert_eq!(graph.index_of("src\\main.rs"), Some(0));
    assert_eq!(graph.index_of("C:\\proj\\src\\main.rs"), Some(0));
    assert_eq!(graph.index_of("/home/user/proj/src/lib.rs"), Some(1));
    assert_eq!(graph.index_of("D:/x/src/util/helpers.rs"), Some(2));
    assert_eq!(graph.index_of("src/nope.rs"), None);
    assert_eq!(graph.index_of(""), None);

    let mut neighbours: Vec<(u32, bool)> = graph.neighbours(0).collect();
    neighbours.sort();
    assert_eq!(neighbours, vec![(1, false), (2, false), (4, true)]);
    assert_eq!(graph.neighbours(99).count(), 0);

    assert_eq!(graph.dependents(1, 1), vec![(0, 1)]);
    assert_eq!(graph.dependents(2, 2), vec![(0, 1), (1, 1), (4, 2)]);
    assert_eq!(graph.dependents(0, 1), vec![(4, 1)]);
    assert!(graph.dependents(0, 0).is_empty());
    assert!(graph.dependents(99, 3).is_empty());

    assert_eq!(graph.path_between(4, 2), Some(vec![4, 0, 2]));
    assert_eq!(graph.path_between(2, 4), Some(vec![2, 0, 4]));
    assert_eq!(graph.path_between(4, 3), None);
    assert_eq!(graph.path_between(1, 1), Some(vec![1]));
    assert_eq!(graph.path_between(0, 99), None);

    let at = graph.nodes[2].at;
    assert_eq!(graph.hit(v2(at.x, at.y), 0.01), Some(2));
    let near_at = graph.nodes[1].at;
    assert_eq!(graph.hit(v2(near_at.x + 0.05, near_at.y), 0.5), Some(1));
    assert_eq!(graph.hit(v2(10_000.0, 10_000.0), 0.01), None);

    let ranked = graph.search("core", 10);
    assert_eq!(ranked.first(), Some(&5), "name match should win: {ranked:?}");
    assert!(ranked.contains(&6));
    assert_eq!(graph.search("CORE", 1), vec![5]);
    assert_eq!(graph.search("hlpr", 10).first(), Some(&2));
    assert!(graph.search("srcutl", 10).contains(&2));
    assert_eq!(graph.search("core", 1).len(), 1);
    assert!(graph.search("", 10).is_empty());
    assert!(graph.search("core", 0).is_empty());
    assert!(graph.search("zzzz", 10).is_empty());
}

#[test]
fn a_new_file_is_not_mistaken_for_one_with_the_same_name() {
    let files = vec![file("index.ts", 1), file("src/app/main.ts", 1), file("src/util/helpers.ts", 1)];
    let graph = Graph::layout(files, Vec::new(), 2);
    assert_eq!(graph.index_of("packages/new/index.ts"), None);
    assert_eq!(graph.index_of("index.ts"), Some(0));
    assert_eq!(graph.index_of("./index.ts"), Some(0));
    assert_eq!(graph.index_of("/home/me/project/index.ts"), Some(0));
    assert_eq!(graph.index_of("./src/app/main.ts"), Some(1));
    assert_eq!(graph.index_of("project/src/util/helpers.ts"), Some(2));
}

#[test]
fn empty_single_and_degenerate_inputs_do_not_panic() {
    let empty = Graph::layout(Vec::new(), Vec::new(), 2);
    assert!(empty.nodes.is_empty() && empty.clusters.is_empty() && empty.edges.is_empty());
    let (lo, hi) = empty.bounds();
    assert_eq!(lo, hi);
    assert_eq!(empty.hit(v2(0.0, 0.0), 1.0), None);
    assert!(empty.search("x", 5).is_empty());
    assert!(empty.dependents(0, 2).is_empty());
    assert_eq!(empty.path_between(0, 1), None);
    let detail = empty.detail(v2(-1.0, -1.0), v2(1.0, 1.0), 100.0, 10);
    assert_eq!(detail.nodes.len() + detail.edges.len() + detail.node_labels.len() + detail.cluster_labels.len(), 0);

    let one = Graph::layout(vec![file("only.rs", 0)], Vec::new(), 3);
    assert_eq!(one.nodes.len(), 1);
    assert_eq!(one.nodes[0].radius, 0.05);
    assert_finite(&one);

    let mut files = Vec::new();
    for i in 0..30u32 {
        files.push(file(&format!("only/file{i}.rs"), i % 7));
    }
    let one_folder = Graph::layout(files.clone(), Vec::new(), 2);
    assert_eq!(one_folder.clusters.len(), 1);
    assert_eq!(one_folder.clusters[0].members.len(), 30);
    assert!(worst_node_ratio(&one_folder) >= 0.95);
    assert_finite(&one_folder);

    let dup_edges =
        vec![edge(0, 0, 5.0), edge(0, 1, 1.0), edge(0, 1, 2.0), edge(1, 0, 1.0), edge(9, 0, 1.0), edge(0, 1, f32::NAN)];
    let graph = Graph::layout(files[..2].to_vec(), dup_edges, 2);
    assert_eq!(graph.edges.len(), 2);
    assert!(graph.edges.iter().all(|edge| edge.from != edge.to));
    assert!(graph.edges.iter().all(|edge| edge.weight.is_finite()));
    let forward = graph.edges.iter().find(|edge| edge.from == 0 && edge.to == 1).map(|edge| edge.weight).unwrap_or(0.0);
    assert!((forward - 4.0).abs() < 1e-6, "merged weight {forward}");
    assert_eq!(graph.nodes[0].degree_out, 1);
    assert_eq!(graph.nodes[0].degree_in, 1);
    assert_finite(&graph);
}
fn total(detail: &banyan_scene::graph::Detail) -> usize {
    detail.nodes.len() + detail.edges.len() + detail.node_labels.len() + detail.cluster_labels.len()
}

fn assert_labels_do_not_overlap(
    graph: &Graph,
    detail: &banyan_scene::graph::Detail,
    low: banyan_scene::math::V2,
    high: banyan_scene::math::V2,
    ppu: f32,
) {
    let mut rects: Vec<(f32, f32, f32, f32, String)> = Vec::new();
    for ix in detail.node_labels.iter() {
        let node = &graph.nodes[*ix as usize];
        let sx = (node.at.x - low.x) * ppu;
        let sy = (high.y - node.at.y) * ppu;
        rects.push((sx, sy - 14.0, node.name.chars().count() as f32 * 7.0, 14.0, node.name.clone()));
    }
    for ix in detail.cluster_labels.iter() {
        let cluster = &graph.clusters[*ix as usize];
        let sx = (cluster.center.x - low.x) * ppu;
        let sy = (high.y - cluster.center.y) * ppu;
        rects.push((sx, sy - 14.0, cluster.label.chars().count() as f32 * 7.0, 14.0, cluster.label.clone()));
    }
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            let (ax, ay, aw, ah) = (rects[i].0, rects[i].1, rects[i].2, rects[i].3);
            let (bx, by, bw, bh) = (rects[j].0, rects[j].1, rects[j].2, rects[j].3);
            let (an, bn) = (&rects[i].4, &rects[j].4);
            let overlap_w = (ax + aw).min(bx + bw) - ax.max(bx);
            let overlap_h = (ay + ah).min(by + bh) - ay.max(by);
            assert!(overlap_w <= 0.0 || overlap_h <= 0.0, "labels {an} and {bn} overlap by {overlap_w} x {overlap_h}");
        }
    }
}

#[test]
fn detail_respects_budget_and_label_spacing() {
    let (files, edges) = repo_180();
    let graph = Graph::layout(files, edges, 2);
    let (lo3, hi3) = graph.bounds();
    let low = v2(lo3.x, lo3.y);
    let high = v2(hi3.x, hi3.y);

    let zoomed = graph.detail(low, high, 160.0, 120);
    println!(
        "zoomed-in detail: nodes {} edges {} node_labels {} cluster_labels {}",
        zoomed.nodes.len(),
        zoomed.edges.len(),
        zoomed.node_labels.len(),
        zoomed.cluster_labels.len()
    );
    assert!(total(&zoomed) <= 120, "total {}", total(&zoomed));
    assert!(!zoomed.nodes.is_empty());
    assert!(!zoomed.node_labels.is_empty());
    assert!(!zoomed.cluster_labels.is_empty());
    for ix in zoomed.node_labels.iter() {
        assert!(zoomed.nodes.contains(ix));
    }
    let mut chosen = vec![false; graph.nodes.len()];
    for ix in zoomed.nodes.iter() {
        chosen[*ix as usize] = true;
        let node = &graph.nodes[*ix as usize];
        assert!(node.at.x >= low.x - node.radius && node.at.x <= high.x + node.radius);
        assert!(node.at.y >= low.y - node.radius && node.at.y <= high.y + node.radius);
    }
    for eix in zoomed.edges.iter() {
        let edge = &graph.edges[*eix as usize];
        assert!(chosen[edge.from as usize] && chosen[edge.to as usize]);
    }
    assert_labels_do_not_overlap(&graph, &zoomed, low, high, 160.0);

    // Zoomed right out, files are still listed (drawn as flat tiles by the
    // caller), up to half the budget, busiest first. District names come first.
    let out = graph.detail(low, high, 2.0, 80);
    assert!(total(&out) <= 80);
    assert!(!out.nodes.is_empty() && out.nodes.len() <= 40);
    assert!(!out.cluster_labels.is_empty());
    let mut chosen_out = vec![false; graph.nodes.len()];
    for ix in out.nodes.iter() {
        chosen_out[*ix as usize] = true;
    }
    for eix in out.edges.iter() {
        let edge = &graph.edges[*eix as usize];
        assert!(chosen_out[edge.from as usize] && chosen_out[edge.to as usize]);
    }
    let weights: Vec<f32> = out.edges.iter().map(|eix| graph.edges[*eix as usize].weight).collect();
    assert!(weights.windows(2).all(|pair| pair[0] >= pair[1]));
    assert_labels_do_not_overlap(&graph, &out, low, high, 2.0);

    for budget in [0usize, 1, 2, 5, 17] {
        let small = graph.detail(low, high, 160.0, budget);
        assert!(total(&small) <= budget, "budget {budget} total {}", total(&small));
        assert_labels_do_not_overlap(&graph, &small, low, high, 160.0);
    }

    let mid = v2((low.x + high.x) * 0.5, (low.y + high.y) * 0.5);
    let crop_low = v2(mid.x - 1.0, mid.y - 1.0);
    let crop_high = v2(mid.x + 1.0, mid.y + 1.0);
    let cropped = graph.detail(crop_low, crop_high, 200.0, 50);
    assert!(total(&cropped) <= 50);
    for ix in cropped.nodes.iter() {
        let node = &graph.nodes[*ix as usize];
        assert!(node.at.x >= crop_low.x - node.radius && node.at.x <= crop_high.x + node.radius);
        assert!(node.at.y >= crop_low.y - node.radius && node.at.y <= crop_high.y + node.radius);
    }
    assert_labels_do_not_overlap(&graph, &cropped, crop_low, crop_high, 200.0);
}
#[test]
fn single_large_folder_packs_without_overlap() {
    for size in [30u32, 150, 400] {
        let mut files = Vec::new();
        for i in 0..size {
            files.push(file(&format!("only/file{i}.rs"), (i * 11) % 40));
        }
        let mut edges = Vec::new();
        for i in 0..size - 1 {
            edges.push(edge(i, i + 1, 1.0));
        }
        let graph = Graph::layout(files, edges, 2);
        assert_eq!(graph.clusters.len(), 1);
        assert_finite(&graph);
        let ratio = worst_node_ratio(&graph);
        assert!(ratio >= 0.95, "size {size} worst node spacing ratio {ratio}");
    }
    let mut files = Vec::new();
    for i in 0..150u32 {
        files.push(file(&format!("only/file{i}.rs"), (i * 11) % 40));
    }
    let ball = Graph::layout(files, Vec::new(), 3);
    assert_finite(&ball);
    let ratio = worst_node_ratio(&ball);
    assert!(ratio >= 0.95, "3d ball worst node spacing ratio {ratio}");
}

#[test]
fn one_big_folder_among_many_small_ones_is_laid_out_quickly() {
    let big = (0..2500u32).map(|ix| file(&format!("src/f{ix}.ts"), ix % 40));
    let small = (0..1200u32).map(|ix| file(&format!("lib/m{}/f{ix}.ts", ix / 3), 0));
    let started = std::time::Instant::now();
    let graph = Graph::layout(big.chain(small).collect(), Vec::new(), 2);
    let elapsed = started.elapsed();
    assert!(elapsed.as_secs() < 12, "layout took {elapsed:?}");
    assert_finite(&graph);
    assert_clusters_disjoint(&graph);
}

#[cfg(not(debug_assertions))]
#[test]
fn large_graph_layout_and_detail_timing() {
    use std::time::Instant;
    let mut files = Vec::with_capacity(20_000);
    for i in 0..20_000u32 {
        files.push(file(&format!("pkg{}/mod{}/file{i}.rs", i % 40, (i / 40) % 25), (i * 13) % 30));
    }
    let mut edges = Vec::with_capacity(100_000);
    let mut rng = Rng::new(7);
    while edges.len() < 100_000 {
        let a = (rng.unit() * 20_000.0) as u32;
        let jump = 1 + (rng.unit() * 400.0) as u32;
        let b = if rng.unit() < 0.6 { (a + jump) % 20_000 } else { (rng.unit() * 20_000.0) as u32 };
        if a != b {
            edges.push(edge(a, b, 1.0 + rng.unit() * 4.0));
        }
    }
    let started = Instant::now();
    let graph = Graph::layout(files, edges, 2);
    let layout_elapsed = started.elapsed();
    assert_finite(&graph);
    assert!(layout_elapsed.as_secs_f64() < 2.0, "layout took {layout_elapsed:?} for 20k files and 100k edges");
    println!("layout {layout_elapsed:?}");
    let (lo3, hi3) = graph.bounds();
    let low = v2(lo3.x, lo3.y);
    let high = v2(hi3.x, hi3.y);
    let width = (hi3.x - lo3.x).max(1.0);
    let ppu = 1400.0 / width;
    let warm = graph.detail(low, high, ppu, 500);
    println!(
        "bounds {}x{} ppu {ppu:.2} clusters {} detail nodes {} edges {} node_labels {} cluster_labels {}",
        hi3.x - lo3.x,
        hi3.y - lo3.y,
        graph.clusters.len(),
        warm.nodes.len(),
        warm.edges.len(),
        warm.node_labels.len(),
        warm.cluster_labels.len()
    );
    let started = Instant::now();
    let mut total_items = 0usize;
    let mut best = std::time::Duration::MAX;
    for _ in 0..11 {
        let one = Instant::now();
        total_items += total(&graph.detail(low, high, ppu, 500));
        best = best.min(one.elapsed());
    }
    let per_call = started.elapsed() / 11;
    println!("detail average {per_call:?} best {best:?}");
    assert!(total_items > 0);
    assert!(per_call.as_secs_f64() < 0.002, "detail averaged {per_call:?}");
    println!("layout {layout_elapsed:?}, detail per call {per_call:?}");

    // The other extreme: thousands of tiny clusters.
    let mut files = Vec::with_capacity(20_001);
    for i in 0..20_001u32 {
        files.push(file(&format!("f{}/file{i}.rs", i / 3), (i * 7) % 20));
    }
    let mut edges = Vec::with_capacity(100_000);
    let mut rng = Rng::new(11);
    while edges.len() < 100_000 {
        let a = (rng.unit() * 20_001.0) as u32;
        let b = (rng.unit() * 20_001.0) as u32;
        if a != b {
            edges.push(edge(a, b, 1.0 + rng.unit() * 4.0));
        }
    }
    let started = Instant::now();
    let graph = Graph::layout(files, edges, 2);
    let elapsed = started.elapsed();
    println!("many-clusters layout {elapsed:?} clusters {}", graph.clusters.len());
    assert!(elapsed.as_secs_f64() < 2.0, "many-clusters layout took {elapsed:?}");
    assert_finite(&graph);
    assert_clusters_disjoint(&graph);
}

#[test]
#[ignore = "writes an SVG snapshot to the temp folder for eyeballing"]
fn dump_svg_snapshot() {
    let (files, edges) = repo_180();
    let graph = Graph::layout(files, edges, 2);
    let (lo, hi) = graph.bounds();
    let width = (hi.x - lo.x).max(0.001);
    let height = (hi.y - lo.y).max(0.001);
    let scale = (860.0 / width).min(560.0 / height);
    let map_x = |x: f32| 20.0 + (x - lo.x) * scale;
    let map_y = |y: f32| 20.0 + (hi.y - y) * scale;
    let colours = ["#e6194b", "#3cb44a", "#4363d8", "#f58231", "#911eb4", "#42d4f4", "#f032e6", "#bfef45"];
    let mut svg = String::new();
    svg.push_str("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"900\" height=\"620\" viewBox=\"0 0 900 620\">\n");
    svg.push_str("<rect width=\"900\" height=\"620\" fill=\"#101318\"/>\n");
    for cluster in graph.clusters.iter() {
        svg.push_str(&format!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{:.1}\" fill=\"none\" stroke=\"{}\" stroke-opacity=\"0.55\"/>\n",
            map_x(cluster.center.x),
            map_y(cluster.center.y),
            (cluster.radius * scale).max(2.0),
            colours[(cluster.hue % 8) as usize]
        ));
    }
    for edge in graph.edges.iter() {
        let a = graph.nodes[edge.from as usize].at;
        let b = graph.nodes[edge.to as usize].at;
        let opacity = (edge.weight / 5.0).clamp(0.08, 0.7);
        svg.push_str(&format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#8a94a6\" stroke-opacity=\"{opacity:.2}\"/>\n",
            map_x(a.x),
            map_y(a.y),
            map_x(b.x),
            map_y(b.y)
        ));
    }
    for node in graph.nodes.iter() {
        let cluster = &graph.clusters[node.cluster as usize];
        svg.push_str(&format!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{:.1}\" fill=\"{}\"/>\n",
            map_x(node.at.x),
            map_y(node.at.y),
            (node.radius * scale).max(1.5),
            colours[(cluster.hue % 8) as usize]
        ));
    }
    for cluster in graph.clusters.iter() {
        svg.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"#d7dde8\" font-size=\"11\" font-family=\"sans-serif\">{}</text>\n",
            map_x(cluster.center.x),
            map_y(cluster.center.y) - 4.0,
            cluster.label
        ));
    }
    svg.push_str("</svg>\n");
    let path = std::env::temp_dir().join("banyan-graph-180.svg");
    std::fs::write(&path, svg).expect("write svg snapshot");
    assert!(std::fs::metadata(&path).expect("svg metadata").len() > 0);
    println!("svg written to {}", path.display());
}

fn random_repo(rng: &mut Rng, count: usize) -> (Vec<FileInput>, Vec<EdgeInput>) {
    let mut pick = |limit: usize| (rng.next_u64() % limit.max(1) as u64) as usize;
    let files = (0..count)
        .map(|ix| {
            let folder = ["", "src/", "src/core/", "src/core/io/", "lib/", "lib/ui/parts/", "a/b/c/d/e/"][pick(7)];
            file(&format!("{folder}f{ix}.rs"), pick(50) as u32)
        })
        .collect();
    let edges = (0..count * 4).map(|_| edge(pick(count) as u32, pick(count) as u32, pick(4) as f32)).collect();
    (files, edges)
}

#[test]
fn detail_and_hit_match_a_plain_search_of_everything() {
    for seed in 0..12 {
        let mut rng = Rng::new(seed);
        let (files, edges) = random_repo(&mut rng, 40 + seed as usize * 60);
        let graph = Graph::layout(files, edges, 2);
        let (low, high) = graph.bounds();
        let busier = |a: &u32, b: &u32| {
            let key = |ix: u32| {
                let node = &graph.nodes[ix as usize];
                (node.degree_in + node.degree_out, node.radius)
            };
            key(*b).partial_cmp(&key(*a)).expect("no NaN").then(a.cmp(b))
        };
        for _ in 0..30 {
            let mut corner = || v2(rng.range(low.x - 1.0, high.x + 1.0), rng.range(low.y - 1.0, high.y + 1.0));
            let (a, b) = (corner(), corner());
            let budget = 1 + (rng.unit() * 900.0) as usize;
            let detail = graph.detail(a, b, 900.0, budget);
            let mut shown: Vec<u32> = (0..graph.nodes.len() as u32)
                .filter(|ix| {
                    let node = &graph.nodes[*ix as usize];
                    let inside = |at: f32, a: f32, b: f32| at >= a.min(b) - node.radius && at <= a.max(b) + node.radius;
                    inside(node.at.x, a.x, b.x) && inside(node.at.y, a.y, b.y)
                })
                .collect();
            shown.sort_by(busier);
            shown.truncate((budget / 2).max(1));
            assert_eq!(detail.nodes, shown, "seed {seed}");
            let mut inner: Vec<u32> = (0..graph.edges.len() as u32)
                .filter(|ix| {
                    let edge = graph.edges[*ix as usize];
                    shown.contains(&edge.from) && shown.contains(&edge.to)
                })
                .collect();
            inner.sort_by(|a, b| {
                graph.edges[*b as usize].weight.total_cmp(&graph.edges[*a as usize].weight).then(a.cmp(b))
            });
            assert!(inner.starts_with(&detail.edges), "seed {seed}: the heaviest edges come first");
            assert!(total(&detail) <= budget);
            assert!(detail.edges.len() == inner.len() || total(&detail) == budget, "seed {seed}: room was left");

            let reach = rng.range(0.0, 3.0);
            let away = |ix: &u32| {
                let at = graph.nodes[*ix as usize].at;
                (at.x - a.x) * (at.x - a.x) + (at.y - a.y) * (at.y - a.y)
            };
            let nearest = (0..graph.nodes.len() as u32)
                .filter(|ix| away(ix) <= reach * reach)
                .min_by(|a, b| away(a).total_cmp(&away(b)).then(a.cmp(b)));
            assert_eq!(graph.hit(a, reach), nearest, "seed {seed} at {a:?} within {reach}");
        }
    }
}

/// What `index_of` promises, read literally: the longest known end of the path, then the same without
/// regard to case, then the shortest known path that ends with all of it.
fn plain_index_of(paths: &[String], query: &str) -> Option<u32> {
    let tidy = |path: &str| path.replace('\\', "/").trim_end_matches('/').to_owned();
    let query = tidy(query).trim_start_matches("./").to_owned();
    if query.is_empty() {
        return None;
    }
    let whole = !query.starts_with('/') && !query.starts_with("D:") && query.contains('/');
    let find = |query: &str, known: &[String]| {
        let ends = (0..query.len()).filter(|at| {
            let start = *at == 0 || query[*at..].starts_with('/') || query[..*at].ends_with('/');
            start && !(whole && !query[*at..].trim_start_matches('/').contains('/'))
        });
        ends.filter_map(|at| known.iter().position(|path| *path == query[at..])).next()
    };
    let known: Vec<String> = paths.iter().map(|path| tidy(path)).collect();
    let lower: Vec<String> = known.iter().map(|path| path.to_lowercase()).collect();
    let small = query.to_lowercase();
    let longer = || {
        let ends = lower.iter().enumerate().filter(|(_, path)| path.ends_with(&format!("/{small}")));
        ends.min_by_key(|(ix, path)| (path.len(), *ix)).map(|(ix, _)| ix)
    };
    find(&query, &known).or_else(|| find(&small, &lower)).or_else(longer).map(|ix| ix as u32)
}

#[test]
fn paths_are_found_as_a_plain_search_finds_them() {
    const PARTS: [&str; 7] = ["src", "Lib", "core", "a", "Main.rs", "main.rs", "index.ts"];
    let mut found = 0;
    for seed in 0..40 {
        let mut rng = Rng::new(seed);
        let mut path = |most: usize| -> Vec<&str> {
            (0..1 + rng.next_u64() as usize % most).map(|_| PARTS[rng.next_u64() as usize % PARTS.len()]).collect()
        };
        let paths: Vec<String> = (0..40).map(|_| path(5).join("/")).collect();
        let graph = Graph::layout(paths.iter().map(|path| file(path, 1)).collect(), Vec::new(), 2);
        for path in &paths {
            let ix = graph.index_of(path).expect("a known path") as usize;
            assert_eq!(paths[ix], *path);
        }
        for ix in 0..200 {
            let parts = path(6);
            let query = match ix % 5 {
                0 => format!("/home/me/{}", parts.join("/")),
                1 => format!("D:\\work\\{}", parts.join("\\")),
                2 => parts.join("/").to_uppercase(),
                3 => format!("./{}/", parts.join("/")),
                _ => parts.join("/"),
            };
            let known = graph.index_of(&query);
            assert_eq!(known, plain_index_of(&paths, &query), "seed {seed}: {query}");
            found += usize::from(known.is_some());
        }
    }
    assert!(found > 1000, "only {found} queries found a file");
}

#[test]
fn odd_repositories_still_give_a_sound_map() {
    let paths = [
        "",
        "/",
        "//",
        "a",
        "a",
        "./b.rs",
        "x/b.rs",
        "x//y///z.rs",
        "\\win\\file.rs",
        "C:\\repo\\src\\a.rs",
        "dir/",
        "ünï/Straße.rs",
        " / ",
        "../up/one.rs",
        "x/b.rs",
    ];
    for seed in 0..20 {
        let mut rng = Rng::new(seed);
        let mut pick = |limit: usize| (rng.next_u64() % limit as u64) as usize;
        let mut files: Vec<FileInput> = (0..5 + pick(200)).map(|_| file(paths[pick(paths.len())], 0)).collect();
        files.iter_mut().for_each(|file| {
            file.symbols = [0, 1, 40, u32::MAX][pick(4)];
            file.size = [0.0, -1.0, f32::NAN, f32::INFINITY][pick(4)];
        });
        let count = files.len();
        // Reaches past the last file, meets itself, repeats and runs in circles.
        let edges: Vec<EdgeInput> = (0..count * 3)
            .map(|_| {
                let weight = [1.0, 0.0, -5.0, f32::NAN, f32::INFINITY, f32::MAX][pick(6)];
                edge(pick(count + 2) as u32, pick(count.min(6)) as u32, weight)
            })
            .collect();
        for dimensions in [2, 3] {
            let graph = Graph::layout(files.clone(), edges.clone(), dimensions);
            assert_finite(&graph);
            assert_clusters_disjoint(&graph);
            assert!(worst_node_ratio(&graph) >= 0.95, "seed {seed}: {}", worst_node_ratio(&graph));
            let mut members: Vec<u32> = graph.clusters.iter().flat_map(|cluster| cluster.members.clone()).collect();
            members.sort_unstable();
            assert_eq!(members, (0..count as u32).collect::<Vec<_>>());
            assert!(graph.edges.iter().all(|edge| edge.from != edge.to && (edge.from.max(edge.to) as usize) < count));
            let again = Graph::layout(files.clone(), edges.clone(), dimensions);
            assert_eq!((&graph.nodes, &graph.clusters, &graph.edges), (&again.nodes, &again.clusters, &again.edges));

            let plain = |path: &str| path.replace('\\', "/").trim_end_matches('/').trim_start_matches("./").to_owned();
            for path in paths.iter().filter(|path| files.iter().any(|file| file.path == **path)) {
                let known = graph.index_of(path).map(|ix| plain(&files[ix as usize].path));
                assert_eq!(known.unwrap_or_default(), plain(path), "seed {seed}");
            }
            for ix in 0..count as u32 {
                let near = graph.dependents(ix, 255);
                assert!(near.is_sorted_by_key(|(node, hops)| (*hops, *node)));
                assert!(near.iter().all(|(node, hops)| *node != ix && *hops > 0));
                for (node, hops) in near.iter().take(5) {
                    let path = graph.path_between(ix, *node).expect("a dependent is connected");
                    assert!(path.len() <= *hops as usize + 1 && path[0] == ix && path.last() == Some(node));
                }
            }
            assert_eq!(graph.hit(v2(f32::NAN, 0.0), 1.0), None);
            assert_eq!(graph.hit(v2(f32::NAN, 0.0), f32::INFINITY), None);
            assert!(graph.hit(v2(0.0, 0.0), f32::INFINITY).is_some());
        }
    }
}

#[test]
fn a_path_written_from_here_is_not_mistaken_for_a_deeper_one() {
    let graph = Graph::layout(vec![file("x/src/a.rs", 1), file("./src/a.rs", 1)], Vec::new(), 2);
    assert_eq!(graph.index_of("./src/a.rs"), Some(1));
    assert_eq!(graph.index_of("src/a.rs"), Some(1));
    assert_eq!(graph.index_of("SRC/a.rs"), Some(1));
    assert_eq!(graph.index_of("/repo/x/src/a.rs"), Some(0));
}

#[test]
fn switching_a_kind_off_removes_only_links_that_have_no_other_kind_on() {
    // 2 -> 1 is import only, 3 -> 1 is a call only, 4 -> 1 has both, 5 -> 1 is a test only.
    let files: Vec<FileInput> = (0..6).map(|ix| file(&format!("src/f{ix}.rs"), 1)).collect();
    let edges = vec![
        kind_edge(2, 1, [3, 0, 0, 0]),
        kind_edge(3, 1, [0, 2, 0, 0]),
        kind_edge(4, 1, [1, 1, 0, 0]),
        kind_edge(5, 1, [0, 0, 4, 0]),
        kind_edge(3, 2, [0, 0, 0, 1]),
    ];
    let graph = Graph::layout(files, edges, 2);
    assert_eq!(graph.kind_totals, [4, 3, 4, 1]);
    let pairs = |mask: u8| {
        let mut pairs: Vec<(u32, u32)> = graph.edges_for(mask).iter().map(|edge| (edge.from, edge.to)).collect();
        pairs.sort_unstable();
        pairs
    };
    assert_eq!(pairs(ALL_KINDS), [(2, 1), (3, 1), (3, 2), (4, 1), (5, 1)]);
    // With imports off, the mixed pair stays through its call.
    assert_eq!(pairs(KIND_CALL), [(3, 1), (4, 1)]);
    assert_eq!(pairs(KIND_IMPORT), [(2, 1), (4, 1)]);
    assert_eq!(pairs(0), []);
    assert_eq!(graph.dependents_for(1, 3, KIND_CALL), [(3, 1), (4, 1)]);
    assert_eq!(graph.path_between_for(3, 1, KIND_CALL), Some(vec![3, 1]));
    assert_eq!(graph.path_between_for(2, 1, KIND_CALL), None);
    assert_eq!(graph.path_between_for(2, 3, KIND_CALL), None);
    // Heights and positions come from every link, whatever the mask.
    let only_imports = Graph::layout(
        (0..6).map(|ix| file(&format!("src/f{ix}.rs"), 1)).collect(),
        vec![kind_edge(2, 1, [1, 0, 0, 0])],
        2,
    );
    assert_eq!(graph.nodes[1].degree_in, 4);
    assert_eq!(only_imports.nodes[1].degree_in, 1);
}

#[test]
fn the_kind_split_never_moves_any_file() {
    // The same pairs with the same weights, split by kind two ways: the layout reads pairs and
    // weights only, so every file keeps its place, size and incoming count either way.
    let files: Vec<FileInput> = (0..6).map(|ix| file(&format!("src/f{ix}.rs"), 1)).collect();
    let imports = Graph::layout(
        files.clone(),
        vec![kind_edge(2, 1, [3, 0, 0, 0]), kind_edge(3, 1, [2, 0, 0, 0]), kind_edge(4, 1, [1, 0, 0, 0])],
        2,
    );
    let calls = Graph::layout(
        files,
        vec![kind_edge(2, 1, [0, 3, 0, 0]), kind_edge(3, 1, [0, 2, 0, 0]), kind_edge(4, 1, [0, 1, 0, 0])],
        2,
    );
    assert_eq!(imports.nodes, calls.nodes);
    assert_eq!(imports.clusters, calls.clusters);
    // Asking under a mask does not move them either.
    let placed = imports.nodes.clone();
    for mask in [0, KIND_IMPORT, KIND_CALL, ALL_KINDS] {
        let _ = imports.edges_for(mask);
        let _ = imports.dependents_for(1, 3, mask);
        let _ = imports.path_between_for(2, 1, mask);
        assert_eq!(imports.nodes, placed, "mask {mask}");
    }
}

#[test]
fn a_short_list_of_hits_is_the_start_of_the_long_one() {
    let mut rng = Rng::new(8);
    let (files, edges) = random_repo(&mut rng, 600);
    let graph = Graph::layout(files, edges, 2);
    for query in ["f", "f1", "src", "ui9", "CORE", "zz", "é"] {
        let all = graph.search(query, usize::MAX);
        for limit in [1, 2, 50, all.len(), all.len() + 1] {
            assert_eq!(graph.search(query, limit), all[..limit.min(all.len())], "{query} {limit}");
        }
    }
}
