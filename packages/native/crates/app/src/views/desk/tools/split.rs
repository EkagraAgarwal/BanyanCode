//! Split: one large uncommitted change as a few commits. The person can move pieces between the
//! proposed commits, and nothing is written before the second press.

use std::ops::Range;
use std::rc::Rc;

use banyan_client::change::LineKind;
use banyan_client::read::split::{self, Done, Group, Piece, Plan};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FocusHandle, FontWeight, ListHorizontalSizingBehavior, MouseButton,
    ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, WeakEntity, Window, canvas, div, px,
    uniform_list,
};

use super::Tool;
use crate::theme::Palette;
use crate::views::desk::data::{Desk, DeskEvent, Load, Source};
use crate::views::desk::parts::{self, plural};

pub const TOOL: Tool = Tool {
    id: "split",
    name: "Split",
    line: "Cuts what is not committed into a few commits that can be read one at a time.",
    open,
};

fn open(desk: Entity<Desk>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Split::new(desk, window, cx)).into()
}

const ROW: f32 = 28.0;
/// Below this width the change shows under the commits instead of beside them.
const STACK_BELOW: f32 = 640.0;

struct Commit {
    id: u64,
    title: Entity<InputState>,
    why: SharedString,
    pieces: Vec<usize>,
    /// The person moved something, so the reason given at first may not hold.
    edited: bool,
    _subscription: Subscription,
}

enum Trial {
    Running,
    Fits,
    Fails(usize, SharedString),
}

#[derive(Clone, Copy)]
enum Row {
    Title(usize),
    Why(usize),
    Piece(usize),
    Add,
}

#[derive(Clone, Copy)]
enum Act {
    Up,
    Down,
    MergeUp,
    MergeDown,
    Rename,
    Remove,
}

enum Work {
    Idle,
    Asking,
    Running(&'static str),
}

struct Split {
    desk: Entity<Desk>,
    load: Load,
    plan: Option<Rc<Plan>>,
    commits: Vec<Commit>,
    next: u64,
    rows: Vec<Row>,
    selected: Option<usize>,
    colours: Option<(usize, Palette, parts::Colours)>,
    trial: Trial,
    /// Names used before the commit that adds them.
    early: Vec<(usize, usize, String)>,
    work: Work,
    notice: Option<SharedString>,
    error: Option<SharedString>,
    done: Option<Done>,
    narrow: bool,
    list: UniformListScrollHandle,
    lines: UniformListScrollHandle,
    focus: FocusHandle,
    reading: Task<()>,
    trying: Task<()>,
    painting: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Split {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
            DeskEvent::Changes => this.read(window, cx),
            DeskEvent::File => this.follow(cx),
        })];
        let mut this = Self {
            desk,
            load: Load::Waiting,
            plan: None,
            commits: Vec::new(),
            next: 0,
            rows: Vec::new(),
            selected: None,
            colours: None,
            trial: Trial::Running,
            early: Vec::new(),
            work: Work::Idle,
            notice: None,
            error: None,
            done: None,
            narrow: false,
            list: UniformListScrollHandle::new(),
            lines: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            reading: Task::ready(()),
            trying: Task::ready(()),
            painting: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.read(window, cx);
        this
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.read(cx);
        let Some(git) = desk.git.clone().filter(|_| desk.source == Source::Uncommitted) else {
            self.load = Load::Waiting;
            self.reading = Task::ready(());
            return cx.notify();
        };
        self.load = Load::Loading;
        cx.notify();
        let plan = cx.background_executor().spawn(async move { split::plan(&git) });
        // Replacing the task drops an answer that is still on its way.
        self.reading = cx.spawn_in(window, async move |this, cx| {
            let plan = plan.await;
            this.update_in(cx, |this, window, cx| this.install(plan, window, cx)).ok();
        });
    }

    fn install(&mut self, plan: Result<Plan, String>, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                self.load = Load::Failed(error.into());
                self.plan = None;
                return;
            }
        };
        self.load = Load::Ready;
        let same = self
            .plan
            .as_ref()
            .is_some_and(|old| (&old.head, &old.tree, &old.pieces) == (&plan.head, &plan.tree, &plan.pieces));
        if same {
            // Only what stands in the way of committing can be new. The person's groups stay.
            self.plan = Some(Rc::new(plan));
            return;
        }
        let edited = self.commits.iter().any(|commit| commit.edited) && !plan.pieces.is_empty();
        self.notice = edited.then(|| "The files changed, so the commits were proposed again.".into());
        self.commits.clear();
        for group in &plan.groups {
            let commit = self.commit(group, window, cx);
            self.commits.push(commit);
        }
        self.plan = Some(Rc::new(plan));
        self.error = None;
        self.colours = None;
        self.work = Work::Idle;
        self.selected = None;
        self.follow(cx);
        if self.selected.is_none()
            && let Some(first) = self.commits.first().and_then(|commit| commit.pieces.first().copied())
        {
            self.show(first, cx);
        }
        self.regroup(cx);
    }

    fn commit(&mut self, group: &Group, window: &mut Window, cx: &mut Context<Self>) -> Commit {
        let text = group.title.clone();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title of this commit").default_value(text));
        let subscription = cx.subscribe_in(&title, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
            InputEvent::Change => {
                this.error = None;
                cx.notify();
            }
            _ => {}
        });
        self.next += 1;
        Commit {
            id: self.next,
            title,
            why: group.why.clone().into(),
            pieces: group.pieces.clone(),
            edited: false,
            _subscription: subscription,
        }
    }

    /// Follows the file the other tools look at.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.clone() else { return };
        let Some(file) = self.desk.read(cx).file.clone() else { return };
        if self.selected.and_then(|ix| plan.pieces.get(ix)).is_some_and(|piece| piece.path == file) {
            return;
        }
        let ours = |ix: &usize| plan.pieces.get(*ix).is_some_and(|piece| piece.path == file);
        if let Some(ix) = self.commits.iter().flat_map(|commit| commit.pieces.iter().copied()).find(|ix| ours(ix)) {
            self.show(ix, cx);
        }
    }

    fn show(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = Some(ix);
        self.lines.scroll_to_item(0, ScrollStrategy::Top);
        if let Some(row) = self.rows.iter().position(|row| matches!(row, Row::Piece(at) if *at == ix)) {
            self.list.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.paint(ix, cx);
        cx.notify();
    }

    fn paint(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(piece) = self.plan.as_ref().and_then(|plan| plan.pieces.get(ix)) else { return };
        let p = Palette::of(cx);
        let path = piece.path.clone();
        let text: Vec<String> = piece.lines.iter().map(|line| line.text.clone()).collect();
        let colours = cx.background_executor().spawn(async move { parts::colours(&text.join("\n"), &path, p) });
        self.painting = cx.spawn(async move |this, cx| {
            let colours = colours.await;
            this.update(cx, |this, cx| {
                this.colours = Some((ix, p, colours));
                cx.notify();
            })
            .ok();
        });
    }

    /// Lists the rows again and tries the commits in their new order.
    fn regroup(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        for (at, commit) in self.commits.iter().enumerate() {
            self.rows.extend([Row::Title(at), Row::Why(at)]);
            self.rows.extend(commit.pieces.iter().map(|&piece| Row::Piece(piece)));
        }
        self.rows.push(Row::Add);
        self.error = None;
        if matches!(self.work, Work::Asking) {
            self.work = Work::Idle;
        }
        self.trial = Trial::Running;
        cx.notify();
        let (Some(plan), Some(git)) = (self.plan.clone(), self.desk.read(cx).git.clone()) else { return };
        // Empty groups make no commit, so positions are those of the commits that will exist.
        let groups: Vec<Vec<usize>> =
            self.commits.iter().map(|commit| commit.pieces.clone()).filter(|pieces| !pieces.is_empty()).collect();
        self.early = split::early(&plan, &groups);
        if groups.is_empty() {
            return;
        }
        let plan = Plan::clone(&plan);
        let trial = cx.background_executor().spawn(async move { split::check(&git, &plan, &groups) });
        self.trying = cx.spawn(async move |this, cx| {
            let answer = trial.await;
            this.update(cx, |this, cx| {
                this.trial = match answer {
                    Ok(()) => Trial::Fits,
                    Err((at, why)) => Trial::Fails(at, why.into()),
                };
                cx.notify();
            })
            .ok();
        });
    }

    fn at(&self, id: u64) -> Option<usize> {
        self.commits.iter().position(|commit| commit.id == id)
    }

    /// Moves a piece to a commit, or to a new one at the end.
    fn give(&mut self, piece: usize, to: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.work, Work::Running(_)) {
            return;
        }
        if to.is_none() {
            self.add(window, cx);
        }
        let Some(to) = to.map_or(self.commits.len().checked_sub(1), |id| self.at(id)) else { return };
        for (at, commit) in self.commits.iter_mut().enumerate() {
            let held = commit.pieces.contains(&piece);
            if held == (at == to) {
                continue;
            }
            commit.edited = true;
            if held {
                commit.pieces.retain(|&other| other != piece);
            } else {
                commit.pieces.push(piece);
                commit.pieces.sort_unstable();
            }
        }
        self.regroup(cx);
        self.show(piece, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let commit = self.commit(&Group::default(), window, cx);
        let title = commit.title.clone();
        window.defer(cx, move |window, cx| title.update(cx, |title, cx| title.focus(window, cx)));
        self.commits.push(commit);
        self.regroup(cx);
        self.list.scroll_to_item(self.rows.len().saturating_sub(1), ScrollStrategy::Nearest);
    }

    fn act(&mut self, id: u64, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.at(id).filter(|_| !matches!(self.work, Work::Running(_))) else { return };
        let last = self.commits.len() - 1;
        match act {
            Act::Up if at > 0 => self.commits.swap(at, at - 1),
            Act::Down if at < last => self.commits.swap(at, at + 1),
            Act::MergeUp if at > 0 => self.merge(at, at - 1),
            Act::MergeDown if at < last => self.merge(at, at + 1),
            Act::Remove if self.commits[at].pieces.is_empty() => {
                self.commits.remove(at);
            }
            Act::Rename => {
                let title = self.commits[at].title.clone();
                // The menu hands focus back as it closes, so the field takes it afterwards.
                window.defer(cx, move |window, cx| title.update(cx, |title, cx| title.focus(window, cx)));
                return;
            }
            _ => return,
        }
        self.regroup(cx);
    }

    /// The commit that receives the pieces keeps its title and place.
    fn merge(&mut self, from: usize, to: usize) {
        let pieces = std::mem::take(&mut self.commits[from].pieces);
        let into = &mut self.commits[to];
        into.edited |= !pieces.is_empty();
        into.pieces.extend(pieces);
        into.pieces.sort_unstable();
        self.commits.remove(from);
    }

    fn full(&self) -> usize {
        self.commits.iter().filter(|commit| !commit.pieces.is_empty()).count()
    }

    /// A group's number among the commits it will make. Empty groups have none.
    fn number(&self, at: usize) -> Option<usize> {
        let held = |commit: &Commit| !commit.pieces.is_empty();
        self.commits.get(at).filter(|commit| held(commit))?;
        Some(self.commits[..at].iter().filter(|commit| held(commit)).count() + 1)
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.work = Work::Asking;
        self.error = None;
        cx.notify();
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let (Some(plan), Some(git)) = (self.plan.clone(), self.desk.read(cx).git.clone()) else { return };
        let groups: Vec<Group> = self
            .commits
            .iter()
            .map(|commit| Group {
                title: commit.title.read(cx).value().trim().to_owned(),
                why: String::new(),
                pieces: commit.pieces.clone(),
            })
            .collect();
        let plan = Plan::clone(&plan);
        self.run("Making the commits", move || split::commit(&git, &plan, &groups).map(Some), cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let (Some(done), Some(git)) = (self.done.clone(), self.desk.read(cx).git.clone()) else { return };
        self.run("Taking the commits back", move || split::undo(&git, &done).map(|()| None), cx);
    }

    /// Runs a step that writes, then reads the repository again for every tool.
    fn run(
        &mut self,
        doing: &'static str,
        step: impl FnOnce() -> Result<Option<Done>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.work, Work::Running(_)) {
            return;
        }
        self.work = Work::Running(doing);
        self.error = None;
        cx.notify();
        let answer = cx.background_executor().spawn(async move { step() });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                this.work = Work::Idle;
                match answer {
                    Ok(done) => {
                        this.done = done;
                        this.desk.update(cx, |desk, cx| desk.reload(cx));
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn status(&self, plan: &Plan, p: Palette) -> Div {
        let mut files: Vec<&str> = plan.pieces.iter().map(|piece| piece.path.as_str()).collect();
        files.dedup();
        let counts = format!("{} from {}", plural(self.full(), "commit"), plural(files.len(), "file"));
        let (tone, text) = match &self.trial {
            Trial::Running => (p.muted, "Trying them in order.".to_owned()),
            Trial::Fits => (p.leaf, "They apply in order and end at the files on disk.".to_owned()),
            Trial::Fails(at, why) => {
                (p.coral, format!("Commit {} does not apply after the ones before it. {why}", at + 1))
            }
        };
        v_flex()
            .flex_1()
            .min_w(px(200.))
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(counts))
            .child(div().text_xs().text_color(tone).child(text))
    }

    fn bar(&self, plan: &Plan, p: Palette, cx: &mut Context<Self>) -> Div {
        let full = self.full();
        let running = matches!(self.work, Work::Running(_));
        let ready = plan.refusal.is_none() && matches!(self.trial, Trial::Fits) && full > 0;
        let label = match (&self.work, full) {
            (Work::Running(doing), _) => (*doing).to_owned(),
            (_, 1) => "Commit this group".to_owned(),
            (_, full) => format!("Commit these {full} groups"),
        };
        let warning = |tone, text: String| div().px_3().pb_2().text_xs().text_color(tone).child(text);
        let early = self.early.first().map(|(user, source, name)| {
            let rest = match self.early.len() - 1 {
                0 => String::new(),
                1 => " There is one more like this.".to_owned(),
                more => format!(" There are {more} more like this."),
            };
            format!("Commit {} uses {name}, which commit {} adds.{rest}", user + 1, source + 1)
        });
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .child(h_flex().flex_wrap().gap_x_3().gap_y_2().px_3().py_2().child(self.status(plan, p)).when(
                !matches!(self.work, Work::Asking),
                |bar| {
                    bar.child(
                        Button::new("split-commit")
                            .primary()
                            .small()
                            .label(label)
                            .disabled(!ready || running)
                            .on_click(cx.listener(|this, _, _, cx| this.ask(cx))),
                    )
                },
            ))
            .when_some(plan.refusal.clone(), |bar, why| bar.child(warning(p.amber, why)))
            .when_some(early, |bar, text| bar.child(warning(p.amber, text)))
            .when_some(self.notice.clone(), |bar, text| bar.child(warning(p.amber, text.to_string())))
            .when(matches!(self.work, Work::Asking), |bar| bar.child(self.question(plan, p, cx)))
            .when_some(self.error.clone(), |bar, text| bar.child(self.failure(text, p)))
    }

    fn failure(&self, text: SharedString, p: Palette) -> impl IntoElement {
        div()
            .id("split-error")
            .max_h(px(120.))
            .overflow_y_scroll()
            .px_3()
            .pb_2()
            .text_xs()
            .text_color(p.coral)
            .child(text)
    }

    fn question(&self, plan: &Plan, p: Palette, cx: &mut Context<Self>) -> Div {
        let empty = self.commits.len() - self.full();
        let mut text =
            format!("This makes {} on {}. Your files stay as they are.", plural(self.full(), "commit"), plan.branch,);
        if empty > 0 {
            text.push_str(" Groups without changes are left out.");
        }
        for note in &plan.notes {
            text.push(' ');
            text.push_str(note);
        }
        h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_2()
            .mx_3()
            .mb_2()
            .p_2()
            .border_1()
            .border_color(p.line_strong)
            .rounded(px(6.))
            .bg(p.raised)
            .child(div().flex_1().min_w(px(200.)).text_sm().child(text))
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("split-no").ghost().small().label("Not now").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.work = Work::Idle;
                            cx.notify();
                        },
                    )))
                    .child(
                        Button::new("split-yes")
                            .primary()
                            .small()
                            .label(format!("Make {}", plural(self.full(), "commit")))
                            .on_click(cx.listener(|this, _, _, cx| this.write(cx))),
                    ),
            )
    }

    /// What the last run made, with the way back.
    fn finished(&self, done: &Done, p: Palette, cx: &mut Context<Self>) -> Div {
        let running = matches!(self.work, Work::Running(_));
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_2()
                    .px_3()
                    .py_2()
                    .child(div().flex_1().min_w(px(180.)).text_sm().child(format!(
                        "Made {} on {}.",
                        plural(done.commits.len(), "commit"),
                        done.branch
                    )))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("split-undo")
                                    .outline()
                                    .small()
                                    .label("Undo")
                                    .tooltip("Moves the branch back. Your files stay as they are.")
                                    .disabled(running)
                                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
                            )
                            .child(
                                Button::new("split-dismiss")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .tooltip("Hide this")
                                    .disabled(running)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.done = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |bar, text| bar.child(self.failure(text, p)))
    }

    fn made(&self, done: &Done, p: Palette, cx: &App) -> AnyElement {
        let commits: Rc<Vec<(String, String)>> = Rc::new(done.commits.clone());
        let mono = gpui_kit::component::Theme::global(cx).mono_font_family.clone();
        uniform_list("split-made", commits.len(), move |range: Range<usize>, _, _| {
            range
                .filter_map(|ix| commits.get(ix).map(|commit| (ix, commit)))
                .map(|(ix, (hash, title))| {
                    h_flex()
                        .h(px(ROW))
                        .w_full()
                        .px_3()
                        .gap_3()
                        .text_sm()
                        .child(number(Some(ix + 1), p))
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono.clone())
                                .text_xs()
                                .text_color(p.muted)
                                .child(SharedString::from(hash.chars().take(8).collect::<String>())),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(title.clone())))
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0()
        .py_1()
        .into_any_element()
    }

    fn row(&self, row: Row, plan: &Plan, titles: &Rc<Vec<(u64, SharedString)>>, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        match row {
            Row::Title(at) => self.title_row(at, plan, p, cx),
            Row::Why(at) => {
                let commit = &self.commits[at];
                let text = match (commit.pieces.is_empty(), commit.edited) {
                    (true, _) => "Empty. Move a change here, or it makes no commit.".into(),
                    (false, true) => "You put these together.".into(),
                    (false, false) => commit.why.clone(),
                };
                div()
                    .id(("split-why", commit.id))
                    .h(px(ROW))
                    .w_full()
                    .pl(px(38.))
                    .pr_3()
                    .text_xs()
                    .text_color(p.muted)
                    .truncate()
                    .tooltip({
                        let text = text.clone();
                        move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                    })
                    .child(text)
                    .into_any_element()
            }
            Row::Piece(ix) => match plan.pieces.get(ix) {
                Some(piece) => self.piece_row(ix, piece, titles, p, cx),
                None => div().h(px(ROW)).into_any_element(),
            },
            Row::Add => h_flex()
                .h(px(ROW))
                .w_full()
                .px_2()
                .border_t_1()
                .border_color(p.line)
                .child(
                    Button::new("split-add")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .label("Add a group")
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                )
                .into_any_element(),
        }
    }

    fn title_row(&self, at: usize, plan: &Plan, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let commit = &self.commits[at];
        let id = commit.id;
        let (first, last, empty) = (at == 0, at + 1 == self.commits.len(), commit.pieces.is_empty());
        let sum = |of: fn(&Piece) -> usize| commit.pieces.iter().filter_map(|&ix| plan.pieces.get(ix)).map(of).sum();
        let (added, removed): (usize, usize) = (sum(|piece| piece.added), sum(|piece| piece.removed));
        let view = cx.entity().downgrade();
        h_flex()
            .h(px(ROW))
            .w_full()
            .px_2()
            .gap_1()
            .when(at > 0, |row| row.border_t_1().border_color(p.line))
            .child(number(self.number(at), p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(4.))
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|field| field.bg(p.lifted))
                    .child(
                        Input::new(&commit.title)
                            .xsmall()
                            .appearance(false)
                            .aria_label(format!("Title of group {}", at + 1)),
                    ),
            )
            .when(!empty, |row| row.child(counts(added, removed, p)))
            .child(
                Button::new(("split-group", id))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Ellipsis)
                    .tooltip("Move, merge or rename this group")
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, act: Act, off: bool| {
                            let view = view.clone();
                            PopupMenuItem::new(label).disabled(off).on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.act(id, act, window, cx)).ok();
                            })
                        };
                        menu.item(item("Rename", Act::Rename, false))
                            .separator()
                            .item(item("Move up", Act::Up, first))
                            .item(item("Move down", Act::Down, last))
                            .separator()
                            .item(item("Merge into the one above", Act::MergeUp, first))
                            .item(item("Merge into the one below", Act::MergeDown, last))
                            .when(empty, |menu| menu.separator().item(item("Remove this group", Act::Remove, false)))
                    }),
            )
            .into_any_element()
    }

    fn piece_row(
        &self,
        ix: usize,
        piece: &Piece,
        titles: &Rc<Vec<(u64, SharedString)>>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (folder, name) = piece.path.rsplit_once('/').unwrap_or(("", piece.path.as_str()));
        let active = self.selected == Some(ix);
        let from = self.commits.iter().find(|commit| commit.pieces.contains(&ix)).map(|commit| commit.id);
        let menu = move_menu(ix, from, titles.clone(), cx.entity().downgrade());
        let group = SharedString::from(format!("split-piece-{ix}"));
        h_flex()
            .id(("split-piece", ix))
            .group(group.clone())
            .role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(format!("{} line {}", piece.path, piece.line)))
            .tab_index(0)
            .h(px(ROW))
            .w_full()
            .pl(px(38.))
            .pr_2()
            .gap_2()
            .text_sm()
            .cursor_pointer()
            .when(active, |row| row.bg(p.lifted))
            .hover(|row| row.bg(if active { p.lifted } else { p.raised }))
            .focus_visible(|row| row.bg(p.lifted))
            .child(
                div()
                    .w(px(10.))
                    .flex_none()
                    .text_xs()
                    .text_color(parts::status_color(piece.status, p))
                    .child(piece.status.letter()),
            )
            .child(
                h_flex()
                    .flex_shrink()
                    .min_w(px(60.))
                    .overflow_hidden()
                    .child(div().min_w_0().truncate().child(SharedString::from(name.to_owned())))
                    .child(div().flex_none().text_color(p.faint).child(format!(":{}", piece.line))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.faint)
                    .child(SharedString::from(folder.to_owned())),
            )
            .child(counts(piece.added, piece.removed, p))
            .child(
                div()
                    .id(("split-stop", ix))
                    .flex_none()
                    .invisible()
                    .when(active, |more| more.visible())
                    .group_hover(group, |more| more.visible())
                    // A click on the button must not also select the row.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(("split-move", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Ellipsis)
                            .tooltip("Move this change to another group")
                            .dropdown_menu(menu),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(piece) = this.plan.as_ref().and_then(|plan| plan.pieces.get(ix)) else { return };
                let (path, line) = (piece.path.clone(), (piece.added > 0).then_some(piece.line));
                this.show(ix, cx);
                this.desk.update(cx, |desk, cx| desk.open(path, line, cx));
            }))
            .into_any_element()
    }

    fn detail(
        &self,
        plan: &Rc<Plan>,
        titles: &Rc<Vec<(u64, SharedString)>>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let pane = v_flex().min_w_0().min_h_0().overflow_hidden();
        let Some((ix, piece)) = self.selected.and_then(|ix| Some((ix, plan.pieces.get(ix)?))) else {
            return pane.child(parts::message("No change is selected", "Pick one from the list to read it.", p));
        };
        let at = self.commits.iter().position(|commit| commit.pieces.contains(&ix));
        let menu = move_menu(ix, at.map(|at| self.commits[at].id), titles.clone(), cx.entity().downgrade());
        let head = h_flex()
            .flex_none()
            .h(px(32.))
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .child(div().min_w_0().flex_1().truncate().text_sm().child(SharedString::from(piece.path.clone())))
            .when(piece.spacing, |head| head.child(parts::chip("Only spacing", p.muted, p)))
            .child(
                Button::new("split-give")
                    .ghost()
                    .xsmall()
                    .label(at.and_then(|at| self.number(at)).map_or("Move".to_owned(), |at| format!("In commit {at}")))
                    .dropdown_caret(true)
                    .tooltip("Move this change to another group")
                    .dropdown_menu(menu),
            );
        let note =
            piece.note.clone().map(|note| div().flex_none().px_3().py_1().text_xs().text_color(p.muted).child(note));
        let height = parts::line_height(cx);
        let widest = piece.lines.iter().enumerate().max_by_key(|(_, line)| line.text.len()).map(|(ix, _)| ix);
        let source = plan.clone();
        let lines = uniform_list(
            "split-lines",
            piece.lines.len(),
            cx.processor(move |this, range: Range<usize>, _, _| {
                let Some(piece) = source.pieces.get(ix) else { return Vec::new() };
                let colours = this.colours.as_ref().filter(|(of, _, _)| *of == ix).map(|(_, _, colours)| colours);
                range
                    .filter_map(|at| piece.lines.get(at).map(|line| (at, line)))
                    .map(|(at, line)| {
                        let (marker, tone, back) = match line.kind {
                            LineKind::Added => ("+", p.leaf, Some(p.added)),
                            LineKind::Removed => ("−", p.coral, Some(p.removed)),
                            LineKind::Context => ("", p.faint, None),
                        };
                        let number = line.new.or(line.old).map(|number| number.to_string()).unwrap_or_default();
                        let spans = colours.and_then(|colours| colours.get(at)).map_or(&[][..], Vec::as_slice);
                        h_flex()
                            .h(px(height))
                            .min_w_full()
                            .when_some(back, |row, back| row.bg(back))
                            .child(
                                h_flex()
                                    .flex_none()
                                    .w(px(44.))
                                    .justify_end()
                                    .text_color(p.faint)
                                    .child(SharedString::from(number)),
                            )
                            .child(div().flex_none().w(px(22.)).text_center().text_color(tone).child(marker))
                            .child(div().flex_none().pr_4().child(parts::code(&line.text, spans, &[], p.lifted)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.lines)
        .with_width_from_item(widest)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .size_full();
        pane.child(head).children(note).child(parts::code_font(cx).flex_1().min_h_0().w_full().py_1().child(lines))
    }

    fn body(&self, plan: &Rc<Plan>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let titles: Rc<Vec<(u64, SharedString)>> = Rc::new(
            self.commits
                .iter()
                .enumerate()
                .map(|(at, commit)| {
                    let title = commit.title.read(cx).value();
                    let title = if title.trim().is_empty() { "No title yet".into() } else { title };
                    let title = self.number(at).map_or(title.clone(), |at| format!("{at}  {title}").into());
                    (commit.id, title)
                })
                .collect(),
        );
        let detail = self.detail(plan, &titles, p, cx);
        let source = plan.clone();
        let list = uniform_list(
            "split-groups",
            self.rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let rows: Vec<Row> = range.filter_map(|at| this.rows.get(at).copied()).collect();
                rows.into_iter().map(|row| this.row(row, &source, &titles, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.list)
        .size_full();
        let list = div().min_w_0().min_h_0().overflow_hidden().child(list);
        if self.narrow {
            return v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list.w_full().h(gpui_kit::relative(0.58)))
                .child(detail.w_full().flex_1().border_t_1().border_color(p.line))
                .into_any_element();
        }
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_start()
            .child(list.h_full().w(gpui_kit::relative(0.48)))
            .child(detail.h_full().flex_1().border_l_1().border_color(p.line))
            .into_any_element()
    }

    /// Notes when the tool gets too narrow for two panes side by side.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, narrow) = (cx.entity().downgrade(), self.narrow);
        canvas(
            move |bounds, _, cx| {
                let next = f32::from(bounds.size.width) < STACK_BELOW;
                if next == narrow {
                    return;
                }
                cx.defer(move |cx| {
                    view.update(cx, |this, cx| {
                        this.narrow = next;
                        cx.notify();
                    })
                    .ok();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

fn number(at: Option<usize>, p: Palette) -> Div {
    let text = at.map_or_else(|| "·".to_owned(), |at| at.to_string());
    div().flex_none().w(px(22.)).text_xs().text_center().text_color(p.faint).child(text)
}

fn counts(added: usize, removed: usize, p: Palette) -> Div {
    h_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .child(div().text_color(p.leaf).child(format!("+{added}")))
        .child(div().text_color(p.coral).child(format!("−{removed}")))
}

/// The groups a piece can go to.
fn move_menu(
    piece: usize,
    from: Option<u64>,
    titles: Rc<Vec<(u64, SharedString)>>,
    view: WeakEntity<Split>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, _, _| {
        let give = |to: Option<u64>| {
            let view = view.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.give(piece, to, window, cx)).ok();
            }
        };
        titles
            .iter()
            .fold(menu.label("Move to").max_w(px(420.)).scrollable(titles.len() > 12), |menu, (id, title)| {
                let here = from == Some(*id);
                menu.item(PopupMenuItem::new(title.clone()).checked(here).disabled(here).on_click(give(Some(*id))))
            })
            .separator()
            .item(PopupMenuItem::new("A new group").on_click(give(None)))
    }
}

impl Render for Split {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if let (Some(ix), Some((_, used, _))) = (self.selected, &self.colours)
            && *used != p
        {
            self.colours = None;
            self.paint(ix, cx);
        }
        let shell = v_flex().relative().size_full().track_focus(&self.focus).child(self.measure(cx));
        if self.desk.read(cx).source != Source::Uncommitted {
            return shell
                .items_center()
                .justify_center()
                .gap_3()
                .p_4()
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .child(div().text_center().child("Only changes that are not committed can be split"))
                        .child(
                            div().text_sm().text_center().text_color(p.muted).child("The rest is in commits already."),
                        ),
                )
                .child(Button::new("split-source").outline().small().label("Show what is not committed").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.desk.update(cx, |desk, cx| desk.set_source(Source::Uncommitted, cx))
                    }),
                ));
        }
        let plan = match (&self.load, &self.plan) {
            (Load::Failed(why), _) => return shell.child(parts::message("Could not read the changes", why.clone(), p)),
            (_, None) => {
                return shell.child(parts::message("Looking for what belongs together", "This takes a moment.", p));
            }
            (_, Some(plan)) => plan.clone(),
        };
        let shell = shell.when_some(self.done.as_ref(), |shell, done| shell.child(self.finished(done, p, cx)));
        if !plan.pieces.is_empty() {
            return shell.child(self.bar(&plan, p, cx)).child(self.body(&plan, p, cx));
        }
        match &self.done {
            Some(done) => shell.child(self.made(done, p, cx)),
            None => shell.child(parts::message(
                "Nothing to split",
                "Everything is committed. Changes show here as soon as a file differs from the last commit.",
                p,
            )),
        }
    }
}
