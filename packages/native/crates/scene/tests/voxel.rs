use banyan_scene::camera::Camera;
use banyan_scene::math::Rng;
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Role, Tree, Voxels};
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

#[test]
fn every_tool_call_shows_from_some_angle() {
    let tree = tree(4, 300, Growth::Resting);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let mut seen = std::collections::HashSet::new();
    for yaw in [0.0, std::f32::consts::FRAC_PI_2, std::f32::consts::PI, 3.0 * std::f32::consts::FRAC_PI_2] {
        let frame = voxels.facets(&tree, 60.0, &camera(yaw, 0.25), false);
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
            for motion in [false, true] {
                let frame = voxels.facets(&tree, now, &camera(yaw, pitch), motion);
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
fn a_growing_limb_that_has_grown_is_still() {
    let tree = tree(5, 80, Growth::Growing);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let frame = voxels.facets(&tree, 60.0, &camera(0.3, 0.2), true);
    assert!(!frame.moving);
}

#[test]
fn settled_tree_with_wind_zero_is_still() {
    let tree = tree(5, 80, Growth::Done);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let frame = voxels.facets(&tree, 60.0, &camera(0.3, 0.2), false);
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
        let frame = voxels.facets(&tree, 60.0, &cam, false);
        frame.facets.iter().filter(|facet| facet.limb < 4).map(|facet| (facet.limb, corner_bits(facet))).collect()
    };
    tree.sync(&limbs(6, Growth::Resting), &leaves(40, 4));
    voxels.sync(&tree);
    let frame = voxels.facets(&tree, 60.0, &cam, false);
    let after: std::collections::HashSet<(u16, [u32; 8])> =
        frame.facets.iter().filter(|facet| facet.limb < 4).map(|facet| (facet.limb, corner_bits(facet))).collect();
    let kept = before.intersection(&after).count();
    // Overlapping cubes may be taken by the new limb; the rest must not move.
    assert!(kept * 100 >= before.len() * 90, "only {kept} of {} old-limb facets kept their place", before.len());
    // The rebuilt grid must be painter-sorted again, not left in build order.
    let last = frame.facets.last().expect("a facet");
    let last = *last;
    let hit = voxels.hit(centroid(last.corners)).expect("last facet centroid must hit");
    assert_eq!(corner_bits(hit), corner_bits(&last));
}

#[test]
fn a_tree_that_changed_looks_like_one_built_anew() {
    let mut tree = Tree::new(0.0);
    let mut kept = Voxels::default();
    let done = || limbs(12, Growth::Done);
    let steps = [
        (limbs(8, Growth::Growing), leaves(40, 8)),
        (limbs(8, Growth::Growing), leaves(90, 8)),
        (limbs(8, Growth::Waiting), leaves(60, 8)),
        (limbs(12, Growth::Growing), leaves(60, 8)),
        (done(), leaves(400, 12)),
        (Vec::new(), Vec::new()),
        (done(), leaves(400, 12)),
    ];
    for (step, (limbs, leaves)) in steps.iter().enumerate() {
        tree.sync(limbs, leaves);
        let faces = |voxels: &mut Voxels| {
            let frame = voxels.facets(&tree, 60.0, &camera(0.4, 0.25), true);
            frame.facets.iter().map(|facet| (corner_bits(facet), facet.tone, facet.leaf)).collect::<Vec<_>>()
        };
        assert!(faces(&mut kept) == faces(&mut Voxels::default()), "step {step}");
    }
}

#[test]
fn a_grid_that_followed_every_change_matches_a_fresh_one() {
    for seed in 0..5 {
        let mut rng = Rng::new(seed);
        let mut pick = |limit: usize| (rng.next_u64() % limit as u64) as usize;
        let (mut known, mut calls) = (limbs(3, Growth::Growing), leaves(40, 3));
        let mut tree = Tree::new(0.0);
        let mut voxels = Voxels::default();
        let mut next = calls.len();
        for step in 0..40 {
            match pick(8) {
                0 if known.len() < 14 => {
                    let mut fresh = limbs(known.len() + 1, Growth::Growing).pop().expect("a limb");
                    fresh.parent = Some(pick(known.len()));
                    fresh.born = step as f32;
                    known.push(fresh);
                }
                1 => {
                    let limb = pick(known.len());
                    known[limb].state = [Growth::Done, Growth::Failed, Growth::Waiting, Growth::Growing][pick(4)];
                    known[limb].ended = (pick(2) == 0).then_some(step as f32);
                }
                2 if !calls.is_empty() => {
                    let call = pick(calls.len());
                    calls[call].failed ^= true;
                }
                3 if !calls.is_empty() => {
                    let call = pick(calls.len());
                    calls[call].live ^= true;
                }
                4 => calls.truncate(calls.len() - pick(5).min(calls.len())),
                5 => drop(calls.drain(..pick(3).min(calls.len()))),
                _ => {
                    for _ in 0..=pick(6) {
                        let mut fresh = leaves(1, 1).remove(0);
                        // One in thirteen names a limb that is not there.
                        fresh.limb = pick(known.len() * 13 / 12 + 1);
                        fresh.key = format!("call_{next}");
                        fresh.born = step as f32;
                        next += 1;
                        calls.push(fresh);
                    }
                }
            }
            tree.sync(&known, &calls);
            let view = camera(pick(7) as f32, 0.2);
            let mut fresh = Voxels::default();
            for (now, motion) in [(step as f32 + 0.3, true), (90.0, false)] {
                let faces = |voxels: &mut Voxels| -> Vec<_> {
                    let frame = voxels.facets(&tree, now, &view, motion);
                    frame.facets.iter().map(|face| (corner_bits(face), face.tone, face.limb, face.leaf)).collect()
                };
                assert!(faces(&mut voxels) == faces(&mut fresh), "seed {seed} step {step} motion {motion}");
            }
            assert_eq!(voxels.extent(), fresh.extent());
        }
    }
}

#[test]
fn a_limb_that_finds_its_parent_moves_its_cubes() {
    let input = |parent: Option<usize>| {
        let mut known = limbs(3, Growth::Resting);
        known[2].parent = parent;
        known
    };
    let mut tree = Tree::new(0.0);
    let mut voxels = Voxels::default();
    tree.sync(&input(None), &[]);
    voxels.sync(&tree);
    tree.sync(&input(Some(1)), &[]);
    let corners = |voxels: &mut Voxels| -> Vec<[u32; 8]> {
        voxels.facets(&tree, 20.0, &camera(0.0, 0.0), false).facets.iter().map(corner_bits).collect()
    };
    let (updated, fresh) = (corners(&mut voxels), corners(&mut Voxels::default()));
    assert!(updated == fresh, "the picture still shows the limb where it was before its parent was known");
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
    voxels.facets(&tree, 60.0, &camera(0.7, 0.3), false);
    let facets = voxels.drawn();
    for ix in [facets.len() - 1, facets.len() / 2] {
        let hit = voxels.hit(centroid(facets[ix].corners)).expect("the middle of a face must hit something");
        let found = facets.iter().position(|facet| std::ptr::eq(facet, hit)).unwrap();
        assert!(found >= ix, "hit returned a face behind the picked one");
    }
    assert!(voxels.hit(v2(-5000.0, -5000.0)).is_none());
}

#[test]
fn the_extent_holds_the_tree_however_it_turns() {
    let tree = tree(6, 60, Growth::Resting);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let (reach, low, high) = voxels.extent();
    assert!(low < 0.0 && high > 3.0 && reach > 2.0, "{reach} {low} {high}");
    for step in 0..12 {
        let camera = camera(step as f32 * 0.5, 0.0);
        let most = reach * camera.zoom.value;
        let frame = voxels.facets(&tree, 60.0, &camera, false);
        assert!(frame.facets.iter().flat_map(|facet| facet.corners).all(|corner| (corner.x - 450.0).abs() <= most));
    }
}

#[test]
fn looking_back_before_the_session_was_opened_shows_the_tree() {
    let mut tree = Tree::new(0.0);
    let old: Vec<_> = limbs(3, Growth::Growing).into_iter().map(|limb| LimbInput { born: -900.0, ..limb }).collect();
    tree.sync(&old, &[]);
    let mut voxels = Voxels::default();
    let frame = voxels.facets(&tree, -300.0, &camera(0.0, 0.2), true);
    assert!(frame.facets.iter().any(|facet| facet.tone.role == Role::Foliage));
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
    let frame = voxels.facets(&growing, 3.7, &cam, true);
    assert!(frame.facets.iter().any(|facet| facet.tone.role == Role::Sap));
    let frame = voxels.facets(&growing, 3.7, &cam, false);
    assert!(!frame.facets.iter().any(|facet| facet.tone.role == Role::Sap));

    // Waiting clump tips take the attention colour, slowly alternating.
    let waiting = tree(3, 30, Growth::Waiting);
    voxels.sync(&waiting);
    let frame = voxels.facets(&waiting, 3.7, &cam, true);
    assert!(frame.facets.iter().any(|facet| facet.tone.role == Role::Attention));
    let frame = voxels.facets(&waiting, 3.7, &cam, false);
    assert!(!frame.facets.iter().any(|facet| facet.tone.role == Role::Attention));

    // A failed limb's foliage is darker than the same limb at rest.
    let mean_foliage = |state: Growth| {
        let tree = tree(3, 30, state);
        let mut voxels = Voxels::default();
        voxels.sync(&tree);
        let frame = voxels.facets(&tree, 60.0, &cam, false);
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
        std::hint::black_box(voxels.facets(&tree, 30.0 + step as f32 * 0.016, &cam, true).facets.len());
    }
    let start = std::time::Instant::now();
    for step in 0..200 {
        std::hint::black_box(voxels.facets(&tree, 30.0 + step as f32 * 0.016, &cam, true).facets.len());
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
        std::hint::black_box(voxels.facets(&tree, 60.0, &cam, false).facets.len());
    }
    let sync_ms = sync_total.as_secs_f64() * 1000.0 / 20.0;
    println!("{sync_ms:.3} ms per sync after a change");
    assert!(facets_ms < 2.5, "{facets_ms:.2} ms per facets call");
    assert!(sync_ms < 15.0, "{sync_ms:.2} ms per sync");
}

#[test]
fn odd_sessions_still_give_a_sound_tree() {
    const TIMES: [f32; 7] = [0.0, 3.0, -4.0, 1e9, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    const STATES: [Growth; 5] = [Growth::Growing, Growth::Waiting, Growth::Resting, Growth::Done, Growth::Failed];
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        let mut pick = |limit: usize| (rng.next_u64() % limit as u64) as usize;
        let known: Vec<LimbInput> = (0..pick(9))
            .map(|ix| LimbInput {
                id: ["", "same", "ses_1", "ses_2"][pick(4)].into(),
                // Itself, a later one or none at all.
                parent: (pick(4) != 0).then(|| [ix, pick(12), usize::MAX][pick(3)]),
                born: TIMES[pick(7)],
                ended: (pick(2) == 0).then(|| TIMES[pick(7)]),
                state: STATES[pick(5)],
            })
            .collect();
        let mut calls = leaves(pick(60), 10);
        for call in &mut calls {
            call.born = TIMES[pick(7)];
            call.key.truncate(5 + pick(2));
        }
        let mut tree = Tree::new(TIMES[pick(7)]);
        tree.sync(&known, &calls);
        let mut voxels = Voxels::default();
        for now in TIMES {
            for motion in [true, false] {
                let view = camera(TIMES[pick(7)], TIMES[pick(3)]);
                for face in voxels.facets(&tree, now, &view, motion).facets {
                    assert!(face.corners.iter().all(|at| at.x.is_finite() && at.y.is_finite()), "seed {seed}");
                    assert!(face.tone.light.is_finite() && face.tone.haze.is_finite(), "seed {seed} at {now}");
                    assert!(face.leaf.is_none_or(|leaf| tree.leaf_key(leaf).is_some()));
                }
                voxels.hit(v2(f32::NAN, 3.0));
                for tag in tree.tags(now, &view) {
                    assert!(tag.anchor.x.is_finite() && tag.anchor.y.is_finite(), "seed {seed}: a label at {tag:?}");
                    assert!(tag.alpha.is_finite() && tag.limb < known.len());
                }
            }
        }
        let (reach, low, high) = voxels.extent();
        assert!(reach.is_finite() && low.is_finite() && high.is_finite());
        voxels.rebuild(f32::NAN);
        voxels.facets(&tree, 1.0, &camera(0.0, 0.0), true);
    }
}
