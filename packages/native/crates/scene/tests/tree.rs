use banyan_scene::camera::Camera;
use banyan_scene::tree::{Frame, Growth, LeafInput, LimbInput, Look, Neighbour, Role, Tree};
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
    (0..count)
        .map(|ix| LeafInput {
            key: format!("call_{ix}"),
            limb: ix % limbs,
            role: Role::Edit,
            born: 0.0,
            failed: false,
            live: false,
        })
        .collect()
}

fn camera() -> Camera {
    let mut camera = Camera::new(v3(0.0, 2.2, 0.0), 90.0);
    camera.viewport = v2(900.0, 700.0);
    camera
}

fn draw(limb_count: usize, leaf_count: usize, state: Growth, now: f32) -> (Tree, Frame) {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(limb_count, state), &leaves(leaf_count, limb_count));
    let frame = tree.frame(now, &camera(), Look::default(), &[]);
    (tree, frame)
}

fn finite(frame: &Frame) -> bool {
    let strokes = frame.wood.iter().chain(&frame.grain).chain(&frame.ground).flat_map(|stroke| &stroke.points);
    let sprites = frame.front.iter().chain(&frame.back).chain(&frame.horizon);
    strokes.into_iter().all(|(at, half)| at.x.is_finite() && at.y.is_finite() && half.is_finite())
        && sprites.into_iter().all(|sprite| sprite.at.x.is_finite() && sprite.half.is_finite())
}

#[test]
fn a_new_limb_never_moves_an_old_one() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(4, Growth::Resting), &[]);
    let before: Vec<_> = (0..4).map(|ix| tree.center_of(&format!("ses_{ix}"))).collect();
    tree.sync(&limbs(9, Growth::Resting), &[]);
    let after: Vec<_> = (0..4).map(|ix| tree.center_of(&format!("ses_{ix}"))).collect();
    assert_eq!(before, after);
}

#[test]
fn a_finished_tree_holds_still() {
    let (_, frame) = draw(5, 60, Growth::Done, 60.0);
    assert!(!frame.moving, "nothing should ask for another frame once everything has settled");
}

#[test]
fn sap_runs_in_a_working_tree() {
    let (_, frame) = draw(3, 10, Growth::Growing, 60.0);
    assert!(frame.moving);
    let sap = |frame: &Frame| frame.grain.iter().filter(|stroke| stroke.tone.role == Role::Sap).count();
    assert!(sap(&frame) > 0);
    let (_, done) = draw(3, 10, Growth::Done, 60.0);
    assert_eq!(sap(&done), 0);
}

#[test]
fn drawing_is_finite_at_every_age_angle_and_size() {
    for count in [1, 2, 11, 40] {
        let mut tree = Tree::new(0.0);
        tree.sync(&limbs(count, Growth::Done), &leaves(300, count));
        for step in 0..40 {
            let mut camera = camera();
            camera.yaw.snap(step as f32 * 0.3);
            camera.pitch.snap(step as f32 * 0.03);
            camera.depth.snap(1.0);
            assert!(finite(&tree.frame(step as f32 * 0.2, &camera, Look::default(), &[])));
        }
    }
}

#[test]
fn every_call_keeps_a_leaf_until_the_cap() {
    let (tree, frame) = draw(4, 200, Growth::Resting, 60.0);
    let keys = frame
        .front
        .iter()
        .chain(&frame.back)
        .filter_map(|sprite| sprite.leaf)
        .filter_map(|leaf| tree.leaf_key(leaf))
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(keys.len(), 200);
    let (_, huge) = draw(6, 20_000, Growth::Resting, 60.0);
    assert!(huge.front.len() + huge.back.len() <= 1400);
}

#[test]
fn pointer_finds_leaves_limbs_and_neighbours() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(3, Growth::Resting), &leaves(6, 3));
    let other = Neighbour { id: "ses_other".into(), size: 0.5, limbs: 2, state: Growth::Resting };
    let frame = tree.frame(60.0, &camera(), Look { wind: 0.0, ..Look::default() }, &[other]);
    let leaf = frame.front.iter().rev().find(|sprite| sprite.leaf.is_some()).expect("a leaf in front");
    assert_eq!(frame.leaf_at(leaf.at), leaf.leaf);
    let tag = &frame.tags[0];
    assert_eq!(frame.limb_at(camera().project(tree.center_of("ses_1").unwrap()).at, 20.0), Some(1));
    assert!(tag.limb > 0);
    let (id, at, _) = frame.neighbours[0].clone();
    assert_eq!(frame.neighbour_at(at), Some(id.as_str()));
}

#[test]
fn names_on_one_side_do_not_cover_each_other() {
    let (_, frame) = draw(11, 0, Growth::Resting, 60.0);
    for (a, first) in frame.tags.iter().enumerate() {
        for second in &frame.tags[a + 1..] {
            let close = (first.anchor.x - second.anchor.x).abs() < 190.0 && first.side == second.side;
            assert!(!close || (first.anchor.y - second.anchor.y).abs() >= 30.0, "{first:?} covers {second:?}");
        }
    }
}

#[cfg(not(debug_assertions))]
#[test]
fn a_frame_is_cheap() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(12, Growth::Growing), &leaves(1200, 12));
    let camera = camera();
    let start = std::time::Instant::now();
    for step in 0..200 {
        std::hint::black_box(tree.frame(5.0 + step as f32 * 0.016, &camera, Look::default(), &[]));
    }
    let each = start.elapsed().as_secs_f64() * 1000.0 / 200.0;
    println!("{each:.3} ms per frame");
    assert!(each < 1.5, "{each:.2} ms per frame");
}
