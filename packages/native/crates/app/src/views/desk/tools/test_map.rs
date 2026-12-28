//! The tests behind a change: each changed function, the cases that name it, and what to run.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::SystemTime;

use banyan_client::change::FileStatus;
use banyan_client::read::test_map::{self as map, Case, CaseChange, FuncChange, Function, How, Report, SourceState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardItem, Context, Div, Entity, Hsla, ListHorizontalSizingBehavior, Role,
    ScrollStrategy, SharedString, Stateful, Subscription, UniformListScrollHandle, Window, canvas, div, px,
    uniform_list,
};

use super::Tool;
use crate::theme::Palette;
use crate::views::desk::data::{Desk, DeskEvent};
use crate::views::desk::parts::{self, Colours, plural};

pub const TOOL: Tool = Tool {
    id: "tests",
    name: "Tests",
    line: "Shows which tests name each changed function, which tests changed, and how to run them.",
    open,
};

const ROW: f32 = 26.0;
/// Below this width the list and the details take turns.
const NARROW: f32 = 600.0;

fn open(desk: Entity<Desk>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| TestMap::new(desk, cx)).into()
}

/// What the list has selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Source(usize),
    Function(usize, usize),
    /// A changed test file that is tied to no changed source.
    Test(usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Pick(Pick),
    Note(SharedString),
    Heading(SharedString),
}

/// A row of the details.
#[derive(Clone, Debug, PartialEq)]
enum Detail {
    Heading(SharedString),
    Note(SharedString),
    File(usize, SharedString),
    Case(usize, usize),
}

/// The piece of a file in the code view.
struct Code {
    path: String,
    /// The file before the change, for what is gone.
    old: bool,
    range: Range<usize>,
    lines: Arc<Vec<SharedString>>,
    colours: Arc<Colours>,
    added: BTreeSet<u32>,
    /// Lines the coverage file knows, and whether they ran.
    ran: Vec<(u32, bool)>,
    widest: usize,
}

struct TestMap {
    desk: Entity<Desk>,
    report: Option<Result<Arc<Report>, SharedString>>,
    generation: u64,
    rows: Vec<Row>,
    pick: Option<Pick>,
    /// The test file and the case in it whose code shows.
    case: Option<(usize, usize)>,
    details: Vec<Detail>,
    code: Option<Code>,
    code_generation: u64,
    palette: Palette,
    narrow: bool,
    /// On a narrow window, whether the details cover the list.
    inside: bool,
    list_scroll: UniformListScrollHandle,
    detail_scroll: UniformListScrollHandle,
    code_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl TestMap {
    fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&desk, |this, _, event, cx| match event {
            DeskEvent::Changes => this.read(cx),
            DeskEvent::File => this.follow(cx),
        })];
        let mut this = Self {
            desk,
            report: None,
            generation: 0,
            rows: Vec::new(),
            pick: None,
            case: None,
            details: Vec::new(),
            code: None,
            code_generation: 0,
            palette: Palette::of(cx),
            narrow: false,
            inside: false,
            list_scroll: UniformListScrollHandle::new(),
            detail_scroll: UniformListScrollHandle::new(),
            code_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.read(cx);
        this
    }

    fn report(&self) -> Option<&Arc<Report>> {
        self.report.as_ref()?.as_ref().ok()
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let desk = self.desk.read(cx);
        let Some(git) = desk.git.clone() else { return };
        let changes = desk.changes.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { map::read(&git, &changes) }).await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.install(found, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn install(&mut self, found: Result<Report, String>, cx: &mut Context<Self>) {
        let report = match found {
            Ok(report) => Arc::new(report),
            Err(error) => {
                self.report = Some(Err(error.into()));
                return cx.notify();
            }
        };
        let kept = self.report().zip(self.pick).and_then(|(old, pick)| same_pick(old, pick, &report));
        self.rows = rows(&report);
        self.report = Some(Ok(report));
        let open = self.desk.read(cx).file.clone();
        let first = self.rows.iter().find_map(|row| match row {
            Row::Pick(pick) => Some(*pick),
            _ => None,
        });
        match kept.or_else(|| self.pick_of(open.as_deref())).or(first) {
            Some(pick) => self.select(pick, cx),
            None => {
                (self.pick, self.case, self.code) = (None, None, None);
                self.details.clear();
            }
        }
        cx.notify();
    }

    fn pick_of(&self, path: Option<&str>) -> Option<Pick> {
        let report = self.report()?;
        report.sources.iter().position(|source| Some(source.path.as_str()) == path).map(Pick::Source)
    }

    /// Another tool opened a file: show its tests when it is one of the changed ones.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let open = self.desk.read(cx).file.clone();
        let Some(Pick::Source(ix)) = self.pick_of(open.as_deref()) else { return };
        if matches!(self.pick, Some(Pick::Source(at) | Pick::Function(at, _)) if at == ix) {
            return;
        }
        self.select(Pick::Source(ix), cx);
        if let Some(row) = self.rows.iter().position(|row| *row == Row::Pick(Pick::Source(ix))) {
            self.list_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn select(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let Some(report) = self.report().cloned() else { return };
        self.pick = Some(pick);
        self.details = details(&report, pick);
        self.detail_scroll.scroll_to_item(0, ScrollStrategy::Top);
        // A function shows its own code first. A file has no single piece to show, so its first case stands in.
        self.case = match pick {
            Pick::Function(..) => None,
            _ => self.details.iter().find_map(|detail| match detail {
                Detail::Case(test, case) => Some((*test, *case)),
                _ => None,
            }),
        };
        self.show_code(cx);
    }

    /// A click in the list also makes the file the one every tool looks at.
    fn press(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.inside = true;
        self.select(pick, cx);
        let Some(report) = self.report().cloned() else { return };
        let target = match pick {
            Pick::Source(ix) => report.sources.get(ix).map(|source| (source.path.clone(), None)),
            Pick::Function(ix, at) => report.sources.get(ix).and_then(|source| {
                let function = source.functions.get(at)?;
                Some((source.path.clone(), Some(function.first).filter(|_| function.change != FuncChange::Removed)))
            }),
            Pick::Test(ix) => report.tests.get(ix).map(|test| (test.path.clone(), None)),
        };
        if let Some((path, line)) = target {
            self.desk.update(cx, |desk, cx| desk.open(path, line, cx));
        }
        cx.notify();
    }

    fn press_case(&mut self, test: usize, case: usize, cx: &mut Context<Self>) {
        // A second click goes back to the function's own code.
        let back = self.case == Some((test, case)) && matches!(self.pick, Some(Pick::Function(..)));
        self.case = Some((test, case)).filter(|_| !back);
        self.show_code(cx);
        cx.notify();
    }

    fn open_code(&mut self, cx: &mut Context<Self>) {
        let Some(code) = &self.code else { return };
        let (path, line) = (code.path.clone(), Some(code.range.start as u32 + 1).filter(|_| !code.old));
        self.desk.update(cx, |desk, cx| desk.open(path, line, cx));
    }

    fn show_code(&mut self, cx: &mut Context<Self>) {
        self.code_generation += 1;
        let generation = self.code_generation;
        let Some(report) = self.report().cloned() else { return };
        let Some(mut code) = piece(&report, self.pick, self.case) else {
            self.code = None;
            return cx.notify();
        };
        let text = code_text(&report, self.pick, self.case, code.old).unwrap_or_default();
        let p = self.palette;
        cx.spawn(async move |this, cx| {
            let code = cx
                .background_executor()
                .spawn(async move {
                    code.colours = Arc::new(parts::colours(&text, &code.path, p));
                    let lines = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned());
                    let lines: Vec<SharedString> = lines.map(SharedString::from).collect();
                    let to = code.range.end.min(lines.len());
                    code.range = code.range.start.min(to)..to;
                    let widths = lines[code.range.clone()].iter().map(|line| line.chars().count()).enumerate();
                    code.widest = widths.max_by_key(|(_, width)| *width).map_or(0, |(ix, _)| ix);
                    code.lines = Arc::new(lines);
                    code
                })
                .await;
            this.update(cx, |this, cx| {
                if this.code_generation == generation {
                    this.code = Some(code);
                    this.code_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn header(&self, report: &Report, p: Palette) -> Div {
        let mut facts = Vec::new();
        for coverage in &report.coverage {
            let age = SystemTime::now().duration_since(coverage.written).unwrap_or_default().as_secs();
            facts.push(format!("Coverage read from {}, written {}.", coverage.path, ago(age)));
        }
        if report.coverage.is_empty() {
            facts.push("No coverage file (lcov.info) found, so whether lines ran is not known.".to_owned());
        }
        if report.other > 0 {
            facts.push(format!("{} in other languages not looked at.", plural(report.other, "changed file")));
        }
        if report.cut {
            facts.push("The repository is very large, so some test files were not read.".to_owned());
        }
        let run =
            report.commands.iter().enumerate().map(|(ix, command)| {
                let text = command.text.clone();
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id(("run", ix))
                            .min_w_0()
                            .px_2()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(p.line)
                            .overflow_hidden()
                            .tooltip({
                                let text = SharedString::from(text.clone());
                                move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                                }
                            })
                            .child(self.mono(command.text.clone())),
                    )
                    .child(
                        Button::new(("copy-run", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Copy)
                            .tooltip("Copy the command")
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))),
                    )
                    .when(!self.narrow, |line| {
                        line.child(
                            div().flex_1().min_w_0().truncate().text_xs().text_color(p.faint).child(
                                SharedString::from(format!("A guess from {}. Nothing is run here.", command.why)),
                            ),
                        )
                    })
            });
        let none = report.commands.is_empty() && !report.sources.is_empty();
        v_flex()
            .flex_none()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .child(div().text_sm().text_color(p.text).child(SharedString::from(report.totals().sentence())))
            .child(div().text_xs().text_color(p.muted).child(SharedString::from(facts.join(" "))))
            .when(!report.commands.is_empty(), |head| {
                head.child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .min_w_0()
                        .child(div().flex_none().text_xs().text_color(p.muted).pt(px(3.)).child("What to run"))
                        .child(v_flex().flex_1().min_w_0().gap_1().children(run)),
                )
            })
            .when(none, |head| {
                head.child(
                    div().text_xs().text_color(p.muted).child("Nothing to run: no test was found behind this change."),
                )
            })
    }

    fn mono(&self, text: String) -> Div {
        div()
            .text_xs()
            .truncate()
            .text_color(self.palette.text)
            .font_family("monospace")
            .child(SharedString::from(text))
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        uniform_list(
            "tests-list",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()),
        )
        .track_scroll(&self.list_scroll)
        .size_full()
        .into_any_element()
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let (Some(row), Some(report)) = (self.rows.get(ix), self.report()) else {
            return div().h(px(ROW)).into_any_element();
        };
        let pick = match row {
            Row::Pick(pick) => *pick,
            Row::Note(text) => return line(px(32.), p).text_color(p.faint).child(cut(text.clone())).into_any_element(),
            Row::Heading(text) => {
                return line(px(12.), p).text_color(p.muted).child(cut(text.clone())).into_any_element();
            }
        };
        let (name, extra, said, tone, status) = match pick {
            Pick::Source(ix) => {
                let source = &report.sources[ix];
                let (folder, name) = source.path.rsplit_once('/').unwrap_or(("", &source.path));
                let (said, tone) = source_state(source.state, p);
                (name.to_owned(), folder.to_owned(), said.to_owned(), tone, Some(source.status))
            }
            Pick::Function(ix, at) => {
                let function = &report.sources[ix].functions[at];
                let (said, tone) = function_state(function, report, p);
                let owner = function.owner.as_ref().map(|owner| format!("{owner}.")).unwrap_or_default();
                (owner + &function.name, change_word(function).to_owned(), said, tone, None)
            }
            Pick::Test(ix) => {
                let test = &report.tests[ix];
                let (folder, name) = test.path.rsplit_once('/').unwrap_or(("", &test.path));
                (name.to_owned(), folder.to_owned(), test_counts(&test.cases), p.muted, test.status)
            }
        };
        let label = format!("{name}, {said}");
        let function = matches!(pick, Pick::Function(..));
        press_row(("tests-row", ix), label, self.pick == Some(pick), p)
            .pl(if function { px(32.) } else { px(12.) })
            .on_click(cx.listener(move |this, _, _, cx| this.press(pick, cx)))
            .when_some(status, |row, status| {
                let letter = div().w(px(12.)).flex_none().text_xs();
                row.child(letter.text_color(parts::status_color(status, p)).child(status.letter()))
            })
            .child(div().flex_shrink_1().min_w(px(60.)).truncate().child(SharedString::from(name)))
            .child(
                div()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.faint)
                    .child(SharedString::from(extra)),
            )
            .child(div().flex_none().text_xs().text_color(tone).child(SharedString::from(said)))
            .into_any_element()
    }

    fn detail_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let (Some(detail), Some(report)) = (self.details.get(ix), self.report()) else {
            return div().h(px(ROW)).into_any_element();
        };
        match detail {
            Detail::Heading(text) => line(px(12.), p).text_color(p.muted).child(cut(text.clone())).into_any_element(),
            Detail::Note(text) => line(px(12.), p).text_color(p.faint).child(cut(text.clone())).into_any_element(),
            Detail::File(test, how) => {
                let test = &report.tests[*test];
                let name = test.path.rsplit('/').next().unwrap_or(&test.path).to_owned();
                let path = SharedString::from(test.path.clone());
                h_flex()
                    .id(("tests-file", ix))
                    .h(px(ROW))
                    .w_full()
                    .gap_2()
                    .px(px(12.))
                    .text_sm()
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(path.clone()).build(window, cx)
                    })
                    .child(div().flex_shrink_1().min_w(px(60.)).truncate().child(SharedString::from(name)))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.faint).child(how.clone()))
                    .when(test.status == Some(FileStatus::Deleted), |row| {
                        row.child(parts::chip("File deleted", p.coral, p))
                    })
                    .into_any_element()
            }
            Detail::Case(test, at) => {
                let (test, at) = (*test, *at);
                let Some(case) = report.tests.get(test).and_then(|test| test.cases.get(at)) else {
                    return div().h(px(ROW)).into_any_element();
                };
                let title = match case.found.group.is_empty() {
                    true => case.found.title.clone(),
                    false => format!("{} / {}", case.found.group, case.found.title),
                };
                let gone = case.change == CaseChange::Removed;
                press_row(("tests-case", ix), title.clone(), self.case == Some((test, at)), p)
                    .pl(px(28.))
                    .on_click(cx.listener(move |this, _, _, cx| this.press_case(test, at, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(gone, |title| title.line_through().text_color(p.muted))
                            .child(SharedString::from(title)),
                    )
                    .children(case_marks(case, p).into_iter().map(|(word, tone)| parts::chip(word, tone, p)))
                    .into_any_element()
            }
        }
    }

    fn detail_pane(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let rows = uniform_list(
            "tests-details",
            self.details.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.map(|ix| this.detail_row(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.detail_scroll)
        .size_full();
        // Just enough room for a short list, so that the code gets the rest.
        let tall = (self.details.len() as f32 * ROW + 8.).min(286.);
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(self.narrow, |pane| {
                pane.child(
                    h_flex().flex_none().px_2().py_1().border_b_1().border_color(p.line).child(
                        Button::new("tests-back")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ArrowLeft)
                            .label("All changed files")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inside = false;
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(div().flex_none().h(px(tall)).max_h(gpui_kit::relative(0.5)).py_1().child(rows))
            .when_some(self.code.as_ref(), |pane, code| pane.child(self.code_view(code, p, cx)))
    }

    fn code_view(&self, code: &Code, p: Palette, cx: &mut Context<Self>) -> Div {
        let height = px(parts::line_height(cx));
        let name = code.path.rsplit('/').next().unwrap_or(&code.path);
        let lines = format!("{name}, lines {} to {}", code.range.start + 1, code.range.end);
        let title = if code.old { format!("{lines}, before the change") } else { lines };
        let known = !code.ran.is_empty();
        let on_disk = !code.old;
        v_flex()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(28.))
                    .gap_2()
                    .px(px(12.))
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(title)))
                    .when(known, |bar| bar.child(key(p.leaf, "Ran", p)).child(key(p.coral, "Did not run", p)))
                    .when(on_disk, |bar| {
                        bar.child(
                            Button::new("tests-open")
                                .ghost()
                                .xsmall()
                                .label("Open here")
                                .tooltip("Make this the open file in every reading tool")
                                .on_click(cx.listener(|this, _, _, cx| this.open_code(cx))),
                        )
                    }),
            )
            .child(
                parts::code_font(cx).flex_1().min_h_0().w_full().child(
                    uniform_list(
                        "tests-code",
                        code.range.len(),
                        cx.processor(move |this, range: Range<usize>, _, _| {
                            range.map(|ix| this.code_line(ix, height)).collect::<Vec<_>>()
                        }),
                    )
                    .with_width_from_item(Some(code.widest))
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .track_scroll(&self.code_scroll)
                    .size_full(),
                ),
            )
    }

    fn code_line(&self, ix: usize, height: gpui_kit::Pixels) -> AnyElement {
        let p = self.palette;
        let row = h_flex().h(height).w_full();
        let Some(code) = &self.code else { return row.into_any_element() };
        let at = code.range.start + ix;
        let Some(text) = code.lines.get(at) else { return row.into_any_element() };
        let number = at as u32 + 1;
        let colours = code.colours.get(at).map(Vec::as_slice).unwrap_or_default();
        let ran = code.ran.binary_search_by_key(&number, |(line, _)| *line).ok().map(|found| code.ran[found].1);
        row.when(code.old, |row| row.bg(p.removed))
            .when(!code.old && code.added.contains(&number), |row| row.bg(p.added))
            .child(
                div()
                    .w(px(3.))
                    .h_full()
                    .flex_none()
                    .when_some(ran, |bar, ran| bar.bg(if ran { p.leaf } else { p.coral })),
            )
            .child(div().w(px(40.)).flex_none().pr_2().text_right().text_color(p.faint).child(number.to_string()))
            .child(div().flex_none().pr_4().text_color(p.text).child(parts::code(text, colours, &[], p.added)))
            .into_any_element()
    }
}

impl Render for TestMap {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.palette != p {
            self.palette = p;
            self.show_code(cx);
        }
        let report = match &self.report {
            None => return parts::message("Looking for tests", "Reading the test files of this repository.", p),
            Some(Err(why)) => {
                return parts::message("Could not look for tests", format!("{why} Then press refresh above."), p);
            }
            Some(Ok(report)) => report.clone(),
        };
        if self.rows.is_empty() {
            let detail = match report.other {
                0 => "Change some code, or pick another source above.",
                _ => "This tool reads TypeScript, JavaScript, Rust, Python and Go. No changed file is in one of them.",
            };
            return parts::message("No changed code to find tests for", detail, p);
        }
        let narrow = self.narrow;
        let measure = cx.weak_entity();
        let watch = canvas(
            move |bounds, _, cx| {
                let next = f32::from(bounds.size.width) < NARROW;
                if next != narrow {
                    let measure = measure.clone();
                    cx.defer(move |cx| {
                        measure
                            .update(cx, |this, cx| {
                                this.narrow = next;
                                cx.notify();
                            })
                            .ok();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let list = !narrow || !self.inside;
        let details = !narrow || self.inside;
        v_flex()
            .relative()
            .size_full()
            .child(watch.absolute().size_full())
            .child(self.header(&report, p))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_start()
                    .when(list, |body| {
                        body.child(
                            div()
                                .h_full()
                                .py_1()
                                .overflow_hidden()
                                .map(|pane| match narrow {
                                    true => pane.w_full(),
                                    false => pane
                                        .w(gpui_kit::relative(0.5))
                                        .max_w(px(460.))
                                        .flex_none()
                                        .border_r_1()
                                        .border_color(p.line),
                                })
                                .child(self.list(cx)),
                        )
                    })
                    .when(details, |body| body.child(self.detail_pane(p, cx))),
            )
            .into_any_element()
    }
}

fn line(indent: gpui_kit::Pixels, _: Palette) -> Div {
    h_flex().h(px(ROW)).w_full().pl(indent).pr(px(12.)).text_xs()
}

fn cut(text: SharedString) -> Div {
    div().flex_1().min_w_0().truncate().child(text)
}

fn press_row(id: (&'static str, usize), label: String, active: bool, p: Palette) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(label))
        .h(px(ROW))
        .w_full()
        .gap_2()
        .pr(px(12.))
        .text_sm()
        .cursor_pointer()
        .hover(|row| row.bg(p.raised))
        .when(active, |row| row.bg(p.lifted))
}

fn key(tone: Hsla, word: &'static str, p: Palette) -> Div {
    h_flex().flex_none().gap_1().child(div().w(px(3.)).h(px(12.)).bg(tone)).child(div().text_color(p.muted).child(word))
}

/// "just now", "5 minutes ago", "3 days ago".
fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} ago", plural((seconds / 60) as usize, "minute")),
        3600..86_400 => format!("{} ago", plural((seconds / 3600) as usize, "hour")),
        _ => format!("{} ago", plural((seconds / 86_400) as usize, "day")),
    }
}

fn source_state(state: SourceState, p: Palette) -> (&'static str, Hsla) {
    match state {
        SourceState::TestsChanged => ("Tests changed with it", p.leaf),
        SourceState::HasTests => ("Has tests, none changed", p.amber),
        SourceState::Reached => ("Reached through another file", p.amber),
        SourceState::NoTest => ("No test names it", p.coral),
        SourceState::Deleted => ("Deleted", p.muted),
    }
}

fn change_word(function: &Function) -> &'static str {
    match function.change {
        FuncChange::New => "new",
        FuncChange::Changed => "changed",
        FuncChange::Moved => "moved",
        FuncChange::Removed if function.other.is_some() => "moved away",
        FuncChange::Removed => "removed",
    }
}

fn function_state(function: &Function, report: &Report, p: Palette) -> (String, Hsla) {
    let gone = function.change == FuncChange::Removed;
    if function.nameless() {
        return ("No name to look for".into(), p.muted);
    }
    if !function.named() {
        return ("Not named in a test".into(), if gone { p.faint } else { p.coral });
    }
    if gone && function.other.is_none() {
        return ("Still named in a test".into(), p.coral);
    }
    if function.cases.is_empty() {
        return ("Named in a test helper".into(), p.amber);
    }
    let cases = || function.cases.iter().filter_map(|(test, case)| report.tests.get(*test)?.cases.get(*case));
    let count = function.cases.len();
    if cases().all(|case| case.found.skipped) {
        return (format!("Named in {}, skipped", plural(count, "test")), p.coral);
    }
    let changed = cases().filter(|case| case.change != CaseChange::Same).count();
    match changed {
        0 => (format!("Named in {}, not changed", plural(count, "test")), p.amber),
        _ if count == 1 => ("Named in 1 test, changed".into(), p.leaf),
        _ => (format!("Named in {count} tests, {changed} changed"), p.leaf),
    }
}

fn case_marks(case: &Case, p: Palette) -> Vec<(&'static str, Hsla)> {
    let mut marks = Vec::new();
    match case.change {
        CaseChange::New => marks.push(("New", p.leaf)),
        CaseChange::Removed => marks.push(("Removed", p.coral)),
        CaseChange::Changed if !case.newly_skipped => marks.push(("Changed", p.amber)),
        CaseChange::Changed | CaseChange::Same => {}
    }
    if case.found.skipped && case.change != CaseChange::Removed {
        marks.push(if case.newly_skipped { ("Now skipped", p.coral) } else { ("Skipped", p.muted) });
    }
    if case.found.only && case.change != CaseChange::Removed {
        marks.push(("Runs alone", p.amber));
    }
    marks
}

/// "2 changed, 1 removed", for a test file on its own.
fn test_counts(cases: &[Case]) -> String {
    let count = |change: CaseChange| cases.iter().filter(|case| case.change == change).count();
    let parts = [(CaseChange::New, "new"), (CaseChange::Changed, "changed"), (CaseChange::Removed, "removed")];
    let said: Vec<String> = parts
        .into_iter()
        .map(|(change, word)| (count(change), word))
        .filter(|(count, _)| *count > 0)
        .map(|(count, word)| format!("{count} {word}"))
        .collect();
    if said.is_empty() { "No case changed".to_owned() } else { said.join(", ") }
}

fn how_word(how: &How) -> String {
    match how {
        How::Inline => "in the same file".to_owned(),
        How::Name => "has its name".to_owned(),
        How::Import => "imports it".to_owned(),
        How::Through(path) => format!("through {}", path.rsplit('/').next().unwrap_or(path)),
        How::Mentions(name) => format!("names {name}, no import found"),
    }
}

fn rows(report: &Report) -> Vec<Row> {
    let mut rows = Vec::new();
    for (ix, source) in report.sources.iter().enumerate() {
        rows.push(Row::Pick(Pick::Source(ix)));
        if source.stale {
            rows.push(Row::Note("The file on disk differs from this change".into()));
            continue;
        }
        if source.functions.is_empty() {
            rows.push(Row::Note("No named function changed".into()));
        }
        rows.extend((0..source.functions.len()).map(|at| Row::Pick(Pick::Function(ix, at))));
    }
    let tied: BTreeSet<usize> = report.sources.iter().flat_map(|source| &source.links).map(|link| link.test).collect();
    let alone: Vec<usize> = (0..report.tests.len()).filter(|ix| !tied.contains(ix)).collect();
    if !alone.is_empty() {
        rows.push(Row::Heading("Changed tests tied to no changed file".into()));
        rows.extend(alone.into_iter().map(|ix| Row::Pick(Pick::Test(ix))));
    }
    rows
}

/// Finds a selection again after the repository was read again.
fn same_pick(old: &Report, pick: Pick, new: &Report) -> Option<Pick> {
    let source = |ix: usize| {
        let path = &old.sources.get(ix)?.path;
        new.sources.iter().position(|source| source.path == *path)
    };
    match pick {
        Pick::Source(ix) => source(ix).map(Pick::Source),
        Pick::Function(ix, at) => {
            let function = old.sources.get(ix)?.functions.get(at)?;
            let ix = source(ix)?;
            let same = |f: &Function| f.name == function.name && f.owner == function.owner;
            Some(new.sources[ix].functions.iter().position(same).map_or(Pick::Source(ix), |at| Pick::Function(ix, at)))
        }
        Pick::Test(ix) => {
            let path = &old.tests.get(ix)?.path;
            new.tests.iter().position(|test| test.path == *path).map(Pick::Test)
        }
    }
}

fn details(report: &Report, pick: Pick) -> Vec<Detail> {
    let (ix, at) = match pick {
        Pick::Source(ix) => (ix, None),
        Pick::Function(ix, at) => (ix, Some(at)),
        Pick::Test(ix) => {
            let count = report.tests.get(ix).map_or(0, |test| test.cases.len());
            let mut rows = vec![Detail::File(ix, "".into())];
            rows.extend((0..count).map(|case| Detail::Case(ix, case)));
            return rows;
        }
    };
    let Some(source) = report.sources.get(ix) else { return Vec::new() };
    let mut rows = Vec::new();
    if let Some(covered) = &source.coverage {
        let (ran, all) = at.and_then(|at| source.functions.get(at)).map_or(covered.ran, |f| f.ran.unwrap_or((0, 0)));
        let said = match all {
            0 => "The coverage file knows none of the added lines.".to_owned(),
            1 if ran == 1 => "The one added line that coverage knows ran.".to_owned(),
            _ => format!("{ran} of {all} added lines that coverage knows ran."),
        };
        rows.push(Detail::Heading(said.into()));
        if covered.older {
            rows.push(Detail::Note("Coverage is older than this file, so its lines may be off.".into()));
        }
    }
    let how = |test: usize| {
        let link = source.links.iter().find(|link| link.test == test);
        SharedString::from(link.map(|link| how_word(&link.how)).unwrap_or_default())
    };
    let name = source.path.rsplit('/').next().unwrap_or(&source.path);
    let Some(function) = at.and_then(|at| source.functions.get(at)) else {
        if !source.links.is_empty() {
            rows.push(Detail::Heading(format!("Tests of {name}").into()));
        }
        for link in &source.links {
            rows.push(Detail::File(link.test, how(link.test)));
            rows.extend((0..report.tests[link.test].cases.len()).map(|case| Detail::Case(link.test, case)));
        }
        if !source.reached.is_empty() {
            rows.push(Detail::Heading("Tests that reach it only through another file".into()));
        }
        rows.extend(source.reached.iter().map(|(test, via)| {
            let via = via.rsplit('/').next().unwrap_or(via);
            Detail::Note(format!("{test}, through {via}").into())
        }));
        if source.links.is_empty() && source.reached.is_empty() {
            rows.push(Detail::Heading(format!("No test was found for {name}").into()));
            rows.push(Detail::Note("Looked for its name, its imports and its functions.".into()));
        }
        return rows;
    };
    match (&function.other, function.change) {
        (Some(path), FuncChange::Moved) => rows.push(Detail::Heading(format!("Moved as it was from {path}").into())),
        (Some(path), _) => rows.push(Detail::Heading(format!("Moved as it was to {path}").into())),
        _ => {}
    }
    if function.named() {
        rows.push(Detail::Heading(format!("Tests that name {}", function.name).into()));
    } else if function.nameless() {
        rows.push(Detail::Heading("A default export has no name to look for".into()));
    } else {
        rows.push(Detail::Heading(format!("No test names {}", function.name).into()));
    }
    let mut last = None;
    for (test, case) in &function.cases {
        if last != Some(*test) {
            rows.push(Detail::File(*test, how(*test)));
            last = Some(*test);
        }
        rows.push(Detail::Case(*test, *case));
    }
    for test in &function.helpers {
        rows.push(Detail::File(*test, how(*test)));
        rows.push(Detail::Note("Named in this file, outside its cases.".into()));
    }
    let others: Vec<(usize, usize)> = source
        .links
        .iter()
        .flat_map(|link| (0..report.tests[link.test].cases.len()).map(|case| (link.test, case)))
        .filter(|pair| !function.cases.contains(pair))
        .collect();
    if !others.is_empty() {
        rows.push(Detail::Heading(format!("Other tests of {name}").into()));
    }
    let mut last = None;
    for (test, case) in others {
        if last != Some(test) {
            rows.push(Detail::File(test, how(test)));
            last = Some(test);
        }
        rows.push(Detail::Case(test, case));
    }
    rows
}

/// The code to show: the chosen case, or else the chosen function.
fn piece(report: &Report, pick: Option<Pick>, case: Option<(usize, usize)>) -> Option<Code> {
    let blank = |path: &str, old: bool, first: u32, last: u32| Code {
        path: path.to_owned(),
        old,
        range: first.saturating_sub(1) as usize..last as usize,
        lines: Arc::default(),
        colours: Arc::default(),
        added: BTreeSet::new(),
        ran: Vec::new(),
        widest: 0,
    };
    if let Some((test, case)) = case {
        let test = report.tests.get(test)?;
        let case = test.cases.get(case)?;
        let old = case.change == CaseChange::Removed;
        let code = blank(&test.path, old, case.found.first, case.found.last);
        return Some(Code { added: test.added.clone(), ..code });
    }
    let Some(Pick::Function(ix, at)) = pick else { return None };
    let source = report.sources.get(ix)?;
    let function = source.functions.get(at)?;
    let old = function.change == FuncChange::Removed;
    let ran = source.coverage.as_ref().filter(|_| !old).map(|covered| {
        covered.lines.range(function.first..=function.last).map(|(line, count)| (*line, *count > 0)).collect()
    });
    let code = blank(&source.path, old, function.first, function.last);
    Some(Code { added: source.added.clone(), ran: ran.unwrap_or_default(), ..code })
}

fn code_text(report: &Report, pick: Option<Pick>, case: Option<(usize, usize)>, old: bool) -> Option<Arc<str>> {
    if let Some((test, _)) = case {
        let test = report.tests.get(test)?;
        return Some(if old { test.old_text.clone() } else { test.text.clone() });
    }
    let Some(Pick::Function(ix, _)) = pick else { return None };
    let source = report.sources.get(ix)?;
    Some(if old { source.old_text.clone() } else { source.text.clone() })
}

#[cfg(test)]
mod tests {
    use banyan_client::git::{Git, Scope};
    use banyan_client::sample::Sample;

    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn lists_the_sample() {
        let sample = Sample::make(1_780_000_000_000.0).unwrap();
        let git = Git::open(sample.repo()).unwrap();
        let report = map::read(&git, &git.changes(Scope::Uncommitted).unwrap()).unwrap();
        let rows = rows(&report);
        let find = |path: &str| report.sources.iter().position(|source| source.path == path).unwrap();
        let session = find("src/auth/session.ts");
        let at = rows.iter().position(|row| *row == Row::Pick(Pick::Source(session))).unwrap();
        assert_eq!(rows[at + 1], Row::Pick(Pick::Function(session, 0)));
        let p = SCHEMES[0].palette(true);
        let said = |ix: usize| function_state(&report.sources[session].functions[ix], &report, p).0;
        assert_eq!(said(0), "Named in 1 test, changed");
        assert_eq!(said(1), "Named in 2 tests, 2 changed");

        let shown = details(&report, Pick::Function(session, 0));
        assert!(matches!(&shown[0], Detail::Heading(text) if text.as_ref() == "Tests that name createSession"));
        assert!(matches!(shown[2], Detail::Case(..)));
        let code = piece(&report, Some(Pick::Function(session, 0)), None).unwrap();
        assert_eq!((code.range.start, code.old), (10, false));

        let legacy = find("src/auth/legacy-token.ts");
        let gone = piece(&report, Some(Pick::Function(legacy, 0)), None).unwrap();
        assert!(
            gone.old && code_text(&report, Some(Pick::Function(legacy, 0)), None, true).unwrap().contains("random")
        );
        assert_eq!(same_pick(&report, Pick::Function(session, 1), &report), Some(Pick::Function(session, 1)));
    }

    #[test]
    fn says_how_old_a_file_is() {
        assert_eq!(
            [ago(5), ago(60), ago(7300), ago(200_000)],
            ["just now", "1 minute ago", "2 hours ago", "2 days ago"]
        );
    }
}
