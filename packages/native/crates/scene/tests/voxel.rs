use banyan_scene::camera::Camera;
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Look, Role, Tree, Voxels};
use banyan_scene::{v2, v3};

fn limbs(count: usize, state: Growth) -> Vec<LimbInput> {
    (0..count)
        .map(|ix| LimbInput {
            id: format!("ses_{ix}"),
            parent: (ix > 0).then_some(0),
            born: 0.0,
            ended: (state == Growth::Done).then_some(1.0),
            state,
        })
        .collect()
}

fn leaves(count: usize, limbs: usize) -> Vec<LeafInput> {
    const ROLES: [Role; 7] = [Role::Read, Role::Search, Role::Edit, Role::Shell, Role::Verify, Role::Web, Role::Agent];
    (0..count)
        .map(|ix| LeafInput {
            key: format!("call_{ix}"),
            limb: ix % limbs,
            role: ROLES[ix % ROLES.len()],
            born: 0.0,
            failed: false,
            live: false,
        })
        .collect()
}

fn tree(limb_count: usize, leaf_count: usize, state: Growth) -> Tree {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(limb_count, state), &leaves(leaf_count, limb_count));
    tree
}

fn camera(yaw: f32, pitch: f32) -> Camera {
    let mut camera = Camera::new(v3(0.0, 2.2, 0.0), 80.0);
    camera.viewport = v2(900.0, 700.0);
    camera.yaw.snap(yaw);
    camera.pitch.snap(pitch);
    camera
}

fn still() -> Look {
    Look { wind: 0.0, falling: false, scenery: false, density: 1.0 }
}

#[test]
fn every_tool_call_shows_from_some_angle() {
    let tree = tree(4, 300, Growth::Resting);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let mut seen = std::collections::HashSet::new();
    for yaw in [0.0, std::f32::consts::FRAC_PI_2, std::f32::consts::PI, 3.0 * std::f32::consts::FRAC_PI_2] {
        let frame = voxels.facets(&tree, 60.0, &camera(yaw, 0.25), still());
        for facet in frame.facets {
            if let Some(leaf) = facet.leaf {
                seen.insert(leaf);
            }
        }
    }
    // Tree leaf indices for calls are the ones with keys; there are 300 of them.
    let mut expected = std::collections::HashSet::new();
    for ix in 0..2000u32 {
        if tree.leaf_key(ix).is_some() {
            expected.insert(ix);
        }
    }
    assert_eq!(expected.len(), 300, "test setup: tree should keep 300 calls");
    let missing: Vec<_> = expected.difference(&seen).collect();
    assert!(missing.is_empty(), "calls with no facet from any yaw: {missing:.10?}");
}

#[test]
fn nothing_non_finite_across_angles_and_ages() {
    for state in [Growth::Growing, Growth::Waiting, Growth::Done, Growth::Failed] {
        let tree = tree(5, 120, state);
        let mut voxels = Voxels::default();
        voxels.sync(&tree);
        for step in 0..40 {
            let yaw = step as f32 * 0.3;
            let pitch = step as f32 * 0.03 - 0.4;
            let now = [-1.0, 0.0, 0.2, 0.9, 3.0, 60.0][step % 6];
            for look in [still(), Look::default()] {
                let frame = voxels.facets(&tree, now, &camera(yaw, pitch), look);
                assert!(
                    frame.facets.iter().all(|facet| {
                        facet.corners.iter().all(|c| c.x.is_finite() && c.y.is_finite()) && facet.tone.light.is_finite()
                    }),
                    "non-finite facet at step {step} now {now} state {state:?}"
                );
            }
        }
    }
}

#[test]
fn settled_tree_with_wind_zero_is_still() {
    let tree = tree(5, 80, Growth::Done);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let frame = voxels.facets(&tree, 60.0, &camera(0.3, 0.2), still());
    assert!(!frame.facets.is_empty());
    assert!(!frame.moving);
}

#[test]
fn old_limbs_keep_their_place_when_a_limb_is_added() {
    let cam = camera(0.4, 0.25);
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(4, Growth::Resting), &leaves(40, 4));
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let before: std::collections::HashSet<(u16, [u32; 8])> = {
        let frame = voxels.facets(&tree, 60.0, &cam, still());
        frame.facets.iter().filter(|facet| facet.limb < 4).map(|facet| (facet.limb, corner_bits(facet))).collect()
    };
    tree.sync(&limbs(6, Growth::Resting), &leaves(40, 4));
    voxels.sync(&tree);
    let frame = voxels.facets(&tree, 60.0, &cam, still());
    let after: std::collections::HashSet<(u16, [u32; 8])> =
        frame.facets.iter().filter(|facet| facet.limb < 4).map(|facet| (facet.limb, corner_bits(facet))).collect();
    let kept = before.intersection(&after).count();
    // Overlapping cubes may be taken by the new limb; the rest must not move.
    assert!(kept * 100 >= before.len() * 90, "only {kept} of {} old-limb facets kept their place", before.len());
    // The rebuilt grid must be painter-sorted again, not left in build order.
    let last = frame.facets.last().expect("a facet");
    let hit = frame.hit(centroid(last.corners)).expect("last facet centroid must hit");
    assert_eq!(corner_bits(hit), corner_bits(last));
}

fn corner_bits(facet: &banyan_scene::tree::Facet) -> [u32; 8] {
    let mut bits = [0u32; 8];
    for (ix, corner) in facet.corners.iter().enumerate() {
        bits[ix * 2] = corner.x.to_bits();
        bits[ix * 2 + 1] = corner.y.to_bits();
    }
    bits
}

#[test]
fn hit_returns_the_front_most_face() {
    let tree = tree(4, 60, Growth::Resting);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let frame = voxels.facets(&tree, 60.0, &camera(0.7, 0.3), still());
    assert!(!frame.facets.is_empty());
    let last = frame.facets.last().expect("a facet");
    let at = centroid(last.corners);
    let hit = frame.hit(at).expect("centroid of the last facet must hit");
    assert_eq!(corner_bits(hit), corner_bits(last));
    // A facet earlier in the pile: the hit at its centre can only be it or
    // something drawn later (more front), never something behind it.
    let mid_ix = frame.facets.len() / 2;
    let at = centroid(frame.facets[mid_ix].corners);
    let hit = frame.hit(at).expect("mid facet centre must hit something");
    let hit_ix =
        frame.facets.iter().position(|facet| std::ptr::eq(facet, hit)).expect("hit facet must come from the frame");
    assert!(hit_ix >= mid_ix, "hit returned a facet behind the picked one");
    assert!(frame.hit(v2(-5000.0, -5000.0)).is_none());
}

fn centroid(corners: [banyan_scene::V2; 4]) -> banyan_scene::V2 {
    let mut sum = v2(0.0, 0.0);
    for corner in corners {
        sum += corner;
    }
    sum * 0.25
}

#[test]
fn sap_waiting_and_failed_states_show_on_the_tree() {
    let cam = camera(0.4, 0.25);
    // Sap runs along a growing limb, and is gone when still.
    let growing = tree(3, 30, Growth::Growing);
    let mut voxels = Voxels::default();
    voxels.sync(&growing);
    let frame = voxels.facets(&growing, 3.7, &cam, Look::default());
    assert!(frame.facets.iter().any(|facet| facet.tone.role == Role::Sap));
    let frame = voxels.facets(&growing, 3.7, &cam, still());
    assert!(!frame.facets.iter().any(|facet| facet.tone.role == Role::Sap));

    // Waiting clump tips take the attention colour, slowly alternating.
    let waiting = tree(3, 30, Growth::Waiting);
    voxels.sync(&waiting);
    let frame = voxels.facets(&waiting, 3.7, &cam, Look::default());
    assert!(frame.facets.iter().any(|facet| facet.tone.role == Role::Attention));
    let frame = voxels.facets(&waiting, 3.7, &cam, still());
    assert!(!frame.facets.iter().any(|facet| facet.tone.role == Role::Attention));

    // A failed limb's foliage is darker than the same limb at rest.
    let mean_foliage = |state: Growth| {
        let tree = tree(3, 30, state);
        let mut voxels = Voxels::default();
        voxels.sync(&tree);
        let frame = voxels.facets(&tree, 60.0, &cam, still());
        let lights: Vec<f32> = frame
            .facets
            .iter()
            .filter(|facet| facet.limb == 1 && facet.tone.role == Role::Foliage)
            .map(|facet| facet.tone.light)
            .collect();
        lights.iter().sum::<f32>() / lights.len().max(1) as f32
    };
    assert!(mean_foliage(Growth::Failed) < mean_foliage(Growth::Resting));
}

#[cfg(not(debug_assertions))]
#[test]
fn facets_and_sync_stay_within_budget() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(12, Growth::Growing), &leaves(1200, 12));
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let cam = camera(0.4, 0.25);
    for step in 0..20 {
        std::hint::black_box(voxels.facets(&tree, 30.0 + step as f32 * 0.016, &cam, Look::default()).facets.len());
    }
    let start = std::time::Instant::now();
    for step in 0..200 {
        std::hint::black_box(voxels.facets(&tree, 30.0 + step as f32 * 0.016, &cam, Look::default()).facets.len());
    }
    let facets_ms = start.elapsed().as_secs_f64() * 1000.0 / 200.0;
    println!("{facets_ms:.3} ms per facets call");

    let mut sync_total = std::time::Duration::ZERO;
    for step in 0..20u32 {
        let mut changed = leaves(1200, 12);
        changed[1199].born = step as f32 * 0.01;
        tree.sync(&limbs(12, Growth::Growing), &changed);
        let start = std::time::Instant::now();
        voxels.sync(&tree);
        sync_total += start.elapsed();
        std::hint::black_box(voxels.facets(&tree, 60.0, &cam, still()).facets.len());
    }
    let sync_ms = sync_total.as_secs_f64() * 1000.0 / 20.0;
    println!("{sync_ms:.3} ms per sync after a change");
    assert!(facets_ms < 2.5, "{facets_ms:.2} ms per facets call");
    assert!(sync_ms < 15.0, "{sync_ms:.2} ms per sync");
}
