//! Loose ends of the sample's change, and of small repositories written here.

use banyan_client::change::{ChangeHunk, ChangeLine, FileChange, FileStatus, LineKind, parse};
use banyan_client::git::{Git, Scope};
use banyan_client::read::loose::tree::Tree;
use banyan_client::read::loose::{Item, Kind, before, check, look};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

type Text<'a> = (&'a str, &'a str);

/// The change that turns one set of files into another, as whole files.
fn between(old: &[Text], new: &[Text]) -> Vec<FileChange> {
    let mut changes = Vec::new();
    for (path, text) in new {
        let was = old.iter().find(|(known, _)| known == path).map(|(_, text)| *text);
        if was != Some(*text) {
            let status = if was.is_some() { FileStatus::Modified } else { FileStatus::Added };
            changes.push(FileChange {
                path: (*path).to_owned(),
                status,
                hunks: vec![hunk(was.unwrap_or_default(), text)],
                ..Default::default()
            });
        }
    }
    for (path, text) in old.iter().filter(|(path, _)| !new.iter().any(|(known, _)| known == path)) {
        let path = (*path).to_owned();
        changes.push(FileChange {
            path,
            status: FileStatus::Deleted,
            hunks: vec![hunk(text, "")],
            ..Default::default()
        });
    }
    changes
}

/// Lines both texts begin and end with stay, the rest is replaced.
fn hunk(old: &str, new: &str) -> ChangeHunk {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let mut lines = Vec::new();
    let mut push = |kind, text: &str, old: Option<usize>, new: Option<usize>| {
        let number = |ix: Option<usize>| ix.map(|ix| ix as u32 + 1);
        lines.push(ChangeLine { kind, text: text.to_owned(), old: number(old), new: number(new) });
    };
    for (ix, line) in old.iter().enumerate().take(old.len() - tail).skip(head) {
        push(LineKind::Removed, line, Some(ix), None);
    }
    for (ix, line) in new.iter().enumerate().take(new.len() - tail).skip(head) {
        push(LineKind::Added, line, None, Some(ix));
    }
    ChangeHunk { old_start: head as u32 + 1, new_start: head as u32 + 1, section: String::new(), lines }
}

fn found(old: &[Text], new: &[Text]) -> Vec<Item> {
    let report = check(&Tree::of(new), &between(old, new));
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    report.items
}

fn texts(old: &[Text], new: &[Text]) -> Vec<String> {
    found(old, new).into_iter().map(|item| item.text).collect()
}

/// `old` and `added` side by side, so a case only names what is new.
fn with(base: &[Text<'static>], more: &[Text<'static>]) -> Vec<Text<'static>> {
    let mut all: Vec<Text> =
        base.iter().filter(|(path, _)| !more.iter().any(|(new, _)| new == path)).copied().collect();
    all.extend(more);
    all
}

fn adds(base: &[Text<'static>], more: &[Text<'static>]) -> Vec<String> {
    texts(base, &with(base, more))
}

const PACKAGE: Text = ("package.json", r#"{"name":"x","private":true,"dependencies":{"hono":"1"}}"#);
const INDEX: Text = ("src/index.ts", "import { a } from \"./a\";\na();\n");
const A: Text = ("src/a.ts", "export function a() {\n  return 1;\n}\n");
const BASE: [Text; 3] = [PACKAGE, INDEX, A];

#[test]
fn finds_what_the_sample_left_open() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let status = git.read(&["status", "--porcelain"]).unwrap();
    let report = look(&git, &git.changes(Scope::Uncommitted).unwrap()).unwrap();
    assert_eq!(git.read(&["status", "--porcelain"]).unwrap(), status);
    let said: Vec<(Kind, &str)> = report.items.iter().map(|item| (item.kind, item.text.as_str())).collect();
    assert_eq!(
        said,
        [
            (Kind::File, "src/mail/config.ts is new, but no file imports it."),
            (Kind::Option, "createSession got a new option device, but nothing passes it and nothing reads it."),
            (Kind::Package, "left-pad was added to package.json, but no file imports it."),
            (Kind::Docs, "README.md says \"one day\", but MAX_AGE went from 1 day to 30 days."),
        ]
    );
    assert!(report.skipped.is_empty());
    let option = &report.items[1];
    assert_eq!((option.places[0].path.as_str(), option.places[0].line), ("src/auth/session.ts", 11));
    assert!(option.places[1..].iter().all(|place| place.text.contains("createSession(")), "{:?}", option.places);
    assert_eq!(report.items[2].places[0].line, 12);
    let (start, lines) = &option.excerpt;
    assert!(lines[(11 - start) as usize].starts_with("export function createSession"));
}

#[test]
fn a_branch_and_a_commit_do_not_crash_and_stay_true() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let branch = look(&git, &git.changes(Scope::Branch).unwrap()).unwrap();
    assert!(branch.items.iter().any(|item| item.text.starts_with("left-pad")));
    // An older commit no longer fits what is on disk, so nothing is said about it.
    let old = look(&git, &git.commit_changes("HEAD~1").unwrap()).unwrap();
    assert!(old.items.is_empty(), "{:?}", old.items);
    assert_eq!(old.skipped.len(), 1);
}

#[test]
fn turns_a_change_back() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let new = "a\nB\nc\nd\ne\nf\ng\nnew\nh\n";
    let text = "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -6,3 +6,4 @@\n f\n g\n+new\n h\n";
    assert_eq!(before(Some(new), &parse(text)[0]).as_deref(), Some(old));
    let bare = "--- a/x\n+++ b/x\n@@ -2 +2 @@\n-b\n+B\n@@ -7,0 +8 @@\n+new\n";
    assert_eq!(before(Some(new), &parse(bare)[0]).as_deref(), Some(old));
    let cut = "--- a/x\n+++ b/x\n@@ -2,2 +1,0 @@\n-b\n-c\n";
    assert_eq!(before(Some("a\nd\n"), &parse(cut)[0]).as_deref(), Some("a\nb\nc\nd\n"));
    assert_eq!(before(Some("other\n"), &parse(text)[0]), None);
}

#[test]
fn names_new_exports_nothing_uses() {
    let found = adds(
        &BASE,
        &[("src/a.ts", "export function a() {\n  return 1;\n}\nexport const lonely = 2;\nexport type Shape = 1;\n")],
    );
    assert_eq!(
        found,
        [
            "The value lonely is new in src/a.ts, but nothing uses it.",
            "The type Shape is new in src/a.ts, but nothing uses it."
        ]
    );
}

#[test]
fn leaves_used_and_conventional_exports_alone() {
    let cases: &[&[Text<'static>]] = &[
        // Used in its own file, by another file, by a string, by a namespace import.
        &[("src/a.ts", "export const own = 1;\nexport function a() {\n  return own;\n}\n")],
        &[
            ("src/a.ts", "export function a() {}\nexport const b = 1;\n".trim_end()),
            ("src/index.ts", "import * as m from \"./a\";\nm.a(m.b);\n"),
        ],
        &[
            ("src/a.ts", "export function a() {\n  return 1;\n}\nexport const b = 1;\n"),
            ("src/index.ts", "import { a } from \"./a\";\na()[\"b\"];\n"),
        ],
        &[
            ("src/a.ts", "export function a() {\n  return 1;\n}\nexport const b = 1;\n"),
            ("src/View.vue", "<p>Don't</p><script>import { b } from './a'</script>"),
        ],
        // Handed out by a list, decorated, or expected by a framework.
        &[
            ("src/a.ts", "export function a() {\n  return 1;\n}\nexport const b = 1;\n"),
            ("src/index.ts", "export { a, b } from \"./a\";\n"),
        ],
        &[("src/a.ts", "export function a() {\n  return 1;\n}\n@Injectable()\nexport class Mail {}\n")],
        &[(
            "app/page.tsx",
            "export const revalidate = 1;\nexport default function Page() {\n  return <p>Don't</p>;\n}\n",
        )],
        &[("src/index.ts", "import { a } from \"./a\";\na();\nexport const version = 1;\n")],
        &[("src/a.test.ts", "import { a } from \"./a\";\nexport const helper = a;\n")],
        &[("vite.config.ts", "export const extra = 1;\nexport default {};\n")],
        &[("src/types.d.ts", "export interface Extra {}\n")],
        // Only a comment or a string looks like an export.
        &[(
            "src/a.ts",
            "export function a() {\n  return 1;\n}\n// export const ghost = 1;\nconst t = `\nexport const ghost = 1;\n`;\na(t);\n",
        )],
    ];
    for case in cases {
        assert_eq!(adds(&BASE, case), Vec::<String>::new(), "{case:?}");
    }
}

#[test]
fn a_name_that_only_moved_is_not_new() {
    let old = with(
        &BASE,
        &[("src/a.ts", "export function a() {\n  return 1;\n}\nexport function idle() {\n  return 2;\n}\n")],
    );
    let new = with(
        &BASE,
        &[
            ("src/b.ts", "import { a } from \"./a\";\nexport function idle() {\n  return 2;\n}\nexport const c = a;\n"),
            ("src/index.ts", "import { c } from \"./b\";\nc();\n"),
        ],
    );
    assert_eq!(texts(&old, &new), Vec::<String>::new());
}

#[test]
fn names_new_files_nothing_imports() {
    assert_eq!(
        adds(&BASE, &[("src/mail/send.ts", "export const send = 1;\n")]),
        ["src/mail/send.ts is new, but no file imports it."]
    );
    let rust =
        [("Cargo.toml", "[package]\nname = \"x\"\n"), ("src/lib.rs", "pub mod a;\n"), ("src/a.rs", "pub fn a() {}\n")];
    assert_eq!(
        adds(&rust, &[("src/b.rs", "pub fn b() {}\n")]),
        ["src/b.rs is new, but no `mod` line names it, so it is not compiled."]
    );
    let python = [("shop/__init__.py", ""), ("shop/cart.py", "def total():\n    return 1\n")];
    assert_eq!(
        adds(&python, &[("shop/refund.py", "def refund():\n    return 1\n")]),
        ["shop/refund.py is new, but no file imports it."]
    );
}

#[test]
fn leaves_files_that_something_opens_alone() {
    let cases: &[&[Text<'static>]] = &[
        &[
            ("src/b.ts", "export const b = 1;\n"),
            ("src/index.ts", "import { a } from \"./a\";\na(await import(\"./b\"));\n"),
        ],
        &[
            ("src/b.ts", "export const b = 1;\n"),
            ("src/index.ts", "import { a } from \"./a\";\nimport { b } from \"@/b\";\na(b);\n"),
        ],
        &[
            ("src/b.ts", "export const b = 1;\n"),
            ("src/index.ts", "import { a } from \"./a\";\nimport { b } from \"./b.js\";\na(b);\n"),
        ],
        &[
            ("src/work/heavy.ts", "export const b = 1;\n"),
            (
                "src/index.ts",
                "import { a } from \"./a\";\na(new Worker(new URL(\"./work/heavy.ts\", import.meta.url)));\n",
            ),
        ],
        &[
            ("tools/b.ts", "export const b = 1;\n"),
            (
                "package.json",
                r#"{"name":"x","private":true,"scripts":{"b":"bun tools/b.ts"},"dependencies":{"hono":"1"}}"#,
            ),
        ],
        &[
            ("src/cmd.ts", "export const b = 1;\n"),
            ("package.json", r#"{"name":"x","private":true,"bin":"./dist/cmd.js","dependencies":{"hono":"1"}}"#),
        ],
        &[
            ("src/tools/b.ts", "export const b = 1;\n"),
            ("src/index.ts", "import { a } from \"./a\";\na(import.meta.glob(\"./tools/*.ts\"));\n"),
        ],
        &[
            ("src/tools/b.ts", "export const b = 1;\n"),
            ("src/index.ts", "import { a } from \"./a\";\na(readdirSync(\"src/tools\"));\n"),
        ],
        &[("scripts/b.ts", "export const b = 1;\n")],
        &[("src/routes/b.ts", "export const b = 1;\n")],
        &[("src/b.test.ts", "export const b = 1;\n")],
        &[("vitest.config.ts", "export default {};\n")],
        &[("clean.ts", "export const b = 1;\n")],
        &[("src/b.ts", "#!/usr/bin/env bun\nexport const b = 1;\n")],
        &[("src/run.ts", "console.log(1);\n")],
    ];
    for case in cases {
        assert_eq!(adds(&BASE, case), Vec::<String>::new(), "{case:?}");
    }
    // The files beside it are not imported either, so something collects them.
    let folder =
        with(&BASE, &[("src/jobs/one.ts", "export const one = 1;\n"), ("src/jobs/two.ts", "export const two = 1;\n")]);
    assert_eq!(adds(&folder, &[("src/jobs/three.ts", "export const three = 1;\n")]), Vec::<String>::new());

    let rust =
        [("Cargo.toml", "[package]\nname = \"x\"\n"), ("src/lib.rs", "pub mod a;\n"), ("src/a.rs", "pub fn a() {}\n")];
    let fine: &[&[Text<'static>]] = &[
        &[("src/bin/tool.rs", "fn main() {}\n")],
        &[("tests/a.rs", "pub fn b() {}\n")],
        &[
            ("src/a.rs", "mod inner;\npub fn a() {}\n"),
            ("src/a/inner.rs", "pub(super) fn go<'a>(x: &'a str) -> char { 'x' }\n"),
            ("src/lib.rs", "pub mod a;\nfn f() { go(\"\"); }\n"),
        ],
        &[("src/b/mod.rs", "pub fn b() {}\n"), ("src/lib.rs", "pub mod a;\npub mod b;\npub use b::b;\n")],
    ];
    for case in fine {
        assert_eq!(adds(&rust, case), Vec::<String>::new(), "{case:?}");
    }
    let python = [("shop/__init__.py", ""), ("shop/cart.py", "def total():\n    return 1\n")];
    let fine: &[&[Text<'static>]] = &[
        &[
            ("shop/refund.py", "def refund():\n    return 1\n"),
            ("shop/cart.py", "from .refund import refund\n\ndef total():\n    return refund()\n"),
        ],
        &[("shop/refund.py", "def refund():\n    return 1\n\nif __name__ == \"__main__\":\n    refund()\n")],
        &[("shop/migrations/0002_x.py", "def go():\n    return 1\n")],
        &[("tests/test_cart.py", "def test_total():\n    pass\n")],
        &[("shop/cart.py", "def total():\n    return 1\n\n@app.get(\"/\")\ndef page():\n    return 1\n")],
    ];
    for case in fine {
        assert_eq!(adds(&python, case), Vec::<String>::new(), "{case:?}");
    }
}

#[test]
fn finds_imports_that_lead_nowhere() {
    let gone = texts(
        &with(
            &BASE,
            &[
                ("src/index.ts", "import { a } from \"./a\";\nimport { b } from \"./b\";\na(b);\n"),
                ("src/b.ts", "export const b = 1;\n"),
            ],
        ),
        &with(&BASE, &[("src/index.ts", "import { a } from \"./a\";\nimport { b } from \"./b\";\na(b);\n")]),
    );
    assert_eq!(gone, ["src/index.ts still points to src/b.ts, which this change removed."]);
    assert_eq!(
        adds(
            &BASE,
            &[(
                "src/index.ts",
                "import { a } from \"./a\";\nimport { b } from \"./lib/b\";\nimport { c } from \"./a\";\na(b, c);\n"
            )]
        ),
        [
            "src/index.ts imports \"./lib/b\", but there is no such file.",
            "src/index.ts imports c from src/a.ts, which does not export it."
        ]
    );
    let rust = [("Cargo.toml", "[package]\n"), ("src/lib.rs", "pub fn x() {}\n")];
    assert_eq!(
        adds(&rust, &[("src/lib.rs", "pub fn x() {}\nmod util;\n")]),
        ["src/lib.rs declares `mod util`, but there is no file for it."]
    );
}

#[test]
fn leaves_imports_that_work_alone() {
    let lines = [
        "import x from \"./logo.svg?raw\";\nimport \"./style.css\";",
        "import { b } from \"./b.js\";",
        "import { b } from \"./dir\";",
        "import type { B, default as D } from \"./all\";",
        "import { everything } from \"./open\";",
        "import old from \"./old.cjs\";",
        "import { type PageLoad } from \"./$types\";",
        "import data from \"./data.json\";",
        "// import { ghost } from \"./ghost\";\nconst s = \"import x from './ghost'\";",
        "import { one, two } from \"./many\";",
        "import { a as default1, x } from \"./parts\";",
        "import pkg from \"unknown-package\";",
    ];
    let around = with(
        &BASE,
        &[
            ("src/logo.svg", ""),
            ("src/style.css", ""),
            ("src/b.ts", "export const b = 1;\n"),
            ("src/dir/index.ts", "export { b } from \"../b\";\n"),
            ("src/all.ts", "export * from \"./deep\";\nexport default 1;\n"),
            ("src/deep.ts", "export interface B {}\n"),
            ("src/open.ts", "export * from \"some-package\";\n"),
            ("src/old.cjs", "module.exports = 1;\n"),
            ("src/data.json", "{}"),
            ("src/many.ts", "export const one = 1, two = 2;\n"),
            ("src/parts.ts", "const x = 1;\nexport const { a, b: c } = make();\nexport { x };\n"),
        ],
    );
    for line in lines {
        let text: &'static str = Box::leak(format!("import {{ a }} from \"./a\";\n{line}\na();\n").into_boxed_str());
        assert_eq!(adds(&around, &[("src/index.ts", text)]), Vec::<String>::new(), "{line}");
    }
    let rust = [("Cargo.toml", "[package]\n"), ("src/lib.rs", "pub fn x() {}\n"), ("src/made.rs", "")];
    for line in [
        "mod made;",
        "#[path = \"other/file.rs\"]\nmod odd;",
        "#[cfg(windows)]\nmod windows;",
        "mod inline { pub(super) const A: u8 = 1; }",
    ] {
        let text: &'static str = Box::leak(format!("pub fn x() {{}}\n{line}\n").into_boxed_str());
        let found = adds(&rust, &[("src/lib.rs", text)]);
        assert!(found.iter().all(|text| !text.contains("declares")), "{line}: {found:?}");
    }
}

#[test]
fn finds_names_that_are_gone_but_used() {
    let old = with(
        &BASE,
        &[
            ("src/a.ts", "export function a() {\n  return 1;\n}\nexport const limit = 2;\n"),
            ("src/index.ts", "import { a, limit } from \"./a\";\na(limit);\n"),
        ],
    );
    let new = with(&old, &[("src/a.ts", "export function a() {\n  return 1;\n}\n")]);
    assert_eq!(texts(&old, &new), ["limit is gone from src/a.ts, but src/index.ts still uses it."]);

    let old = with(
        &BASE,
        &[
            ("src/a.ts", "import { helper } from \"./b\";\nexport function a() {\n  return helper(1);\n}\n"),
            ("src/b.ts", "export const helper = 1;\n"),
        ],
    );
    let new = with(
        &old,
        &[
            ("src/a.ts", "export function a() {\n  return helper(1);\n}\n"),
            ("src/index.ts", "import { a } from \"./a\";\nimport \"./b\";\na();\n"),
        ],
    );
    assert_eq!(
        texts(&old, &new),
        ["helper is no longer declared or imported in src/a.ts, but it is still called there."]
    );

    let old = [
        ("Cargo.toml", "[package]\n"),
        ("src/main.rs", "mod util;\nfn main() { util::greet(); }\n"),
        ("src/util.rs", "pub fn greet() {}\n"),
    ];
    let new = with(&old, &[("src/util.rs", "pub fn hello() {}\n")]);
    assert!(texts(&old, &new).contains(&"greet is gone from src/util.rs, but src/main.rs still uses it.".to_owned()));

    let old = [
        ("shop/cart.py", "def total():\n    return 1\n\ndef tax():\n    return 1\n"),
        ("shop/main.py", "from shop.cart import tax\n\ntax()\n"),
    ];
    let new = with(&old, &[("shop/cart.py", "def total():\n    return 1\n")]);
    assert_eq!(texts(&old, &new), ["tax is gone from shop/cart.py, but shop/main.py still uses it."]);
}

#[test]
fn leaves_names_that_live_on_alone() {
    let old = with(
        &BASE,
        &[
            (
                "src/a.ts",
                "import { fetch } from \"node-fetch\";\nexport function a() {\n  return fetch(1);\n}\nexport const limit = 2;\nfunction pick() {\n  return 1;\n}\npick();\n",
            ),
            ("src/index.ts", "import { a, limit } from \"./a\";\na(limit);\n"),
        ],
    );
    let moved = [
        // The runtime has its own fetch, `limit` is passed on, and `pick` is now a method.
        (
            "src/a.ts",
            "export function a() {\n  return fetch(1);\n}\nexport * from \"./limits\";\nclass B {\n  pick() {\n    return this.pick();\n  }\n}\nnew B();\n",
        ),
        ("src/limits.ts", "export const limit = 2;\n"),
    ];
    assert_eq!(texts(&old, &with(&old, &moved)), Vec::<String>::new());
}

#[test]
fn finds_options_that_do_nothing() {
    let old = with(
        &BASE,
        &[
            ("src/a.ts", "export function a(id: string) {\n  return id;\n}\n"),
            ("src/index.ts", "import { a } from \"./a\";\na(\"1\");\n"),
        ],
    );
    let gain = |text: &'static str, call: &'static str| {
        texts(&old, &with(&old, &[("src/a.ts", text), ("src/index.ts", call)]))
    };
    let plain = "import { a } from \"./a\";\na(\"1\");\n";
    assert_eq!(
        gain("export function a(id: string, limit = 5) {\n  return id + limit;\n}\n", plain),
        ["a got a new option limit, but no call passes it."]
    );
    assert_eq!(
        gain(
            "export function a(id: string, limit: number) {\n  return id;\n}\n",
            "import { a } from \"./a\";\na(\"1\", 2);\n"
        ),
        ["a got a new option limit, but nothing in it reads that."]
    );
    let python = [
        ("shop/cart.py", "def total(a):\n    return a\n"),
        ("shop/main.py", "from shop.cart import total\n\ntotal(1)\n"),
    ];
    assert_eq!(
        texts(&python, &with(&python, &[("shop/cart.py", "def total(a, tax=None):\n    return a\n")])),
        ["total got a new option tax, but nothing passes it and nothing reads it."]
    );

    let fine: &[(&str, &str)] = &[
        (
            "export function a(id: string, limit = 5) {\n  return id + limit;\n}\n",
            "import { a } from \"./a\";\na(\"1\", 2);\n",
        ),
        (
            "export function a(id: string, limit = 5) {\n  return id + limit;\n}\n",
            "import { a } from \"./a\";\na(...list);\n",
        ),
        (
            "export function a(id: string, limit = 5) {\n  return id + limit;\n}\n",
            "import { a } from \"./a\";\nlist.map(a);\n",
        ),
        ("export function a(id: string, _limit?: number) {\n  return id;\n}\n", plain),
        (
            "export function a(id: string, limit?: number) {\n  return `${id} ${limit}`;\n}\n",
            "import { a } from \"./a\";\na(\"1\", 2);\n",
        ),
        (
            "export function a(id: string, opts: { fast?: boolean } = {}) {\n  return run(id, opts);\n}\n",
            "import { a } from \"./a\";\na(\"1\", options);\n",
        ),
        (
            "export function a(id: string, opts: { fast?: boolean } = {}) {\n  return id + opts.fast;\n}\n",
            "import { a } from \"./a\";\na(\"1\", { ...rest });\n",
        ),
        (
            "export function a(id: string, opts: { fast?: boolean } = {}) {\n  return id + opts?.fast;\n}\n",
            "import { a } from \"./a\";\na(\"1\", { fast });\n",
        ),
        (
            "export function a(id: string, { fast }: { fast?: boolean } = {}) {\n  return id + fast;\n}\n",
            "import { a } from \"./a\";\na(\"1\", { fast: true });\n",
        ),
        ("export function a(name: string) {\n  return 1;\n}\n", plain),
    ];
    for (text, call) in fine {
        assert_eq!(gain(text, call), Vec::<String>::new(), "{text} {call}");
    }
}

#[test]
fn finds_packages_nothing_imports() {
    let list = |more: &str| -> &'static str {
        Box::leak(format!(r#"{{"name":"x","private":true,"dependencies":{{"hono":"1",{more}}}}}"#).into_boxed_str())
    };
    assert_eq!(
        adds(&BASE, &[("package.json", list(r#""left-pad":"1""#))]),
        ["left-pad was added to package.json, but no file imports it."]
    );
    let fine: &[(&str, &'static str)] = &[
        (r#""zod":"1""#, "import { z } from \"zod/v4\";\nimport { a } from \"./a\";\na(z);\n"),
        (r#""zod":"1""#, "import { a } from \"./a\";\na(require(\"zod\"));\n"),
        (r#""@types/node":"1","eslint-plugin-x":"1","typescript":"5""#, INDEX.1),
        (r#""some-transport":"1""#, "import { a } from \"./a\";\na({ target: \"some-transport\" });\n"),
    ];
    for (more, index) in fine {
        assert_eq!(
            adds(&BASE, &[("package.json", list(more)), ("src/index.ts", index)]),
            Vec::<String>::new(),
            "{more}"
        );
    }
    let removed = r#"{"name":"x","private":true,"dependencies":{}}"#;
    let old = with(
        &BASE,
        &[("src/a.ts", "import { Hono } from \"hono\";\nexport function a() {\n  return new Hono();\n}\n")],
    );
    assert_eq!(
        adds(&old, &[("package.json", removed)]),
        ["hono was removed from package.json, but src/a.ts still imports it."]
    );

    let rust = [
        ("Cargo.toml", "[package]\nname = \"x\"\n\n[dependencies]\nserde = \"1\"\n"),
        ("src/lib.rs", "use serde::Serialize;\n"),
    ];
    assert_eq!(
        adds(&rust, &[("Cargo.toml", "[package]\nname = \"x\"\n\n[dependencies]\nserde = \"1\"\nhalf-step = \"1\"\n")]),
        ["half-step was added to Cargo.toml, but no Rust file names it."]
    );
    assert_eq!(
        adds(
            &rust,
            &[
                ("Cargo.toml", "[package]\nname = \"x\"\n\n[dependencies]\nserde = \"1\"\nhalf-step = \"1\"\n"),
                ("src/lib.rs", "use serde::Serialize;\nuse half_step::go;\n")
            ]
        ),
        Vec::<String>::new()
    );
}

#[test]
fn finds_stubs_but_not_quiet_functions() {
    let stub = |text: &'static str| adds(&BASE, &[("src/a.ts", text)]);
    assert_eq!(
        stub("export function a() {\n  throw new Error(\"Not implemented\");\n}\n"),
        ["src/a.ts throws \"Not implemented\" instead of doing the work."]
    );
    assert_eq!(stub("export function a() {}\n"), ["a in src/a.ts has no body yet."]);
    for text in [
        "export function a() {\n  // Nothing to close here.\n}\n",
        "export function a() {\n  return noop;\n}\nfunction noop() {}\n",
        "export function a() {\n  throw new Error(\"That is not an email address.\");\n}\n",
        "export function a() {\n  return \"throw new Error('not implemented')\";\n}\n",
        "export function a() {\n  return [1].map(() => {});\n}\n",
    ] {
        assert_eq!(stub(text), Vec::<String>::new(), "{text}");
    }
    let rust = [("Cargo.toml", "[package]\n"), ("src/lib.rs", "pub fn x() {}\n")];
    let found = adds(
        &rust,
        &[(
            "src/lib.rs",
            "pub fn x() {\n    todo!()\n}\n// todo!()\n#[cfg(test)]\nmod tests {\n    fn y() { todo!() }\n}\n",
        )],
    );
    assert_eq!(found, ["src/lib.rs still has a todo!(), which stops the program when it runs."]);
    let python = [
        ("shop/cart.py", "def total():\n    return 1\n"),
        ("shop/main.py", "from shop.cart import total\n\ntotal()\n"),
    ];
    let found = adds(
        &python,
        &[(
            "shop/cart.py",
            "def total():\n    \"\"\"All of it.\"\"\"\n    pass\n\nclass Base:\n    def go(self):\n        raise NotImplementedError\n\ntotal(Base)\n",
        )],
    );
    assert_eq!(found, ["total in shop/cart.py has no body yet."]);
}

#[test]
fn finds_routes_nothing_mounts() {
    let routes =
        "import { Hono } from \"hono\";\nexport const berths = new Hono();\nberths.get(\"/\", (c) => c.text(\"\"));\n";
    let app = "import { Hono } from \"hono\";\nimport { a } from \"./a\";\nconst app = new Hono();\napp.get(\"/\", a);\nexport default app;\n";
    let base = with(&BASE, &[("src/index.ts", app)]);
    assert_eq!(
        adds(&base, &[("src/berths.ts", routes)]),
        ["berths in src/berths.ts defines routes, but nothing mounts it."]
    );
    let imported = "import { Hono } from \"hono\";\nimport { a } from \"./a\";\nimport { berths } from \"./berths\";\nconst app = new Hono();\napp.get(\"/\", a);\nexport default app;\n";
    assert_eq!(
        adds(&base, &[("src/berths.ts", routes), ("src/index.ts", imported)]),
        ["src/index.ts imports berths, but never mounts it."]
    );
    let mounted = "import { Hono } from \"hono\";\nimport { a } from \"./a\";\nimport { berths as b } from \"./berths\";\nconst app = new Hono();\napp.get(\"/\", a);\napp.route(\"/berths\", b);\nexport default app;\n";
    assert_eq!(adds(&base, &[("src/berths.ts", routes), ("src/index.ts", mounted)]), Vec::<String>::new());
}

#[test]
fn compares_settings_with_what_documents_them() {
    let read = "export function a() {\n  return process.env.HARBOR_KEY ?? process.env.NODE_ENV;\n}\n";
    assert_eq!(
        adds(&BASE, &[("src/a.ts", read)]),
        ["src/a.ts reads HARBOR_KEY, but no README or .env.example names it."]
    );
    assert_eq!(adds(&BASE, &[("src/a.ts", read), (".env.example", "HARBOR_KEY=\n")]), Vec::<String>::new());
    assert_eq!(adds(&BASE, &[("src/a.ts", read), ("README.md", "Set `HARBOR_KEY` first.\n")]), Vec::<String>::new());
    assert_eq!(
        adds(&BASE, &[(".env.example", "HARBOR_KEY=\nAWS_REGION=\n")]),
        ["HARBOR_KEY was added to .env.example, but nothing reads it."]
    );
    let old = with(&BASE, &[("src/a.ts", read), (".env.example", "HARBOR_KEY=\n")]);
    assert_eq!(texts(&old, &with(&old, &[A])), [".env.example still lists HARBOR_KEY, but nothing reads it any more."]);
    // It was read before, so it is not this change that forgot to document it.
    let more =
        "export function a() {\n  const key = process.env.HARBOR_KEY;\n  return key ?? process.env.HARBOR_KEY;\n}\n";
    assert_eq!(adds(&with(&BASE, &[("src/a.ts", read)]), &[("src/a.ts", more)]), Vec::<String>::new());
}

#[test]
fn finds_documentation_that_is_behind() {
    let docs = ("docs/use.md", "Call `readLimit` from src/limits.ts.\n");
    let old = with(&BASE, &[("src/limits.ts", "export function readLimit() {\n  return 1;\n}\n"), docs]);
    let new = with(&BASE, &[docs]);
    let mut found = texts(&old, &new);
    found.sort();
    assert_eq!(
        found,
        [
            "docs/use.md still names limits.ts, which this change removed.",
            "docs/use.md still names readLimit, which is gone from src/limits.ts."
        ]
    );
    let log = ("CHANGELOG.md", "Removed `readLimit` and src/limits.ts.\n");
    let old = with(&BASE, &[("src/limits.ts", "export function readLimit() {\n  return 1;\n}\n"), log]);
    assert_eq!(texts(&old, &with(&BASE, &[log])), Vec::<String>::new());
    // The change itself wrote the line, so it knows.
    let old = with(&BASE, &[("src/limits.ts", "export function readLimit() {\n  return 1;\n}\n")]);
    assert_eq!(
        texts(&old, &with(&BASE, &[("NOTES.md", "readLimit from src/limits.ts is gone.\n")])),
        Vec::<String>::new()
    );
}

#[test]
fn says_what_it_could_not_read() {
    let mut changes = between(&BASE, &with(&BASE, &[("src/a.ts", "export const other = 1;\n")]));
    changes[0].path = "src/index.ts".into();
    let report = check(&Tree::of(&BASE), &changes);
    assert!(report.items.is_empty());
    assert_eq!(report.skipped, ["The text of 1 changed file on disk does not fit this change, so it was left out."]);
}

#[test]
fn odd_texts_do_not_stop_it() {
    for text in [
        "\"",
        "'",
        "`${",
        "`${`${",
        "/*",
        "r#\"",
        "export",
        "export {",
        "export * as",
        "import",
        "import {",
        "function",
        "const a = (",
        "\\",
        "é`${é}é`",
        "/[",
        "export const = ;",
        "from",
        "def",
        "def f(",
        "pub",
        "pub(",
        "mod",
        "#[",
        "env::var(",
    ] {
        for path in ["src/a.ts", "src/a.rs", "src/a.py", "package.json", "Cargo.toml", ".env"] {
            let files = [(path, text), ("README.md", text)];
            check(&Tree::of(&files), &between(&[], &files));
        }
    }
}
