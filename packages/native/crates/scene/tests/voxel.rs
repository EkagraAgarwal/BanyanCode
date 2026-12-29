use banyan_scene::camera::Camera;
use banyan_scene::math::Rng;
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Role, Shape, Tree, Voxels};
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
    voxels.sync(&tree, Shape::Banyan);
    let mut seen = std::collections::HashSet::new();
    for yaw in [0.0, std::f32::consts::FRAC_PI_2, std::f32::consts::PI, 3.0 * std::f32::consts::FRAC_PI_2] {
        let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &camera(yaw, 0.25), false, 1.0);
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
        voxels.sync(&tree, Shape::Banyan);
        for step in 0..40 {
            let yaw = step as f32 * 0.3;
            let pitch = step as f32 * 0.03 - 0.4;
            let now = [-1.0, 0.0, 0.2, 0.9, 3.0, 60.0][step % 6];
            for motion in [false, true] {
                let frame = voxels.facets(&tree, Shape::Banyan, now, &camera(yaw, pitch), motion, 1.0);
                assert!(
                    frame.facets.iter().all(|facet| {
                        facet.corners.iter().all(|c| c.x.is_finite() && c.y.is_finite()) && facet.tone.glow.is_finite()
                    }),
                    "non-finite facet at step {step} now {now} state {state:?}"
                );
            }
        }
    }
}

#[test]
fn only_a_working_agent_keeps_the_picture_moving() {
    for (state, moves) in [(Growth::Growing, true), (Growth::Waiting, false), (Growth::Done, false)] {
        let tree = tree(5, 80, state);
        let mut voxels = Voxels::default();
        assert_eq!(voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.3, 0.2), true, 1.0).alive, moves, "{state:?}");
        assert!(!voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.3, 0.2), true, 1.0).moving);
        assert!(!voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.3, 0.2), false, 1.0).alive);
    }
}

#[test]
fn settled_tree_with_wind_zero_is_still() {
    let tree = tree(5, 80, Growth::Done);
    let mut voxels = Voxels::default();
    voxels.sync(&tree, Shape::Banyan);
    let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.3, 0.2), false, 1.0);
    assert!(!frame.facets.is_empty());
    assert!(!frame.moving);
}

#[test]
fn old_limbs_keep_their_place_when_a_limb_is_added() {
    let cam = camera(0.4, 0.25);
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(4, Growth::Resting), &leaves(40, 4));
    let mut voxels = Voxels::default();
    voxels.sync(&tree, Shape::Banyan);
    let before: std::collections::HashSet<(u16, [u32; 8])> = {
        let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &cam, false, 1.0);
        frame.facets.iter().filter(|facet| facet.limb < 4).map(|facet| (facet.limb, corner_bits(facet))).collect()
    };
    tree.sync(&limbs(6, Growth::Resting), &leaves(40, 4));
    voxels.sync(&tree, Shape::Banyan);
    let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &cam, false, 1.0);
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
            let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.4, 0.25), true, 1.0);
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
                    let frame = voxels.facets(&tree, Shape::Banyan, now, &view, motion, 1.0);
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
    voxels.sync(&tree, Shape::Banyan);
    tree.sync(&input(Some(1)), &[]);
    let corners = |voxels: &mut Voxels| -> Vec<[u32; 8]> {
        voxels
            .facets(&tree, Shape::Banyan, 20.0, &camera(0.0, 0.0), false, 1.0)
            .facets
            .iter()
            .map(corner_bits)
            .collect()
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
    voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.7, 0.3), false, 1.0);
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
    voxels.sync(&tree, Shape::Banyan);
    let (reach, low, high) = voxels.extent();
    assert!(low < 0.0 && high > 3.0 && reach > 2.0, "{reach} {low} {high}");
    for step in 0..12 {
        let camera = camera(step as f32 * 0.5, 0.0);
        let most = reach * camera.zoom.value;
        let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &camera, false, 1.0);
        assert!(frame.facets.iter().flat_map(|facet| facet.corners).all(|corner| (corner.x - 450.0).abs() <= most));
    }
}

#[test]
fn looking_back_before_the_session_was_opened_shows_the_tree() {
    let mut tree = Tree::new(0.0);
    let old: Vec<_> = limbs(3, Growth::Growing).into_iter().map(|limb| LimbInput { born: -900.0, ..limb }).collect();
    tree.sync(&old, &[]);
    let mut voxels = Voxels::default();
    let frame = voxels.facets(&tree, Shape::Banyan, -300.0, &camera(0.0, 0.2), true, 1.0);
    assert!(frame.facets.iter().any(|facet| facet.tone.role == Role::Foliage));
}

fn centroid(corners: [banyan_scene::V2; 4]) -> banyan_scene::V2 {
    let mut sum = v2(0.0, 0.0);
    for corner in corners {
        sum += corner;
    }
    sum * 0.25
}

fn facet_bits(facets: &[banyan_scene::tree::Facet]) -> Vec<String> {
    facets
        .iter()
        .map(|facet| {
            let corners: Vec<u32> =
                facet.corners.iter().flat_map(|corner| [corner.x.to_bits(), corner.y.to_bits()]).collect();
            format!(
                "{:?}/{:?}/{}/{:?}/{:?}/{}",
                facet.tone.role, facet.tone.pick, facet.tone.face, facet.limb, facet.leaf, facet.island
            ) + &format!("{corners:?}")
        })
        .collect()
}

#[test]
fn animals_off_keeps_the_exact_tree() {
    for shape in [Shape::Banyan, Shape::Layered] {
        let tree = tree(6, 24, Growth::Growing);
        let cam = camera(0.4, 0.25);
        let mut plain = Voxels::default();
        plain.sync(&tree, shape);
        let mut off = Voxels::default();
        off.sync_with(&tree, shape, false);
        plain.facets(&tree, shape, 60.0, &cam, false, 1.0);
        off.facets(&tree, shape, 60.0, &cam, false, 1.0);
        assert_eq!(plain.extent(), off.extent());
        assert_eq!(facet_bits(plain.drawn()), facet_bits(off.drawn()));
        assert_eq!(
            tree.tags(60.0, plain.drawn(), |ix| plain.shown(ix), |_| 120.0),
            tree.tags(60.0, off.drawn(), |ix| off.shown(ix), |_| 120.0)
        );
    }
}

#[test]
fn animals_keep_the_extent_and_names_and_are_not_island() {
    for shape in [Shape::Banyan, Shape::Layered] {
        for subs in 1..=12 {
            let tree = tree(subs + 1, 20, Growth::Growing);
            let cam = camera(0.4, 0.25);
            let mut plain = Voxels::default();
            plain.sync_with(&tree, shape, false);
            plain.facets(&tree, shape, 60.0, &cam, false, 1.0);
            let mut with = Voxels::default();
            with.sync_with(&tree, shape, true);
            with.facets(&tree, shape, 60.0, &cam, false, 1.0);
            assert_eq!(plain.extent(), with.extent(), "{shape:?} {subs}");
            assert_eq!(
                tree.tags(60.0, plain.drawn(), |ix| plain.shown(ix), |_| 120.0),
                tree.tags(60.0, with.drawn(), |ix| with.shown(ix), |_| 120.0),
                "{shape:?} {subs}"
            );
            assert!(with.drawn().iter().any(|facet| facet.tone.role.is_animal()), "{shape:?} {subs}");
            for facet in with.drawn().iter().filter(|facet| facet.tone.role.is_animal()) {
                assert!(!facet.island, "{shape:?} {subs} animal marked as island");
            }
        }
    }
}

#[test]
fn what_an_agent_does_shows_beside_its_tree() {
    let roles = |state: Growth| {
        let tree = tree(2, 0, state);
        let mut voxels = Voxels::default();
        let frame = voxels.facets(&tree, Shape::Banyan, 60.0, &camera(0.4, 0.25), false, 1.0);
        frame.facets.iter().filter(|facet| facet.limb == 1).map(|facet| facet.tone.role).collect::<Vec<_>>()
    };
    let signs = [Role::Signal, Role::Attention, Role::Error, Role::Sap];
    for (state, sign) in [
        (Growth::Growing, Role::Signal),
        (Growth::Waiting, Role::Attention),
        (Growth::Failed, Role::Error),
        (Growth::Done, Role::Sap),
    ] {
        let seen = roles(state);
        assert!(signs.iter().all(|role| seen.contains(role) == (*role == sign)), "{state:?}");
        // A failed agent's tree is bare and its grass is dry.
        assert_eq!(seen.contains(&Role::Foliage), state != Growth::Failed);
        assert_eq!(seen.contains(&Role::Dry), state == Growth::Failed);
    }
}

#[test]
fn water_only_changes_colour() {
    let tree = tree(3, 0, Growth::Growing);
    let mut voxels = Voxels::default();
    let mut water = |now: f32, flow: f32| {
        let frame = voxels.facets(&tree, Shape::Banyan, now, &camera(2.56, 0.24), true, flow);
        let faces = frame.facets.iter().filter(|facet| facet.tone.role == Role::Water);
        faces.map(|facet| (corner_bits(facet), facet.tone.pick)).unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let (places, colours) = water(60.0, 1.0);
    assert!(!places.is_empty());
    let mut changed = false;
    for step in 1..20 {
        let (now_places, now_colours) = water(60.0 + step as f32 * 0.1, 3.0);
        assert!(now_places == places, "a water cube moved");
        changed |= now_colours != colours;
    }
    assert!(changed);
}

#[cfg(not(debug_assertions))]
#[test]
fn facets_and_sync_stay_within_budget() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(12, Growth::Growing), &leaves(1200, 12));
    let mut voxels = Voxels::default();
    voxels.sync(&tree, Shape::Banyan);
    let cam = camera(0.4, 0.25);
    for step in 0..20 {
        std::hint::black_box(
            voxels.facets(&tree, Shape::Banyan, 30.0 + step as f32 * 0.016, &cam, true, 1.0).facets.len(),
        );
    }
    let start = std::time::Instant::now();
    for step in 0..200 {
        std::hint::black_box(
            voxels.facets(&tree, Shape::Banyan, 30.0 + step as f32 * 0.016, &cam, true, 1.0).facets.len(),
        );
    }
    let facets_ms = start.elapsed().as_secs_f64() * 1000.0 / 200.0;
    println!("{facets_ms:.3} ms per facets call");

    let mut sync_total = std::time::Duration::ZERO;
    for step in 0..20u32 {
        let mut changed = leaves(1200, 12);
        changed[1199].born = step as f32 * 0.01;
        tree.sync(&limbs(12, Growth::Growing), &changed);
        let start = std::time::Instant::now();
        voxels.sync(&tree, Shape::Banyan);
        sync_total += start.elapsed();
        std::hint::black_box(voxels.facets(&tree, Shape::Banyan, 60.0, &cam, false, 1.0).facets.len());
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
                for face in voxels.facets(&tree, Shape::Banyan, now, &view, motion, 1.0).facets {
                    assert!(face.corners.iter().all(|at| at.x.is_finite() && at.y.is_finite()), "seed {seed}");
                    assert!(face.tone.glow.is_finite(), "seed {seed} at {now}");
                    assert!(face.leaf.is_none_or(|leaf| tree.leaf_key(leaf).is_some()));
                }
                voxels.hit(v2(f32::NAN, 3.0));
                for tag in tree.tags(now, voxels.drawn(), |ix| voxels.shown(ix), |_| 120.0) {
                    assert!(tag.anchor.x.is_finite() && tag.anchor.y.is_finite(), "seed {seed}: a label at {tag:?}");
                    assert!(tag.alpha.is_finite() && tag.limb < known.len());
                }
            }
        }
        let (reach, low, high) = voxels.extent();
        assert!(reach.is_finite() && low.is_finite() && high.is_finite());
        voxels.rebuild(f32::NAN);
        voxels.facets(&tree, Shape::Banyan, 1.0, &camera(0.0, 0.0), true, 1.0);
    }
}
