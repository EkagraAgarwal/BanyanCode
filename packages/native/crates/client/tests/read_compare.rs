//! Reads the noise out of real changes.

use std::collections::HashSet;

use banyan_client::change::{self, FileChange, LineKind};
use banyan_client::git::{Git, Scope};
use banyan_client::read::compare::{self, Analysis, At, Class, Count, Row, Shown, View, What, analyze, rows, wrap};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

fn sample() -> (Vec<FileChange>, Analysis) {
    let sample = Sample::make(NOW).unwrap();
    let files = Git::open(sample.repo()).unwrap().changes(Scope::Uncommitted).unwrap();
    let found = analyze(&files);
    (files, found)
}

fn file(files: &[FileChange], path: &str) -> usize {
    files.iter().position(|file| file.path == path).unwrap()
}

/// One hunk with these lines, each starting with its marker.
fn diff(files: &[(&str, &str)]) -> Vec<FileChange> {
    let text: String = files
        .iter()
        .map(|(path, body)| {
            let body = body.trim_matches('\n');
            let old = body.lines().filter(|line| !line.starts_with('+')).count();
            let new = body.lines().filter(|line| !line.starts_with('-')).count();
            format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,{old} +1,{new} @@\n{body}\n")
        })
        .collect();
    change::parse(&text)
}

#[test]
fn finds_the_function_that_moved_in_the_sample() {
    let (files, found) = sample();
    let (login, email) = (file(&files, "src/auth/password-login.ts"), file(&files, "src/users/email.ts"));
    assert_eq!(found.blocks.len(), 1, "{:?}", found.blocks);
    let block = found.blocks[0];
    assert_eq!((block.from.file, block.from.start, block.from.end), (login, 4, 9));
    assert_eq!((block.to.file, block.to.start, block.to.end), (email, 1, 6));
    assert_eq!((block.same, block.edited), (6, 0));
    assert_eq!(found.files[email].read, 0);
    assert_eq!(found.files[email].sentence(), "6 changed lines, nothing left to read: 6 only moved");
    // The new import, and the empty line after the function.
    assert_eq!(found.files[login], Count { changed: 8, read: 1, moved: 6, spacing: 1 });
}

#[test]
fn finds_the_spacing_in_the_sample() {
    let (files, found) = sample();
    let router = file(&files, "src/http/router.ts");
    assert_eq!(found.files[router], Count { changed: 6, read: 2, moved: 0, spacing: 4 });
    assert_eq!(found.files[router].sentence(), "6 changed lines, 2 to read: 4 only spacing");
}

#[test]
fn every_changed_line_is_counted_once() {
    let (files, found) = sample();
    let lines: usize = files.iter().map(|file| file.added() + file.removed()).sum();
    assert_eq!(found.total.changed, lines);
    assert_eq!(found.total.read + found.total.moved + found.total.spacing, lines);
    let order = found.order(&files);
    assert!(order.windows(2).all(|pair| found.files[pair[0]].read >= found.files[pair[1]].read));
    assert_eq!(order.len(), files.len());
}

#[test]
fn every_line_is_drawn_once_in_every_view() {
    let (files, found) = sample();
    for (ix, change) in files.iter().enumerate() {
        for split in [false, true] {
            let mut lines = Vec::new();
            for row in rows(change, &found, ix, View { split, ..View::default() }, &HashSet::new()) {
                match row {
                    Row::One { hunk, line } => lines.push((hunk, line)),
                    Row::Two { hunk, old, new } if old == new => lines.extend(old.map(|line| (hunk, line))),
                    Row::Two { hunk, old, new } => lines.extend(old.into_iter().chain(new).map(|line| (hunk, line))),
                    _ => {}
                }
            }
            lines.sort_unstable();
            let all: Vec<_> = change
                .hunks
                .iter()
                .enumerate()
                .flat_map(|(hunk, lines)| (0..lines.lines.len()).map(move |line| (hunk, line)))
                .collect();
            assert_eq!(lines, all, "{} split: {split}", change.path);
        }
    }
}

const MOVED: &str = "
-export function price(berth: Berth, nights: number) {
-  const base = berth.length * RATE;
-  const total = base * nights;
-  return Math.round(total);
-}
";

#[test]
fn an_edit_inside_moved_code_is_still_read() {
    let files = diff(&[
        ("src/a.ts", MOVED),
        (
            "src/b.ts",
            "
+    export function price(berth: Berth, nights: number) {
+      const base = berth.length * RATE;
+      const total = base * nights * 2;
+      return Math.round(total);
+    }
",
        ),
    ]);
    let found = analyze(&files);
    assert_eq!(found.blocks.len(), 1);
    assert_eq!((found.blocks[0].same, found.blocks[0].edited), (4, 2));
    assert_eq!(found.total, Count { changed: 10, read: 2, moved: 8, spacing: 0 });
    let edited = At { file: 1, hunk: 0, line: 2 };
    assert_eq!(found.at(edited).pair, Some(At { file: 0, hunk: 0, line: 2 }));
    let marks = compare::changed_words(&files, &found, edited);
    assert_eq!(
        marks.iter().map(|mark| &files[1].hunks[0].lines[2].text[mark.clone()]).collect::<String>().trim(),
        "* 2"
    );
    // With moved code hidden the edit stays in view between two folds.
    let shown = rows(&files[1], &found, 1, View { hide_moved: true, ..View::default() }, &HashSet::new());
    assert!(matches!(shown[1], Row::Head { what: What::Came(0), lines: 2, open: Some(false), .. }), "{shown:?}");
    assert_eq!(shown[2], Row::One { hunk: 0, line: 2 });
    assert!(matches!(shown[3], Row::Head { lines: 2, .. }));
    let Row::Head { fold, .. } = shown[1] else { unreachable!() };
    let opened = rows(&files[1], &found, 1, View { hide_moved: true, ..View::default() }, &HashSet::from([fold]));
    assert_eq!(opened.len(), shown.len() + 2);
    assert_eq!(compare::find(&files[1], &opened, false, 2), Some(3));
}

#[test]
fn a_block_can_gain_a_line_on_the_way() {
    let files = diff(&[
        ("src/a.ts", MOVED),
        (
            "src/b.ts",
            "
+export function price(berth: Berth, nights: number) {
+  const base = berth.length * RATE;
+  if (nights < 1) throw new Error(\"Stay a night.\");
+  const total = base * nights;
+  return Math.round(total);
+}
",
        ),
    ]);
    let found = analyze(&files);
    assert_eq!(found.blocks.len(), 1, "{:?}", found.blocks);
    assert_eq!(found.total, Count { changed: 11, read: 1, moved: 10, spacing: 0 });
}

#[test]
fn short_or_common_pieces_are_not_called_moved() {
    let files = diff(&[
        ("src/a.ts", "-  }\n-  });\n-}\n-return 1;"),
        ("src/b.ts", "+  }\n+  });\n+}\n+return 1;"),
        ("src/c.ts", "-import { something } from \"./somewhere\";\n-import { other } from \"./other-place\";"),
        ("src/d.ts", "+import { something } from \"./somewhere\";\n+import { other } from \"./other-place\";"),
    ]);
    let found = analyze(&files);
    assert!(found.blocks.is_empty(), "{:?}", found.blocks);
    assert_eq!(found.total.read, 12);
}

#[test]
fn indented_code_is_spacing_and_not_a_move() {
    let old: String = (0..400).map(|ix| format!("-  step{ix}(value{ix});\n-\n")).collect();
    let new: String = (0..400).map(|ix| format!("+    step{ix}(value{ix});\n+\n")).collect();
    let files = diff(&[("src/a.ts", &format!("-before();\n{old}+after();\n{new}"))]);
    let found = analyze(&files);
    assert!(found.blocks.is_empty());
    assert_eq!(found.total, Count { changed: 1602, read: 2, moved: 0, spacing: 1600 });
    let python = diff(&[("a.py", "-return total(value)\n+    return total(value)")]);
    assert_eq!(analyze(&python).total.read, 2, "indentation is structure in Python");
    let shown = rows(&files[0], &found, 0, View { hide_spacing: true, ..View::default() }, &HashSet::new());
    assert!(shown.len() < 8, "{}", shown.len());
}

#[test]
fn edited_lines_are_paired_with_what_they_were() {
    let files = diff(&[(
        "src/a.ts",
        " const a = 1;\n-const limit = rate * 60;\n-old.gone(now);\n+const limit = rate * 60 * 24;\n+brand.new(thing, here);\n const b = 2;",
    )]);
    let found = analyze(&files);
    let at = |line| At { file: 0, hunk: 0, line };
    assert_eq!(found.at(at(1)).pair, Some(at(3)));
    assert_eq!(found.at(at(2)).pair, None);
    assert_eq!(found.at(at(0)).class, Class::Context);
    let split = rows(&files[0], &found, 0, View { split: true, ..View::default() }, &HashSet::new());
    assert_eq!(split[2], Row::Two { hunk: 0, old: Some(1), new: Some(3) });
    assert_eq!(split[3], Row::Two { hunk: 0, old: Some(2), new: Some(4) });
}

#[test]
fn line_endings_alone_are_spacing() {
    let files = diff(&[("src/a.ts", "-const a = 1;\n-const b = 2;\n+const a = 1;\n+const b = 2;")]);
    assert_eq!(analyze(&files).total, Count { changed: 4, read: 0, moved: 0, spacing: 4 });
}

#[test]
fn very_big_changes_finish() {
    let old: String = (0..15_000).map(|ix| format!("-  value.number{} = read({});\n", ix % 700, ix % 13)).collect();
    let new: String =
        (0..15_000).map(|ix| format!("+  value.count{} = read({}, true);\n", ix % 900, ix % 17)).collect();
    let started = std::time::Instant::now();
    let found = analyze(&diff(&[("a.ts", &format!("{old}{new}")), ("b.ts", &new), ("c.ts", &old)]));
    assert_eq!(found.total.changed, 60_000);
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn says_what_is_left() {
    let say = |changed, read, moved, spacing| Count { changed, read, moved, spacing }.sentence();
    assert_eq!(say(128, 61, 12, 55), "128 changed lines, 61 to read: 12 only moved, 55 only spacing");
    assert_eq!(say(3, 3, 0, 0), "3 changed lines, all to read");
    assert_eq!(say(1, 0, 0, 1), "1 changed line, nothing left to read: 1 only spacing");
    assert_eq!(say(0, 0, 0, 0), "No changed lines");
}

#[test]
fn draws_tabs_and_wraps_long_lines() {
    let shown = Shown::of("\ta\tb");
    assert_eq!(shown.text, "    a   b");
    assert_eq!(shown.range(&(3..4)), 8..9);
    assert_eq!(shown.range(&(1..2)), 4..5);
    assert_eq!(Shown::of(&"x".repeat(2_500)).cut, 500);
    let text = "const answer = await fetch(address, options);";
    let pieces = wrap(text, 20);
    assert_eq!(pieces.iter().map(|piece| &text[piece.clone()]).collect::<String>(), text);
    assert!(pieces.iter().all(|piece| piece.len() <= 20));
    assert_eq!(&text[pieces[0].clone()], "const answer = ");
    assert_eq!(wrap("", 20), [0..0]);
    let wide = "日本語".repeat(20);
    assert!(wrap(&wide, 10).iter().all(|piece| wide.get(piece.clone()).is_some_and(|text| text.chars().count() <= 5)));
}

#[test]
fn an_empty_change_is_fine() {
    assert_eq!(analyze(&[]), Analysis::default());
    let bare = [FileChange { path: "a.png".into(), binary: true, ..Default::default() }];
    let found = analyze(&bare);
    assert_eq!(found.files, [Count::default()]);
    assert!(bare[0].lines().all(|line| line.kind == LineKind::Context));
    assert!(rows(&bare[0], &found, 0, View::default(), &HashSet::new()).is_empty());
}
