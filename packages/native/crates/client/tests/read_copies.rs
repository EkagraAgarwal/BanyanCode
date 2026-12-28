//! Finds new code that repeats old code, in real repositories on disk.

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use banyan_client::git::{Git, Scope};
use banyan_client::read::copies::{self, Pair, Reach, Report};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

struct Repo(tempfile::TempDir);

impl Repo {
    /// A repository with these files committed.
    fn new(files: &[(&str, &str)]) -> Repo {
        let repo = Repo(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo.put(files);
        repo.git(&["add", "-A"]);
        repo.git(&["-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "one"]);
        repo
    }

    fn put(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.0.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn git(&self, args: &[&str]) {
        let done = Command::new("git").args(args).current_dir(self.0.path()).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }

    fn find(&self, reach: Reach) -> Report {
        find(self.0.path(), reach)
    }
}

fn find(path: &Path, reach: Reach) -> Report {
    let git = Git::open(path).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    copies::find(&git, &changes, reach).unwrap()
}

fn lines(pair: &Pair) -> [(u32, u32); 2] {
    [(pair.new.first(), pair.new.last()), (pair.old.first(), pair.old.last())]
}

const EMAIL: &str = r#"import { log } from "../log";

export function normalizeEmail(email: string): string {
  const trimmed = email.trim().toLowerCase();
  const [name, domain] = trimmed.split("@");
  if (!name || !domain) throw new Error("That is not an email address.");
  return `${name.split("+")[0]}@${domain}`;
}

export function domainOf(email: string): string {
  return email.slice(email.indexOf("@") + 1);
}
"#;

const RENAMED: &str = r#"import { log } from "../log";
import { other } from "../other";

export const LIMIT = 5;

// Written again by an agent that did not look.
function cleanAddress(address: string): string {
  const value = address.trim().toLowerCase();
  const [local, host] = value.split("@");
  if (!local || !host) throw new Error("Not an address.");
  return `${local.split("+")[0]}@${host}`;
}
"#;

#[test]
fn finds_a_copy_with_other_names() {
    let repo = Repo::new(&[("src/users/email.ts", EMAIL), ("src/log.ts", "export function log() {}\n")]);
    repo.put(&[("src/bookings/invite.ts", RENAMED)]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs.len(), 1, "{:#?}", report.pairs);
    let pair = &report.pairs[0];
    assert_eq!((pair.new.path.as_str(), pair.old.path.as_str()), ("src/bookings/invite.ts", "src/users/email.ts"));
    assert_eq!(
        (pair.new.function.as_deref(), pair.old.function.as_deref()),
        (Some("cleanAddress"), Some("normalizeEmail"))
    );
    assert_eq!(lines(pair), [(7, 12), (3, 8)]);
    assert!(!pair.both_new);
    assert!(pair.percent() > 50 && pair.percent() < 100, "{}", pair.percent());
    let first = &pair.new.lines[1];
    let marked: Vec<&str> = first.differs.iter().map(|range| &first.text[range.clone()]).collect();
    assert_eq!(marked, ["value", "address"]);
    assert!(pair.rows.iter().all(|row| row.0 == row.1));
    assert_eq!((report.seen.files, report.seen.new_files), (3, 1));
}

#[test]
fn a_true_copy_is_all_alike_and_names_every_place() {
    let copy = EMAIL.replace("normalizeEmail", "cleanEmail");
    let repo = Repo::new(&[("a.ts", EMAIL), ("b.ts", &copy)]);
    let indented: String = EMAIL.lines().map(|line| format!("\t{line}\n")).collect();
    repo.put(&[("c.ts", &format!("namespace Mail {{\n{indented}}}\n"))]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs.len(), 1);
    let pair = &report.pairs[0];
    assert_eq!((pair.percent(), pair.old.path.as_str()), (100, "a.ts"));
    assert_eq!(pair.more.iter().map(|spot| spot.path.as_str()).collect::<Vec<_>>(), ["b.ts"]);
    assert_eq!(pair.new.lines, {
        let mut lines = pair.old.lines.clone();
        lines.iter_mut().for_each(|line| line.number += 1);
        lines
    });
}

#[test]
fn small_edits_in_the_middle_keep_one_pair() {
    let repo = Repo::new(&[("a.py", PY)]);
    let edited = PY
        .replace("def total", "def sum_up")
        .replace("        if row.open:\n", "        if row.open and row.paid:\n            seen += 1\n");
    repo.put(&[("b.py", &edited)]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs.len(), 1, "{:#?}", report.pairs);
    let pair = &report.pairs[0];
    assert_eq!(lines(pair), [(3, 13), (3, 12)]);
    let alone: Vec<_> = pair.rows.iter().filter(|row| row.1.is_none()).collect();
    assert_eq!(alone.len(), 1, "the line that only the copy has stands alone: {:?}", pair.rows);
}

const PY: &str = "import os\n\ndef total(rows, rate):\n    sum = 0\n    for row in rows:\n        if row.open:\n            sum += row.price * rate\n        else:\n            sum -= row.credit\n    if sum < 0:\n        raise ValueError(\"negative\")\n    return round(sum, 2)\n";

#[test]
fn two_new_blocks_are_one_pair() {
    let repo = Repo::new(&[("keep.ts", "export const a = 1;\n")]);
    repo.put(&[("one.ts", EMAIL), ("two.ts", RENAMED)]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs.len(), 1);
    assert!(report.pairs[0].both_new);
    assert_eq!((report.pairs[0].old.path.as_str(), report.pairs[0].new.path.as_str()), ("one.ts", "two.ts"));
}

#[test]
fn a_repeat_inside_one_new_file_is_found() {
    let repo = Repo::new(&[("keep.ts", "export const a = 1;\n")]);
    let body = EMAIL.split_once("\n\n").unwrap().1;
    repo.put(&[("one.ts", &format!("{body}\nconst between = 1;\n\n{}", body.replace("Email", "Mail")))]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs.len(), 1, "{:#?}", report.pairs);
    assert_eq!(lines(&report.pairs[0])[1].0, 1);
    assert!(lines(&report.pairs[0])[0].0 > lines(&report.pairs[0])[1].1);
}

#[test]
fn moved_code_is_not_a_copy() {
    let repo = Repo::new(&[("a.ts", EMAIL), ("b.ts", "export const b = 1;\n")]);
    std::fs::remove_file(repo.0.path().join("a.ts")).unwrap();
    // Changed enough that git does not call it a rename.
    repo.put(&[("b.ts", &format!("export const b = 1;\n{}", EMAIL.split_once("\n\n").unwrap().1))]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs, []);
    // Now one of the two new places is a move and the other is a copy.
    repo.put(&[("c.ts", EMAIL)]);
    assert_eq!(repo.find(Reach::Normal).pairs.len(), 1);
}

#[test]
fn a_moved_copy_of_existing_code_counts_as_moved() {
    let repo = Repo::new(&[("a.ts", EMAIL), ("b.ts", EMAIL)]);
    std::fs::remove_file(repo.0.path().join("a.ts")).unwrap();
    // With this much beside it, git sees a new file and not a rename.
    let around: String = (0..40).map(|ix| format!("export const berth{ix} = open(\"{ix}\");\n")).collect();
    repo.put(&[("c.ts", &format!("{around}{EMAIL}"))]);
    let report = repo.find(Reach::Normal);
    assert_eq!((report.pairs.len(), report.moved), (0, 1));
}

#[test]
fn tables_and_imports_and_licences_do_not_count() {
    let table: String = (0..30).map(|ix| format!("  {{ id: {ix}, name: \"n{ix}\", size: {ix}.5 }},\n")).collect();
    let imports: String = (0..20).map(|ix| format!("import {{ a{ix}, b{ix} }} from \"./m{ix}\";\n")).collect();
    let licence = "// Copyright someone.\n// Permission is granted to use this.\n".repeat(8);
    let text = format!("{licence}{imports}export const rows = [\n{table}];\n");
    let repo = Repo::new(&[("a.ts", &text), ("x.json", "{}\n"), ("dist/a.js", "a()\n")]);
    repo.put(&[("b.ts", &text.replace("rows", "berths"))]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs, []);
    assert_eq!((report.seen.data, report.seen.generated), (1, 1));
}

#[test]
fn similar_names_are_a_signal_of_their_own() {
    let repo = Repo::new(&[("a.ts", EMAIL), ("b.ts", "export function openPort(port: number) { return port; }\n")]);
    repo.put(&[(
        "c.ts",
        "export const normaliseEmailAddress = (text: string) => text.toUpperCase();\nexport function closePort() {}\n",
    )]);
    let report = repo.find(Reach::Normal);
    assert_eq!(report.pairs, []);
    assert_eq!(report.names.len(), 1);
    let found = &report.names[0];
    assert_eq!((found.new.name.as_str(), found.old.name.as_str()), ("normaliseEmailAddress", "normalizeEmail"));
    assert_eq!((found.new.line, found.old.line), (1, 3));
}

#[test]
fn a_change_that_does_not_match_the_disk_uses_its_own_lines() {
    let repo = Repo::new(&[("a.ts", EMAIL)]);
    repo.put(&[("b.ts", RENAMED)]);
    let git = Git::open(repo.0.path()).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    repo.put(&[("b.ts", "// all different now\n")]);
    let report = copies::find(&git, &changes, Reach::Normal).unwrap();
    assert_eq!(report.stale, ["b.ts"]);
    assert_eq!(report.pairs.len(), 1);
    assert_eq!(lines(&report.pairs[0])[0], (7, 12));
}

#[test]
fn reads_odd_files_without_trouble() {
    let repo = Repo::new(&[("a.ts", EMAIL), ("empty.ts", ""), ("crlf.ts", &EMAIL.replace('\n', "\r\n"))]);
    std::fs::write(repo.0.path().join("bin.ts"), [0u8, 159, 146, 150]).unwrap();
    std::fs::write(repo.0.path().join("big.ts"), "let a = b(c);\n".repeat(40_000)).unwrap();
    repo.put(&[("é.ts", "const é = \"ü\nlet x = `"), ("tail.ts", EMAIL.trim_end())]);
    let report = repo.find(Reach::Short);
    assert_eq!(report.pairs[0].new.path, "tail.ts");
    assert!(report.pairs[0].new.lines.iter().chain(&report.pairs[0].old.lines).all(|line| !line.text.contains('\r')));
    for place in report.pairs.iter().flat_map(|pair| [&pair.new, &pair.old]) {
        for line in &place.lines {
            assert!(line.differs.iter().all(|range| line.text.get(range.clone()).is_some()), "{line:?}");
        }
    }
}

#[test]
fn the_sample_holds_no_long_copy() {
    let sample = Sample::make(NOW).unwrap();
    let report = find(&sample.repo(), Reach::Normal);
    assert_eq!(report.pairs, []);
    let short = find(&sample.repo(), Reach::Short);
    let query = short.pairs.iter().find(|pair| pair.old.path == "src/users/user-repository.ts").unwrap();
    assert_eq!((query.new.path.as_str(), query.new.lines.len()), ("src/auth/passkeys.ts", 1));
    assert!(query.new.lines[0].text.starts_with("const [user] = await query<User>("));
    assert!(short.pairs.iter().all(|pair| pair.new.path != "src/users/email.ts"), "that one was moved");
    for pair in &short.pairs {
        println!("{} {:?} {} {:?} {}%", pair.new.path, lines(pair), pair.old.path, pair.both_new, pair.percent());
    }
    println!("{:?} {} {:?}", short.seen, short.moved, short.names);
}

#[test]
fn a_few_thousand_files_take_moments() {
    let repo = Repo::new(&[("a.ts", EMAIL)]);
    let mut files = Vec::new();
    for number in 0..3000 {
        let mut text = String::new();
        for part in 0..8 {
            text.push_str(&format!(
                "export function step{number}x{part}(input: Row{part}[]): number {{\n  let sum{part} = {number};\n  for (const row of input) {{\n    if (row.kind === \"k{part}\") sum{part} += row.size * {part};\n  }}\n  return sum{part};\n}}\n\n"
            ));
        }
        files.push((format!("src/m{}/f{number}.ts", number % 50), text));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
    repo.put(&files);
    repo.git(&["add", "-A"]);
    repo.git(&["-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "two"]);
    repo.put(&[("new.ts", RENAMED), ("more.ts", files[7].1)]);
    let git = Git::open(repo.0.path()).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    let start = Instant::now();
    let report = copies::find(&git, &changes, Reach::Normal).unwrap();
    let took = start.elapsed();
    println!("{took:?} for {} files, {} lines, {} pairs", report.seen.files, report.seen.lines, report.pairs.len());
    assert_eq!(report.seen.files, 3003);
    assert!(report.pairs.iter().any(|pair| pair.new.path == "new.ts" && pair.old.path == "a.ts"));
    assert!(took.as_secs_f32() < 4.0, "{took:?}");
}
