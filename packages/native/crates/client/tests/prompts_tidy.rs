//! Making pasted text smaller while keeping what it says.

use std::fmt::Write;
use std::time::Instant;

use banyan_client::prompts::tidy::*;

fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(str::to_owned).collect()
}

fn on(step: fn(&[String]) -> Vec<String>, text: &str) -> String {
    step(&lines(text)).join("\n")
}

fn all(text: &str) -> String {
    tidy(text, &pasted(text), &Step::ALL, r"C:\work\harbor").text
}

fn log(count: usize) -> String {
    let mut out = String::new();
    for ix in 0..count {
        writeln!(out, "2026-12-28T14:{:02}:{:02}Z INFO request {ix} took {} ms", ix / 60 % 60, ix % 60, ix % 90)
            .unwrap();
    }
    out
}

#[test]
fn colours_and_redrawn_lines_go() {
    assert_eq!(on(plain, "\u{1b}[1;31merror\u{1b}[0m: é🦀"), "error: é🦀");
    assert_eq!(on(plain, "10%\r50%\r100% done\r"), "100% done");
    assert_eq!(on(plain, "\u{1b}]8;;http://x\u{7}link\u{1b}]8;;\u{7}"), "link");
    assert_eq!(on(plain, "a\u{8}b\tc\u{1b}["), "b\tc");
    assert_eq!(on(plain, "untouched  "), "untouched  ");
}

#[test]
fn equal_lines_fold() {
    let text = format!("start\n{}end", "waiting for the port\n".repeat(215));
    assert_eq!(on(fold, &text), "start\nwaiting for the port\n[the line above 214 more times]\nend");
    let few = "}\n}\n}\n}";
    assert_eq!(on(fold, few), few, "a note longer than the lines helps nobody");
}

#[test]
fn lines_that_differ_by_numbers_keep_both_ends() {
    let text = (1..=50).map(|n| format!("copied {n} of 50 files")).collect::<Vec<_>>().join("\n");
    assert_eq!(
        on(fold, &text),
        "copied 1 of 50 files\n[the line above 48 more times, only numbers differ]\ncopied 50 of 50 files"
    );
}

#[test]
fn a_failed_request_is_not_folded_away() {
    let mut text: Vec<String> = (0..40).map(|n| format!("GET /berths/{n} 200 in {n} ms")).collect();
    text[20] = "GET /berths/20 500 in 20 ms".into();
    let out = fold(&text).join("\n");
    assert!(out.contains("GET /berths/20 500 in 20 ms"), "{out}");
    assert!(out.lines().count() < 10);
}

#[test]
fn repeated_groups_fold() {
    let text = "connecting to the mail server\nit did not answer in time\n".repeat(30);
    assert_eq!(
        on(fold, text.trim_end()),
        "connecting to the mail server\nit did not answer in time\n[the 2 lines above 29 more times]"
    );
}

#[test]
fn shared_starts_and_times_are_noted_once() {
    let text = "api-1  | 2026-12-28 10:00:01,120 INFO listening on port 3000\napi-1  | 2026-12-28 10:00:02,340 WARN slow query, 812 ms\napi-1  | 2026-12-28 10:00:09,001 INFO closed the last connection\napi-1  | 2026-12-28 10:00:10,001 INFO done";
    let out = on(prefixes, text);
    let mut out = out.lines();
    let note = out.next().unwrap();
    assert!(note.contains("api-1") && note.contains("10:00:01,120") && note.contains("10:00:10,001"), "{note}");
    assert_eq!(out.next(), Some("INFO listening on port 3000"));
    assert_eq!(out.next(), Some("WARN slow query, 812 ms"));
}

#[test]
fn many_kinds_of_time_are_known() {
    let kinds = [
        "2026-12-28T10:00:01.123Z",
        "[2026-12-28 10:00:01]",
        "[10:00:01]",
        "10:00:01.5",
        "Dec  8 10:00:01",
        "[   12.345678]",
        "2026/12/28 10:00:01",
        "2026-12-28T10:00:01+05:30",
        "(10:00:01)",
    ];
    for time in kinds {
        let text =
            (0..9).map(|n| format!("{time} something happened {}", "x".repeat(n))).collect::<Vec<_>>().join("\n");
        let out = on(prefixes, &text);
        assert!(
            out.lines().nth(1).unwrap().starts_with("something happened") || !out.contains("\nDec"),
            "{time}: {out}"
        );
        assert!(!out.lines().last().unwrap().contains(":0"), "{time}: {out}");
    }
    let plain = "10 apples\n12 pears\n2026 was a year\n14:3 is a score";
    assert_eq!(on(prefixes, plain), plain);
}

#[test]
fn lines_without_a_shared_start_stay() {
    let text = "alpha one\nbeta two\ngamma three\ndelta four";
    assert_eq!(on(prefixes, text), text);
    let short = "src/a.ts\nsrc/b.ts\nsrc/c.ts";
    assert_eq!(on(prefixes, short), short, "the note would be longer");
    let accents = "é1 x\né2 x\né3 x\nè4 x";
    assert_eq!(on(prefixes, accents), accents);
}

#[test]
fn traces_keep_the_start_and_the_projects_own_frames() {
    let mut text = "TypeError: x is not a function\n    at load (/app/src/a.ts:1:2)\n".to_owned();
    for n in 0..20 {
        writeln!(text, "    at run{n} (/app/node_modules/lib/index.js:{n}:1)").unwrap();
    }
    text.push_str("    at main (/app/src/main.ts:9:3)\nafter");
    let out = traces(&lines(&text), "/app").join("\n");
    assert_eq!(
        out,
        "TypeError: x is not a function\n    at load (/app/src/a.ts:1:2)\n    at run0 (/app/node_modules/lib/index.js:0:1)\n    at run1 (/app/node_modules/lib/index.js:1:1)\n    [18 frames left out]\n    at main (/app/src/main.ts:9:3)\nafter"
    );
}

#[test]
fn python_and_rust_traces_shorten_too() {
    let mut python = "Traceback (most recent call last):\n".to_owned();
    for n in 0..12 {
        writeln!(python, "  File \"/usr/lib/python3/x{n}.py\", line {n}, in f\n    call({n})").unwrap();
    }
    python.push_str("ValueError: bad");
    let out = traces(&lines(&python), "").join("\n");
    assert!(out.contains("x11.py") && out.contains("call(11)") && !out.contains("x3.py"), "{out}");
    assert!(out.contains("[9 frames left out]") && out.ends_with("ValueError: bad"));
    let mut rust = "stack backtrace:\n".to_owned();
    for n in 0..12 {
        writeln!(rust, "  {n:>2}: core::ops::call{n}\n             at /rustc/abc/library/core/src/ops.rs:{n}:5")
            .unwrap();
    }
    let out = traces(&lines(&rust), "").join("\n");
    assert!(out.contains("[9 frames left out]") && out.contains("call2") && !out.contains("call3"), "{out}");
}

#[test]
fn long_output_keeps_both_ends_and_the_errors() {
    let mut text: Vec<String> = (0..1000).map(|n| format!("step {}", "ab".repeat(n % 7))).collect();
    text[500] = "ERROR disk is full".into();
    text[600] = "0 errors so far".into();
    let out = cut(&text);
    assert!(out.len() < 200);
    assert_eq!((&out[0], out.last()), (&text[0], text.last()));
    let error = out.iter().position(|line| line == "ERROR disk is full").unwrap();
    assert_eq!(out[error - 1], "[410 lines cut here]");
    assert!(!out.iter().any(|line| line.starts_with("0 errors")));
    assert_eq!(cut(&text[..200]), text[..200]);
}

#[test]
fn one_huge_line_loses_its_middle() {
    let line = "é".repeat(50_000);
    let out = on(cut, &line);
    assert!(out.contains("[49,200 characters cut]") && out.chars().count() < 900, "{}", out.chars().count());
}

#[test]
fn shared_indentation_goes() {
    assert_eq!(on(dedent, "    a\n\n      b\n    c"), "a\n\n  b\nc");
    assert_eq!(on(dedent, "\ta\n    b"), "\ta\n    b");
    assert_eq!(on(dedent, "\n  \n"), "\n  \n");
}

#[test]
fn blank_lines_collapse() {
    assert_eq!(on(blanks, "\n\na  \n\n \n\nb\n\n"), "a\n\nb");
}

#[test]
fn project_paths_become_relative() {
    let cut = |text: &str, project: &str| paths(&lines(text), project).join("\n");
    let windows = r"C:\work\harbor";
    assert_eq!(cut(r"in C:\work\harbor\src\a.ts:3", windows), r"in src\a.ts:3");
    assert_eq!(cut("in c:/work/harbor/src/a.ts and file:///C:/work/harbor/b", windows), "in src/a.ts and b");
    assert_eq!(cut(r"C:\work\harbor-old\a C:\work\harbor", windows), r"C:\work\harbor-old\a C:\work\harbor");
    assert_eq!(cut("/home/é/app/x é/home/é/app/y", "/home/é/app/"), "x éy");
    assert_eq!(cut("/x/home/me/app/a", "/home/me/app"), "/x/home/me/app/a");
    assert_eq!(cut("/a/b", "/"), "/a/b");
}

#[test]
fn prose_around_a_paste_is_never_touched() {
    let before = "Hi,   this fails   since  this morning.\n\n\n  Can you see why? It broke at 10:30 I think.\n- one\n- one\n- one thing\n";
    let after = "\n\n\nThanks!  Please   keep C:\\work\\harbor\\x in mind.\n\n\n";
    let text = format!("{before}{}{after}", log(100).trim_end());
    let sections = pasted(&text);
    assert_eq!(sections.len(), 1, "{sections:?}");
    assert_eq!((sections[0].range.start, sections[0].range.end), (before.len(), text.len() - after.len()));
    let out = all(&text);
    assert!(out.starts_with(before) && out.ends_with(after), "{out}");
    assert!(out.len() < text.len() / 4);
    assert_eq!(out.matches("```").count(), 2);
}

#[test]
fn writing_alone_is_not_a_paste() {
    for text in [
        "",
        "Please fix the login. It fails with error 500.\nWhy does it do that?\nThanks\nBye\nMe",
        "1. Open src/auth/session.ts\n2. Change line 12\n3. Run the tests\n4. Commit\n5. Push",
        "- INFO lines should go to stdout.\n- WARN lines too.\n- ERROR lines go to stderr.\n- DEBUG is off.",
        "Make the button say:\n\n    Sign in\n\nand put it on the left.",
        "```\nnever closed\n2026-12-28 10:00:01 x",
    ] {
        assert_eq!(pasted(text), Vec::new(), "{text}");
        assert_eq!(all(text), text);
    }
}

#[test]
fn a_sentence_between_two_logs_splits_them() {
    let text = format!("{}and then I pressed the button again and got this:\n{}", log(10), log(10));
    let sections = pasted(&text);
    assert_eq!(sections.len(), 2);
    assert!(all(&text).contains("\nand then I pressed the button again and got this:\n"));
}

#[test]
fn code_in_a_fence_keeps_every_line() {
    let code = "    const a = [\n        1,\n        2,\n        3,\n        4,\n        5,\n        6,\n        7,\n        8,\n        9,\n    ];";
    let text = format!("Look:\n```ts\n{code}\n```\nok");
    assert_eq!(pasted(&text)[0].kind, Kind::Code);
    let wanted: String = code.lines().map(|line| format!("{}\n", &line[4..])).collect();
    assert_eq!(all(&text), format!("Look:\n```ts\n{wanted}```\nok"));
}

#[test]
fn a_fenced_log_gets_no_second_fence() {
    let text = format!("```\n{}```", log(50));
    let sections = pasted(&text);
    assert_eq!((sections.len(), sections[0].fenced, sections[0].lines), (1, true, (2, 51)));
    let out = all(&text);
    assert_eq!(out.matches("```").count(), 2);
    assert!(out.len() < text.len() / 5, "{out}");
}

#[test]
fn savings_say_what_each_step_does() {
    let text = everything(SAMPLE);
    let done = tidy(SAMPLE, &text, &Step::ALL, r"C:\work\harbor");
    assert_eq!(done.saved.len(), Step::ALL.len());
    let total: isize = done.saved.iter().map(|(_, saved)| saved).sum();
    assert_eq!(total, done.before.characters as isize - done.after.characters as isize);
    let none = tidy(SAMPLE, &text, &[], r"C:\work\harbor");
    assert_eq!(none.text, SAMPLE.replace("\r\n", "\n"));
    assert!(none.saved.iter().any(|(step, saved)| *step == Step::Plain && *saved > 100));
    assert!(done.after.characters * 4 < done.before.characters, "{}", done.text);
    for kept in ["SessionError: session_not_found", "GET /bookings/218 500", r"src\http\bookings-api.ts:41:12"] {
        assert!(done.text.contains(kept), "{kept}\n{}", done.text);
    }
}

#[test]
fn a_second_run_changes_nothing() {
    let once = all(&format!("Why?\n\n{}", SAMPLE.trim_end()));
    assert_eq!(all(&once), once);
}

#[test]
fn hostile_text_does_not_break_it() {
    for text in
        ["\r\n\r\n", "[", "[10:00", "at (:", "\u{1b}", "🦀:1:1\n🦀:1:1\n🦀:1:1\n🦀:1:1", "File \", line \n\"", "é: ::"]
    {
        let _ = all(text);
        let _ = tidy(text, &everything(text), &Step::ALL, "é");
    }
    let windows = log(20).replace('\n', "\r\n");
    assert!(!tidy(&windows, &everything(&windows), &Step::ALL, "").text.contains('\r'));
}

#[test]
fn megabytes_take_a_moment_only() {
    let texts = [
        log(60_000),
        "x\n".repeat(1_000_000),
        "ab".repeat(1_500_000),
        "at a (b.js:1:1)\n".repeat(150_000),
        "\r".repeat(2_000_000),
        "C:\\work\\harbo".repeat(150_000),
        (0..200_000).map(|n| format!("{}\n", "ab".repeat(n % 11))).collect::<String>(),
    ];
    for text in texts {
        let started = Instant::now();
        let _ = all(&text);
        let _ = tidy(&text, &everything(&text), &Step::ALL, r"C:\work\harbor");
        eprintln!("{:?} for {:.20?}", started.elapsed(), text);
        assert!(started.elapsed().as_secs() < 25, "{:?} for {:.20}", started.elapsed(), text);
    }
}

#[test]
fn the_choice_of_steps_round_trips() {
    let off = [Step::Traces, Step::Fence];
    assert_eq!(read_off(&write_off(&off)), off);
    assert_eq!(read_off("nonsense\r\ncut\r\n"), [Step::Cut]);
}
