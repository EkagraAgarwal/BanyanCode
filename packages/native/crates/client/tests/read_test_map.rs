//! Finds the tests behind a change in real repositories on disk.

use std::path::Path;

use banyan_client::git::{Git, Scope};
use banyan_client::read::test_map::scan::{Lang, scan};
use banyan_client::read::test_map::{self, CaseChange, FuncChange, How, Report, Source, SourceState};
use banyan_client::sample::Sample;

const NOW: f64 = 1_780_000_000_000.0;

struct Repo(tempfile::TempDir);

impl Repo {
    fn new(files: &[(&str, &str)]) -> Repo {
        let repo = Repo(tempfile::tempdir().unwrap());
        repo.git().write(&["init", "-q"], None).unwrap();
        repo.put(files);
        repo.git().write(&["add", "-A"], None).unwrap();
        let who = ["-c", "user.name=a", "-c", "user.email=a@b.example", "-c", "commit.gpgsign=false"];
        repo.git().write(&[&who[..], &["commit", "-qm", "start"]].concat(), None).unwrap();
        repo
    }

    fn git(&self) -> Git {
        Git { root: self.0.path().canonicalize().unwrap() }
    }

    fn put(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.0.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn read(&self) -> Report {
        read(&self.git())
    }
}

fn read(git: &Git) -> Report {
    test_map::read(git, &git.changes(Scope::Uncommitted).unwrap()).unwrap()
}

fn source<'a>(report: &'a Report, path: &str) -> &'a Source {
    report.sources.iter().find(|source| source.path == path).unwrap()
}

/// Each function with how it changed and the cases that name it.
fn functions(report: &Report, path: &str) -> Vec<(String, FuncChange, Vec<String>)> {
    let named = |function: &test_map::Function| {
        function.cases.iter().map(|(test, case)| report.tests[*test].cases[*case].found.title.clone()).collect()
    };
    source(report, path).functions.iter().map(|f| (f.name.clone(), f.change, named(f))).collect()
}

#[test]
fn reads_the_sample() {
    let sample = Sample::make(NOW).unwrap();
    let report = read(&Git::open(sample.repo()).unwrap());
    let state = |path: &str| source(&report, path).state;
    assert_eq!(state("src/auth/session.ts"), SourceState::TestsChanged);
    assert_eq!(state("src/auth/passkeys.ts"), SourceState::NoTest);
    assert_eq!(state("src/auth/legacy-token.ts"), SourceState::Deleted);
    let first = "a session names its user".to_owned();
    let second = "a changed cookie is refused".to_owned();
    assert_eq!(
        functions(&report, "src/auth/session.ts"),
        [
            ("createSession".into(), FuncChange::Changed, vec![first.clone()]),
            ("readSession".into(), FuncChange::Changed, vec![first, second]),
        ]
    );
    let email = &source(&report, "src/users/email.ts").functions[0];
    assert_eq!((email.change, email.other.as_deref()), (FuncChange::Moved, Some("src/auth/password-login.ts")));
    let totals = report.totals();
    assert_eq!((totals.functions, totals.named), (5, 2));
    assert_eq!((totals.removed, totals.skipped, totals.newly_skipped, totals.new), (2, 1, 1, 0));
    assert_eq!(
        totals.sentence(),
        "2 of 5 changed functions are named in a test. 2 tests were removed and 1 test is now skipped."
    );
    assert_eq!(report.other, 2);
    assert!(report.coverage.is_empty());
    let commands: Vec<&str> = report.commands.iter().map(|command| command.text.as_str()).collect();
    assert_eq!(commands, ["bun test ./test/auth/session.test.ts"]);
}

#[test]
fn a_change_that_is_not_on_disk_is_not_guessed_at() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let changes = git.changes(Scope::Uncommitted).unwrap();
    std::fs::write(sample.repo().join("src/auth/session.ts"), "export function other() {}\n").unwrap();
    let report = test_map::read(&git, &changes).unwrap();
    let session = source(&report, "src/auth/session.ts");
    assert!(session.stale && session.functions.is_empty() && session.added.is_empty());
}

#[test]
fn follows_typescript_imports_one_step() {
    let repo = Repo::new(&[
        ("package.json", r#"{"name":"box","scripts":{"test":"vitest"}}"#),
        ("bun.lock", ""),
        ("src/math.ts", "export const half = (n: number) => n / 2\nexport const run = () => 1\n"),
        ("src/index.ts", "export * from \"./math.js\"\n"),
        ("src/deep.ts", "export function deep() {\n  return 1;\n}\n"),
        ("src/uses-deep.ts", "import { deep } from \"./deep\";\nexport const shallow = () => deep();\n"),
        ("test/a.test.ts", "import { half } from \"../src\";\ntest(\"halves\", () => { half(2) });\n"),
        ("test/b.test.ts", "import { shallow } from \"@/uses-deep\";\ntest(\"runs\", () => { shallow() }); // deep\n"),
    ]);
    repo.put(&[
        ("src/math.ts", "export const half = (n: number) => n * 0.5\nexport const run = () => 2\n"),
        ("src/deep.ts", "export function deep() {\n  return 20;\n}\n"),
    ]);
    let report = repo.read();
    assert_eq!(source(&report, "src/math.ts").links[0].how, How::Through("src/index.ts".into()));
    assert_eq!(
        functions(&report, "src/math.ts"),
        [("half".into(), FuncChange::Changed, vec!["halves".to_owned()]), ("run".into(), FuncChange::Changed, vec![])]
    );
    let deep = source(&report, "src/deep.ts");
    assert_eq!(deep.state, SourceState::Reached);
    assert_eq!(deep.reached, [("test/b.test.ts".to_owned(), "src/uses-deep.ts".to_owned())]);
    assert_eq!(report.commands[0].text, "bunx vitest run ./test/a.test.ts");
}

#[test]
fn reads_a_cargo_workspace() {
    let lib = "pub mod shape;\npub use shape::Square;\n";
    let shape = "pub struct Square(pub f32);\n\nimpl Square {\n    pub fn area(&self) -> f32 {\n        self.0 * self.0\n    }\n}\n\npub fn unit() -> Square {\n    Square(1.0)\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn a_unit_is_one() {\n        assert_eq!(unit().0, 1.0);\n    }\n}\n";
    let repo = Repo::new(&[
        ("rust/Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("rust/crates/geo/Cargo.toml", "[package]\nname = \"geo-kit\"\n"),
        ("rust/crates/geo/src/lib.rs", lib),
        ("rust/crates/geo/src/shape.rs", shape),
        (
            "rust/crates/geo/tests/areas.rs",
            "use geo_kit::shape::{self, Square};\n\n#[test]\n#[ignore]\nfn squares() {\n    assert_eq!(Square(2.0).area(), 4.0);\n}\n",
        ),
    ]);
    let edited = shape.replace("self.0 * self.0", "self.0.powi(2)").replace("Square(1.0)", "Square(1.)");
    repo.put(&[("rust/crates/geo/src/shape.rs", &edited)]);
    let report = repo.read();
    let path = "rust/crates/geo/src/shape.rs";
    let how: Vec<&How> = source(&report, path).links.iter().map(|link| &link.how).collect();
    assert_eq!(how, [&How::Inline, &How::Import]);
    assert_eq!(source(&report, path).state, SourceState::HasTests, "only the code beside the inline tests changed");
    assert_eq!(
        functions(&report, path),
        [
            ("area".into(), FuncChange::Changed, vec!["squares".to_owned()]),
            ("unit".into(), FuncChange::Changed, vec!["a_unit_is_one".to_owned()]),
        ]
    );
    let commands: Vec<&str> = report.commands.iter().map(|command| command.text.as_str()).collect();
    assert_eq!(
        commands,
        ["cd rust && cargo test -p geo-kit --test areas", "cd rust && cargo test -p geo-kit --lib shape"]
    );
}

#[test]
fn reads_python_and_go() {
    let repo = Repo::new(&[
        ("api/pyproject.toml", "[tool.pytest.ini_options]\n"),
        ("api/src/harbor/__init__.py", ""),
        (
            "api/src/harbor/tide.py",
            "class Tide:\n    def __init__(self, at):\n        self.at = at\n\n    def high(\n        self,\n    ) -> bool:\n        return self.at > 3\n\n\ndef low(at):\n    return at < 1\n",
        ),
        (
            "api/tests/test_tide.py",
            "import pytest\nfrom harbor.tide import (\n    Tide,\n    low,\n)\n\n\nclass TestTide:\n    @pytest.mark.skip(reason=\"slow\")\n    def test_high(self):\n        assert Tide(4).high()\n\n\ndef test_other():\n    assert True\n",
        ),
        ("go/go.mod", "module harbor.example/tide\n"),
        (
            "go/moon/moon.go",
            "package moon\n\nfunc (m *Moon) Full() bool {\n\treturn m.age == 14\n}\n\nfunc next(m map[string]interface{}) interface{} {\n\treturn 1\n}\n",
        ),
        (
            "go/moon/moon_test.go",
            "package moon\n\nimport \"testing\"\n\nfunc TestFull(t *testing.T) {\n\tif !(&Moon{}).Full() {\n\t\tt.Fatal()\n\t}\n}\n",
        ),
    ]);
    repo.put(&[
        ("api/src/harbor/tide.py", "class Tide:\n    def __init__(self, at):\n        self.at = at\n\n    def high(\n        self,\n    ) -> bool:\n        return self.at > 4\n\n\ndef low(at):\n    return at < 2\n"),
        ("go/moon/moon.go", "package moon\n\nfunc (m *Moon) Full() bool {\n\treturn m.age == 15\n}\n\nfunc next(m map[string]interface{}) interface{} {\n\treturn 2\n}\n"),
    ]);
    let report = repo.read();
    assert_eq!(
        functions(&report, "api/src/harbor/tide.py"),
        [
            ("high".into(), FuncChange::Changed, vec!["test_high".to_owned()]),
            ("low".into(), FuncChange::Changed, vec![])
        ]
    );
    let skipped: Vec<bool> = report.tests[0].cases.iter().map(|case| case.found.skipped).collect();
    assert_eq!(skipped, [true, false]);
    assert_eq!(
        functions(&report, "go/moon/moon.go"),
        [
            ("Full".into(), FuncChange::Changed, vec!["TestFull".to_owned()]),
            ("next".into(), FuncChange::Changed, vec![])
        ]
    );
    let commands: Vec<&str> = report.commands.iter().map(|command| command.text.as_str()).collect();
    assert_eq!(commands, ["cd api && pytest tests/test_tide.py", "cd go && go test ./moon -run \"^(TestFull)$\""]);
}

#[test]
fn tells_which_cases_changed() {
    let old = "describe(\"a\", () => {\n  test(\"same\", () => { one() });\n  test(\"edited\", () => { two() });\n  test(\"old title\", () => { three() });\n  test(\"gone\", () => { four() });\n});\n";
    let new = "describe(\"a\", () => {\n  // moved down\n  test(\"same\", () => { one() });\n  test(\"edited\", () => { 2 });\n  test(\"new title\", () => { three() });\n  test.only(\"fresh\", () => { five() });\n});\n";
    let repo = Repo::new(&[("x.test.ts", old)]);
    repo.put(&[("x.test.ts", new)]);
    let report = repo.read();
    let cases: Vec<(&str, CaseChange)> =
        report.tests[0].cases.iter().map(|case| (case.found.title.as_str(), case.change)).collect();
    assert_eq!(
        cases,
        [
            ("same", CaseChange::Same),
            ("edited", CaseChange::Changed),
            ("new title", CaseChange::Changed),
            ("fresh", CaseChange::New),
            ("gone", CaseChange::Removed),
        ]
    );
    assert_eq!(report.tests[0].cases[0].found.group, "a");
    assert_eq!(report.totals().only, 1);
}

#[test]
fn marks_the_added_lines_that_ran() {
    let sample = Sample::make(NOW).unwrap();
    let git = Git::open(sample.repo()).unwrap();
    let root = git.root.display();
    let lcov = format!(
        "SF:{root}/src/mail/mailer.ts\nDA:6,2\nDA:7,2\nDA:8,0\nDA:10,2\nend_of_record\nSF:src/users/email.ts\nDA:2,0\nend_of_record\n"
    );
    std::fs::create_dir(sample.repo().join("coverage")).unwrap();
    std::fs::write(sample.repo().join("coverage/lcov.info"), lcov).unwrap();
    let report = read(&git);
    let mailer = source(&report, "src/mail/mailer.ts");
    let covered = mailer.coverage.as_ref().unwrap();
    assert_eq!((covered.ran, covered.older), ((1, 2), false));
    assert_eq!(mailer.functions[0].ran, Some((1, 2)));
    assert_eq!(source(&report, "src/users/email.ts").coverage.as_ref().unwrap().ran, (0, 1));
    assert!(source(&report, "src/auth/passkeys.ts").coverage.is_none());

    std::thread::sleep(std::time::Duration::from_millis(20));
    let path = sample.repo().join("src/mail/mailer.ts");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text + "// later\n").unwrap();
    assert!(source(&read(&git), "src/mail/mailer.ts").coverage.as_ref().unwrap().older);
}

fn names(text: &str, lang: Lang) -> Vec<(String, u32, u32)> {
    scan(text, lang, false)
        .functions
        .into_iter()
        .map(|f| (f.owner.map_or(String::new(), |owner| owner + ".") + &f.name, f.first, f.last))
        .collect()
}

#[test]
fn scans_typescript() {
    let text = r#"export function over(a: string): void
export function over(a: number): void
export function over(a: any): { b: string } {
  const re = /["'{]/g; // it's
  return `${a ? `}${"{"}` : ""}`
}
const arrow = async <T,>(x: T): Promise<{ a: T }> => {
  return { a: x }
}
const list = [1, 2].map((x) => x)
let plain: (x: number) => number = (x) =>
  x + 1
@Tag("x")
export class Box<T> extends Base<{ a: 1 }> {
  private count = 0
  constructor(private a: number) { super() }
  static async *all(): AsyncGenerator<number> { yield 1 }
  handle = (e: Event) => { go() }
  get size() { return 1 }
}
export const load = Effect.fn("load")(function* () {
  yield* 1
})
export default async function () {}
"#;
    assert_eq!(
        names(text, Lang::Js),
        [
            ("over".to_owned(), 3, 6),
            ("arrow".into(), 7, 9),
            ("plain".into(), 11, 12),
            ("Box.constructor".into(), 16, 16),
            ("Box.all".into(), 17, 17),
            ("Box.handle".into(), 18, 18),
            ("Box.size".into(), 19, 19),
            ("load".into(), 21, 23),
            ("default".into(), 24, 24),
        ]
    );
}

#[test]
fn scans_rust() {
    let text = r##"const S: &str = r#"fn no() {"#;
pub(crate) fn life<'a>(c: char) -> &'a str where char: Copy {
    if c == '{' { "}" } else { "\"" }
}
impl<T: Clone> Trait<T> for Holder<T> {
    fn go(&self) { fn inner() {} }
}
trait Named: Send { fn name(&self); fn both(&self) {} }
macro_rules! m { () => { fn hidden() {} } }
#[cfg(test)]
mod tests {
    fn help() {}
    #[tokio::test]
    async fn waits() { help() }
}
"##;
    let found = scan(text, Lang::Rust, false);
    let functions: Vec<_> = found.functions.iter().map(|f| (f.owner.as_deref(), f.name.as_str(), f.helper)).collect();
    assert_eq!(
        functions,
        [(None, "life", false), (Some("Holder"), "go", false), (Some("Named"), "both", false), (None, "help", true)]
    );
    assert_eq!((found.cases[0].title.as_str(), found.cases[0].first, found.cases[0].last), ("waits", 13, 14));
}

#[test]
fn scans_tables_skips_and_odd_titles() {
    let text = "xdescribe('off', () => { it(\"in\", f) })\ntest.each([[1, 2]])(\"adds %i\", (a) => {})\nit.effect(`t ${1}`, () => {})\nconst ok = /a/.test(name)\ntest.todo(\"later\")\nfunction test(a, b) {}\n";
    let cases: Vec<_> = scan(text, Lang::Js, true).cases.into_iter().map(|c| (c.title, c.skipped)).collect();
    assert_eq!(
        cases[..4],
        [("in".into(), true), ("adds %i".into(), false), ("t ${1}".into(), false), ("later".into(), true)]
    );
}
