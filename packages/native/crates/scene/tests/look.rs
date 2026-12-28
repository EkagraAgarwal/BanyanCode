use std::collections::{BTreeSet, HashSet};
use std::f32::consts::FRAC_PI_2;

use banyan_scene::camera::Camera;
use banyan_scene::tree::{
    Detail, Facet, Ground, Growth, Hue, LeafInput, LimbInput, Look, Role, Season, Species, Tree, Voxels,
};
use banyan_scene::{v2, v3};

fn limbs(count: usize, state: Growth) -> Vec<LimbInput> {
    (0..count)
        .map(|ix| LimbInput {
            id: format!("ses_{ix}"),
            // Every sixth agent works for another subagent.
            parent: (ix > 0).then_some(if ix % 6 == 5 { 1 } else { 0 }),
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
            failed: ix % 40 == 7,
            live: false,
        })
        .collect()
}

fn camera(yaw: f32, pitch: f32) -> Camera {
    let mut camera = Camera::new(v3(0.0, 2.2, 0.0), 80.0);
    camera.viewport = v2(900.0, 700.0);
    camera.yaw.snap(yaw);
    camera.pitch.snap(pitch);
    camera
}

/// What is drawn, in order, without the last bits of the positions.
#[cfg(target_os = "linux")]
fn fingerprint(facets: &[Facet]) -> (usize, u64) {
    let hash = facets.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, facet| {
        let at = facet.corners[0];
        let text = format!(
            "{:?} {} {:?} {:.3} {:.0} {:.0}",
            facet.tone.role, facet.limb, facet.leaf, facet.tone.light, at.x, at.y
        );
        text.bytes().fold(hash, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
    });
    (facets.len(), hash)
}

/// Recorded before the tree had looks. Rounding differs a little between systems, so only one of them compares all.
#[cfg(target_os = "linux")]
#[test]
fn the_plain_banyan_is_the_tree_it_always_was() {
    let recorded: [(usize, u64); 5] = [
        (7114, 17137988019090295055),
        (7114, 4640276540063074441),
        (7114, 1347054819917649195),
        (7320, 2584415067960162698),
        (7114, 14096822247285445926),
    ];
    let states = [Growth::Growing, Growth::Waiting, Growth::Resting, Growth::Done, Growth::Failed];
    let drawn: Vec<_> = states
        .into_iter()
        .map(|state| {
            let mut tree = Tree::new(0.0);
            tree.sync(&limbs(9, state), &leaves(160, 9));
            fingerprint(Voxels::default().facets(&tree, 60.0, &camera(0.3, 0.2), true).facets)
        })
        .collect();
    assert_eq!(drawn, recorded);
}

fn dressed(look: Look, limb_count: usize, calls: usize, state: Growth) -> Tree {
    let mut tree = Tree::new(0.0);
    tree.wear(look);
    tree.sync(&limbs(limb_count, state), &leaves(calls, limb_count));
    tree
}

/// Every species in every season, and each ground and extreme shape at least once per species.
fn looks() -> Vec<Look> {
    let mut looks = Vec::new();
    for species in Species::ALL {
        for (ix, season) in Season::ALL.into_iter().enumerate() {
            looks.push(Look { species, season, ..Look::default() });
            let ground = Ground::ALL[(species as usize + ix) % Ground::ALL.len()];
            let (density, crown, trunk) =
                [(0.25, 0.75, 0.6), (1.0, 1.25, 1.8), (0.5, 1.25, 0.6), (0.7, 0.75, 1.8)][ix];
            let look = Look { species, season, ground, density, crown, trunk, ..Look::default() };
            looks.push(Detail::ALL.into_iter().fold(look, Look::with));
        }
    }
    looks
}

fn seen(voxels: &mut Voxels, tree: &Tree, mark: impl Fn(&Facet) -> Option<u32>) -> HashSet<u32> {
    let mut seen = HashSet::new();
    for turn in 0..4 {
        let frame = voxels.facets(tree, 60.0, &camera(turn as f32 * FRAC_PI_2, 0.25), false);
        seen.extend(frame.facets.iter().filter_map(&mark));
    }
    seen
}

#[test]
fn every_tool_call_shows_in_every_look() {
    for look in looks() {
        for (agents, calls) in [(4, 300), (1, 60)] {
            let tree = dressed(look, agents, calls, Growth::Resting);
            let mut voxels = Voxels::default();
            let found = seen(&mut voxels, &tree, |facet| facet.leaf);
            assert_eq!(found.len(), calls, "{look:?} with {agents} agents");
        }
    }
}

#[test]
fn every_call_keeps_its_own_colour_in_every_look() {
    for look in looks() {
        let tree = dressed(look, 5, 120, Growth::Done);
        let inputs = leaves(120, 5);
        let mut voxels = Voxels::default();
        for facet in voxels.facets(&tree, 60.0, &camera(0.4, 0.3), false).facets {
            let Some(leaf) = facet.leaf else { continue };
            let input = &inputs[leaf as usize];
            let role = if input.failed { Role::Error } else { input.role };
            assert_eq!((facet.tone.role, facet.limb as usize), (role, input.limb), "{look:?}");
        }
    }
}

#[test]
fn every_agent_can_be_pointed_at_in_every_look() {
    for look in looks() {
        let tree = dressed(look, 12, 120, Growth::Resting);
        let mut voxels = Voxels::default();
        let mut found = HashSet::new();
        for turn in 0..8 {
            voxels.facets(&tree, 60.0, &camera(turn as f32 * 0.8, 0.25), false);
            for facet in voxels.drawn().iter().step_by(3) {
                let middle = facet.corners.into_iter().fold(v2(0.0, 0.0), |sum, corner| sum + corner) * 0.25;
                found.extend(voxels.hit(middle).map(|hit| hit.limb).filter(|limb| *limb < 12));
            }
        }
        assert_eq!(found.len(), 12, "{look:?}: only {:?}", found.iter().collect::<BTreeSet<_>>());
    }
}

#[test]
fn a_finished_agent_leaves_its_mark_in_every_look() {
    let is_wood = |facet: &Facet| match facet.tone.role {
        Role::Wood | Role::Look(Hue::PaleBark | Hue::BarkMark) => (facet.limb == 1).then_some(0),
        _ => None,
    };
    for look in looks() {
        let wood = |state| {
            let tree = dressed(look, 5, 20, state);
            let mut voxels = Voxels::default();
            (0..4)
                .map(|turn| {
                    let camera = camera(turn as f32 * FRAC_PI_2, 0.0);
                    voxels.facets(&tree, 60.0, &camera, false).facets.iter().filter_map(is_wood).count()
                })
                .sum::<usize>()
        };
        let (resting, done) = (wood(Growth::Resting), wood(Growth::Done));
        assert!(done >= resting + 8, "{look:?}: {resting} wood faces at rest, {done} when done");
    }
}

#[test]
fn every_look_is_finite_inside_its_extent_and_still_when_idle() {
    for look in looks() {
        for state in [Growth::Growing, Growth::Waiting, Growth::Done, Growth::Failed] {
            let tree = dressed(look, 7, 80, state);
            let mut voxels = Voxels::default();
            voxels.sync(&tree);
            let (reach, low, high) = voxels.extent();
            assert!(low < 0.0 && high > 1.5 && reach > 1.0, "{look:?}: {reach} {low} {high}");
            for step in 0..6 {
                let camera = camera(step as f32 * 1.1, step as f32 * 0.2 - 0.1);
                for (now, motion) in [(-1.0, true), (0.4, true), (60.0, true), (60.0, false)] {
                    let frame = voxels.facets(&tree, now, &camera, motion);
                    assert!(frame.facets.iter().all(|facet| {
                        facet.tone.light.is_finite()
                            && facet.corners.iter().all(|at| (at.x - 450.0).abs() <= reach * 90.0 && at.y.is_finite())
                    }));
                    let idle = !motion || (now > 50.0 && matches!(state, Growth::Done | Growth::Failed));
                    assert!(!idle || !frame.moving, "{look:?} moves while {state:?}");
                }
            }
        }
    }
}

#[test]
fn waiting_and_working_still_show_in_every_look() {
    for look in looks() {
        for (state, role) in [(Growth::Growing, Role::Sap), (Growth::Waiting, Role::Attention)] {
            let tree = dressed(look, 4, 30, state);
            let mut voxels = Voxels::default();
            let shows = (0..12).any(|step| {
                let frame = voxels.facets(&tree, 30.0 + step as f32 * 0.4, &camera(0.4, 0.25), true);
                frame.facets.iter().any(|facet| facet.tone.role == role)
            });
            assert!(shows, "{look:?}: {state:?} does not show");
        }
    }
}

#[test]
fn old_limbs_keep_their_place_in_every_species() {
    for species in Species::ALL {
        let look = Look { species, ..Look::default() };
        let mut tree = dressed(look, 4, 0, Growth::Resting);
        let centres = |tree: &Tree| (0..4).map(|ix| tree.center_of(&format!("ses_{ix}"))).collect::<Vec<_>>();
        let before = centres(&tree);
        tree.sync(&limbs(9, Growth::Resting), &[]);
        assert_eq!(before, centres(&tree), "{species:?}");
    }
}

#[test]
fn changing_the_look_rebuilds_the_picture_and_changing_it_back_restores_it() {
    let picture = |voxels: &mut Voxels, tree: &Tree| {
        let frame = voxels.facets(tree, 60.0, &camera(0.3, 0.2), false);
        frame.facets.iter().map(|facet| (facet.tone.role, facet.corners[0].x.to_bits())).collect::<Vec<_>>()
    };
    let mut tree = dressed(Look::default(), 5, 60, Growth::Resting);
    let mut voxels = Voxels::default();
    let plain = picture(&mut voxels, &tree);
    let mut pictures = HashSet::from([plain.clone()]);
    for look in looks().into_iter().filter(|look| *look != Look::default()) {
        tree.wear(look);
        tree.sync(&limbs(5, Growth::Resting), &leaves(60, 5));
        assert!(pictures.insert(picture(&mut voxels, &tree)), "{look:?} looks like another one");
    }
    tree.wear(Look::default());
    tree.sync(&limbs(5, Growth::Resting), &leaves(60, 5));
    assert!(picture(&mut voxels, &tree) == plain);
}

#[test]
fn snow_never_covers_a_tool_call_and_only_lies_in_winter() {
    let snow = |facet: &&Facet| facet.tone.role == Role::Look(Hue::Snow);
    for look in looks() {
        let tree = dressed(look, 4, 80, Growth::Resting);
        let mut voxels = Voxels::default();
        let facets = voxels.facets(&tree, 60.0, &camera(0.3, 0.3), false).facets;
        assert_eq!(facets.iter().any(|facet| snow(&facet)), look.season == Season::Winter, "{look:?}");
        assert!(facets.iter().filter(snow).all(|facet| facet.leaf.is_none()));
    }
}

#[test]
fn a_crowded_tree_drops_no_more_calls_than_a_banyan() {
    let shown = |species| {
        let tree = dressed(Look { species, ..Look::default() }, 24, 1400, Growth::Resting);
        seen(&mut Voxels::default(), &tree, |facet| facet.leaf).len()
    };
    let banyan = shown(Species::Banyan);
    for species in Species::ALL {
        assert!(shown(species) >= banyan, "{species:?} shows {} of 1400, a banyan {banyan}", shown(species));
    }
}

/// Not a check, because machines differ: run with `--release -- --ignored --nocapture` to compare species.
#[test]
#[ignore = "prints how long each species takes"]
fn how_long_each_species_takes() {
    let mut report = String::new();
    for season in [Season::Summer, Season::Winter] {
        for species in Species::ALL {
            let look = Look { species, season, ..Look::default() };
            let (mut build, mut draw) = (f64::MAX, f64::MAX);
            let mut voxels = Voxels::default();
            for round in 0..30 {
                let mut calls = leaves(1400, 24);
                calls[3].born = round as f32 * 0.01;
                let mut tree = Tree::new(0.0);
                tree.wear(look);
                tree.sync(&limbs(24, Growth::Growing), &calls);
                let start = std::time::Instant::now();
                voxels.sync(&tree);
                build = build.min(start.elapsed().as_secs_f64() * 1000.0);
                for step in 0..10 {
                    let start = std::time::Instant::now();
                    std::hint::black_box(voxels.facets(&tree, 30.0 + step as f32, &camera(0.4, 0.2), true).facets.len());
                    draw = draw.min(start.elapsed().as_secs_f64() * 1000.0);
                }
            }
            report += &format!("{season:?} {species:?}: build {build:.2} ms, faces {draw:.2} ms\n");
        }
    }
    println!("{report}");
    if let Some(path) = std::env::var_os("LOOK_REPORT") {
        std::fs::write(path, report).expect("the report");
    }
}
