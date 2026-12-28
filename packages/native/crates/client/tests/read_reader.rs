use std::collections::HashSet;

use banyan_client::change::{FileStatus, parse};
use banyan_client::git::{Git, Scope};
use banyan_client::read::reader::{
    Family, FileRow, Files, Mark, Opened, Page, Side, columns, enclosing, folds, open, outline, slice, uncover, visible,
};
use banyan_client::sample::Sample;

/// `name kind first-last depth`, with lines counted from one.
fn names(text: &str, path: &str) -> Vec<String> {
    outline(text, Family::of(path))
        .iter()
        .map(|s| format!("{} {} {}-{} {}", s.name, s.kind.word(), s.line + 1, s.end + 1, s.depth))
        .collect()
}

fn ranges(text: &str, path: &str) -> Vec<(u32, u32)> {
    folds(text, Family::of(path)).iter().map(|fold| (fold.start + 1, fold.end + 1)).collect()
}

const TYPESCRIPT: &str = r#"import { a } from "b";

// function commented() {
export interface Shape<T = {}> {
  size: number;
}
type Pair = { left: string } | {
  right: string;
};
export const total = (items: number[]): number => {
  const text = `not ${items.map((i) => { return `${i}`; })} function inner() {
  }`;
  return items.length / 2;
};
export default async function load(
  url: string,
): Promise<{ ok: boolean }> {
  const pattern = /["'`{]/g;
  function nested(): { a: number } {
    return { a: 1 };
  }
  return { ok: pattern.test(url) };
}
export abstract class Box extends Base {
  #count = 0;
  static async *open(path: string) {
    yield path;
  }
  get size() {
    return this.#count;
  }
  #hide() {
    if (this.size) {
      return;
    }
  }
  onClick = (event: Event) => {
    event.stop();
  };
  abstract later(): void;
}
const limit = 3;
describe("a box's lid", () => {
  test('opens', async () => {
    expect(1).toBe(1);
  });
});
"#;

#[test]
fn reads_typescript() {
    assert_eq!(
        names(TYPESCRIPT, "a.ts"),
        [
            "Shape type 4-6 0",
            "Pair type 7-9 0",
            "total function 10-14 0",
            "load function 15-23 0",
            "nested function 19-21 1",
            "Box class 24-41 0",
            "open function 26-28 1",
            "size function 29-31 1",
            "#hide function 32-36 1",
            "onClick function 37-39 1",
            "a box's lid test 43-47 0",
            "opens test 44-46 1",
        ]
    );
}

#[test]
fn folds_typescript_by_its_brackets() {
    let found = ranges(TYPESCRIPT, "a.ts");
    for fold in [(4, 5), (10, 13), (17, 22), (19, 20), (24, 40), (33, 34), (43, 46)] {
        assert!(found.contains(&fold), "{fold:?} in {found:?}");
    }
    // The braces inside the template and the regular expression belong to no block.
    assert!(!found.iter().any(|fold| fold.0 == 11 || fold.0 == 18), "{found:?}");
}

const RUST: &str = r##"//! fn hidden() {
use std::fmt;

/* fn also_hidden() {
   /* nested */
*/
pub struct Point<'a> {
    name: &'a str,
}

pub(crate) enum Way {
    Up,
}

impl<'a, T: Into<String>> fmt::Display for Point<'a>
where
    T: Clone,
{
    type Out = u8;

    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let open = '{';
        let raw = r#"} fn nope() { "#;
        f.write_str(raw)
    }
}

pub async unsafe extern "C" fn run(
    a: [u8; 3],
) -> Option<[u8; 2]> {
    None
}

const LIMIT: usize = 3;

trait Walk {
    fn step(&self);
}

macro_rules! twice {
    ($x:expr) => {
        $x + $x
    };
}

mod other;

#[cfg(test)]
mod tests {
    #[test]
    fn works() {}
}
"##;

#[test]
fn reads_rust() {
    assert_eq!(
        names(RUST, "a.rs"),
        [
            "Point type 7-9 0",
            "Way type 11-13 0",
            "impl fmt::Display for Point<'a> class 15-26 0",
            "fmt function 21-25 1",
            "run function 28-32 0",
            "Walk type 36-38 0",
            "step function 37-37 1",
            "twice function 40-44 0",
            "tests module 49-52 0",
            "works function 51-51 1",
        ]
    );
    let found = ranges(RUST, "a.rs");
    for fold in [(4, 6), (7, 8), (18, 25), (21, 24), (30, 31), (40, 43), (49, 51)] {
        assert!(found.contains(&fold), "{fold:?} in {found:?}");
    }
}

const PYTHON: &str = r#"import os

LIMITS = {
    "a": 1,
    "b": 2,
}


@cached
class Store(Base):
    """Keeps things.

def not_code():
    """

    async def load(
        self,
        path,
    ):
        # A note
# at the wrong depth
        if path:
            return '# not a comment'

        return None

    def save(self): pass


def main():
	for x in y:
		print(x)


main()
"#;

#[test]
fn reads_python() {
    assert_eq!(
        names(PYTHON, "a.py"),
        ["Store class 10-27 0", "load function 16-25 1", "save function 27-27 1", "main function 30-32 0"]
    );
    assert_eq!(ranges(PYTHON, "a.py"), [(3, 5), (10, 27), (16, 25), (22, 23), (30, 32), (31, 32)]);
}

const MARKDOWN: &str =
    "# Harbor\n\nIntro\n\n## Run ##\n\n```sh\n# not a heading\nbun dev\n```\n\n### Deep\ntext\n\n## Test\n#no\nx\n\n";

#[test]
fn reads_markdown() {
    assert_eq!(
        names(MARKDOWN, "README.md"),
        ["Harbor heading 1-17 0", "Run heading 5-13 1", "Deep heading 12-13 2", "Test heading 15-17 1"]
    );
    assert_eq!(ranges(MARKDOWN, "README.md"), [(1, 17), (5, 13), (7, 9), (12, 13), (15, 17)]);
}

#[test]
fn reads_other_languages() {
    let go = "package a\n\ntype Box struct {\n\tn int\n}\n\nfunc (b *Box) Size() int {\n\treturn b.n\n}\n";
    assert_eq!(names(go, "a.go"), ["Box type 3-5 0", "Box.Size function 7-9 0"]);
    let java = "public class Box<T> {\n  private int n;\n  @Override\n  public List<T> all(int a) throws X {\n    if (a) {\n    }\n    return x(1);\n  }\n}\n";
    assert_eq!(names(java, "Box.java"), ["Box class 1-9 0", "all function 4-8 1"]);
    let c = "#include <a.h>\nint run(void);\nstatic int *run(void)\n{\n  while (1) {\n  }\n}\n";
    assert_eq!(names(c, "a.c"), ["run function 3-7 0"]);
    let shell = "# hi() {\nstart-up() {\n  echo \"${#x}\"\n}\nfunction stop {\n  :\n}\n";
    assert_eq!(names(shell, "a.sh"), ["start-up function 2-4 0", "stop function 5-7 0"]);
    let toml = "[package]\nname = \"a\"\nlist = [\n  [1],\n]\n\n[[bin]]\nname = 'b'\n";
    assert_eq!(names(toml, "a.toml"), ["package heading 1-5 0", "bin heading 7-8 0"]);
    let ruby = "class Box\n  def self.open?(a)\n    a\n  end\nend\n";
    assert_eq!(names(ruby, "a.rb"), ["Box class 1-5 0", "self.open? function 2-4 1"]);
    assert_eq!(ranges("a:\n  b: 1\n\n  c: don't\nd: 2\n", "a.yml"), [(1, 4)]);
}

#[test]
fn broken_code_is_still_read() {
    for text in
        ["", "\n", "}", "function (", "const a = `${`", "export class", "export function", "/*", "'", "x = /[", "((("]
    {
        for path in ["a.ts", "a.rs", "a.py", "a.go", "a.java", "a.sh", "a.md", "a.toml", "a.rb", "a.css", "a"] {
            outline(text, Family::of(path));
            folds(text, Family::of(path));
        }
    }
    // Every cut of a real file, at every byte that starts a character.
    for (text, path) in [(TYPESCRIPT, "a.ts"), (RUST, "a.rs"), (PYTHON, "a.py"), (TYPESCRIPT, "a.java"), (RUST, "a.go")]
    {
        for (at, _) in text.char_indices() {
            for part in [&text[..at], &text[at..]] {
                let count = part.lines().count() as u32;
                for symbol in outline(part, Family::of(path)) {
                    assert!(symbol.line <= symbol.end && symbol.end < count, "{symbol:?} of {count} in {part:?}");
                }
                assert!(folds(part, Family::of(path)).iter().all(|f| f.start < f.end && f.end < count));
            }
        }
    }
}

#[test]
fn closed_folds_hide_their_lines() {
    let found = folds(RUST, Family::Rust);
    let count = RUST.lines().count() as u32;
    assert_eq!(visible(count, &found, &HashSet::new()).len() as u32, count);
    let mut closed = HashSet::from([17, 20]);
    let rows = visible(count, &found, &closed);
    assert!(rows.contains(&17) && !rows.contains(&20) && rows.contains(&25));
    assert!(uncover(22, &found, &mut closed));
    assert!(closed.is_empty());
    assert!(!uncover(22, &found, &mut closed));
    let all: HashSet<u32> = found.iter().map(|fold| fold.start).collect();
    assert!(visible(count, &found, &all).windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn names_what_is_around_a_line() {
    let symbols = outline(TYPESCRIPT, Family::Script);
    let around = |line: u32| -> Vec<&str> {
        enclosing(&symbols, line - 1).into_iter().map(|ix| symbols[ix].name.as_str()).collect()
    };
    assert_eq!(around(27), ["Box", "open"]);
    assert_eq!(around(25), ["Box"]);
    assert!(around(42).is_empty());
}

fn page(repo: &Git, path: &str, scope: Scope) -> Page {
    let changes = repo.changes(scope).unwrap();
    let change = changes.iter().find(|change| change.path == path);
    match open(repo, path, change, scope).unwrap() {
        Opened::Page(page) => *page,
        other => panic!("{path} opened as {other:?}"),
    }
}

#[test]
fn marks_what_changed_in_the_sample() {
    let sample = Sample::make(1.8e12).unwrap();
    let repo = Git::open(sample.repo()).unwrap();
    let session = page(&repo, "src/auth/session.ts", Scope::Uncommitted);
    assert_eq!(session.missed, 0);
    let change = repo.changes(Scope::Uncommitted).unwrap();
    let change = change.iter().find(|change| change.path == "src/auth/session.ts").unwrap();
    let marked: u32 = session.runs.iter().map(|run| run.len).sum();
    let old: usize = session.runs.iter().map(|run| run.old.len()).sum();
    assert_eq!((marked as usize, old), (change.added(), change.removed()));
    assert_eq!(session.run_at(0).map(|run| run.mark()), Some(Mark::Changed));
    assert_eq!(session.run_at(1), None);
    let touched: Vec<_> =
        session.symbols.iter().zip(&session.touched).filter(|(_, on)| **on).map(|(s, _)| s.name.as_str()).collect();
    assert_eq!(touched, ["createSession", "readSession"]);

    let added = page(&repo, "src/auth/passkeys.ts", Scope::Uncommitted);
    assert_eq!(added.runs.len(), 1);
    assert!((0..added.lines.len() as u32).all(|line| added.run_at(line).is_some_and(|run| run.mark() == Mark::New)));

    let deleted = page(&repo, "src/auth/legacy-token.ts", Scope::Uncommitted);
    assert_eq!(deleted.side, Side::Before);
    assert!(deleted.text.contains("legacyToken") && deleted.runs.is_empty());
}

#[test]
fn a_change_that_no_longer_fits_marks_nothing() {
    let patch = "--- a/a.ts\n+++ b/a.ts\n@@ -1,2 +1,2 @@\n-one\n+two\n same\n@@ -9,2 +9,1 @@\n end\n-gone\n";
    let change = parse(patch).remove(0);
    let page = |text: &str| Page::new("a.ts", text.into(), Side::Now, Some(&change));
    let moved = page("new first line\ntwo\nsame\n4\n5\n6\n7\n8\nend\n");
    assert_eq!((moved.missed, moved.runs.len()), (1, 1));
    // Removed below the last line: still a place to stop at.
    let run = moved.gone_at(9).unwrap();
    assert_eq!((run.mark(), run.old.as_slice(), moved.stop(run)), (Mark::Removed, &["gone".to_owned()][..], 8));
    assert_eq!(page("x\n").missed, 2);
}

#[test]
fn reads_odd_files() {
    let sample = Sample::make(1.8e12).unwrap();
    let repo = Git::open(sample.repo()).unwrap();
    let write = |name: &str, bytes: &[u8]| std::fs::write(repo.root.join(name), bytes).unwrap();
    write("dos.ts", b"\xef\xbb\xbfconst a = 1;\r\nfunction b() {\r\n\treturn;\r\n}\r\n");
    write("empty.ts", b"");
    write("picture.png", b"\x89PNG\r\n\x1a\n\0\0");
    write("latin.txt", b"caf\xe9\n");
    let dos = page(&repo, "dos.ts", Scope::Uncommitted);
    assert!(dos.crlf && dos.missed <= 1);
    assert_eq!((dos.line(0), dos.line(2), dos.lines.len()), ("const a = 1;", "\treturn;", 4));
    assert_eq!((dos.symbols[0].name.as_str(), dos.symbols[0].end), ("b", 3));
    assert!(matches!(open(&repo, "empty.ts", None, Scope::Uncommitted), Ok(Opened::Empty)));
    assert!(matches!(open(&repo, "picture.png", None, Scope::Uncommitted), Ok(Opened::Binary { bytes: 10 })));
    assert!(page(&repo, "latin.txt", Scope::Uncommitted).lossy);
    assert!(open(&repo, "../harbor/dos.ts", None, Scope::Uncommitted).is_err());
    assert!(open(&repo, "src", None, Scope::Uncommitted).is_err());
    assert!(open(&repo, "nowhere.ts", None, Scope::Uncommitted).is_err());
}

#[test]
fn a_byte_order_mark_does_not_hide_the_change() {
    let sample = Sample::make(1.8e12).unwrap();
    let repo = Git::open(sample.repo()).unwrap();
    std::fs::write(repo.root.join("mark.ts"), "\u{feff}a\nb\n").unwrap();
    let page = page(&repo, "mark.ts", Scope::Uncommitted);
    assert_eq!((page.missed, page.runs.len()), (0, 1));
}

#[test]
fn slices_long_and_odd_lines() {
    assert_eq!(columns("\ta\tb"), 9);
    let line = "\tlet é = '\u{202e}x';";
    let whole = slice(line, 0, 1000);
    assert_eq!(whole.text, "    let é = '<U+202E>x';");
    let at = line.find('é').unwrap();
    assert_eq!(whole.place(&(at..at + 2)).map(|range| &whole.text[range]), Some("é"));
    let x = line.find('x').unwrap();
    assert_eq!(whole.place(&(x..x + 1)).map(|range| &whole.text[range]), Some("x"));
    let part = slice(line, 2, 6);
    assert_eq!(part.text, "  let ");
    assert_eq!(part.place(&(1..4)).map(|range| &part.text[range]), Some("let"));
    assert_eq!(part.place(&(at..at + 2)), None);
    let long = "ab ".repeat(300_000);
    let far = slice(&long, 600_000, 9);
    assert_eq!((far.text.as_str(), far.from.clone()), ("ab ab ab ", 600_000..600_009));
    assert_eq!(slice("abc", 10, 5).text, "");
    assert_eq!(slice("é", 10, 5).text, "");
}

#[test]
fn lists_files_by_folder() {
    let sample = Sample::make(1.8e12).unwrap();
    let repo = Git::open(sample.repo()).unwrap();
    let changes = repo.changes(Scope::Uncommitted).unwrap();
    let files = Files::new(&repo.files().unwrap(), &changes);
    let paths = |rows: &[FileRow]| -> Vec<String> {
        rows.iter()
            .filter_map(|row| match row {
                FileRow::File { path, .. } => Some(path.clone()),
                FileRow::Folder { .. } => None,
            })
            .collect()
    };
    let all = files.rows("", false, &HashSet::new());
    assert_eq!(paths(&all).len(), files.len());
    assert!(
        all.contains(&FileRow::File { path: "src/auth/legacy-token.ts".into(), status: Some(FileStatus::Deleted) })
    );
    assert_eq!(paths(&files.rows("", true, &HashSet::new())).len(), changes.len());
    let closed = HashSet::from(["src/auth".to_owned()]);
    let some = files.rows("", false, &closed);
    assert!(some.iter().any(|row| matches!(row, FileRow::Folder { path, open: false, .. } if path == "src/auth")));
    assert!(!paths(&some).iter().any(|path| path.starts_with("src/auth/")));
    assert_eq!(paths(&files.rows("AUTH sess", false, &closed)), ["src/auth/session.ts", "test/auth/session.test.ts"]);
}

#[test]
fn a_long_file_is_read_quickly() {
    let block = "export function name(a: number) {\n  if (a) {\n    return `${a}`;\n  }\n}\n";
    let text = block.repeat(4000);
    let start = std::time::Instant::now();
    let page = Page::new("long.ts", text, Side::Now, None);
    assert_eq!((page.lines.len(), page.symbols.len()), (20_000, 4000));
    assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
    let chunks = page.chunks(100_000);
    assert!(chunks.len() > 5);
    assert!(chunks.windows(2).all(|pair| pair[0].end == pair[1].start));
    assert!(chunks.iter().all(|chunk| page.line(chunk.start as u32).starts_with("export")));
    assert_eq!(chunks.last().map(|chunk| chunk.end), Some(20_000));
}
