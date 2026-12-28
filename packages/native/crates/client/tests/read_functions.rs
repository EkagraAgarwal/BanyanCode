//! Changes by function, on snippets and on the sample repository.

use banyan_client::change::LineKind;
use banyan_client::git::{Git, Scope};
use banyan_client::read::functions::lex::{Language, Tokens};
use banyan_client::read::functions::lines::Row;
use banyan_client::read::functions::parse::{Arity, Kind, parse};
use banyan_client::read::functions::uses::UseKind;
use banyan_client::read::functions::{Change, FileText, Move, Report, What, compare, read};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

fn names(source: &str, language: Language) -> Vec<String> {
    let parsed = parse(source, language);
    parsed
        .symbols
        .iter()
        .map(|symbol| {
            let kind = symbol.kind.label();
            let shown = if symbol.exported { "+" } else { "-" };
            let owner = if symbol.owner.is_empty() { String::new() } else { format!("{}.", symbol.owner) };
            format!("{shown}{kind} {owner}{}", symbol.name)
        })
        .collect()
}

fn signature(source: &str, language: Language, name: &str) -> String {
    let parsed = parse(source, language);
    let symbol = parsed.symbols.iter().find(|symbol| symbol.name == name).unwrap();
    source[symbol.signature.clone()].to_owned()
}

fn whole(source: &str, language: Language, name: &str) -> String {
    let parsed = parse(source, language);
    let symbol = parsed.symbols.iter().find(|symbol| symbol.name == name).unwrap();
    source[symbol.whole.clone()].to_owned()
}

fn file(path: &str, old: &str, new: &str) -> FileText {
    FileText { path: path.into(), old_path: path.into(), old: old.into(), new: new.into() }
}

fn one(path: &str, old: &str, new: &str) -> Vec<(What, String)> {
    let report = compare(vec![file(path, old, new)]);
    report.changes.into_iter().map(|change| (change.what, change.name)).collect()
}

fn find<'a>(report: &'a Report, name: &str) -> &'a Change {
    report.changes.iter().find(|change| change.name == name).unwrap_or_else(|| panic!("no change of {name}"))
}

#[test]
fn strings_and_comments_hide_brackets() {
    let source = r#"
// function no() {
const a = "}{" + '\'{' + `x ${call({ a: `in ${deep}` })} } {`; /* { */
const b = /[/"{]+/g.test(a) ? a / 2 / 1 : <p>Don't {b}</p>;
"#;
    let tokens = Tokens::read(source, Language::Script);
    assert!(tokens.balanced);
    let words: Vec<_> = (0..tokens.len()).filter_map(|ix| tokens.word(ix)).collect();
    assert!(words.contains(&"call") && words.contains(&"deep") && !words.contains(&"no"), "{words:?}");
    assert_eq!(names(source, Language::Script), ["-constant a", "-constant b"]);

    let rust = r##"fn a<'x>(v: &'x str) -> char { let _ = r#"}"{"#; /* { /* } */ { */ if v == "\"{" { '{' } else { '\'' } }
fn b() {}"##;
    assert!(Tokens::read(rust, Language::Rust).balanced);
    assert_eq!(names(rust, Language::Rust), ["-function a", "-function b"]);

    let python = "def a():\n    '''\ndef no():\n    '''\n    return f\"{b(1)} {{\" # )\n\ndef b(x): pass\n";
    assert!(Tokens::read(python, Language::Python).balanced);
    assert_eq!(names(python, Language::Python), ["+function a", "+function b"]);

    let go = "package a\nfunc a() string { return `}\n{` + \"}\" + string('{') }\nfunc b() {}\n";
    assert!(Tokens::read(go, Language::Go).balanced);
    assert_eq!(names(go, Language::Go), ["-function a", "-function b"]);
}

#[test]
fn reads_typescript() {
    let source = r#"import { x } from "./x"
import type { Y } from "./y"

/** Adds. */
export async function add<T extends { id: string }>(a: T, b = 1): Promise<{ sum: number }> {
  return { sum: b }
}
export const pick = (a: Map<string, number>, ...rest: string[]): ((b: string) => void) => {
  return () => {}
}
const double = async (n) => n * 2
let count: number
export const limits = { most: 3, run() { return 1 } }
export type Id<T> = T extends string
  ? T
  : never
type Short = "a" | "b"
export interface Shape {
  area(): number
}
export enum Color { Red, Green }
@sealed
export class Store<T> extends Base<{ a: T }> implements Shape {
  static size = 1
  #secret = 2
  private onClick = (event: Event) => { this.go(event) }
  constructor(private readonly db: Db) { super() }
  @log("x") get value(): { a: T } { return this.a }
  async *walk(): AsyncGenerator<T> {}
  private go(event: Event) {}
  [Symbol.iterator]() {}
  abstract area(): number
}
function over(a: string): string
function over(a: number): number
function over(a: any) { return a }
export default function () {}
export { double as twice }
"#;
    assert_eq!(
        names(source, Language::Script),
        [
            "+function add",
            "+function pick",
            "+function double",
            "-constant count",
            "+constant limits",
            "+type Id",
            "-type Short",
            "+type Shape",
            "+type Color",
            "+class Store",
            "-method Store.onClick",
            "+method Store.constructor",
            "+method Store.value",
            "+method Store.walk",
            "-method Store.go",
            "+method Store.[Symbol.iterator]",
            "+method Store.area",
            "-function over",
            "-function over",
            "-function over",
            "+function default",
        ]
    );
    let sign = |name| signature(source, Language::Script, name);
    assert_eq!(
        sign("add"),
        "export async function add<T extends { id: string }>(a: T, b = 1): Promise<{ sum: number }>"
    );
    assert_eq!(sign("pick"), "export const pick = (a: Map<string, number>, ...rest: string[]): ((b: string) => void)");
    assert_eq!(sign("value"), "get value(): { a: T }");
    assert_eq!(sign("limits"), "export const limits");
    assert!(whole(source, Language::Script, "add").starts_with("/** Adds. */"));
    assert!(whole(source, Language::Script, "Id").ends_with("never"));
    assert!(whole(source, Language::Script, "Store").starts_with("@sealed"));
    let parsed = parse(source, Language::Script);
    let arity = |name: &str| parsed.symbols.iter().find(|symbol| symbol.name == name).unwrap().arity;
    assert_eq!(arity("add"), Some(Arity { least: 1, most: Some(2) }));
    assert_eq!(arity("pick"), Some(Arity { least: 1, most: None }));
}

#[test]
fn reads_blocks_with_titles() {
    let source = r#"describe("math", () => {
  const helper = () => 1;
  it("adds", async () => { expect(helper()).toBe(1); });
  it.skip("divides", () => {});
});
routes.get("/a", async (c) => c.text("a"));
app.use("/b", guard);
"#;
    assert_eq!(
        names(source, Language::Script),
        [
            "-block describe(\"math\")",
            "-block math.it(\"adds\")",
            "-block math.it.skip(\"divides\")",
            "-block routes.get(\"/a\")",
        ]
    );
}

#[test]
fn reads_rust() {
    let source = r#"//! Module docs.
use std::{fmt, io};

/// Adds.
#[inline]
pub(crate) fn add<F: Fn(u8) -> u8>(a: u8, f: F) -> u8 where F: Send, { f(a) }
pub const MAX: [u8; 2] = [1; 2];
static mut COUNT: u32 = 0;
pub struct Point(pub u8, u8);
pub struct Grid<const N: usize> { cells: [u8; N] }
#[derive(Debug)]
enum Side { Left, Right }
pub trait Draw { const X: u8; type Out; fn draw(&self); fn twice(&self) { self.draw() } }
impl<'a, T: Clone> Store<'a, T> where T: Copy {
    pub async fn open(&'a mut self, at: u8) -> Vec<T> { vec![] }
    unsafe extern "C" fn raw() {}
}
impl fmt::Display for Point { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) } }
macro_rules! twice { ($a:expr) => { $a; $a }; }
mod tests {
    #[test]
    fn works() {}
}
"#;
    assert_eq!(
        names(source, Language::Rust),
        [
            "+function add",
            "+constant MAX",
            "-constant COUNT",
            "+type Point",
            "+type Grid",
            "-type Side",
            "+type Draw",
            "+constant Draw.X",
            "+method Draw.draw",
            "+method Draw.twice",
            "+method Store.open",
            "-method Store.raw",
            "+method fmt::Display for Point.fmt",
            "-function twice",
            "-function tests.works",
        ]
    );
    let sign = |name| signature(source, Language::Rust, name);
    assert_eq!(sign("add"), "pub(crate) fn add<F: Fn(u8) -> u8>(a: u8, f: F) -> u8 where F: Send,");
    assert_eq!(sign("Point"), "pub struct Point");
    assert_eq!(sign("MAX"), "pub const MAX: [u8; 2]");
    assert!(whole(source, Language::Rust, "add").starts_with("/// Adds.\n#[inline]"));
    let parsed = parse(source, Language::Rust);
    let open = parsed.symbols.iter().find(|symbol| symbol.name == "open").unwrap();
    assert_eq!(open.arity, Some(Arity { least: 1, most: Some(1) }));
}

#[test]
fn reads_python() {
    let source = r#"import os

LIMIT = 3
names: list[str] = []

if os.name == "nt":
    def hidden(): pass

# Adds two numbers.
@cache
async def add(a: int, *, b: int = 2, c) -> dict[str, int]:
    text = """
not the end
"""
    if a:
        return {}

    return {"a": a}

class Store(Base):
    size = 1

    def __init__(self, db):
        self.db = db

    @property
    def value(self): return 1

    def _private(self,
                 a,
                 b=1):
        return a
def last(): return 1
"#;
    assert_eq!(
        names(source, Language::Python),
        [
            "+constant LIMIT",
            "+constant names",
            "+function add",
            "+class Store",
            "+method Store.__init__",
            "+method Store.value",
            "-method Store._private",
            "+function last",
        ]
    );
    assert_eq!(signature(source, Language::Python, "add"), "async def add(a: int, *, b: int = 2, c) -> dict[str, int]");
    let add = whole(source, Language::Python, "add");
    assert!(add.starts_with("# Adds two numbers.\n@cache") && add.ends_with("return {\"a\": a}"), "{add}");
    let parsed = parse(source, Language::Python);
    let arity = |name: &str| parsed.symbols.iter().find(|symbol| symbol.name == name).unwrap().arity;
    assert_eq!(arity("add"), Some(Arity { least: 2, most: Some(3) }));
    assert_eq!(arity("_private"), Some(Arity { least: 1, most: Some(2) }));
}

#[test]
fn reads_go() {
    let source = r#"package harbor

import (
	"fmt"
)

// Limits.
const (
	Most = 3
	least = iota +
		1
)

type Store[K comparable] struct {
	items map[K]string
}

type (
	ID string
	reader interface{ Read() error }
)

func New(a, b int, rest ...string) (*Store[int], struct{ ok bool }) {
	return nil, struct{ ok bool }{true}
}

func (s *Store[K]) Get(key K) interface{} { return s.items[key] }

func Map[T any](items []T, f func(T) T) []T {
	return items
}
"#;
    assert_eq!(
        names(source, Language::Go),
        [
            "+constant Most",
            "-constant least",
            "+type Store",
            "+type ID",
            "-type reader",
            "+function New",
            "+method Store.Get",
            "+function Map",
        ]
    );
    assert_eq!(
        signature(source, Language::Go, "New"),
        "func New(a, b int, rest ...string) (*Store[int], struct{ ok bool })"
    );
    assert_eq!(signature(source, Language::Go, "Store"), "type Store[K comparable] struct");
    let parsed = parse(source, Language::Go);
    assert_eq!(
        parsed.symbols.iter().find(|symbol| symbol.name == "New").unwrap().arity,
        Some(Arity { least: 2, most: None })
    );
}

#[test]
fn tells_kinds_of_change_apart() {
    let old = "export function a(x: number) {\n  return x;\n}\n\nfunction b() {\n  return 1;\n}\n\n// Says c.\nfunction c() {\n  return [1, 2];\n}\n\nfunction gone() {}\n";
    let new = "export function a(x: number, y?: number) {\n  return x;\n}\n\nfunction b() {\n  return 2;\n}\n\n// Says more.\nfunction c() {\n  return [1, 2];\n}\n\nexport const fresh = 1;\n";
    assert_eq!(
        one("a.ts", old, new),
        [
            (What::Signature, "a".into()),
            (What::Removed, "gone".into()),
            (What::Added, "fresh".into()),
            (What::Body, "b".into()),
            (What::Comments, "c".into()),
        ]
    );
    let wrapped = new.replace("[1, 2]", "[\n    1,\n    2,\n  ]");
    assert_eq!(one("a.ts", new, &wrapped), [(What::Spacing, "c".into())]);
    assert_eq!(one("a.ts", new, new), []);
    let hidden = new.replace("export function a", "function a");
    assert_eq!(one("a.ts", new, &hidden), [(What::Signature, "a".into())]);
}

#[test]
fn indentation_is_code_in_python() {
    let old = "def f(items):\n    for item in items:\n        use(item)\n        done()\n";
    let new = "def f(items):\n    for item in items:\n        use(item)\n    done()\n";
    assert_eq!(one("a.py", old, new), [(What::Body, "f".into())]);
    // A whole function that moves into a class keeps its own indentation.
    let wider = "def f(items):\n    for item in items:\n        use( item )\n        done()\n";
    assert_eq!(one("a.py", old, wider), [(What::Spacing, "f".into())]);
}

const LONG: &str = "(items: string[]): string {\n  const seen = new Set<string>();\n  for (const item of items) {\n    if (seen.has(item)) return item;\n    seen.add(item);\n  }\n  return \"\";\n}\n";

#[test]
fn follows_moves_and_renames() {
    let old = format!("export function firstTwice{LONG}\nexport function other() {{\n  return 1;\n}}\n");
    let renamed = old.replace("firstTwice", "findRepeat");
    let report = compare(vec![file("a.ts", &old, &renamed)]);
    let change = find(&report, "findRepeat");
    assert_eq!((change.what, change.renamed.as_deref()), (What::Renamed, Some("firstTwice")));
    assert_eq!(report.changes.len(), 1);

    let left = "export function other() {\n  return 1;\n}\n";
    let taken = format!("export function firstTwice{LONG}");
    let report = compare(vec![file("a.ts", &old, left), file("b.ts", "", &taken)]);
    let change = find(&report, "firstTwice");
    assert_eq!((change.what, change.moved), (What::Moved, Some(Move::File)));
    assert_eq!((change.added, change.removed), (0, 0));
    assert_eq!(change.old.as_ref().unwrap().path, "a.ts");

    let swapped = format!("{left}\n{taken}");
    let report = compare(vec![file("a.ts", &old, &swapped)]);
    assert_eq!(report.changes.len(), 1, "{:?}", report.changes);
    assert_eq!((report.changes[0].what, report.changes[0].moved), (What::Moved, Some(Move::Order)));

    // Another function that happens to share the name is not a move.
    let unlike = "export function firstTwice(a: number, b: number) {\n  console.log(a * b);\n}\n";
    let report = compare(vec![file("a.ts", &old, left), file("b.ts", "", unlike)]);
    let whats: Vec<_> = report.changes.iter().map(|change| change.what).collect();
    assert_eq!(whats, [What::Removed, What::Added]);
}

#[test]
fn a_class_reports_its_methods_apart() {
    let old = "class A {\n  size = 1;\n  one() {\n    return 1;\n  }\n  two() {\n    return 2;\n  }\n}\n";
    let new = old.replace("return 2", "return 3");
    let report = compare(vec![file("a.ts", old, &new)]);
    assert_eq!(report.changes.len(), 1);
    assert_eq!((report.changes[0].what, report.changes[0].owner.as_str()), (What::Body, "A"));
    // Wholly new, it is one row that holds everything.
    let report = compare(vec![file("a.ts", "", old)]);
    assert_eq!(report.changes.len(), 1);
    assert_eq!((report.changes[0].added, report.changes[0].kind), (9, Kind::Class));
}

fn demo(scope: Scope) -> (Sample, Report) {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let base = git.base(scope).unwrap();
    let changes = git.changes(scope).unwrap();
    let report = read(&git, &changes, Some(&base)).unwrap();
    (sample, report)
}

#[test]
fn reads_the_sample_by_function() {
    let (sample, report) = demo(Scope::Uncommitted);
    let create = find(&report, "createSession");
    assert_eq!(create.what, What::Signature);
    assert_eq!(
        create.old.as_ref().unwrap().signature,
        "export function createSession(userId: string, opts: { passkey: boolean }): string"
    );
    assert_eq!((create.new.as_ref().unwrap().line, create.added, create.removed), (11, 3, 2));
    assert_eq!(
        create.callers().unwrap(),
        "3 places call createSession. 1 of them did not change: src/auth/password-login.ts:10."
    );
    let uses = create.uses.as_ref().unwrap();
    assert_eq!(uses.places[0].within.as_deref(), Some("loginWithPassword"));
    assert_eq!(uses.places[0].code(), "return createSession(user.id, { passkey: false });");
    assert!(uses.places.iter().all(|place| !place.misfit));

    let email = find(&report, "normalizeEmail");
    assert_eq!((email.what, email.moved, email.added), (What::Moved, Some(Move::File), 0));
    assert_eq!(email.new.as_ref().unwrap().path, "src/users/email.ts");
    assert_eq!(email.callers().unwrap(), "1 place calls normalizeEmail.");

    let legacy = find(&report, "legacyToken");
    assert_eq!((legacy.what, legacy.exported()), (What::Removed, Some(true)));
    assert_eq!(legacy.callers().unwrap(), "No file uses the name legacyToken any more.");

    // Skipping a test keeps its title and changes how it is called.
    let skipped = find(&report, "test.skip(\"a changed cookie is refused\")");
    assert_eq!((skipped.what, skipped.removed, skipped.added), (What::Signature, 1, 1));
    assert_eq!(find(&report, "test(\"an empty cookie is refused\")").what, What::Removed);
    assert_eq!(find(&report, "MAX_AGE").what, What::Body);
    assert_eq!(find(&report, "bookingConfirmationCopy").what, What::Body);
    assert_eq!(find(&report, "router.ts").what, What::Outside);
    assert!(report.changes.iter().all(|change| change.name != "loginWithPassword"));
    assert_eq!(
        report.skipped.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
        ["docs/passkeys.md", "package.json"]
    );
    assert!(report.unsure.is_empty());
    drop(sample);
}

#[test]
fn every_changed_line_of_the_sample_is_in_one_place() {
    for scope in [Scope::Uncommitted, Scope::Branch] {
        let sample = Sample::make(NOW).unwrap();
        let git = Git::open(sample.repo()).unwrap();
        let changes = git.changes(scope).unwrap();
        let report = read(&git, &changes, Some(&git.base(scope).unwrap())).unwrap();
        for change in &changes {
            if report.skipped.iter().any(|file| file.path == change.path) {
                continue;
            }
            for line in change.lines().filter(|line| line.kind == LineKind::Added && !line.text.trim().is_empty()) {
                let holds = |found: &&Change| {
                    let here = found.new.as_ref().is_some_and(|place| place.path == change.path);
                    here && found.rows.iter().any(|row| matches!(row, Row::Line { new, .. } if *new == line.new))
                };
                assert_eq!(report.changes.iter().filter(holds).count(), 1, "{}: {line:?}", change.path);
            }
        }
    }
}

#[test]
fn works_out_the_old_side_without_a_base() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    let with = read(&git, &changes, Some("HEAD")).unwrap();
    let without = read(&git, &changes, None).unwrap();
    assert_eq!(with.files, without.files);
    std::fs::write(sample.repo().join("src/auth/session.ts"), "export const other = 1;\n").unwrap();
    let late = read(&git, &changes, None).unwrap();
    let skipped = late.skipped.iter().find(|file| file.path == "src/auth/session.ts").unwrap();
    assert_eq!(skipped.why, "The file on disk no longer matches these changes.");
    assert!(late.changes.iter().all(|change| change.name != "createSession"));
}

#[test]
fn flags_calls_that_no_longer_fit() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let write = |path: &str, text: &str| std::fs::write(sample.repo().join(path), text).unwrap();
    let old = git.file(None, "src/users/email.ts").unwrap();
    write("src/users/email.ts", &old.replace("(email: string)", "(email: string, strict: boolean)"));
    write(
        "src/users/import.ts",
        "import { normalizeEmail as clean } from \"./email\";\nconst list = [\"a@b\"];\nlist.map(clean);\nclean(...list);\nclean(list[0], true);\nclean(list[0]);\n",
    );
    // Same name, own function: not a caller.
    write("src/users/own.ts", "function normalizeEmail(a: string) { return a; }\nnormalizeEmail(\"a\");\n");
    let changes = git.changes(Scope::Uncommitted).unwrap();
    let report = read(&git, &changes, Some("HEAD")).unwrap();
    let email = find(&report, "normalizeEmail");
    assert_eq!(email.what, What::Signature);
    let uses = email.uses.as_ref().unwrap();
    let misfits: Vec<_> = uses.places.iter().filter(|place| place.misfit).map(|p| (p.path.as_str(), p.line)).collect();
    assert_eq!(misfits, [("src/auth/password-login.ts", 6), ("src/users/import.ts", 6)]);
    assert!(uses.places.iter().all(|place| place.path != "src/users/own.ts"));
    assert_eq!(uses.places.iter().filter(|place| place.kind == UseKind::Mention).count(), 1);
    assert_eq!(uses.places.iter().filter(|place| place.kind == UseKind::Import).count(), 2);
    assert!(email.callers().unwrap().ends_with("2 places pass a number of arguments it does not take."));
}
