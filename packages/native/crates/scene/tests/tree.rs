use banyan_scene::camera::Camera;
use banyan_scene::tree::{Growth, LeafInput, LimbInput, RESTING, Role, Shape, Tag, Tree, Voxels};
use banyan_scene::{v2, v3};

/// Pixels a name takes in these tests.
const WIDE: f32 = 120.0;

fn limbs(count: usize) -> Vec<LimbInput> {
    let limb = |ix: usize| LimbInput {
        id: format!("ses_{ix}"),
        parent: (ix > 0).then_some(0),
        born: 0.0,
        ended: None,
        state: Growth::Resting,
    };
    (0..count).map(limb).collect()
}

fn leaves(count: usize, limbs: usize) -> Vec<LeafInput> {
    let leaf = |ix: usize| LeafInput {
        key: format!("call_{ix}"),
        limb: ix % limbs,
        role: Role::Edit,
        born: 0.0,
        failed: false,
        live: false,
    };
    (0..count).map(leaf).collect()
}

fn tags(count: usize, now: f32, turn: f32) -> Vec<Tag> {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(count), &[]);
    let mut camera = Camera::new(v3(0.0, 2.2, 0.0), 60.0);
    camera.viewport = v2(1200.0, 800.0);
    camera.yaw.snap(RESTING.0 + turn);
    camera.pitch.snap(RESTING.1);
    let mut voxels = Voxels::default();
    voxels.facets(&tree, Shape::Banyan, now, &camera, false, 1.0);
    tree.tags(now, voxels.drawn(), |ix| voxels.shown(ix), |_| WIDE)
}

#[test]
fn a_new_limb_never_moves_an_old_one() {
    let mut tree = Tree::new(0.0);
    let centres = |tree: &Tree| (0..4).map(|ix| tree.center_of(&format!("ses_{ix}"))).collect::<Vec<_>>();
    tree.sync(&limbs(4), &[]);
    let before = centres(&tree);
    tree.sync(&limbs(9), &[]);
    assert_eq!(before, centres(&tree));
}

#[test]
fn the_newest_calls_stay_when_there_are_too_many() {
    let mut tree = Tree::new(0.0);
    let keys = |tree: &Tree| (0..).map_while(|ix| tree.leaf_key(ix).map(str::to_owned)).collect::<Vec<_>>();
    tree.sync(&limbs(4), &leaves(200, 4));
    assert_eq!(keys(&tree).len(), 200);
    tree.sync(&limbs(6), &leaves(20_000, 6));
    let kept = keys(&tree);
    assert_eq!(kept.len(), 1400);
    assert_eq!(kept.last().unwrap(), "call_19999");
}

#[test]
fn names_never_cover_each_other_from_any_side() {
    for count in [2, 5, 9, 13, 40] {
        for step in 0..24 {
            let tags = tags(count, 60.0, step as f32 * std::f32::consts::TAU / 24.0);
            assert!(!tags.is_empty());
            for (ix, first) in tags.iter().enumerate() {
                for second in &tags[ix + 1..] {
                    let beside = (first.anchor.x - second.anchor.x).abs() >= WIDE;
                    let below = (first.anchor.y - second.anchor.y).abs() >= 40.0;
                    assert!(beside || below, "{count} agents, step {step}: {first:?} covers {second:?}");
                }
            }
        }
    }
}

#[test]
fn a_covered_island_loses_its_name() {
    let clear: Vec<usize> = (0..24)
        .map(|step| {
            let turned = tags(5, 60.0, step as f32 * std::f32::consts::TAU / 24.0);
            assert!(turned.iter().all(|tag| (tag.alpha == 1.0) == (tag.hidden <= 0.44)), "{turned:?}");
            turned.iter().filter(|tag| tag.alpha == 1.0).count()
        })
        .collect();
    assert_eq!(clear[0], 5, "all names show in the resting view");
    assert!(clear.iter().any(|clear| *clear < 5), "an island behind the great tree keeps its name: {clear:?}");
}

#[test]
fn at_most_twelve_islands_are_drawn_and_the_rest_are_counted() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(41), &[]);
    let mut voxels = Voxels::default();
    voxels.sync(&tree, Shape::Banyan);
    assert_eq!((0..41).filter(|ix| voxels.shown(*ix)).count(), 13);
    assert_eq!(voxels.hidden_count(), 28);
}
