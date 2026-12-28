//! The scratchpad's items, and two versions of the file kept together.

use banyan_client::prompts::Folders;
use banyan_client::prompts::scratch::{
    Found, Item, Kind, Place, SAMPLE, Used, append, holds, items, merge, passage, shown, sync, tick,
};

fn texts(pad: &str) -> Vec<String> {
    items(pad).into_iter().map(|item| item.text).collect()
}

#[test]
fn finds_paragraphs_bullets_and_check_boxes() {
    let pad = "# Now\n\nA thought\nover two lines\n- one\n  goes on\n* [ ] two\n3. [x] three\n---\n-not a list\n";
    let found = items(pad);
    assert_eq!(texts(pad), ["A thought\nover two lines", "one\ngoes on", "two", "three", "-not a list"]);
    assert_eq!(found[0].kind, Kind::Paragraph);
    assert_eq!(found[1].kind, Kind::Bullet);
    assert_eq!(found[2].kind, Kind::Check { done: false });
    assert!(found[3].done());
    assert_eq!(found[1].lines, 4..6);
}

#[test]
fn code_stays_in_one_piece() {
    let pad = "Try this:\n```rust\nfn a() {\n\n- not a bullet\n}\n```\nafter\n\nnext";
    assert_eq!(texts(pad), ["Try this:\n```rust\nfn a() {\n\n- not a bullet\n}\n```\nafter", "next"]);
    assert_eq!(texts("```\nnever closed\n\nstill code"), ["```\nnever closed\n\nstill code"]);
}

#[test]
fn odd_pads_do_not_break_it() {
    for pad in ["", "\n\n", "-", "- [ ]", "- [ ]   ", "#", "***", "1.", "`"] {
        assert!(texts(pad).len() <= 1, "{pad:?}");
    }
    assert!(items("- [ ]").is_empty());
    assert_eq!(texts("- [ ] \u{1F600} größer\n\u{3000}日本"), ["\u{1F600} größer\n\u{3000}日本"]);
    assert_eq!(texts("- [link](a)"), ["[link](a)"]);
    assert_eq!(items(&"- x\n".repeat(20_000)).len(), 20_000);
}

#[test]
fn ticks_an_item_and_opens_it_again() {
    let pad = "- [ ] a\n  * b\nlong\nthought\n";
    let list = items(pad);
    let ticked = tick(pad, &list[0], true).unwrap();
    assert_eq!(ticked, "- [x] a\n  * b\nlong\nthought\n");
    assert_eq!(tick(&ticked, &items(&ticked)[0], false).unwrap(), pad);
    assert_eq!(tick("p\nq", &items("p\nq")[0], true).unwrap(), "- [x] p\n  q");
    assert_eq!(items("- [x] p\n  q")[0].text, "p\nq");
    assert_eq!(tick("other", &list[0], true), None);
}

#[test]
fn a_new_thought_joins_the_list() {
    assert_eq!(append("", " a \n b "), "- [ ] a b\n");
    assert_eq!(append("- [ ] a\n\n", "b"), "- [ ] a\n- [ ] b\n");
    assert_eq!(append("Text", "b"), "Text\n\n- [ ] b\n");
    assert_eq!(append("Text\n", "  "), "Text");
}

#[test]
fn several_items_become_one_passage() {
    let list = items("- a\n- [ ] b\n\nlonger\nthought\n\n- c\n");
    let all: Vec<&Item> = list.iter().collect();
    assert_eq!(passage(&all), "- a\n- b\n\nlonger\nthought\n\n- c");
    assert_eq!(passage(&all[..1]), "a");
    assert_eq!(passage(&[]), "");
}

#[test]
fn knows_what_the_draft_holds() {
    let item = &items("- Fix login")[0];
    assert!(holds("Hello\n- Fix login\nmore", item));
    assert!(holds("Fix login", item));
    assert!(!holds("Fix login page", item));
    assert!(!holds("Prefix login\nxFix login", item));
    assert!(holds("Fix login page, then\nFix login", item));
}

#[test]
fn search_puts_open_items_first() {
    let list = items("- [x] login a\n- [ ] Login b\n- other\n");
    assert_eq!(shown(&list, ""), [1, 2, 0]);
    assert_eq!(shown(&list, "LOGIN"), [1, 0]);
    assert_eq!(shown(&list, "b login"), [1]);
}

#[test]
fn separate_changes_are_joined() {
    let base = "a\nb\nc\nd\n";
    let merged = merge(base, "A\nb\nc\nd\n", "a\nb\nc\nd\ne\n");
    assert_eq!((merged.text.as_str(), merged.doubled), ("A\nb\nc\nd\ne\n", false));
    let merged = merge(base, "a\nb\nc\nD\n", "a\nc\nd\n");
    assert_eq!((merged.text.as_str(), merged.doubled), ("a\nc\nD\n", false));
    assert_eq!(merge(base, base, "x").text, "x");
    assert_eq!(merge(base, "x", base).text, "x");
}

#[test]
fn changes_in_one_place_are_both_kept() {
    let merged = merge("a\nb\nc\n", "a\nours\nc\n", "a\ntheirs\nc\n");
    assert_eq!((merged.text.as_str(), merged.doubled), ("a\nours\n\ntheirs\nc\n", true));
    let merged = merge("a\n", "a\nours\n", "a\ntheirs\n");
    assert_eq!((merged.text.as_str(), merged.doubled), ("a\nours\n\ntheirs\n", false));
    let merged = merge("", "same\nours", "same\ntheirs");
    assert_eq!(merged.text, "same\nours\n\ntheirs\n");
}

/// No line of either side may be missing, whatever the two edits are.
#[test]
fn merging_never_drops_a_written_line() {
    let base = ["a", "b", "c", "d"];
    let edits: Vec<Vec<String>> = (0..=4)
        .flat_map(|from| (from..=4).flat_map(move |to| (0..3).map(move |new| (from, to, new))))
        .map(|(from, to, new)| {
            let mut lines: Vec<String> = base.iter().map(ToString::to_string).collect();
            lines.splice(from..to, (0..new).map(|n| format!("new{n}")));
            lines
        })
        .collect();
    let theirs: Vec<Vec<String>> =
        edits.iter().map(|lines| lines.iter().map(|line| line.replace("new", "their")).collect()).collect();
    for ours in &edits {
        for theirs in &theirs {
            let merged = merge("a\nb\nc\nd", &ours.join("\n"), &theirs.join("\n")).text;
            for line in ours.iter().chain(theirs) {
                let written = line.starts_with("new") || line.starts_with("their");
                assert!(!written || merged.lines().any(|m| m == line), "{ours:?} {theirs:?} {merged:?}");
            }
        }
    }
}

#[test]
fn the_file_and_the_screen_stay_together() {
    let folder = std::env::temp_dir().join(format!("banyan-scratch-{}", std::process::id()));
    let path = folder.join("deep").join("scratchpad.md");
    std::fs::remove_dir_all(&folder).ok();
    assert_eq!(sync(&path, "", "").unwrap(), (String::new(), Found::Quiet));
    assert!(!path.exists());
    assert_eq!(sync(&path, "", "one").unwrap(), ("one".into(), Found::Quiet));
    std::fs::write(&path, "one\r\ntwo\r\n").unwrap();
    assert_eq!(sync(&path, "one", "one").unwrap(), ("one\ntwo\n".into(), Found::Newer));
    let both = sync(&path, "one", "zero\none").unwrap();
    assert_eq!(both, ("zero\none\ntwo\n".into(), Found::Joined));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), both.0);
    assert_eq!(sync(&path, "one", "three").unwrap().1, Found::Doubled);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(sync(&path, "three", "three").unwrap(), ("three".into(), Found::Restored));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "three");
    sync(&path, "three", "").unwrap();
    assert!(!path.exists());
    std::fs::write(&path, [0xff, 0xfe, 0]).unwrap();
    assert!(sync(&path, "", "mine").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), [0xff, 0xfe, 0]);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn remembers_what_was_used() {
    let path = std::env::temp_dir().join(format!("banyan-used-{}.json", std::process::id()));
    let list = items(SAMPLE);
    assert_eq!(list.iter().filter(|item| item.done()).count(), 1);
    let mut used = Used::load(&path);
    assert!(!used.has(&list[0]));
    used.add(list[0].text.clone());
    used.save(&path).unwrap();
    assert!(Used::load(&path).has(&list[0]));
    (0..600).for_each(|n| used.add(n.to_string()));
    assert!(!used.has(&list[0]));
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(Used::load(&path), Used::default());
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn no_open_project_uses_the_users_own_folder() {
    let folders = Folders { shared: "/me/prompts".into(), project: ".banyancode/prompts".into() };
    assert!(Place::new(&folders, " ").pad.starts_with("/me/prompts"));
    let folders = Folders { shared: "/me/prompts".into(), project: "/work/app/.banyancode/prompts".into() };
    let place = Place::new(&folders, "/work/app");
    assert_eq!(place.pad, folders.project.join("scratchpad.md"));
    assert!(place.used.starts_with("/me/prompts/scratchpad"));
}
