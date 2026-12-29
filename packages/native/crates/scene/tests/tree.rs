use banyan_scene::camera::Camera;
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Neighbour, Role, Tag, Tree, saplings};
use banyan_scene::{v2, v3};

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

fn camera() -> Camera {
    let mut camera = Camera::new(v3(0.0, 2.2, 0.0), 90.0);
    camera.viewport = v2(900.0, 700.0);
    camera
}

fn tags(count: usize, now: f32) -> Vec<Tag> {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(count), &[]);
    tree.tags(now, &camera())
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
fn every_limb_leaves_the_trunk_and_stays_in_reach_however_many_there_are() {
    let mut tree = Tree::new(0.0);
    tree.sync(&limbs(400), &[]);
    for ix in 1..400 {
        let at = tree.center_of(&format!("ses_{ix}")).unwrap();
        assert!((0.25..4.0).contains(&at.x.abs()), "limb {ix} at {at:?}");
    }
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
fn every_agent_but_the_lead_has_a_name_once_its_limb_grew() {
    assert!(tags(5, -1.0).is_empty());
    let mut named: Vec<_> = tags(5, 60.0).iter().map(|tag| (tag.limb, tag.alpha)).collect();
    named.sort_by_key(|tag| tag.0);
    assert_eq!(named, [(1, 1.0), (2, 1.0), (3, 1.0), (4, 1.0)]);
}

#[test]
fn names_do_not_cover_each_other_whichever_side_they_are_on() {
    let tags = tags(11, 60.0);
    let span = |tag: &Tag| {
        if tag.side > 0.0 { (tag.anchor.x, tag.anchor.x + 190.0) } else { (tag.anchor.x - 190.0, tag.anchor.x) }
    };
    for (ix, first) in tags.iter().enumerate() {
        for second in &tags[ix + 1..] {
            let (low_a, high_a) = span(first);
            let (low_b, high_b) = span(second);
            let overlap = low_a < high_b && low_b < high_a && (first.anchor.y - second.anchor.y).abs() < 44.0;
            assert!(!overlap, "{first:?} covers {second:?}");
        }
    }
}

#[test]
fn names_on_one_side_do_not_cover_each_other() {
    for count in [11, 40, 200] {
        let tags = tags(count, 60.0);
        for (ix, first) in tags.iter().enumerate() {
            for second in &tags[ix + 1..] {
                let close = (first.anchor.x - second.anchor.x).abs() < 190.0 && first.side == second.side;
                assert!(!close || (first.anchor.y - second.anchor.y).abs() >= 49.0, "{first:?} covers {second:?}");
            }
        }
    }
}

#[test]
fn neighbours_stay_in_view_and_can_be_clicked() {
    let neighbour = |ix: usize| Neighbour { id: format!("other_{ix}"), size: 0.7, state: Growth::Resting };
    let others: Vec<_> = (0..6).map(neighbour).collect();
    for width in [420.0, 900.0, 1800.0] {
        let mut camera = camera();
        camera.viewport.x = width;
        let (facets, known) = saplings(&others, &camera);
        assert_eq!(known.len(), 6);
        assert!(known.iter().all(|one| one.at.x > 0.0 && one.at.x < width), "{width}: {known:?}");
        for one in &known {
            let inside = |at: &banyan_scene::V2| at.distance(one.at) < one.reach;
            assert!(facets.iter().any(|facet| facet.corners.iter().all(inside)), "nothing drawn around {}", one.id);
        }
    }
}

#[test]
fn a_nearer_neighbour_is_drawn_over_a_farther_one() {
    let neighbour = |ix: usize| Neighbour { id: format!("other_{ix}"), size: 0.7, state: Growth::Resting };
    let others: Vec<_> = (0..6).map(neighbour).collect();
    let (facets, known) = saplings(&others, &camera());
    assert!(known.iter().zip(&others).all(|(known, other)| known.id == other.id));
    assert!(facets.windows(2).all(|pair| pair[0].tone.haze >= pair[1].tone.haze));
}
