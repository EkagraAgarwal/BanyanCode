//! Things that take more than one line: test cases and handlers that do nothing with an error.

use std::ops::Range;

use super::lex::{Kind, Line, call, has_word, words};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    pub from: u32,
    pub to: u32,
    /// Lines that assert something.
    pub asserts: Vec<u32>,
    /// Whether its end was in sight.
    pub whole: bool,
}

/// Line numbers of the test modules inside a Rust source file.
pub fn test_modules(kind: Kind, lines: &[Line]) -> Vec<Range<u32>> {
    if kind != Kind::Rust {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (ix, line) in lines.iter().enumerate() {
        if !line.code.trim_start().starts_with("#[cfg(test)]") {
            continue;
        }
        let end = enclosed(lines, ix, 0, '{', '}').map_or(line.number, |(end, _)| lines[end].number);
        out.push(line.number..end + 1);
    }
    out
}

/// The line and byte just after the bracket that closes the first `open` found from here.
/// Nothing when the lines skip or end first.
fn enclosed(lines: &[Line], ix: usize, at: usize, open: char, close: char) -> Option<(usize, usize)> {
    let (mut depth, mut from) = (0u32, at);
    for here in ix..lines.len() {
        if here > ix && lines[here - 1].number + 1 != lines[here].number {
            return None;
        }
        for (at, letter) in lines[here].code.get(from..).unwrap_or("").char_indices() {
            if letter == open {
                depth += 1;
            }
            if letter == close && depth > 0 {
                depth -= 1;
                if depth == 0 {
                    return Some((here, from + at + 1));
                }
            }
        }
        from = 0;
    }
    None
}

fn asserts(kind: Kind, line: &Line) -> bool {
    let code = &line.code;
    let named = |start: &str| {
        code.match_indices(start).any(|(at, _)| {
            let clear = !code[..at].chars().last().is_some_and(|letter| letter.is_alphanumeric());
            let rest = code[at..].trim_start_matches(|letter: char| letter.is_alphanumeric() || letter == '_');
            clear && (rest.starts_with(['(', '!', '.']) || (kind == Kind::Python && rest.starts_with(' ')))
        })
    };
    let expects = matches!(kind, Kind::Script | Kind::Python | Kind::Braces) && call(code, "expect").is_some();
    let go = kind == Kind::Go
        && ["t.Error(", "t.Errorf(", "t.Fatal(", "t.Fatalf(", "t.Fail(", "require."]
            .iter()
            .any(|end| code.contains(end));
    expects || go || named("assert") || named("prop_assert")
}

/// The test cases a side of a file declares.
pub fn cases(kind: Kind, lines: &[Line]) -> Vec<Case> {
    let mut out = Vec::new();
    for ix in 0..lines.len() {
        let found = match kind {
            Kind::Script => script_case(lines, ix),
            Kind::Rust | Kind::Braces => marked_case(kind, lines, ix),
            Kind::Python => python_case(lines, ix),
            Kind::Go => go_case(lines, ix),
            _ => return out,
        };
        let Some((name, end)) = found else { continue };
        let last = end.unwrap_or(ix);
        let asserts =
            lines[ix..=last].iter().filter(|line| asserts(kind, line)).map(|line| line.number).collect::<Vec<_>>();
        out.push(Case { name, from: lines[ix].number, to: lines[last].number, asserts, whole: end.is_some() });
    }
    out
}

type Found = Option<(String, Option<usize>)>;

/// `test("name", …)`, `it.skip("name", …)`, `it.each(rows)("name", …)`.
fn script_case(lines: &[Line], ix: usize) -> Found {
    let line = &lines[ix];
    let start = line.code.len() - line.code.trim_start().len();
    let rest = &line.code[start..];
    let word = ["test", "it", "xit", "xtest", "fit"]
        .into_iter()
        .find(|word| rest.strip_prefix(word).is_some_and(|rest| rest.starts_with(['(', '.', '`'])))?;
    let chain = rest[word.len()..].split(['(', '`']).next().unwrap_or("");
    let helpers = ["describe", "beforeEach", "afterEach", "beforeAll", "afterAll", "use", "step", "extend"];
    let plain = chain.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.');
    if !plain || chain.split('.').any(|part| helpers.contains(&part)) {
        return None;
    }
    let mut from = (ix, start);
    let mut end = enclosed(lines, ix, start, '(', ')');
    if chain.ends_with(".each")
        && let Some((line, at)) = end
        && lines[line].code[at..].starts_with('(')
    {
        from = (line, at);
        end = enclosed(lines, line, at, '(', ')');
    }
    let name = (from.0..lines.len().min(from.0 + 2)).find_map(|here| {
        let skip = if here == from.0 { from.1 } else { 0 };
        first_string(&lines[here].live(), skip)
    })?;
    Some((name, end.map(|(line, _)| line)))
}

fn first_string(text: &str, from: usize) -> Option<String> {
    let text = text.get(from..)?;
    let at = text.find(['"', '\'', '`'])?;
    let mark = text[at..].chars().next()?;
    let inside = &text[at + 1..];
    Some(inside[..inside.find(mark)?].to_owned())
}

fn name_before_bracket(code: &str) -> Option<&str> {
    let before = code[..code.find('(')?].trim_end();
    let at = before.rfind(|letter: char| !(letter.is_alphanumeric() || letter == '_')).map_or(0, |at| at + 1);
    Some(&before[at..]).filter(|name| !name.is_empty())
}

/// A function under `#[test]` or `@Test`.
fn marked_case(kind: Kind, lines: &[Line], ix: usize) -> Found {
    let code = lines[ix].code.trim_start();
    let (mark, declares) = match kind {
        Kind::Rust => ('#', has_word(code, "fn")),
        _ => ('@', code.contains('(') && !code.starts_with('@')),
    };
    if !declares {
        return None;
    }
    let marked = lines[..ix]
        .iter()
        .rev()
        .take(8)
        .map(|line| line.code.trim_start())
        .take_while(|code| code.is_empty() || code.starts_with(mark))
        .any(|code| match kind {
            Kind::Rust => has_word(code.split('(').next().unwrap_or(code), "test"),
            _ => ["@Test", "@ParameterizedTest", "@RepeatedTest"].iter().any(|mark| code.starts_with(mark)),
        });
    if !marked {
        return None;
    }
    Some((name_before_bracket(code)?.to_owned(), enclosed(lines, ix, 0, '{', '}').map(|(line, _)| line)))
}

fn go_case(lines: &[Line], ix: usize) -> Found {
    let code = &lines[ix].code;
    if !code.starts_with("func Test") {
        return None;
    }
    Some((name_before_bracket(code)?.to_owned(), enclosed(lines, ix, 0, '{', '}').map(|(line, _)| line)))
}

fn indent(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

fn python_case(lines: &[Line], ix: usize) -> Found {
    let code = lines[ix].code.trim_start();
    let code = code.strip_prefix("async ").unwrap_or(code);
    if !code.starts_with("def test") {
        return None;
    }
    let depth = indent(&lines[ix].text);
    let mut last = ix;
    for here in ix + 1..lines.len() {
        if lines[here - 1].number + 1 != lines[here].number {
            return Some((name_before_bracket(code)?.to_owned(), None));
        }
        let line = &lines[here];
        if line.code.trim().is_empty() {
            continue;
        }
        // The closing bracket of a long signature sits as deep as the function itself.
        if indent(&line.text) <= depth && !line.code.trim_start().starts_with(')') {
            break;
        }
        last = here;
    }
    Some((name_before_bracket(code)?.to_owned(), Some(last)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Silent {
    pub from: u32,
    pub to: u32,
    pub mark: Range<usize>,
    pub saw: &'static str,
}

/// Handlers that catch an error and do nothing with it.
pub fn silent(kind: Kind, lines: &[Line]) -> Vec<Silent> {
    let mut out = Vec::new();
    for (ix, line) in lines.iter().enumerate() {
        match kind {
            Kind::Script | Kind::Braces => {
                for at in words(&line.code, "catch") {
                    let method = line.code[..at].ends_with('.');
                    let found = if method { promise(line, at) } else { block(lines, ix, at, "catch block") };
                    out.extend(found);
                }
            }
            Kind::Python => out.extend(except(lines, ix)),
            Kind::Go => {
                let code = line.code.trim();
                if code.starts_with("if ") && code.ends_with("err != nil {") {
                    out.extend(block(lines, ix, indent(&line.text), "error check"));
                }
            }
            _ => return out,
        }
    }
    out
}

fn block(lines: &[Line], ix: usize, at: usize, what: &str) -> Option<Silent> {
    // The bracket may open on the next line, but not after another statement.
    let open = (ix..lines.len().min(ix + 2)).find_map(|here| {
        let from = if here == ix { at } else { 0 };
        lines[here].code[from..].find('{').map(|found| (here, from + found))
    })?;
    let (end, after) = enclosed(lines, open.0, open.1, '{', '}')?;
    let (mut code, mut comment) = (String::new(), String::new());
    for here in open.0..=end {
        let from = if here == open.0 { open.1 + 1 } else { 0 };
        let to = if here == end { after - 1 } else { lines[here].code.len() };
        code.push_str(&lines[here].code[from..to]);
        comment.push_str(&lines[here].comment()[from..to]);
    }
    if !code.trim().is_empty() {
        return None;
    }
    let saw = match (what, comment.trim().is_empty()) {
        ("catch block", true) => "This catch block is empty, so the error disappears.",
        ("catch block", false) => "This catch block holds only a comment, so the error disappears.",
        (_, true) => "This error check is empty, so the error disappears.",
        (_, false) => "This error check holds only a comment, so the error disappears.",
    };
    let mark = at..if open.0 == ix { open.1 + 1 } else { lines[ix].code.trim_end().len().max(at) };
    Some(Silent { from: lines[ix].number, to: lines[end].number, mark, saw })
}

/// `.catch(() => {})`
fn promise(line: &Line, at: usize) -> Option<Silent> {
    let rest = &line.code[at..];
    let open = rest.find('(')?;
    let (_, end) = enclosed(std::slice::from_ref(line), 0, at, '(', ')')?;
    let given: String = line.live()[at + open + 1..end - 1].chars().filter(|letter| !letter.is_whitespace()).collect();
    let body = match given.split_once("=>") {
        Some((names, body)) if !names.contains('{') || names.starts_with("({") => body,
        _ if given.starts_with("function(") => &given[given.find('{')?..],
        _ => given.as_str(),
    };
    let saw = match body {
        "{}" | "noop" | "undefined" | "void0" => "This catch does nothing, so a failed promise disappears.",
        "null" => "This catch turns every failure into null and says nothing.",
        _ => return None,
    };
    Some(Silent { from: line.number, to: line.number, mark: at..end, saw })
}

/// Only broad handlers count: passing over one named error is often meant.
fn except(lines: &[Line], ix: usize) -> Option<Silent> {
    let line = &lines[ix];
    let code = line.code.trim();
    let (caught, same) = code.strip_prefix("except")?.split_once(':')?;
    let caught = caught.split(" as ").next().unwrap_or(caught).trim();
    if !matches!(caught, "" | "Exception" | "BaseException") {
        return None;
    }
    let idle = |code: &str| matches!(code.trim(), "pass" | "...");
    let end = if same.trim().is_empty() {
        let next = lines[ix + 1..].iter().find(|line| !line.code.trim().is_empty())?;
        idle(&next.code).then_some(next.number)?
    } else {
        idle(same).then_some(line.number)?
    };
    let start = indent(&line.text);
    let mark = start..start + code.len();
    Some(Silent { from: line.number, to: end, mark, saw: "This catches every error and passes over it." })
}

#[cfg(test)]
mod tests {
    use super::super::lex;
    use super::*;

    fn lines(path: &str, text: &str) -> Vec<Line> {
        lex::read(Kind::of(path), text.lines().enumerate().map(|(ix, line)| (ix as u32 + 1, line)))
    }

    fn found(path: &str, text: &str) -> Vec<(String, u32, u32, usize)> {
        cases(Kind::of(path), &lines(path, text))
            .into_iter()
            .map(|case| (case.name, case.from, case.to, case.asserts.len()))
            .collect()
    }

    #[test]
    fn finds_cases_in_each_language() {
        let ts = "describe(\"all\", () => {\n  test.skip(\"one\", () => {\n    expect(a).toBe(1);\n    expect(b).toBe(2);\n  });\n  it.each([1, 2])(\"two\", (n) => assert(n));\n  test.beforeEach(() => {});\n  latest(\"x\");\n});";
        assert_eq!(found("a.test.ts", ts), [("one".into(), 2, 5, 2), ("two".into(), 6, 6, 1)]);
        let rust = "#[tokio::test]\n#[ignore]\nasync fn one() {\n    assert_eq!(1, 1);\n}\nfn helper() {}\n#[cfg(test)]\nfn other() {}";
        assert_eq!(found("a.rs", rust), [("one".into(), 3, 5, 1)]);
        let python = "def test_a(x):\n    assert x\n\n    assert not x\n\ndef other():\n    pass\n";
        assert_eq!(found("test_a.py", python), [("test_a".into(), 1, 4, 2)]);
        let go = "func TestA(t *testing.T) {\n\tif x {\n\t\tt.Fatal(\"no\")\n\t}\n}";
        assert_eq!(found("a_test.go", go), [("TestA".into(), 1, 5, 1)]);
        let java = "  @Test\n  void adds() {\n    assertEquals(1, one());\n  }";
        assert_eq!(found("ATest.java", java), [("adds".into(), 2, 4, 1)]);
    }

    #[test]
    fn finds_silent_handlers() {
        let count = |path: &str, text: &str| silent(Kind::of(path), &lines(path, text)).len();
        assert_eq!(count("a.ts", "try { a() } catch (error) {\n}\nb()"), 1);
        assert_eq!(count("a.ts", "try { a() } catch {\n  // fine\n}"), 1);
        assert_eq!(count("a.ts", "try { a() } catch (e) { report(e) }"), 0);
        assert_eq!(count("a.ts", "run().catch(() => {});\nrun().catch((e) => undefined);\nrun().catch(noop)"), 3);
        assert_eq!(count("a.ts", "run().catch((e) => log(e));\nrun().catch(report); // catch {}"), 0);
        assert_eq!(count("a.py", "try:\n    a()\nexcept Exception as e:\n    pass"), 1);
        assert_eq!(count("a.py", "try:\n    a()\nexcept: pass"), 1);
        assert_eq!(count("a.py", "try:\n    a()\nexcept KeyError:\n    pass\nexcept Exception:\n    raise"), 0);
        assert_eq!(count("a.go", "if err != nil {\n}\nif err != nil {\n\treturn err\n}"), 1);
    }

    #[test]
    fn finds_the_test_module() {
        let source = lines("a.rs", "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() {}\n}\nfn c() {}");
        assert_eq!(test_modules(Kind::Rust, &source), [2..6]);
    }
}
