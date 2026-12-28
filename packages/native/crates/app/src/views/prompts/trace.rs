//! Turns a pasted error into a prompt with the code around it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use banyan_client::Change;
use banyan_client::prompts::Size;
use banyan_client::prompts::trace::{self as logic, Around, Excerpt, Problem, Report, Spot, Told};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, kit};
use crate::state::Signal;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "trace",
    name: "From an error",
    about: "Paste an error or test output, and add it with the code it points to.",
    group: super::Group::Add,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const SETTLE: Duration = Duration::from_millis(200);
/// Lines shown above and below the one a frame points to.
const LINES: u32 = 4;
/// More errors than this are rarely worth one prompt. The rest are counted.
const SHOWN: usize = 40;
/// Files looked up for one paste.
const LOOKED_UP: usize = 40;
/// Frames of each error that start out ticked.
const TICKED: usize = 4;
const FOUND: u32 = 30;

/// What is known about a file an error points to.
#[derive(Clone)]
enum Source {
    Reading,
    /// Its path in the project, and its text.
    Found(SharedString, Rc<str>),
    Missing(SharedString),
}

/// One frame of the list: the number of the error and of the frame in it.
type Key = (usize, usize);

pub struct View {
    desk: Entity<Desk>,
    paste: Entity<TextareaState>,
    did: Entity<InputState>,
    expected: Entity<InputState>,
    command: Entity<InputState>,
    /// The command came from the output, so the next output may replace it.
    command_found: Option<String>,
    report: Rc<Report>,
    /// By the path as the tool wrote it.
    sources: HashMap<String, Source>,
    excerpts: HashMap<Key, Excerpt>,
    left_out: HashSet<usize>,
    ticked: HashSet<Key>,
    libraries: HashSet<usize>,
    whole: bool,
    /// Of the prompt as it would be added now.
    size: Size,
    has_failed: bool,
    reading: Option<Task<()>>,
    looking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let paste = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder("Paste an error, a stack trace, or the output of a compiler or test run")
        });
        let field = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let did = field("What I did (optional)", window, cx);
        let expected = field("What I expected (optional)", window, cx);
        let command = field("The command to run again (optional)", window, cx);
        let typed = |input: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            })
        };
        let subscriptions = vec![
            typed(&did, cx),
            typed(&expected, cx),
            typed(&command, cx),
            cx.subscribe_in(&paste, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read_soon(window, cx);
                }
            }),
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| {
                if matches!(event, DeskEvent::Session) {
                    this.look_for_failed(cx);
                }
            }),
            cx.subscribe(&state, |this, state, signal, cx| match signal {
                Signal::Playhead => this.look_for_failed(cx),
                Signal::Store(Change::Transcript(session) | Change::Message { session, .. })
                    if state.read(cx).shown() == Some(session) =>
                {
                    this.look_for_failed(cx);
                }
                _ => {}
            }),
        ];
        let mut view = Self {
            desk,
            paste,
            did,
            expected,
            command,
            command_found: None,
            report: Rc::default(),
            sources: HashMap::new(),
            excerpts: HashMap::new(),
            left_out: HashSet::new(),
            ticked: HashSet::new(),
            libraries: HashSet::new(),
            whole: false,
            size: Size::default(),
            has_failed: false,
            reading: None,
            looking: None,
            _subscriptions: subscriptions,
        };
        view.look_for_failed(cx);
        view
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.size = Size::of(&self.prompt(cx));
        cx.notify();
    }

    fn failed(&self, cx: &App) -> Option<logic::Failed> {
        let state = self.desk.read(cx).state.read(cx);
        let transcript = state.store.transcript(state.shown()?)?;
        logic::last_failed(&transcript.messages, state.playhead.unwrap_or(f64::INFINITY))
    }

    fn look_for_failed(&mut self, cx: &mut Context<Self>) {
        let has = self.failed(cx).is_some();
        if has != self.has_failed {
            self.has_failed = has;
            cx.notify();
        }
    }

    fn take_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(failed) = self.failed(cx) else { return };
        let text = match &failed.command {
            Some(command) if !failed.output.trim_start().starts_with("$ ") => format!("$ {command}\n{}", failed.output),
            _ => failed.output,
        };
        self.fill(&text, window, cx);
    }

    fn fill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.paste.update(cx, |paste, cx| paste.set_value(text, window, cx));
        self.read_soon(window, cx);
    }

    fn read_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok(text) = this.update(cx, |this, cx| this.paste.read(cx).value()) else { return };
            let report = cx.background_executor().spawn(async move { logic::read(&text) }).await;
            this.update_in(cx, |this, window, cx| this.show(report, window, cx)).ok();
        }));
    }

    fn show(&mut self, report: Report, window: &mut Window, cx: &mut Context<Self>) {
        if *self.report == report {
            return;
        }
        let current = self.command.read(cx).value();
        if current.trim().is_empty() || self.command_found.as_deref() == Some(current.as_ref()) {
            let found = report.command.clone().unwrap_or_default();
            self.command.update(cx, |command, cx| command.set_value(found.clone(), window, cx));
            self.command_found = Some(found);
        }
        self.left_out.clear();
        self.libraries.clear();
        self.excerpts.clear();
        self.ticked = report
            .problems
            .iter()
            .enumerate()
            .flat_map(|(problem, found)| {
                let own = found.frames.iter().enumerate().filter(|(_, frame)| !frame.library);
                own.take(TICKED).map(move |(frame, _)| (problem, frame)).collect::<Vec<_>>()
            })
            .collect();
        self.report = Rc::new(report);
        self.look_up(cx);
        self.changed(cx);
    }

    /// Finds the project files the errors point to, and reads them.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        self.sources.clear();
        let mut paths: Vec<String> = Vec::new();
        for frame in self.report.problems.iter().take(SHOWN).flat_map(Problem::own) {
            if paths.len() < LOOKED_UP && frame.place.line.is_some() && !paths.contains(&frame.place.path) {
                paths.push(frame.place.path.clone());
            }
        }
        let state = self.desk.read(cx).state.read(cx);
        if let Some(seed) = state.demo.clone() {
            for path in paths {
                let file = logic::matching(&path, seed.files.iter().map(|file| file.path.as_str()));
                let source = match file.map(|file| (file, logic::sample_text(file))) {
                    Some((file, Some(text))) => Source::Found(file.to_owned().into(), text.into()),
                    Some((file, None)) => Source::Missing(format!("The demo has no text for {file}.").into()),
                    None => Source::Missing("Not found in this project.".into()),
                };
                self.sources.insert(path, source);
            }
            return self.cut();
        }
        let Some(api) = state.api.clone() else {
            for path in paths {
                self.sources.insert(path, Source::Missing("Not connected, so the code was not read.".into()));
            }
            return;
        };
        let directory = state.directory.clone();
        self.sources.extend(paths.iter().map(|path| (path.clone(), Source::Reading)));
        self.looking = Some(cx.spawn(async move |this, cx| {
            for path in paths {
                let source = find(&api, &directory, &path).await;
                let kept = this.update(cx, |this, cx| {
                    this.sources.insert(path, source);
                    this.cut();
                    this.changed(cx);
                });
                if kept.is_err() {
                    return;
                }
            }
        }));
    }

    fn cut(&mut self) {
        for (ix, problem) in self.report.problems.iter().take(SHOWN).enumerate() {
            for (at, frame) in problem.frames.iter().enumerate() {
                let (Some(Source::Found(_, text)), Some(line)) =
                    (self.sources.get(&frame.place.path), frame.place.line)
                else {
                    continue;
                };
                if let std::collections::hash_map::Entry::Vacant(entry) = self.excerpts.entry((ix, at))
                    && let Some(excerpt) = logic::excerpt(text, line, LINES)
                {
                    entry.insert(excerpt);
                }
            }
        }
    }

    /// The place as the prompt names it: by its path in the project when that is known.
    fn label(&self, frame: &logic::Frame) -> String {
        match self.sources.get(&frame.place.path) {
            Some(Source::Found(path, _)) => logic::Place { path: path.to_string(), ..frame.place.clone() }.label(),
            _ => frame.place.label(),
        }
    }

    fn told(&self) -> Vec<Told> {
        let problems = self.report.problems.iter().take(SHOWN).enumerate();
        problems
            .filter(|(ix, _)| !self.left_out.contains(ix))
            .map(|(ix, problem)| Told {
                text: problem.text(),
                test: problem.test.clone(),
                times: problem.times,
                spots: problem
                    .frames
                    .iter()
                    .enumerate()
                    .filter(|(at, frame)| !frame.library && self.ticked.contains(&(ix, *at)))
                    .map(|(at, frame)| Spot {
                        label: self.label(frame),
                        name: frame.name.clone(),
                        code: self.excerpts.get(&(ix, at)).map(|excerpt| excerpt.text.clone()),
                    })
                    .collect(),
            })
            .collect()
    }

    fn prompt(&self, cx: &App) -> String {
        let around = Around {
            did: self.did.read(cx).value().to_string(),
            expected: self.expected.read(cx).value().to_string(),
            command: self.command.read(cx).value().to_string(),
            whole: self.whole.then(|| self.paste.read(cx).value().to_string()),
        };
        logic::prompt(&self.told(), &around)
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompt(cx);
        if prompt.is_empty() {
            return;
        }
        self.desk.update(cx, |desk, cx| {
            desk.add(&prompt, window, cx);
            desk.say(format!("Added the error, {}.", Size::of(&prompt).label()), cx);
        });
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill("", window, cx);
        for input in [&self.did, &self.expected] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.whole = false;
    }

    fn problem(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let problem = &self.report.problems[ix];
        let on = !self.left_out.contains(&ix);
        let libraries = problem.frames.iter().filter(|frame| frame.library).count();
        let open = self.libraries.contains(&ix);
        let mut detail = problem.detail.join("\n");
        if detail.chars().count() > 240 {
            detail = detail.chars().take(240).chain(['…']).collect();
        }
        let head = h_flex()
            .items_start()
            .gap_2()
            .child(
                div().flex_none().pt(px(2.)).child(
                    Checkbox::new(SharedString::from(format!("trace-error-{ix}")))
                        .accessibility_label("Include this error")
                        .checked(on)
                        .on_click(cx.listener(move |this, &on, _, cx| {
                            if on {
                                this.left_out.remove(&ix);
                            } else {
                                this.left_out.insert(ix);
                            }
                            this.changed(cx);
                        })),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().text_color(p.coral).line_clamp(3).child(problem.message.clone()))
                    .when(!detail.is_empty(), |text| text.child(kit::small(detail, p)))
                    .children(problem.test.clone().map(|test| kit::small(format!("In the test {test}"), p).truncate())),
            )
            .when(problem.times > 1, |head| head.child(kit::tag(format!("{} times", problem.times), p.amber, p)));
        let frames: Vec<AnyElement> = problem
            .frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| !frame.library)
            .map(|(at, _)| self.frame((ix, at), on, p, cx))
            .collect();
        let nowhere = problem.frames.is_empty();
        let hidden: Vec<_> = problem.frames.iter().filter(|frame| frame.library && open).collect();
        kit::card(p)
            .flex_none()
            .child(head)
            .children(frames)
            .when(nowhere, |card| card.child(kit::small("It names no file.", p).pl_6()))
            .when(libraries > 0, |card| {
                let noun = if libraries == 1 { "step" } else { "steps" };
                card.child(
                    h_flex().pl_4().child(
                        Button::new(SharedString::from(format!("trace-library-{ix}")))
                            .ghost()
                            .xsmall()
                            .label(format!("{libraries} {noun} in libraries, left out"))
                            .dropdown_caret(true)
                            .tooltip("Installed software is rarely where the mistake is")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.libraries.remove(&ix) {
                                    this.libraries.insert(ix);
                                }
                                cx.notify();
                            })),
                    ),
                )
                .children(hidden.into_iter().map(|frame| {
                    let name = frame.name.as_deref().unwrap_or_default();
                    kit::small(format!("{}  {name}", frame.place.label()), p).pl_6().truncate()
                }))
            })
            .into_any_element()
    }

    fn frame(&self, key: Key, on: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let frame = &self.report.problems[key.0].frames[key.1];
        let ticked = self.ticked.contains(&key);
        let excerpt = self.excerpts.get(&key);
        let note: SharedString = match (excerpt, self.sources.get(&frame.place.path)) {
            (Some(excerpt), _) => {
                let size = Size::of(&excerpt.text);
                format!("{} lines, about {} tokens", size.lines, size.tokens).into()
            }
            (None, Some(Source::Reading)) => "Reading".into(),
            (None, Some(Source::Found(..))) => "The file has no such line now.".into(),
            (None, Some(Source::Missing(why))) => why.clone(),
            (None, None) => "Without its code".into(),
        };
        v_flex()
            .pl_6()
            .gap_1()
            .min_w_0()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .child(
                        Checkbox::new(SharedString::from(format!("trace-frame-{}-{}", key.0, key.1)))
                            .accessibility_label("Include this place")
                            .checked(ticked && on)
                            .disabled(!on)
                            .on_click(cx.listener(move |this, &on, _, cx| {
                                if on {
                                    this.ticked.insert(key);
                                } else {
                                    this.ticked.remove(&key);
                                }
                                this.changed(cx);
                            })),
                    )
                    .child(div().min_w_0().truncate().text_sm().child(self.label(frame)))
                    .children(frame.name.clone().map(|name| {
                        div().min_w_0().truncate().text_sm().text_color(p.muted).child(format!("in {name}"))
                    }))
                    .child(kit::small(note, p)),
            )
            .children(
                excerpt.filter(|_| ticked && on).map(|excerpt| {
                    kit::quote(excerpt.text.clone(), p, cx).overflow_hidden().text_color(p.muted).text_xs()
                }),
            )
            .into_any_element()
    }

    fn found(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let report = self.report.clone();
        let count = report.problems.len();
        if count == 0 {
            let empty = self.paste.read(cx).value().trim().is_empty();
            let text = if empty {
                "Errors from TypeScript, Python, Rust, Go, Java, C and most test runners are read. \
                 The code they point to comes along."
            } else {
                "No error found in this text. Paste the part that names the error or a file and line."
            };
            return vec![kit::empty(text, p).into_any_element()];
        }
        let title = match (report.warnings_only, count) {
            (true, 1) => "1 warning, no errors".to_owned(),
            (true, _) => format!("{count} warnings, no errors"),
            (false, 1) => "1 error".to_owned(),
            (false, _) => format!("{count} different errors"),
        };
        let mut rows = vec![kit::heading(title).flex_none().into_any_element()];
        if report.cut {
            rows.push(kit::small("The text is very long, so only its end was read.", p).into_any_element());
        }
        rows.extend((0..count.min(SHOWN)).map(|ix| self.problem(ix, p, cx)));
        if count > SHOWN {
            rows.push(
                kit::small(
                    format!("{} more are not shown. Fixing the first ones often clears the rest.", count - SHOWN),
                    p,
                )
                .into_any_element(),
            );
        }
        rows
    }
}

/// Reads the file a path means. The path may be from another machine, so its end has to do.
async fn find(api: &banyan_client::Api, directory: &str, path: &str) -> Source {
    if let Some(inside) = logic::inside(path, directory)
        && let Ok(text) = api.fs_read(directory, &inside).await
    {
        return Source::Found(inside.into(), text.into());
    }
    let found = match api.fs_find(directory, logic::file_name(path), FOUND).await {
        Ok(found) => found,
        Err(error) => return Source::Missing(format!("The project could not be searched: {error}").into()),
    };
    let files = found.iter().filter(|entry| entry.kind != "directory").map(|entry| entry.path.as_str());
    let Some(file) = logic::matching(path, files) else {
        return Source::Missing("Not found in this project.".into());
    };
    match api.fs_read(directory, file).await {
        Ok(text) => Source::Found(file.to_owned().into(), text.into()),
        Err(error) => Source::Missing(format!("The file could not be read: {error}").into()),
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let demo = self.desk.read(cx).state.read(cx).demo.is_some();
        let pasted = !self.paste.read(cx).value().trim().is_empty();
        let any = !self.report.problems.is_empty();
        let size = self.size;
        let top = kit::bar()
            .pt_2()
            .child(
                Button::new("trace-failed")
                    .outline()
                    .xsmall()
                    .label("Take the last failed command")
                    .tooltip(if self.has_failed {
                        "Its output, from the open session"
                    } else {
                        "No command has failed in the open session"
                    })
                    .disabled(!self.has_failed)
                    .on_click(cx.listener(|this, _, window, cx| this.take_failed(window, cx))),
            )
            .when(demo && !pasted, |bar| {
                bar.child(
                    Button::new("trace-example")
                        .ghost()
                        .xsmall()
                        .label("Try an example")
                        .on_click(cx.listener(|this, _, window, cx| this.fill(logic::EXAMPLE, window, cx))),
                )
            })
            .when(pasted, |bar| {
                bar.child(
                    Button::new("trace-clear")
                        .ghost()
                        .xsmall()
                        .label("Start over")
                        .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                )
            });
        let fields = |input: &Entity<InputState>, label: &'static str| {
            div().flex_1().min_w(px(200.)).child(Input::new(input).small().aria_label(label))
        };
        let page = v_flex()
            .id("trace-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .child(div().flex_none().child(Textarea::new(&self.paste).small().aria_label("Error output")))
            .children(self.found(p, cx))
            .when(any, |page| {
                page.child(
                    kit::bar()
                        .child(fields(&self.did, "What I did"))
                        .child(fields(&self.expected, "What I expected"))
                        .child(fields(&self.command, "The command to run again")),
                )
            });
        kit::fixed().child(top).child(page).when(any, |tool| {
            tool.child(
                kit::bar()
                    .pt_1()
                    .child(
                        Checkbox::new("trace-whole").label("Include all of the output").checked(self.whole).on_click(
                            cx.listener(|this, &on, _, cx| {
                                this.whole = on;
                                this.changed(cx);
                            }),
                        ),
                    )
                    .child(
                        kit::small(if size.characters == 0 { "Nothing ticked".to_owned() } else { size.label() }, p)
                            .flex_1()
                            .min_w(px(110.))
                            .truncate(),
                    )
                    .child(
                        Button::new("trace-add")
                            .outline()
                            .small()
                            .label("Add to the draft")
                            .disabled(size.characters == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
        })
    }
}
