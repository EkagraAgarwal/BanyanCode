//! Earlier versions of the draft: see what changed and go back.

mod diff;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::Millis;
use banyan_client::prompts::versions::{self as store, Version, Versions, Why};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, HighlightStyle, SharedString, StrikethroughStyle, StyledText, Subscription, Task,
    Window, div, px,
};

use self::diff::Merged;
use super::{Desk, DeskEvent, kit};
use crate::state::now;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "versions",
    name: "Versions",
    about: "Earlier versions of the draft, kept when it changes a lot or goes away. Go back to any of them.",
    group: super::Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const SETTLE: Duration = Duration::from_millis(250);
/// Characters of a version shown in the list and compared when it is opened.
const PREVIEW: usize = 160;
const LONGEST: usize = 20_000;

/// One version, ready to draw.
struct Row {
    /// When it was kept, which also tells it apart from the others.
    at: Millis,
    why: Why,
    name: Option<SharedString>,
    preview: SharedString,
    changed: SharedString,
}

struct Opened {
    at: Millis,
    /// From the draft to this version. None while it is worked out.
    merged: Option<Merged>,
    cut: bool,
}

struct View {
    desk: Entity<Desk>,
    versions: Versions,
    file: PathBuf,
    /// The draft of the session just opened has not been seen yet.
    arriving: bool,
    rows: Arc<Vec<Row>>,
    opened: Option<Opened>,
    name: Entity<InputState>,
    problem: Option<SharedString>,
    listing: Option<Task<()>>,
    comparing: Option<Task<()>>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("A name, if you like"));
        let subscriptions = vec![
            cx.subscribe(&desk, |this, desk, event, cx| match event {
                DeskEvent::Draft => {
                    let text = desk.read(cx).text(cx);
                    if std::mem::take(&mut this.arriving) {
                        this.versions.start(&text);
                    } else if this.versions.saw(&text, now()) {
                        this.changed(cx);
                    }
                    this.compare(SETTLE, cx);
                }
                DeskEvent::Handed(text) => {
                    if this.versions.handed(text, now()) {
                        this.changed(cx);
                    }
                }
                DeskEvent::Session => this.follow(cx),
            }),
            cx.subscribe(&name, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.keep(cx);
                }
            }),
            cx.on_app_quit(|this, _| {
                if this.saving.take().is_some()
                    && let Err(error) = store::write(&this.file, &this.versions.list)
                {
                    tracing::warn!(%error, "the draft's versions were not saved");
                }
                async {}
            }),
        ];
        let mut this = Self {
            desk,
            versions: Versions::default(),
            file: PathBuf::new(),
            arriving: false,
            rows: Arc::default(),
            opened: None,
            name,
            problem: None,
            listing: None,
            comparing: None,
            saving: None,
            _subscriptions: subscriptions,
        };
        this.follow(cx);
        let text = this.desk.read(cx).text(cx);
        this.versions.start(&text);
        this.arriving = false;
        this
    }

    /// Changes to the versions of the draft that is open now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.saving.take().is_some() {
            let (file, list) = (self.file.clone(), self.versions.list.clone());
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = store::write(&file, &list) {
                        tracing::warn!(%error, "the draft's versions were not saved");
                    }
                })
                .detach();
        }
        let desk = self.desk.read(cx);
        let (folders, state) = (desk.folders(cx), desk.state.read(cx));
        let folder = if state.demo.is_some() { folders.project } else { folders.shared };
        let key = state.shown().map_or_else(|| format!("new in {}", state.directory), ToString::to_string);
        self.file = store::path(&folder, &key);
        self.versions = Versions::default();
        self.arriving = true;
        self.opened = None;
        self.rows = Arc::default();
        let file = self.file.clone();
        let read = cx.background_executor().spawn({
            let file = file.clone();
            async move { store::read(&file) }
        });
        cx.spawn(async move |this, cx| {
            let list = read.await;
            this.update(cx, |this, cx| {
                if this.file != file {
                    return;
                }
                match list {
                    Ok(list) => this.versions.loaded(list),
                    Err(error) => this.problem = Some(format!("The versions could not be read: {error}").into()),
                }
                this.list(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The versions are not what is on disk and on screen any more.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.list(cx);
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok(write) = this.update(cx, |this, cx| {
                let (file, list) = (this.file.clone(), this.versions.list.clone());
                cx.background_executor().spawn(async move { store::write(&file, &list) })
            }) else {
                return;
            };
            let done = write.await;
            this.update(cx, |this, cx| {
                this.problem = done.err().map(|error| format!("The versions were not saved: {error}").into());
                this.saving = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Makes the rows, newest first, each with what it changed from the one before.
    fn list(&mut self, cx: &mut Context<Self>) {
        let list = self.versions.list.clone();
        let made = cx.background_executor().spawn(async move {
            let mut before: Option<&Version> = None;
            let mut rows: Vec<Row> = Vec::with_capacity(list.len());
            for version in &list {
                let changed = match before {
                    Some(before) => {
                        let (added, removed) = diff::lines(&before.text, &version.text);
                        store::changes(added, removed)
                    }
                    None => "The first one kept".to_owned(),
                };
                let mut preview: String = version.text.split_whitespace().collect::<Vec<_>>().join(" ");
                if let Some((end, _)) = preview.char_indices().nth(PREVIEW) {
                    preview.truncate(end);
                    preview.push('…');
                }
                rows.push(Row {
                    at: version.at,
                    why: version.why,
                    name: version.name.clone().map(Into::into),
                    preview: preview.into(),
                    changed: changed.into(),
                });
                before = Some(version);
            }
            rows.reverse();
            rows
        });
        self.listing = Some(cx.spawn(async move |this, cx| {
            let rows = made.await;
            this.update(cx, |this, cx| {
                this.rows = Arc::new(rows);
                cx.notify();
            })
            .ok();
        }));
    }

    fn version(&self, at: Millis) -> Option<&Version> {
        self.versions.list.iter().find(|version| version.at == at)
    }

    fn open(&mut self, at: Millis, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.opened.take().is_some_and(|opened| opened.at == at);
        if !same {
            let name = self.version(at).and_then(|version| version.name.clone()).unwrap_or_default();
            self.name.update(cx, |input, cx| input.set_value(name, window, cx));
            self.opened = Some(Opened { at, merged: None, cut: false });
            self.compare(Duration::ZERO, cx);
        }
        cx.notify();
    }

    /// Works out what going back to the opened version would change in the draft.
    fn compare(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let Some(at) = self.opened.as_ref().map(|opened| opened.at) else { return };
        self.comparing = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let Ok(Some((draft, text))) =
                this.update(cx, |this, cx| Some((this.desk.read(cx).text(cx), this.version(at)?.text.clone())))
            else {
                return;
            };
            let made = cx.background_executor().spawn(async move {
                let start = |text: &str| text.char_indices().nth(LONGEST).map_or(text.len(), |(end, _)| end);
                let (a, b) = (start(&draft), start(&text));
                (diff::merged(&draft[..a], &text[..b]), a < draft.len() || b < text.len())
            });
            let (merged, cut) = made.await;
            this.update(cx, |this, cx| {
                if let Some(opened) = this.opened.as_mut().filter(|opened| opened.at == at) {
                    (opened.merged, opened.cut) = (Some(merged), cut);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn go_back(&mut self, at: Millis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.version(at).map(|version| version.text.clone()) else { return };
        let draft = self.desk.read(cx).text(cx);
        // A short draft is worth a version too when it is about to be replaced whole.
        if draft.trim() != text.trim() && self.versions.ask(&draft, now()) {
            if let Some(last) = self.versions.list.last_mut() {
                last.why = Why::Replaced;
            }
            self.changed(cx);
        }
        self.versions.start(&text);
        self.opened = None;
        self.desk.update(cx, |desk, cx| {
            desk.set_text(text, window, cx);
            desk.say("The draft is back to that version. What it was is kept too.", cx);
        });
        cx.notify();
    }

    /// Keeps the draft as it is now, and opens it to be named.
    fn keep_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.desk.read(cx).text(cx);
        let at = now();
        if !self.versions.ask(&text, at) {
            return;
        }
        self.changed(cx);
        self.opened = None;
        self.open(at, window, cx);
        self.name.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Gives the opened version its name. Without one it is kept until there are too many.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.opened.as_ref().map(|opened| opened.at) else { return };
        let typed = self.name.read(cx).value().trim().to_owned();
        let name = if typed.is_empty() { "Kept".to_owned() } else { typed };
        self.rename(at, Some(name), cx);
    }

    fn rename(&mut self, at: Millis, name: Option<String>, cx: &mut Context<Self>) {
        if let Some(version) = self.versions.list.iter_mut().find(|version| version.at == at) {
            version.name = name;
            self.changed(cx);
        }
    }

    fn remove(&mut self, at: Millis, cx: &mut Context<Self>) {
        self.versions.list.retain(|version| version.at != at);
        self.opened = None;
        self.changed(cx);
        cx.notify();
    }

    fn row(&self, ix: usize, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let at = row.at;
        let opened = self.opened.as_ref().filter(|opened| opened.at == at);
        let head = v_flex()
            .id(("version", ix))
            .w_full()
            .min_w_0()
            .gap(px(3.))
            .px_2()
            .py(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .tab_index(0)
            .hover(|row| row.bg(p.lifted))
            .on_click(cx.listener(move |this, _, window, cx| this.open(at, window, cx)))
            .children(row.name.clone().map(kit::name))
            .child(div().w_full().min_w_0().text_sm().truncate().child(row.preview.clone()))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .child(kit::small(ago(at, now()), p))
                    .child(kit::small(row.why.label(), p))
                    .child(kit::small(row.changed.clone(), p).text_color(p.text)),
            );
        v_flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .rounded(px(8.))
            .border_1()
            .border_color(if opened.is_some() { p.line_strong } else { p.line })
            .bg(p.raised)
            .child(head)
            .children(opened.map(|opened| self.whole(opened, row, p, cx)))
            .into_any_element()
    }

    fn whole(&self, opened: &Opened, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let at = row.at;
        let same = opened.merged.as_ref().is_some_and(|merged| merged.marks.is_empty());
        let body = opened.merged.as_ref().map(|merged| {
            let marks = merged.marks.iter().map(|(range, new)| {
                let gone = StrikethroughStyle { thickness: px(1.), color: Some(p.muted) };
                let style = HighlightStyle {
                    background_color: Some(if *new { p.added } else { p.removed }),
                    strikethrough: (!new).then_some(gone),
                    ..Default::default()
                };
                (range.clone(), style)
            });
            div()
                .id("version-text")
                .w_full()
                .max_h(px(220.))
                .overflow_y_scroll()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(p.line)
                .bg(p.bg)
                .text_sm()
                .child(StyledText::new(merged.text.clone()).with_highlights(marks))
        });
        let hint = if same {
            "The draft reads the same as this version now."
        } else {
            "Going back takes the struck words out of the draft and puts the green ones in."
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .pb_2()
            .when(opened.merged.is_some(), |whole| whole.child(kit::small(hint, p)))
            .children(body)
            .when(opened.cut, |whole| {
                whole.child(kit::small("Only the start is compared. Going back takes all of it.", p))
            })
            .child(
                kit::bar()
                    .when(!same, |bar| {
                        bar.child(
                            Button::new("version-back")
                                .primary()
                                .small()
                                .label("Go back to this")
                                .on_click(cx.listener(move |this, _, window, cx| this.go_back(at, window, cx))),
                        )
                    })
                    .child(div().w(px(170.)).child(Input::new(&self.name).small()))
                    .child(
                        Button::new("version-keep")
                            .small()
                            .label(if row.name.is_some() { "Rename" } else { "Keep" })
                            .tooltip("A version you keep is the last to go when there are more than 40")
                            .on_click(cx.listener(|this, _, _, cx| this.keep(cx))),
                    )
                    .when(row.name.is_some(), |bar| {
                        bar.child(
                            Button::new("version-let-go")
                                .ghost()
                                .small()
                                .label("Stop keeping")
                                .on_click(cx.listener(move |this, _, _, cx| this.rename(at, None, cx))),
                        )
                    })
                    .child(
                        Button::new("version-remove")
                            .ghost()
                            .small()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| this.remove(at, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// "just now", "5 minutes ago".
fn ago(at: Millis, now: Millis) -> String {
    let minutes = ((now - at) / 60_000.0).max(0.0) as u64;
    let count = |number: u64, unit: &str| format!("{number} {unit}{} ago", if number == 1 { "" } else { "s" });
    match minutes {
        0 => "Just now".to_owned(),
        1..60 => count(minutes, "minute"),
        60..1440 => count(minutes / 60, "hour"),
        _ => count(minutes / 1440, "day"),
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let empty = self.desk.read(cx).text(cx).trim().is_empty();
        let rows = self.rows.clone();
        let top = kit::bar()
            .when(!empty, |bar| {
                bar.child(
                    Button::new("version-now")
                        .small()
                        .label("Keep the draft as it is")
                        .on_click(cx.listener(|this, _, window, cx| this.keep_draft(window, cx))),
                )
            })
            .child(
                div().flex_1().min_w(px(180.)).child(kit::small(
                    "From the moment you open this tool, a version is kept when the draft changes a lot, is cleared or goes to the chat.",
                    p,
                )),
            );
        let page = kit::page("versions-page")
            .child(top)
            .children(self.problem.clone().map(|problem| kit::hint(problem, p).text_color(p.coral)));
        if rows.is_empty() {
            return page.child(kit::empty(
                "No earlier versions of this draft yet. Write on, and they collect here by themselves.",
                p,
            ));
        }
        let rows: Vec<_> = rows.iter().enumerate().map(|(ix, row)| self.row(ix, row, p, cx)).collect();
        page.children(rows)
    }
}
