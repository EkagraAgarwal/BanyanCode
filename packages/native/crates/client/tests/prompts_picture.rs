//! Marks on a picture and the words they become.

use std::path::Path;

use banyan_client::prompts::Folders;
use banyan_client::prompts::picture::{
    Mark, Tool, extension, hit, mention, passage, pasted, sample, spot,
};

fn mark(tool: Tool, from: (f32, f32), to: (f32, f32), note: &str) -> Mark {
    let drawn = Mark::drawn(tool, spot(from.0, from.1), spot(to.0, to.1)).unwrap();
    Mark { note: note.to_owned(), ..drawn }
}

#[test]
fn a_box_can_be_drawn_from_any_corner() {
    let there = mark(Tool::Box, (0.6, 0.1), (0.2, 0.4), "");
    assert_eq!((there.from, there.to), (spot(0.2, 0.1), spot(0.6, 0.4)));
    let arrow = mark(Tool::Arrow, (0.6, 0.1), (0.2, 0.4), "");
    assert_eq!((arrow.from, arrow.to), (spot(0.6, 0.1), spot(0.2, 0.4)));
    assert_eq!(Mark::drawn(Tool::Box, spot(0.5, 0.5), spot(0.501, 0.9)), None);
    assert_eq!(Mark::drawn(Tool::Arrow, spot(0.5, 0.5), spot(0.5, 0.5)), None);
    assert_eq!(spot(-3., f32::NAN), spot(0., 0.));
}

#[test]
fn says_where_each_mark_is() {
    let marks = [
        mark(Tool::Box, (0.62, 0.14), (0.82, 0.19), "this button is too close\nto the edge"),
        mark(Tool::Arrow, (0.1, 0.1), (0.5, 0.5), ""),
    ];
    let said = passage("shot.png", Some((1000, 500)), &marks);
    assert_eq!(
        said,
        "Look at the picture @shot.png (1000 by 500 pixels). I mean 2 spots in it. The marks are not drawn in the \
         file; places count from its top left corner.\n\n\
         1. Box at 62% across, 14% down, 20% wide, 5% high, near the top right (pixels 620, 70 to 820, 95): \
         this button is too close to the edge\n\
         2. Arrow to 50% across, 50% down, in the middle, starting at 10% across, 10% down."
    );
    assert_eq!(passage("my shot.png", None, &[]), "Look at the picture @\"my shot.png\".");
}

#[test]
fn small_marks_are_picked_before_big_ones() {
    let marks = [
        mark(Tool::Box, (0.1, 0.1), (0.3, 0.3), ""),
        mark(Tool::Box, (0.0, 0.0), (0.9, 0.9), ""),
        mark(Tool::Arrow, (0.4, 0.4), (0.8, 0.8), ""),
    ];
    assert_eq!(hit(&marks, spot(0.2, 0.2)), Some(0));
    assert_eq!(hit(&marks, spot(0.6, 0.61)), Some(2));
    assert_eq!(hit(&marks, spot(0.6, 0.7)), Some(1));
    assert_eq!(hit(&marks, spot(0.95, 0.95)), None);
}

#[test]
fn a_moved_mark_stays_on_the_picture_and_keeps_its_size() {
    let moved = mark(Tool::Box, (0.2, 0.2), (0.4, 0.3), "n").moved(5., -5.);
    assert!((moved.from.x - 0.8).abs() < 1e-6 && moved.from.y == 0.);
    assert!((moved.to.x - 1.).abs() < 1e-6 && (moved.to.y - 0.1).abs() < 1e-6);
    let moved = mark(Tool::Arrow, (0.9, 0.5), (0.1, 0.5), "").moved(-0.5, 0.);
    assert!(moved.to.x == 0. && (moved.from.x - 0.8).abs() < 1e-6);
}

#[test]
fn paths_are_short_inside_the_project() {
    assert_eq!(mention(Path::new("/work/app/shots/a.png"), "/work/app"), "shots/a.png");
    assert_eq!(mention(Path::new("/tmp/a.png"), "/work/app"), "/tmp/a.png");
    assert_eq!(mention(Path::new("/tmp/a.png"), ""), "/tmp/a.png");
}

#[test]
fn knows_which_files_are_pictures() {
    assert_eq!(extension(Path::new("a/B.PNG")), Some("png"));
    assert_eq!(extension(Path::new("a.svg")), None);
    assert_eq!(extension(Path::new("png")), None);
    let folders = Folders { shared: "/me".into(), project: "/work".into() };
    assert_eq!(pasted(&folders, 12, "png"), Path::new("/me/pictures/pasted-12.png"));
}

#[test]
fn the_sample_is_a_whole_bitmap() {
    let bytes = sample();
    assert_eq!(&bytes[..2], b"BM");
    assert_eq!(u32::from_le_bytes(bytes[2..6].try_into().unwrap()) as usize, bytes.len());
}
