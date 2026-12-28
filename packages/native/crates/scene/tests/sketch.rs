//! Layout sketches: what a drag does, what lies in what, and that the text always holds its shape.

use banyan_scene::math::{Rng, V2, v2};
use banyan_scene::sketch::{Corner, Grip, History, Kind, Rect, Sketch, fit, rect, starts};

fn page(boxes: &[(Rect, Kind, &str)]) -> Sketch {
    let mut sketch = Sketch::new(40, 12);
    for (at, kind, name) in boxes {
        sketch.add(*at, *kind, name);
    }
    sketch
}

/// Columns of a drawn line, with wide characters counted twice.
fn columns(line: &str) -> usize {
    line.chars().map(|c| if ('\u{1100}'..='\u{ffdc}').contains(&c) && c > '\u{2e7f}' { 2 } else { 1 }).sum()
}

const REACH: V2 = V2 { x: 0.5, y: 0.5 };

#[test]
fn a_drag_snaps_to_every_cell_it_touched() {
    let sketch = Sketch::new(40, 12);
    assert_eq!(sketch.drawn(v2(2.7, 1.2), v2(9.1, 4.9), Kind::Area), Some(rect(2, 1, 8, 4)));
    assert_eq!(sketch.drawn(v2(9.1, 4.9), v2(2.7, 1.2), Kind::Area), Some(rect(2, 1, 8, 4)));
    assert_eq!(sketch.drawn(v2(5.0, 5.0), v2(5.4, 5.2), Kind::Area), None);
    // One line is enough for a button, but not for an area.
    assert_eq!(sketch.drawn(v2(1.0, 3.5), v2(9.9, 3.5), Kind::Button), Some(rect(1, 3, 9, 1)));
    assert_eq!(sketch.drawn(v2(1.0, 3.5), v2(9.9, 3.5), Kind::Area), Some(rect(1, 3, 9, 2)));
}

#[test]
fn a_drag_outside_stays_on_the_page() {
    let sketch = Sketch::new(40, 12);
    assert_eq!(sketch.drawn(v2(-30.0, -4.0), v2(400.0, 90.0), Kind::Area), Some(rect(0, 0, 40, 12)));
    assert_eq!(sketch.drawn(v2(39.5, 11.0), v2(60.0, 40.0), Kind::Area), Some(rect(36, 10, 4, 2)));
}

#[test]
fn the_smallest_box_under_the_pointer_is_hit() {
    let sketch = page(&[
        (rect(0, 0, 40, 12), Kind::Area, "Page"),
        (rect(4, 2, 10, 1), Kind::Button, "Save"),
        (rect(0, 0, 40, 12), Kind::Area, "Same place"),
    ]);
    assert_eq!(sketch.hit(v2(5.0, 2.5)), Some(1));
    assert_eq!(sketch.hit(v2(20.0, 6.0)), Some(2));
    assert_eq!(sketch.hit(v2(40.0, 6.0)), None);
    assert_eq!(Sketch::default().hit(v2(1.0, 1.0)), None);
}

#[test]
fn the_inside_of_an_area_is_paper() {
    let sketch = page(&[(rect(2, 2, 20, 8), Kind::Area, ""), (rect(5, 5, 8, 1), Kind::Button, "")]);
    assert_eq!(sketch.grip(v2(15.0, 6.0), None, REACH), Grip::Paper);
    assert_eq!(sketch.grip(v2(15.0, 2.5), None, REACH), Grip::Box(0));
    assert_eq!(sketch.grip(v2(2.4, 6.0), None, REACH), Grip::Box(0));
    assert_eq!(sketch.grip(v2(7.0, 5.5), None, REACH), Grip::Box(1));
    // Corners count only on the selected box.
    assert_eq!(sketch.grip(v2(22.2, 10.2), Some(0), REACH), Grip::Corner(0, Corner::BottomRight));
    assert_eq!(sketch.grip(v2(22.2, 10.2), None, REACH), Grip::Paper);
    assert_eq!(sketch.grip(v2(22.2, 10.2), Some(9), REACH), Grip::Paper);
}

#[test]
fn moving_a_box_takes_what_is_in_it() {
    let mut sketch = page(&[
        (rect(2, 2, 20, 6), Kind::Area, "Outer"),
        (rect(4, 3, 10, 4), Kind::Area, "Inner"),
        (rect(5, 4, 6, 1), Kind::Button, "Deep"),
        (rect(30, 2, 6, 1), Kind::Button, "Other"),
    ]);
    assert_eq!(sketch.within(0), [0, 1, 2]);
    sketch.shift(0, 100, -100);
    let places: Vec<Rect> = sketch.shapes.iter().map(|shape| shape.at).collect();
    assert_eq!(places, [rect(20, 0, 20, 6), rect(22, 1, 10, 4), rect(23, 2, 6, 1), rect(30, 2, 6, 1)]);
    sketch.shift(99, 1, 1);
}

#[test]
fn a_corner_pulls_only_its_own_sides() {
    let mut sketch = page(&[(rect(10, 4, 10, 4), Kind::Area, "")]);
    sketch.stretch(0, Corner::TopLeft, v2(6.2, 1.9));
    assert_eq!(sketch.shapes[0].at, rect(6, 2, 14, 6));
    sketch.stretch(0, Corner::BottomRight, v2(500.0, 500.0));
    assert_eq!(sketch.shapes[0].at, rect(6, 2, 34, 10));
    // Past the other side it stops at its smallest size.
    sketch.stretch(0, Corner::TopRight, v2(-9.0, 40.0));
    assert_eq!(sketch.shapes[0].at, rect(6, 10, 4, 2));
    sketch.stretch(0, Corner::BottomLeft, v2(-9.0, -9.0));
    assert_eq!(sketch.shapes[0].at, rect(0, 10, 10, 2));
}

#[test]
fn boxes_nest_by_what_holds_them() {
    let sketch = page(&[
        (rect(5, 4, 6, 1), Kind::Button, "Deep"),
        (rect(0, 0, 40, 12), Kind::Area, "Page"),
        (rect(4, 3, 10, 4), Kind::Area, "Inner"),
        (rect(4, 3, 10, 4), Kind::Area, "Twin"),
        (rect(12, 5, 10, 4), Kind::Area, "Across the edge"),
    ]);
    assert_eq!(sketch.parents(), [Some(3), None, Some(1), Some(2), Some(1)]);
    assert_eq!(sketch.order(), [1, 2, 3, 0, 4]);
}

#[test]
fn draws_each_kind() {
    let sketch = page(&[
        (rect(0, 0, 40, 3), Kind::Area, "Header"),
        (rect(1, 1, 8, 1), Kind::Button, "Back"),
        (rect(20, 1, 18, 1), Kind::Input, "Search"),
        (rect(0, 4, 14, 4), Kind::List, "Files"),
        (rect(16, 4, 14, 3), Kind::Picture, "Logo"),
        (rect(16, 8, 12, 2), Kind::Text, "Two lines of text here"),
        (rect(0, 9, 12, 3), Kind::Button, "Save"),
    ]);
    let expected = "\
┌────────────────────────────────────────┐
│┌ Header ──────────────────────────────┐│
││[ Back ]           [Search__________] ││
│└──────────────────────────────────────┘│
│                                        │
│┌ Files ─────┐  ┌────────────┐          │
││ • ........ │  │   (Logo)   │          │
││ • ........ │  └────────────┘          │
│└────────────┘                          │
│                Two lines of            │
│┌──────────┐    text here               │
││   Save   │                            │
│└──────────┘                            │
└────────────────────────────────────────┘";
    assert_eq!(sketch.drawing(), expected);
}

#[test]
fn shared_and_crossing_edges_join() {
    let sketch = page(&[(rect(0, 0, 20, 6), Kind::Area, ""), (rect(0, 2, 10, 4), Kind::Area, "")]);
    let drawing = sketch.drawing();
    let lines: Vec<&str> = drawing.lines().collect();
    assert_eq!(lines[3], "│├ Area ──┐         │                    │");
    assert_eq!(lines[6], "│└────────┴─────────┘                    │");
    // A box over the edge of another hides what is under it and leaves no loose ends inside.
    let sketch = page(&[(rect(0, 0, 12, 6), Kind::Area, "A"), (rect(6, 2, 14, 6), Kind::Area, "B")]);
    let drawing = sketch.drawing();
    assert_eq!(drawing.lines().nth(5), Some("││     │            │                    │"));
}

/// Every line of every drawing is as wide as the page, whatever lies over what.
#[test]
fn overlaps_never_break_the_drawing() {
    let mut rng = Rng::new(7);
    let names = ["", "Größe", "日本語の名前", "A very long name that cannot fit in any box", "x", "[a] | b"];
    for _ in 0..300 {
        let mut sketch = Sketch::new(40, 12);
        for _ in 0..12 {
            let mut pick = |most: i32| (rng.unit() * most as f32) as i32;
            let at = rect(pick(44) - 2, pick(14) - 1, pick(42), pick(13));
            let kind = Kind::ALL[pick(6).clamp(0, 5) as usize];
            sketch.add(at, kind, names[pick(6).clamp(0, 5) as usize]);
        }
        let drawing = sketch.drawing();
        let lines: Vec<&str> = drawing.lines().collect();
        assert_eq!(lines.len(), 14);
        for line in &lines {
            assert_eq!(columns(line), 42, "{drawing}");
        }
        assert!(lines[1..13].iter().all(|line| line.starts_with('│') && line.ends_with('│')), "{drawing}");
        assert_eq!(sketch.order().len(), sketch.shapes.len());
        assert!(!sketch.description().is_empty());
        assert_eq!(Sketch::read(&sketch.write()), sketch);
    }
}

#[test]
fn says_where_things_are() {
    let sketch = page(&[
        (rect(0, 0, 40, 2), Kind::Area, "Header"),
        (rect(24, 0, 13, 1), Kind::Input, "Search"),
        (rect(0, 3, 9, 9), Kind::Area, "Sidebar"),
        (rect(30, 10, 8, 1), Kind::Button, "Save"),
    ]);
    let expected = "\
The screen is wider than it is tall.
- Header across the top, 1/6 of the height. Inside it:
  - Search input at the top right, 1/3 of the width.
";
    let said = sketch.description();
    assert!(said.starts_with(expected), "{said}");
    assert!(said.contains("- Sidebar on the left side, 1/4 of the width and 3/4 of the height."), "{said}");
    assert!(said.contains("- Save button at the bottom right, 1/5 of the width."), "{said}");
}

#[test]
fn finds_rows_columns_and_grids() {
    let row = page(&[
        (rect(20, 4, 8, 1), Kind::Button, "Two"),
        (rect(10, 4, 8, 1), Kind::Button, "One"),
        (rect(30, 4, 8, 1), Kind::Button, "Three"),
    ]);
    assert!(row.description().contains("from left to right, about the same width each: One button, Two button, Three"));
    let column = page(&[
        (rect(2, 3, 20, 1), Kind::Input, "Password"),
        (rect(2, 1, 20, 1), Kind::Input, "Email"),
        (rect(2, 9, 20, 1), Kind::Text, "Far below"),
    ]);
    let said = column.description();
    assert!(said.contains("from top to bottom: Email input, Password input.\n- Text \"Far below\""), "{said}");
    let mut boxes = Vec::new();
    for ix in 0..6 {
        boxes.push((rect(1 + ix % 3 * 13, 1 + ix / 3 * 6, 12, 5), Kind::Area, "Card"));
    }
    assert!(page(&boxes).description().contains("2 rows of 3, all the same size"), "{}", page(&boxes).description());
    // With a gap in it, it is no grid.
    boxes.pop();
    assert!(!page(&boxes).description().contains("grid"));
}

#[test]
fn layouts_to_start_from_are_sound() {
    for (name, sketch) in starts() {
        assert_eq!(Sketch::read(&sketch.write()), sketch, "{name}");
        assert!(sketch.description().lines().count() > 3, "{name}");
        assert_eq!(sketch.drawing().lines().count() as i32, sketch.rows + 2, "{name}");
    }
}

#[test]
fn a_new_page_shape_keeps_every_box_on_it() {
    for (name, mut sketch) in starts() {
        let count = sketch.shapes.len();
        sketch.turn_page(32, 28);
        sketch.turn_page(64, 20);
        assert_eq!(sketch.shapes.len(), count);
        for shape in &sketch.shapes {
            assert!(rect(0, 0, 64, 20).holds(shape.at), "{name}: {shape:?}");
        }
    }
}

#[test]
fn damaged_files_are_read_as_far_as_they_go() {
    let read = Sketch::read("page\t9999\t-4\nblob\t1\t2\nbutton\t1\t2\nbutton\t-5\t2\t2147483647\t0\tOK\tgo\r\n\u{0}");
    assert_eq!((read.cols, read.rows, read.shapes.len()), (120, 6, 1));
    assert_eq!(read.shapes[0].at, rect(0, 2, 120, 1));
    assert_eq!(read.shapes[0].name, "OK go");
    assert_eq!(Sketch::read(""), Sketch::default());
    assert!(Sketch::read(&"area\t0\t0\t9\t9\t\n".repeat(5000)).shapes.len() <= 400);
}

#[test]
fn names_stay_in_one_line_and_fit() {
    let mut sketch = page(&[(rect(0, 0, 10, 3), Kind::Area, "a\tb\nc")]);
    assert_eq!(sketch.shapes[0].name, "a b c");
    sketch.rename(0, &"x".repeat(500));
    assert_eq!(sketch.shapes[0].name.len(), 80);
    assert_eq!(fit("Settings", 5), "Sett…");
    assert_eq!(fit("日本語", 4), "日…");
    assert_eq!(fit("abc", 0), "");
    assert_eq!(fit("abc", -3), "");
}

#[test]
fn a_kind_that_needs_more_room_gets_it() {
    let mut sketch = page(&[(rect(38, 11, 2, 1), Kind::Text, "")]);
    sketch.turn_into(0, Kind::Area);
    assert_eq!(sketch.shapes[0].at, rect(36, 10, 4, 2));
}

#[test]
fn changes_can_be_taken_back_and_made_again() {
    let (mut now, mut history) = (Sketch::default(), History::default());
    assert!(!history.undo(&mut now));
    for ix in 0..3 {
        history.record(now.clone());
        now.add(rect(ix * 5, 0, 4, 2), Kind::Area, "");
    }
    assert!(history.undo(&mut now) && history.undo(&mut now));
    assert_eq!(now.shapes.len(), 1);
    assert!(history.redo(&mut now));
    assert_eq!(now.shapes.len(), 2);
    history.record(now.clone());
    now.remove(0);
    assert!(!history.can_redo());
    assert!(history.undo(&mut now));
    assert_eq!(now.shapes.len(), 2);
}
