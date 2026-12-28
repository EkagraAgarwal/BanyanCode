use banyan_client::demo;
use banyan_client::model::*;
use banyan_client::prompts::trace::{
    Around, EXAMPLE, Problem, Spot, Told, excerpt, inside, is_library, last_failed, matching, prompt, read,
    sample_text, whole, within,
};
use serde_json::json;

/// `path:line:column name!`, where the mark stands for installed software.
fn frames(problem: &Problem) -> Vec<String> {
    problem
        .frames
        .iter()
        .map(|frame| {
            let name = frame.name.as_ref().map(|name| format!(" {name}")).unwrap_or_default();
            format!("{}{name}{}", frame.place.label(), if frame.library { " !" } else { "" })
        })
        .collect()
}

struct Case {
    tool: &'static str,
    text: &'static str,
    /// Each error: its message and its frames.
    wanted: &'static [(&'static str, &'static [&'static str])],
}

const CASES: &[Case] = &[
    Case {
        tool: "node",
        text: "/work/app/src/user.js:10\n    return user.name;\n                ^\n\nTypeError: Cannot read properties of undefined (reading 'name')\n    at getName (/work/app/src/user.js:10:17)\n    at async Promise.all (index 0)\n    at Object.<anonymous> (/work/app/src/index.js:3:1)\n    at /work/app/node_modules/express/lib/router.js:12:3\n    at Module._compile (node:internal/modules/cjs/loader:1105:14)\n\nNode.js v22.1.0",
        wanted: &[(
            "TypeError: Cannot read properties of undefined (reading 'name')",
            &[
                "/work/app/src/user.js:10:17 getName",
                "/work/app/src/index.js:3:1 Object.<anonymous>",
                "/work/app/node_modules/express/lib/router.js:12:3 !",
                "node:internal/modules/cjs/loader:1105:14 Module._compile !",
            ],
        )],
    },
    Case {
        tool: "browser",
        text: "Uncaught (in promise) Error: nope\n    at save (http://localhost:5173/src/save.tsx?t=1712:8:9)\n    at onClick (webpack-internal:///./src/button.tsx:4:2)",
        wanted: &[("Uncaught (in promise) Error: nope", &["src/save.tsx:8:9 save", "src/button.tsx:4:2 onClick"])],
    },
    Case {
        tool: "firefox",
        text: "Error: nope\nsave@http://localhost:5173/src/save.tsx:8:9\n@http://localhost:5173/src/main.tsx:2:1",
        wanted: &[("Error: nope", &["src/save.tsx:8:9 save", "src/main.tsx:2:1"])],
    },
    Case {
        tool: "windows node",
        text: "ReferenceError: x is not defined\n    at run (C:\\Users\\Zoë B\\app\\src\\a.ts:3:5)\n    at file:///C:/Users/app/src/b.ts:9:1",
        wanted: &[(
            "ReferenceError: x is not defined",
            &["C:\\Users\\Zoë B\\app\\src\\a.ts:3:5 run", "C:/Users/app/src/b.ts:9:1"],
        )],
    },
    Case {
        tool: "tsc",
        text: "src/a.ts(41,3): error TS2305: Module \"./b\" has no exported member \"C\".\nsrc/a.ts(50,12): error TS2322: Type 'string' is not assignable to type 'number'.\n  Type 'x' is not assignable to type 'y'.\n\nFound 2 errors.",
        wanted: &[
            ("TS2305: Module \"./b\" has no exported member \"C\".", &["src/a.ts:41:3"]),
            ("TS2322: Type 'string' is not assignable to type 'number'.", &["src/a.ts:50:12"]),
        ],
    },
    Case {
        tool: "tsc pretty",
        text: "\u{1b}[96msrc/a.ts\u{1b}[0m:\u{1b}[93m41\u{1b}[0m:\u{1b}[93m3\u{1b}[0m - \u{1b}[91merror\u{1b}[0m\u{1b}[90m TS2305: \u{1b}[0mModule has no member.\r\n\r\n41   PasskeyButton,\r\n     ~~~~~~~~~~~~~\r\n",
        wanted: &[("TS2305: Module has no member.", &["src/a.ts:41:3"])],
    },
    Case {
        tool: "bun test",
        text: "bun test v1.2.0\n\nsrc/sum.test.ts:\n3 | test(\"adds\", () => {\n4 |   expect(sum(1, 2)).toBe(4);\n                        ^\nerror: expect(received).toBe(expected)\n\nExpected: 4\nReceived: 3\n\n      at <anonymous> (/work/src/sum.test.ts:4:21)\n(fail) adds [0.51ms]\n\n 0 pass\n 1 fail",
        wanted: &[("expect(received).toBe(expected)", &["/work/src/sum.test.ts:4:21"])],
    },
    Case {
        tool: "vitest",
        text: " FAIL  src/sum.test.ts > math > adds\nAssertionError: expected 3 to be 4 // Object.is equality\n\n- Expected\n+ Received\n\n- 4\n+ 3\n\n ❯ src/sum.test.ts:4:21\n      2| test('adds', () => {\n      4|   expect(sum(1, 2)).toBe(4)\n       |                     ^\n ❯ add node_modules/lib/add.js:1:2\n\n⎯⎯⎯⎯⎯⎯[1/1]⎯",
        wanted: &[(
            "AssertionError: expected 3 to be 4 // Object.is equality",
            &["src/sum.test.ts:4:21", "node_modules/lib/add.js:1:2 add !"],
        )],
    },
    Case {
        tool: "python",
        text: "Traceback (most recent call last):\n  File \"/work/main.py\", line 12, in <module>\n    run()\n  File \"/usr/lib/python3.12/json/decoder.py\", line 355, in raw_decode\n    raise JSONDecodeError(\"x\")\n    ^^^^^\n  File \"/work/load.py\", line 4, in load\n    return x[\"a\"]\nKeyError: 'a'",
        wanted: &[(
            "KeyError: 'a'",
            &["/work/load.py:4 load", "/usr/lib/python3.12/json/decoder.py:355 raw_decode !", "/work/main.py:12"],
        )],
    },
    Case {
        tool: "python chain",
        text: "Traceback (most recent call last):\n  File \"a.py\", line 1, in f\n    x\nValueError: bad\n\nDuring handling of the above exception, another exception occurred:\n\nTraceback (most recent call last):\n  File \"a.py\", line 3, in f\n    y\nRuntimeError: worse",
        wanted: &[("ValueError: bad", &["a.py:1 f"]), ("RuntimeError: worse", &["a.py:3 f"])],
    },
    Case {
        tool: "python syntax",
        text: "  File \"a.py\", line 3\n    def f(:\n          ^\nSyntaxError: invalid syntax",
        wanted: &[("SyntaxError: invalid syntax", &["a.py:3"])],
    },
    Case {
        tool: "pytest",
        text: "    def test_add():\n>       assert add(1, 2) == 4\nE       assert 3 == 4\nE        +  where 3 = add(1, 2)\n\ntests/test_add.py:5: AssertionError\n=== short test summary info ===",
        wanted: &[("assert 3 == 4", &["tests/test_add.py:5"])],
    },
    Case {
        tool: "rustc",
        text: "   Compiling app v0.1.0 (/work/app)\nwarning: unused variable: `x`\n --> src/lib.rs:2:9\n  |\n2 |     let x = 1;\n  |         ^\n\nerror[E0308]: mismatched types\n  --> src/main.rs:10:5\n   |\n9  | fn f() -> u32 {\n   |           --- expected `u32` because of return type\n10 |     \"a\"\n   |     ^^^ expected `u32`, found `&str`\n   |\n  ::: src/other.rs:3:1\n\nerror: aborting due to 1 previous error; 1 warning emitted\n\nFor more information about this error, try `rustc --explain E0308`.\nerror: could not compile `app` (bin \"app\") due to 1 previous error",
        wanted: &[("error[E0308]: mismatched types", &["src/main.rs:10:5", "src/other.rs:3:1"])],
    },
    Case {
        tool: "rust panic",
        text: "thread 'main' (4242) panicked at src/main.rs:4:10:\ncalled `Option::unwrap()` on a `None` value\nstack backtrace:\n   0: rust_begin_unwind\n             at /rustc/abc/library/std/src/panicking.rs:665:5\n   1: app::load\n             at ./src/main.rs:4:10\n   2: app::main\n             at ./src/main.rs:9:5\nnote: run with `RUST_BACKTRACE=full`",
        wanted: &[(
            "panicked: called `Option::unwrap()` on a `None` value",
            &[
                "src/main.rs:4:10 app::load",
                "/rustc/abc/library/std/src/panicking.rs:665:5 rust_begin_unwind !",
                "src/main.rs:9:5 app::main",
            ],
        )],
    },
    Case {
        tool: "old rust panic",
        text: "thread 'tests::adds' panicked at 'assertion failed: `(left == right)`', src/lib.rs:14:9",
        wanted: &[("panicked: assertion failed: `(left == right)`", &["src/lib.rs:14:9"])],
    },
    Case {
        tool: "go build",
        text: "# example.com/app\n./main.go:12:5: undefined: x\n./main.go:14: too many arguments",
        wanted: &[("undefined: x", &["main.go:12:5"]), ("too many arguments", &["main.go:14"])],
    },
    Case {
        tool: "go panic",
        text: "panic: runtime error: index out of range [5] with length 3\n\ngoroutine 1 [running]:\nmain.pick(...)\n\t/work/app/main.go:8\nmain.main()\n\t/work/app/main.go:13 +0x1d\nruntime.main()\n\t/usr/local/go/src/runtime/proc.go:250 +0x212\nexit status 2",
        wanted: &[(
            "panic: runtime error: index out of range [5] with length 3",
            &[
                "/work/app/main.go:8 main.pick",
                "/work/app/main.go:13 main.main",
                "/usr/local/go/src/runtime/proc.go:250 runtime.main !",
            ],
        )],
    },
    Case {
        tool: "go test",
        text: "--- FAIL: TestAdd (0.00s)\n    add_test.go:9: got 3, want 4\nFAIL",
        wanted: &[("got 3, want 4", &["add_test.go:9"])],
    },
    Case {
        tool: "java",
        text: "Exception in thread \"main\" java.lang.IllegalStateException: closed\n\tat com.acme.shop.Cart.add(Cart.java:42)\n\tat java.base/java.util.ArrayList.forEach(ArrayList.java:1511)\n\tat com.acme.App.main(App.java:7)\nCaused by: java.io.IOException: disk\n\tat com.acme.shop.Store.open(Store.java:9)\n\t... 2 more",
        wanted: &[
            (
                "java.lang.IllegalStateException: closed",
                &[
                    "com/acme/shop/Cart.java:42 com.acme.shop.Cart.add",
                    "java/util/ArrayList.java:1511 java.base/java.util.ArrayList.forEach !",
                    "com/acme/App.java:7 com.acme.App.main",
                ],
            ),
            ("java.io.IOException: disk", &["com/acme/shop/Store.java:9 com.acme.shop.Store.open"]),
        ],
    },
    Case {
        tool: "gcc",
        text: "src/main.c: In function 'main':\nsrc/main.c:7:3: warning: unused variable 'y' [-Wunused-variable]\nsrc/main.c:9:12: error: 'x' undeclared (first use in this function)\n    9 |     return x;\n      |            ^\nsrc/x.h:3:5: note: declared here\nmain.c:1:10: fatal error: nope.h: No such file or directory\ncompilation terminated.",
        wanted: &[
            ("'x' undeclared (first use in this function)", &["src/main.c:9:12", "src/x.h:3:5"]),
            ("nope.h: No such file or directory", &["main.c:1:10"]),
        ],
    },
    Case {
        tool: "msvc",
        text: "C:\\work\\src\\main.cpp(12): error C2065: 'x': undeclared identifier\nC:\\work\\src\\main.cpp(14,9): error C2143: syntax error",
        wanted: &[
            ("C2065: 'x': undeclared identifier", &["C:\\work\\src\\main.cpp:12"]),
            ("C2143: syntax error", &["C:\\work\\src\\main.cpp:14:9"]),
        ],
    },
    Case {
        tool: "dotnet",
        text: "System.NullReferenceException: Object reference not set\n   at Shop.Cart.Add(Item item) in C:\\work\\Cart.cs:line 42\n   at System.Linq.Enumerable.ToList()",
        wanted: &[(
            "System.NullReferenceException: Object reference not set",
            &["C:\\work\\Cart.cs:42 Shop.Cart.Add(Item item)"],
        )],
    },
    Case {
        tool: "eslint",
        text: "/work/src/a.ts\n   3:7   error    'x' is assigned a value but never used  no-unused-vars\n  10:1   warning  Missing return type\n\n✖ 2 problems (1 error, 1 warning)",
        wanted: &[("'x' is assigned a value but never used no-unused-vars", &["/work/src/a.ts:3:7"])],
    },
    Case {
        tool: "ruby",
        text: "app/main.rb:12:in 'load': undefined method 'x' for nil (NoMethodError)",
        wanted: &[("app/main.rb:12:in 'load': undefined method 'x' for nil (NoMethodError)", &["app/main.rb:12"])],
    },
    Case {
        tool: "plain place",
        text: "it breaks somewhere near src/auth/session.ts:41:7",
        wanted: &[("it breaks somewhere near src/auth/session.ts:41:7", &["src/auth/session.ts:41:7"])],
    },
    Case { tool: "nothing", text: "all good at 12:30:45, see localhost:3000 and 4 files", wanted: &[] },
    Case {
        tool: "message only",
        text: "error: listen EADDRINUSE: address already in use :::3000",
        wanted: &[("listen EADDRINUSE: address already in use :::3000", &[])],
    },
];

#[test]
fn reads_every_format() {
    let mut wrong = Vec::new();
    for case in CASES {
        for text in [case.text.to_owned(), case.text.replace('\n', "\r\n")] {
            let report = read(&text);
            let found: Vec<(String, Vec<String>)> =
                report.problems.iter().map(|problem| (problem.message.clone(), frames(problem))).collect();
            let wanted: Vec<(String, Vec<String>)> = case
                .wanted
                .iter()
                .map(|(message, frames)| {
                    ((*message).to_owned(), frames.iter().map(|&frame| frame.to_owned()).collect())
                })
                .collect();
            if found != wanted {
                wrong.push(format!("{}\n  found  {found:?}\n  wanted {wanted:?}", case.tool));
                break;
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn keeps_what_was_expected_and_the_test() {
    let bun = read(CASES.iter().find(|case| case.tool == "bun test").unwrap().text);
    assert_eq!(bun.problems[0].detail, ["Expected: 4", "Received: 3"]);
    let vitest = read(CASES.iter().find(|case| case.tool == "vitest").unwrap().text);
    assert_eq!(vitest.problems[0].test.as_deref(), Some("src/sum.test.ts > math > adds"));
    assert_eq!(vitest.problems[0].detail, ["- Expected", "+ Received", "- 4", "+ 3"]);
    let go = read(CASES.iter().find(|case| case.tool == "go test").unwrap().text);
    assert_eq!(go.problems[0].test.as_deref(), Some("TestAdd"));
    let tsc = read(CASES.iter().find(|case| case.tool == "tsc").unwrap().text);
    assert_eq!(tsc.problems[1].detail, ["Type 'x' is not assignable to type 'y'."]);
}

#[test]
fn groups_the_same_error() {
    let report = read(
        "a.ts(1,2): error TS2304: Cannot find name 'x'.\nb.ts(3,4): error TS2304: Cannot find name 'x'.\n\
         a.ts(9,2): error TS2304: Cannot find name 'x'.\na.ts(1,2): error TS2304: Cannot find name 'y'.",
    );
    assert_eq!(report.problems.len(), 2);
    assert_eq!(report.problems[0].times, 3);
    assert_eq!(frames(&report.problems[0]), ["a.ts:1:2", "b.ts:3:4", "a.ts:9:2"]);

    let stack = "Error: x\n    at f (/a/one.js:1:1)\n    at g (/a/two.js:2:2)\n";
    let other = "Error: x\n    at f (/a/three.js:1:1)\n    at g (/a/two.js:2:2)\n";
    let report = read(&format!("{stack}\n{stack}\n{other}"));
    assert_eq!(report.problems.iter().map(|problem| problem.times).collect::<Vec<_>>(), [2, 1]);
}

#[test]
fn finds_the_command() {
    for (text, wanted) in [
        ("$ bun test src\nerror: x", Some("bun test src")),
        ("PS C:\\work> cargo check\nerror: x", Some("cargo check")),
        ("> app@1.0.0 test\n> vitest run\n\nError: x", Some("vitest run")),
        ("a.ts(1,2): error TS1: x\nerror: script \"typecheck\" exited with code 1", Some("bun run typecheck")),
        ("Error: x", None),
    ] {
        let report = read(text);
        assert_eq!(report.command.as_deref(), wanted, "{text}");
        assert_eq!(report.problems.len(), 1, "{text}");
    }
}

#[test]
fn warnings_count_only_when_there_is_nothing_worse() {
    let report = read("warning: unused variable: `x`\n --> src/lib.rs:2:9\n");
    assert!(report.warnings_only);
    assert_eq!(report.problems.len(), 1);
}

#[test]
fn survives_hostile_text() {
    for text in [
        "at (".repeat(50_000),
        "é:1:2\n".repeat(50_000),
        "\u{1b}[".to_owned(),
        "\u{1b}".to_owned(),
        "File \"\nFile \"x\", line , in\n --> \n❯ \nat \nE   \nthread 'a' panicked at \nPS > \n: error\n(1,2): error"
            .to_owned(),
        "Traceback (most recent call last):".to_owned(),
        "नमस्ते.py:1:2: error: नमस्ते\n".repeat(400),
        "a.rs:99999999999999:1: error: x".to_owned(),
        "x".repeat(900_000),
    ] {
        let report = read(&text);
        assert!(report.problems.len() <= 200);
        assert_eq!(report.cut, text.len() > 400_000);
    }
    assert_eq!(read(""), Default::default());
}

#[test]
fn reads_single_places() {
    for (text, wanted) in [
        ("src/a.ts:12:5", Some("src/a.ts:12:5")),
        ("C:\\a b\\c.rs:7", Some("C:\\a b\\c.rs:7")),
        ("Makefile:12", None),
        ("./Makefile:12", Some("Makefile:12")),
        ("a.cs(4,2)", Some("a.cs:4:2")),
        ("12:30:45", None),
        ("http://localhost:3000/", None),
    ] {
        assert_eq!(whole(text).map(|place| place.label()).as_deref(), wanted, "{text}");
    }
    assert_eq!(within("see (src/a.ts:3) there").map(|place| place.label()).as_deref(), Some("src/a.ts:3"));
    assert_eq!(within("example.com:443 refused"), None);
}

#[test]
fn tells_installed_software_from_the_project() {
    for path in [
        "/a/node_modules/x/i.js",
        "C:\\app\\node_modules\\x\\i.js",
        "/home/u/.cargo/registry/src/x/lib.rs",
        "/venv/lib/python3.11/site-packages/x.py",
        "/rustc/abc/library/core/src/panicking.rs",
        "node:internal/process",
        "<frozen importlib._bootstrap>",
        "C:\\Program Files\\x\\a.js",
    ] {
        assert!(is_library(path, None), "{path}");
    }
    for path in ["src/a.ts", "/work/library/std.rs", "C:\\work\\python\\a.py", "internal/user.go"] {
        assert!(!is_library(path, None), "{path}");
    }
}

#[test]
fn matches_paths_to_project_files() {
    let files = ["src/auth/mod.rs", "src/http/mod.rs", "src/main.rs", "crates/x/src/main.rs", "Cargo.toml"];
    let find = |path: &str| matching(path, files);
    assert_eq!(find("/build/src/auth/mod.rs"), Some("src/auth/mod.rs"));
    assert_eq!(find("C:\\work\\SRC\\main.rs"), Some("src/main.rs"));
    assert_eq!(find("mod.rs"), None);
    assert_eq!(find("other.rs"), None);
    assert_eq!(inside("C:\\Work\\harbor\\src\\a.ts", "c:/work/harbor/"), Some("src/a.ts".into()));
    assert_eq!(inside("/work/harbor2/a.ts", "/work/harbor"), None);
}

#[test]
fn cuts_an_excerpt_around_the_line() {
    let text = "one\n    two\n    three\n    four\n    five\nsix\n";
    assert_eq!(excerpt(text, 3, 1).unwrap().text, "  2 | two\n> 3 | three\n  4 | four");
    assert_eq!(excerpt(text, 1, 1).unwrap().text, "> 1 | one\n  2 |     two");
    assert_eq!(excerpt(text, 6, 0).unwrap().text, "> 6 | six");
    assert_eq!(excerpt(text, 7, 1), None);
    assert_eq!(excerpt(text, 0, 1), None);
    assert_eq!(excerpt(text, u32::MAX, 9), None);
    assert!(excerpt(&"é".repeat(5_000), 1, 2).unwrap().text.ends_with('…'));
}

#[test]
fn takes_the_last_failed_command() {
    let tool = |command: &str, exit: i32, output: &str| {
        Part::Tool(ToolPart {
            id: command.into(),
            name: "shell".into(),
            state: ToolState::Completed {
                input: json!({ "command": command }),
                content: vec![ToolContent::Text { text: output.into() }],
                metadata: json!({ "exit": exit }),
            },
            time: PartTime::default(),
        })
    };
    let message = |id: &str, at: f64, content: Vec<Part>| Message {
        id: id.into(),
        time: MessageTime { created: at, ..Default::default() },
        body: MessageBody::Assistant(Assistant { content, ..Default::default() }),
    };
    let messages = [
        message("1", 1.0, vec![tool("bun lint", 1, "old")]),
        message("2", 2.0, vec![tool("bun test", 1, "boom"), tool("ls", 0, "fine")]),
    ];
    let failed = last_failed(&messages, f64::INFINITY).unwrap();
    assert_eq!((failed.command.as_deref(), failed.output.as_str()), (Some("bun test"), "boom"));
    assert_eq!(last_failed(&messages, 1.5).unwrap().output, "old");
    assert_eq!(last_failed(&messages, 0.0), None);
}

#[test]
fn the_example_fits_the_demo() {
    let report = read(EXAMPLE);
    assert_eq!(report.command.as_deref(), Some("bun test src/auth"));
    assert_eq!(report.problems.len(), 2);
    let seed = demo::seed(0.0);
    let files: Vec<&str> = seed.files.iter().map(|file| file.path.as_str()).collect();
    for problem in &report.problems {
        for frame in problem.own() {
            let file =
                matching(&frame.place.path, files.iter().copied()).unwrap_or_else(|| panic!("{}", frame.place.path));
            let line = frame.place.line.unwrap();
            let shown = excerpt(&sample_text(file).unwrap_or_else(|| panic!("{file}")), line, 3).unwrap();
            assert!(shown.text.contains(&format!("> {line} | ")), "{}", shown.text);
        }
    }
    let code = |path: &str, line| excerpt(&sample_text(path).unwrap(), line, 0).unwrap().text;
    assert!(code("src/auth/tokens.ts", 22).contains("value.split"));
    assert!(code("src/auth/session.ts", 43).contains("verify(value)"));
    assert!(code("src/http/middleware.ts", 44).contains("readSessionCookie(req)"));
    assert!(code("src/components/sign-in-sheet.tsx", 41).contains("PasskeyButton"));
}

#[test]
fn writes_the_prompt() {
    let spot = |label: &str, name: Option<&str>, code: Option<&str>| Spot {
        label: label.into(),
        name: name.map(str::to_owned),
        code: code.map(str::to_owned),
    };
    let told = Told {
        text: "TypeError: no".into(),
        test: Some("adds".into()),
        times: 1,
        spots: vec![spot("src/a.ts:3:1", Some("f"), Some("> 3 | f()")), spot("src/b.ts:9", None, None)],
    };
    let around =
        Around { did: "Opened the page".into(), expected: " ".into(), command: "bun  test\n".into(), whole: None };
    assert_eq!(
        prompt(std::slice::from_ref(&told), &around),
        "`bun test` gives an error.\n\nWhat I did: Opened the page\n\n\
         The error, in the test \"adds\":\n\n```\nTypeError: no\n```\n\nWhere, innermost first:\n\n\
         src/a.ts:3:1 in `f`\n```ts\n> 3 | f()\n```\n\nsrc/b.ts:9\n\n\
         Find the cause before you change anything, then fix it and run `bun test` again."
    );
    let many = Told { times: 3, spots: vec![spot("a.c:1", None, None), spot("b.c:2", None, None)], ..told.clone() };
    let text = prompt(&[told, many], &Around { whole: Some("```\nraw".into()), ..Default::default() });
    assert!(text.starts_with("I get 2 errors.\n\nError 1, in the test"));
    assert!(text.contains("Error 2, 3 times, in the test \"adds\":"));
    assert!(text.contains("Where:\n- a.c:1\n- b.c:2"));
    assert!(text.contains("The whole output:\n\n````\n```\nraw\n````"));
    assert!(text.ends_with("then fix them and check that it works."));
    assert_eq!(prompt(&[], &Around::default()), "");
}
