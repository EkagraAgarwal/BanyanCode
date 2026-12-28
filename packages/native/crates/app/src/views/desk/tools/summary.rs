//! Text for a commit, a pull request or a person who will not read code, made from the diff.
//! It only writes text to copy: nothing here commits, pushes or opens anything.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::Change;
use banyan_client::change::FileChange;
use banyan_client::model::MessageBody;
use banyan_client::read::summary::{
    Cause, Draft, Form, Line, Place, Sheet, Tested, Why, WhyKind, read_all, tested, write,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, Theme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardItem, Context, Div, Entity, Role, SharedString, Subscription, Task, Window,
    canvas, div, px, relative, uniform_list,
};

use super::Tool;
use crate::state::Signal;
use crate::theme::Palette;
use crate::views::desk::data::{Desk, DeskEvent, Source};
use crate::views::desk::parts;

pub const TOOL: Tool = Tool {
    id: "summary",
    name: "Summary",
    line: "Writes a commit message, a pull request text or a note in plain words from what the diff shows.",
    open,
};

fn open(desk: Entity<Desk>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Summary::new(desk, window, cx)).into()
}

const ROW: f32 = 26.;
/// From this width on, the facts stand beside the text and leave it 72 columns.
const BESIDE: f32 = 1040.;
const NARROW: f32 = 520.;

/// What the open session adds to the diff.
#[derive(Clone, Debug, Default, PartialEq)]
struct Session {
    whys: Vec<Why>,
    tested: Tested,
}

/// A row under "Where each line comes from".
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Line(usize),
    Why(usize),
    Place(usize, usize),
}

struct Summary {
    desk: Entity<Desk>,
    input: Entity<TextareaState>,
    form: Form,
    /// Files left out of the text. A new file is always in it.
    left_out: HashSet<String>,
    why: Option<WhyKind>,
    session: Session,
    sheets: [Sheet; 3],
    drafts: Arc<[Draft; 3]>,
    /// Lines whose places are listed.
    unfolded: HashSet<usize>,
    files_open: bool,
    copied: Option<&'static str>,
    width: f32,
    generation: u64,
    _copied: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Summary {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx));
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Changes => this.build(Cause::Changes, window, cx),
                DeskEvent::File => cx.notify(),
            }),
            cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value();
                    this.sheets[this.form as usize].typed(&text);
                    this.copied = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| {
                // A tool call that ends changes its session's run state, so streamed text can be ignored.
                let may_have_tested = matches!(
                    signal,
                    Signal::Store(Change::Session(_) | Change::Transcript(_)) | Signal::Active | Signal::Playhead
                );
                if may_have_tested && this.desk.read(cx).visible(cx) && this.read_session(cx) != this.session {
                    this.build(Cause::Changes, window, cx);
                }
            }),
        ];
        let mut this = Self {
            desk,
            input,
            form: Form::default(),
            left_out: HashSet::new(),
            why: None,
            session: Session::default(),
            sheets: Default::default(),
            drafts: Arc::default(),
            unfolded: HashSet::new(),
            files_open: false,
            copied: None,
            width: 0.,
            generation: 0,
            _copied: None,
            _subscriptions: subscriptions,
        };
        this.build(Cause::Changes, window, cx);
        this
    }

    fn read_session(&self, cx: &App) -> Session {
        let state = self.desk.read(cx).state.read(cx);
        let Some(root) = &state.active else { return Session::default() };
        let family = state.family();
        let known: Vec<_> = family.iter().filter_map(|id| state.store.transcript(id)).collect();
        let whole = known.len() == family.len() && known.iter().all(|known| known.loaded && known.older.is_none());
        let messages = known.iter().flat_map(|known| &known.messages);
        let first = state.store.transcript(root).filter(|known| known.older.is_none()).and_then(|known| {
            known.messages.iter().find_map(|message| match &message.body {
                MessageBody::User { text, .. } => Some(text.as_str()),
                _ => None,
            })
        });
        let title = state.store.session(root).and_then(|session| session.info.title.as_deref());
        let whys = [(WhyKind::Request, first), (WhyKind::Title, title)]
            .into_iter()
            .filter_map(|(kind, text)| Why::new(kind, text?))
            .collect();
        Session { whys, tested: tested(messages, state.moment(), whole) }
    }

    fn picked(&self, cx: &App) -> usize {
        self.desk.read(cx).changes.iter().filter(|file| !self.left_out.contains(&file.path)).count()
    }

    /// Writes all three texts again, off the UI thread.
    fn build(&mut self, cause: Cause, window: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.session = self.read_session(cx);
        let changes = self.desk.read(cx).changes.clone();
        let left_out = self.left_out.clone();
        let session = self.session.clone();
        let why = self.why;
        cx.spawn_in(window, async move |this, cx| {
            let drafts =
                cx.background_executor().spawn(async move { drafts(&changes, &left_out, &session, why) }).await;
            this.update_in(cx, |this, window, cx| {
                if this.generation != generation {
                    return;
                }
                if *this.drafts != drafts {
                    this.unfolded.clear();
                }
                for (sheet, draft) in this.sheets.iter_mut().zip(&drafts) {
                    sheet.offer(draft.text(), cause);
                }
                this.drafts = Arc::new(drafts);
                this.show(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Puts the text of the current form into the input, when it is not there yet.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = SharedString::from(self.sheets[self.form as usize].shown().to_owned());
        if self.input.read(cx).value() != text {
            self.copied = None;
            self.input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn set_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.form = form;
        self.unfolded.clear();
        self.show(window, cx);
    }

    fn set_why(&mut self, why: Option<WhyKind>, window: &mut Window, cx: &mut Context<Self>) {
        self.why = why;
        self.build(Cause::Choices, window, cx);
        cx.notify();
    }

    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.left_out.clear();
        self.why = None;
        self.sheets[self.form as usize].rebuild();
        self.show(window, cx);
        self.build(Cause::Choices, window, cx);
    }

    fn copy(&mut self, button: &'static str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(button);
        self._copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn lines(&self) -> &[Line] {
        &self.drafts[self.form as usize].lines
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (ix, line) in self.lines().iter().enumerate().filter(|(_, line)| !line.label.is_empty()) {
            rows.push(Row::Line(ix));
            if self.unfolded.contains(&ix) {
                rows.extend((!line.why.is_empty()).then_some(Row::Why(ix)));
                rows.extend((0..line.places.len()).map(|place| Row::Place(ix, place)));
            }
        }
        rows
    }

    fn options(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let total = self.desk.read(cx).changes.len();
        let picked = self.picked(cx);
        let forms = Form::ALL.map(|(form, label)| {
            Button::new(label)
                .ghost()
                .xsmall()
                .label(label)
                .selected(self.form == form)
                .on_click(cx.listener(move |this, _, window, cx| this.set_form(form, window, cx)))
        });
        let files = if picked == total { format!("All {total} files") } else { format!("{picked} of {total} files") };
        let files = if total == 1 && picked == 1 { "1 file".to_owned() } else { files };
        let copied = |id: &str| self.copied == Some(id);
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(h_flex().gap_1().children(forms))
            .child(
                Button::new("summary-files")
                    .ghost()
                    .xsmall()
                    .icon(if self.files_open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .label(files)
                    .tooltip("Choose which files the text is about")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files_open = !this.files_open;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("summary-start-over")
                            .ghost()
                            .xsmall()
                            .label("Start over")
                            .tooltip("Take in all files again and write the text anew")
                            .on_click(cx.listener(|this, _, window, cx| this.start_over(window, cx))),
                    )
                    .when(self.form == Form::PullRequest, |row| {
                        row.child(
                            Button::new("summary-copy-title")
                                .xsmall()
                                .label(if copied("title") { "Copied" } else { "Copy title" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let text = this.input.read(cx).value();
                                    let title = text.lines().next().unwrap_or_default().to_owned();
                                    this.copy("title", title, cx);
                                })),
                        )
                        .child(
                            Button::new("summary-copy-body")
                                .xsmall()
                                .label(if copied("body") { "Copied" } else { "Copy body" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let text = this.input.read(cx).value();
                                    let body = text.split_once('\n').map_or("", |(_, body)| body).trim_start();
                                    this.copy("body", body.to_owned(), cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("summary-copy")
                            .primary()
                            .xsmall()
                            .label(if copied("all") { "Copied" } else { "Copy" })
                            .tooltip("Copies the text. Nothing is committed or sent.")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.input.read(cx).value().to_string();
                                this.copy("all", text, cx);
                            })),
                    ),
            )
    }

    fn why_bar(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let shown = self.why.or(self.session.whys.first().map(|why| why.kind))?;
        let why = self.session.whys.iter().find(|why| why.kind == shown).or(self.session.whys.first())?;
        let kind = why.kind;
        let on = self.why.is_some();
        let both = self.session.whys.len() > 1;
        let choices = [(WhyKind::Request, "First message"), (WhyKind::Title, "Session title")].map(|(kind, label)| {
            Button::new(label)
                .ghost()
                .xsmall()
                .label(label)
                .selected(shown == kind)
                .on_click(cx.listener(move |this, _, window, cx| this.set_why(Some(kind), window, cx)))
        });
        Some(
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap_x_2()
                .gap_y_1()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(p.line)
                .child(Checkbox::new("summary-why").checked(on).label("Say why").small().on_click(
                    cx.listener(move |this, on: &bool, window, cx| this.set_why(on.then_some(kind), window, cx)),
                ))
                .when(both && on, |row| row.child(h_flex().gap_1().children(choices)))
                .child(
                    div()
                        .id("summary-quote")
                        .flex_1()
                        .min_w(px(160.))
                        .truncate()
                        .text_xs()
                        .text_color(if on { p.text } else { p.faint })
                        .child(SharedString::from(match kind {
                            WhyKind::Request => format!("Your words: \"{}\"", why.text),
                            WhyKind::Title => format!("Title: \"{}\"", why.text),
                        }))
                        .tooltip({
                            let text = SharedString::from(why.text.clone());
                            move |window, cx| Tooltip::new(text.clone()).build(window, cx)
                        }),
                ),
        )
    }

    fn file_list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let changes = self.desk.read(cx).changes.clone();
        let total = changes.len();
        let all = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            Button::new(id).ghost().xsmall().label(label).on_click(cx.listener(move |this, _, window, cx| {
                this.left_out = match on {
                    true => HashSet::new(),
                    false => this.desk.read(cx).changes.iter().map(|file| file.path.clone()).collect(),
                };
                this.build(Cause::Choices, window, cx);
                cx.notify();
            }))
        };
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(all("summary-all", "All", true, cx))
                    .child(all("summary-none", "None", false, cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(p.faint)
                            .child("The text is about checked files."),
                    ),
            )
            .child(
                uniform_list(
                    "summary-file-list",
                    total,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| Some((ix, changes.get(ix)?)))
                            .map(|(ix, file)| this.file_row(ix, file, p, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .h(px(ROW * total.min(7) as f32)),
            )
    }

    fn file_row(&self, ix: usize, file: &FileChange, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let path = file.path.clone();
        let opened = file.path.clone();
        let active = self.desk.read(cx).file.as_ref() == Some(&file.path);
        h_flex()
            .h(px(ROW))
            .w_full()
            .pl_3()
            .gap_1()
            .child(
                Checkbox::new(("summary-file", ix))
                    .checked(!self.left_out.contains(&file.path))
                    .small()
                    .accessibility_label(SharedString::from(format!("Include {path}")))
                    .on_click(cx.listener(move |this, on: &bool, window, cx| {
                        if *on {
                            this.left_out.remove(&path);
                        } else {
                            this.left_out.insert(path.clone());
                        }
                        this.build(Cause::Choices, window, cx);
                        cx.notify();
                    })),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().child(
                parts::file_row(("summary-open", ix), file, active, p).on_click(cx.listener(move |this, _, _, cx| {
                    this.desk.update(cx, |desk, cx| desk.open(opened.clone(), None, cx));
                })),
            ))
            .into_any_element()
    }

    /// Shown when the person's edits kept a newer text out, or can still come back.
    fn notice(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let sheet = &self.sheets[self.form as usize];
        let bar = |text: &'static str, tone| {
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap_2()
                .px_3()
                .py_1()
                .bg(p.raised)
                .border_b_1()
                .border_color(p.line)
                .child(div().flex_1().min_w(px(180.)).text_sm().text_color(tone).child(text))
        };
        if let Some(cause) = sheet.stale() {
            let text = match cause {
                Cause::Changes => "The changes are newer than this text. Your edits are kept until you rebuild it.",
                Cause::Choices => "Your choices are newer than this text. Your edits are kept until you rebuild it.",
            };
            return Some(bar(text, p.amber).child(Button::new("summary-rebuild").xsmall().label("Rebuild").on_click(
                cx.listener(|this, _, window, cx| {
                    this.sheets[this.form as usize].rebuild();
                    this.show(window, cx);
                }),
            )));
        }
        sheet.can_bring_back().then(|| {
            bar("The text was written anew.", p.muted).child(
                Button::new("summary-bring-back").ghost().xsmall().label("Bring my text back").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.sheets[this.form as usize].bring_back();
                        this.show(window, cx);
                    },
                )),
            )
        })
    }

    fn facts(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let rows = Arc::new(self.rows());
        let count = rows.len();
        let hint = match self.desk.read(cx).source {
            Source::Session => "Line numbers are from the session's diff",
            _ => "Press a line to see its files",
        };
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .child(div().flex_none().text_color(p.muted).child("Where each line comes from"))
                    .when(self.width >= NARROW, |head| {
                        head.child(div().min_w_0().truncate().text_color(p.faint).child(hint))
                    }),
            )
            .child(
                uniform_list(
                    "summary-facts",
                    count,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range.filter_map(|ix| rows.get(ix)).map(|row| this.fact_row(row, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
    }

    fn fact_row(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let base = || h_flex().h(px(ROW)).w_full().gap_2().px_3().text_sm().overflow_hidden();
        match *row {
            Row::Line(ix) => {
                let Some(line) = self.lines().get(ix) else { return base().into_any_element() };
                let open = self.unfolded.contains(&ix);
                let label = SharedString::from(line.label.clone());
                let files: HashSet<&str> = line.places.iter().map(|place| place.path.as_str()).collect();
                let count = match files.len() {
                    0 => String::new(),
                    files => parts::plural(files, "file"),
                };
                base()
                    .id(("summary-line", ix))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .cursor_pointer()
                    .hover(|row| row.bg(p.raised))
                    .child(
                        Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                            .xsmall()
                            .text_color(p.faint),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(div().flex_none().text_xs().text_color(p.faint).child(count))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.unfolded.remove(&ix) {
                            this.unfolded.insert(ix);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Row::Why(ix) => {
                let why = self.lines().get(ix).map(|line| line.why.clone()).unwrap_or_default();
                let why = SharedString::from(why);
                base()
                    .id(("summary-line-why", ix))
                    .pl(px(34.))
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().min_w_0().truncate().child(why.clone()))
                    .tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
                    .into_any_element()
            }
            Row::Place(ix, at) => {
                let Some(place) = self.lines().get(ix).and_then(|line| line.places.get(at)) else {
                    return base().into_any_element();
                };
                self.place_row(ix, at, place, p, cx)
            }
        }
    }

    fn place_row(&self, ix: usize, at: usize, place: &Place, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let desk = self.desk.read(cx);
        let active = desk.file.as_ref() == Some(&place.path) && desk.line == place.line;
        let (path, line) = (place.path.clone(), place.line);
        let at_line = match (place.was, place.line) {
            (Some(was), _) => format!("was line {was}"),
            (None, Some(line)) => format!("line {line}"),
            _ => String::new(),
        };
        h_flex()
            .id(SharedString::from(format!("summary-place-{ix}-{at}")))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Open {}", place.label())))
            .h(px(ROW))
            .w_full()
            .gap_2()
            .pl(px(34.))
            .pr_3()
            .overflow_hidden()
            .text_xs()
            .cursor_pointer()
            .when(active, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .child(div().min_w_0().truncate().text_color(p.sky).child(SharedString::from(path.clone())))
            .child(div().flex_none().text_color(p.faint).child(SharedString::from(at_line)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.desk.update(cx, |desk, cx| desk.open(path.clone(), line, cx));
            }))
            .into_any_element()
    }

    fn body(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let sheet = &self.sheets[self.form as usize];
        if self.picked(cx) == 0 && !sheet.edited() {
            return parts::message("No file is checked", "Check at least one file to get a text.", p);
        }
        let mono = Theme::global(cx).mono_font_family.clone();
        let size = Theme::global(cx).mono_font_size;
        let beside = self.width >= BESIDE;
        let text = div().size_full().overflow_hidden().child(
            Textarea::new(&self.input)
                .appearance(false)
                .aria_label("Text to copy")
                .h(relative(1.))
                .when(self.form != Form::Plain, |input| input.font_family(mono).text_size(size)),
        );
        div()
            .size_full()
            .flex()
            .when(!beside, |body| body.flex_col())
            .child(div().flex_grow().flex_shrink().flex_basis(relative(0.6)).min_w_0().min_h_0().child(text))
            .child(
                div()
                    .flex_grow()
                    .flex_shrink()
                    .flex_basis(relative(0.4))
                    .min_w_0()
                    .min_h_0()
                    .border_color(p.line)
                    .map(|pane| if beside { pane.border_l_1() } else { pane.border_t_1() })
                    .child(self.facts(p, cx)),
            )
            .into_any_element()
    }
}

fn drafts(changes: &[FileChange], left_out: &HashSet<String>, session: &Session, why: Option<WhyKind>) -> [Draft; 3] {
    let files: Vec<&FileChange> = changes.iter().filter(|file| !left_out.contains(&file.path)).collect();
    let facts = read_all(&files);
    let of = |kind: WhyKind| session.whys.iter().find(|why| why.kind == kind);
    let request = of(WhyKind::Request).map(|why| why.text.as_str());
    let why = why.and_then(of);
    Form::ALL.map(|(form, _)| write(form, &facts, request, why, &session.tested))
}

impl Render for Summary {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let desk = self.desk.read(cx);
        if desk.changes.is_empty() {
            let detail = match desk.source {
                Source::Uncommitted => "Everything on disk is committed. Pick \"This branch\" for the commits on it.",
                Source::Branch => "This branch is the same as the default one.",
                Source::Session => "This session has not changed a file yet.",
            };
            return parts::message("Nothing changed", detail, p);
        }
        let measure = cx.weak_entity();
        let width = self.width;
        let options = self.options(p, cx);
        let why = self.why_bar(p, cx);
        let files = self.files_open.then(|| self.file_list(p, cx));
        let notice = self.notice(p, cx);
        let body = self.body(p, cx);
        v_flex()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width);
                        if next == width {
                            return;
                        }
                        let measure = measure.clone();
                        cx.defer(move |cx| {
                            measure
                                .update(cx, |this, cx| {
                                    this.width = next;
                                    cx.notify();
                                })
                                .ok();
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(options)
            .children(why)
            .children(files)
            .children(notice)
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
            .into_any_element()
    }
}
