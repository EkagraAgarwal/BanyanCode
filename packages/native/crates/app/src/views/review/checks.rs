//! Type check, tests and lint, run by the service.

use std::time::{Duration, Instant};

use banyan_client::model::VerifyResult;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div, px};

use super::Review;
use super::words::{self, Failure};
use crate::theme::Palette;

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Types,
    Tests,
    Lint,
}

impl Check {
    const ALL: [(Self, &'static str); 3] = [(Self::Types, "Type check"), (Self::Tests, "Tests"), (Self::Lint, "Lint")];
}

enum Run {
    Running(Instant),
    Done { passed: bool, note: String, failures: Vec<Failure> },
}

#[derive(Default)]
pub(super) struct Checks {
    runs: [Option<Run>; 3],
    /// Which check's failures are listed.
    open: Option<usize>,
}

impl Checks {
    /// The one line the ready header shows for checks, and whether they are settled.
    /// Settled means every check ran and passed.
    pub(super) fn gate(&self) -> (String, bool) {
        let mut failed = 0;
        let mut running = false;
        let mut checked = 0;
        for run in &self.runs {
            match run {
                Some(Run::Running(_)) => running = true,
                Some(Run::Done { passed, .. }) => {
                    checked += 1;
                    if !passed {
                        failed += 1;
                    }
                }
                None => {}
            }
        }
        if failed > 0 {
            return (format!("{failed} fail"), false);
        }
        if running {
            return ("Running".to_owned(), false);
        }
        if checked == self.runs.len() {
            return ("All pass".to_owned(), true);
        }
        if checked == 0 {
            return ("Not run".to_owned(), false);
        }
        (format!("{checked} of {} checked", self.runs.len()), false)
    }

    /// An answer that arrives after its session was left is dropped, so nothing waits for it.
    pub(super) fn forget_running(&mut self) {
        for run in &mut self.runs {
            if matches!(run, Some(Run::Running(_))) {
                *run = None;
            }
        }
    }
}

impl Review {
    fn run_check(&mut self, check: Check, cx: &mut Context<Self>) {
        let ix = check as usize;
        if matches!(self.marks.checks.runs[ix], Some(Run::Running(_))) {
            return;
        }
        let state = self.state.read(cx);
        let Some(api) = &state.api else {
            let why = if state.demo.is_some() {
                "Checks are not available in the demo."
            } else {
                "The service is not connected."
            };
            self.state.update(cx, |state, cx| state.notice(why, cx));
            return;
        };
        let dir = state.directory.clone();
        // Tests run where the user is looking: the chosen file's own patch of tests.
        let test_path = test_path(self.files.get(self.file).map(|file| file.path.as_str()));
        let answer: std::pin::Pin<Box<dyn Future<Output = Result<VerifyResult, banyan_client::ApiError>>>> = match check
        {
            Check::Types => Box::pin(api.verify_typecheck(&dir)),
            Check::Tests => Box::pin(api.verify_test(&dir, &test_path)),
            Check::Lint => Box::pin(api.verify_lint(&dir)),
        };
        let started = Instant::now();
        self.marks.checks.runs[ix] = Some(Run::Running(started));
        cx.notify();
        // Counts the seconds while the check runs, then stops.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let running = this.update(cx, |this, cx| {
                    let running = matches!(this.marks.checks.runs[ix], Some(Run::Running(at)) if at == started);
                    if running {
                        cx.notify();
                    }
                    running
                });
                if !running.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                // A session switch cleared the checks; the old answer is about another folder.
                if !matches!(this.marks.checks.runs[ix], Some(Run::Running(at)) if at == started) {
                    return;
                }
                let took = started.elapsed().as_secs_f32();
                let run = match answer {
                    Ok(result) => finished(result, took),
                    Err(error) => Run::Done {
                        passed: false,
                        note: "could not run".into(),
                        failures: vec![Failure { text: error.to_string(), at: None }],
                    },
                };
                if matches!(&run, Run::Done { passed: false, .. }) {
                    this.marks.checks.open = Some(ix);
                }
                this.marks.checks.runs[ix] = Some(run);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_failure(&mut self, path: &str, line: u32, cx: &mut Context<Self>) {
        let found = self.files.iter().position(|file| words::names(path, &file.path));
        let Some(ix) = found else {
            let text = format!("{path}:{line} is not one of the changed files.");
            return self.state.update(cx, |state, cx| state.notice(text, cx));
        };
        self.open_file(ix, cx);
        let position = DiffLinePosition::new(self.files[ix].path.clone(), DiffSide::Modified, line as usize);
        self.diff.update(cx, |diff, cx| diff.scroll_to_line(position, cx));
    }

    pub(super) fn checks_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let demo = self.state.read(cx).demo.is_some();
        let checks = Check::ALL.map(|(check, label)| {
            let ix = check as usize;
            let (status, tone) = match &self.marks.checks.runs[ix] {
                None => (None, p.muted),
                Some(Run::Running(at)) => (Some(format!("running {}s", at.elapsed().as_secs())), p.amber),
                Some(Run::Done { passed, note, .. }) => (Some(note.clone()), if *passed { p.leaf } else { p.coral }),
            };
            let open = self.marks.checks.open == Some(ix);
            h_flex()
                .gap_1()
                .child(
                    Button::new(label)
                        .xsmall()
                        .label(label)
                        .disabled(demo)
                        .on_click(cx.listener(move |this, _, _, cx| this.run_check(check, cx))),
                )
                .when_some(status, |row, status| {
                    row.child(
                        div()
                            .id(("check-result", ix))
                            .role(gpui_kit::Role::Button)
                            .aria_label(SharedString::from(format!("{label}, {status}")))
                            .aria_expanded(open)
                            .tab_index(0)
                            .text_xs()
                            .text_color(tone)
                            .cursor_pointer()
                            .hover(|text| text.text_color(p.text))
                            .focus_visible(|text| text.text_color(p.text))
                            .child(SharedString::from(status))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.marks.checks.open = (this.marks.checks.open != Some(ix)).then_some(ix);
                                cx.notify();
                            })),
                    )
                })
        });
        let failures = self.marks.checks.open.and_then(|ix| match &self.marks.checks.runs[ix] {
            Some(Run::Done { failures, .. }) if !failures.is_empty() => Some(failures.clone()),
            _ => None,
        });
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .child(h_flex().flex_wrap().gap_3().px_3().py_1().children(checks).when(demo, |bar| {
                bar.child(div().text_xs().text_color(p.faint).child("Checks are not available in the demo."))
            }))
            .when_some(failures, |bar, failures| {
                bar.child(
                    v_flex()
                        .id("failures")
                        .max_h(px(120.))
                        .overflow_y_scroll()
                        .px_3()
                        .pb_1()
                        .child(
                            h_flex().justify_end().child(
                                Button::new("close-failures")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip("Hide")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.marks.checks.open = None;
                                        cx.notify();
                                    })),
                            ),
                        )
                        .children(failures.into_iter().enumerate().map(|(ix, failure)| {
                            let at = failure.at.clone();
                            div()
                                .id(("failure", ix))
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .py_0p5()
                                .child(SharedString::from(failure.text))
                                .when_some(at, |row, (path, line)| {
                                    row.role(gpui_kit::Role::Button)
                                        .aria_label(SharedString::from(format!("{path}:{line}")))
                                        .tab_index(0)
                                        .cursor_pointer()
                                        .text_color(p.sky)
                                        .hover(|row| row.bg(p.lifted))
                                        .focus_visible(|row| row.bg(p.lifted))
                                        .on_click(cx.listener(move |this, _, _, cx| this.open_failure(&path, line, cx)))
                                })
                        })),
                )
            })
    }
}

/// The path Tests runs on: a test file runs itself, any other file runs the tests in its
/// folder, and nothing chosen means the whole project. A path the service cannot take
/// (spaces, for one) falls back to the whole project rather than failing to start.
fn test_path(selected: Option<&str>) -> String {
    let Some(path) = selected.filter(|path| !path.is_empty()) else { return ".".to_owned() };
    let usable = path.chars().all(|c| c.is_ascii_alphanumeric() || "._/*?-".contains(c));
    if !usable {
        return ".".to_owned();
    }
    if crate::words::is_test(path) {
        return path.to_owned();
    }
    match path.rsplit_once('/') {
        Some((folder, _)) if !folder.is_empty() => folder.to_owned(),
        _ => ".".to_owned(),
    }
}

fn finished(result: VerifyResult, took: f32) -> Run {
    let passed = result.status == "passed";
    let cached = if result.cache_hit { ", cached" } else { "" };
    let counts = result
        .summary
        .get("failed")
        .and_then(serde_json::Value::as_u64)
        .filter(|&failed| failed > 0)
        .map_or_else(String::new, |failed| format!(", {failed} failed"));
    let note = format!("{}{counts} in {took:.1}s{cached}", result.status);
    let mut failures =
        if passed { Vec::new() } else { words::failures(result.raw_output.as_deref().unwrap_or_default()) };
    if !passed && failures.is_empty() {
        failures.push(Failure {
            text: "This check failed, but it gave no details. Run it in the project folder to see why.".into(),
            at: None,
        });
    }
    Run::Done { passed, note, failures }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_follow_the_chosen_file() {
        assert_eq!(test_path(None), ".");
        assert_eq!(test_path(Some("")), ".");
        assert_eq!(test_path(Some("test/math.test.js")), "test/math.test.js");
        assert_eq!(test_path(Some("src/deep/a.spec.ts")), "src/deep/a.spec.ts");
        assert_eq!(test_path(Some("src/math.js")), "src");
        assert_eq!(test_path(Some("math.js")), ".");
        assert_eq!(test_path(Some("new file.txt")), ".");
    }

    #[test]
    fn a_failure_without_details_still_says_so() {
        let run = finished(
            VerifyResult {
                status: "failed".into(),
                summary: serde_json::json!({}),
                duration_ms: 0.0,
                cache_hit: false,
                raw_output: None,
            },
            1.5,
        );
        let Run::Done { passed, note, failures } = run else { panic!("a finished run") };
        assert!(!passed);
        assert_eq!(note, "failed in 1.5s");
        assert_eq!(failures.len(), 1);
        assert!(failures[0].text.contains("gave no details"), "{}", failures[0].text);
        let ok = finished(
            VerifyResult {
                status: "passed".into(),
                summary: serde_json::json!({}),
                duration_ms: 0.0,
                cache_hit: false,
                raw_output: None,
            },
            0.5,
        );
        let Run::Done { passed, failures, .. } = ok else { panic!("a finished run") };
        assert!(passed && failures.is_empty());
    }
}
