//! Standing lines: sentences the user often adds, as switches over one block at the end of the draft.

mod edit;

use banyan_client::prompts::lines::{self as logic, Book, HEADER, Line, Scope, When};
use banyan_client::prompts::{self as store, Folders, Size};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, kit};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "lines",
    name: "Standing lines",
    about: "Sentences you often add, such as \"Do not commit.\", as switches and named sets.",
    group: super::Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const FILE: &str = "standing-lines.md";
const LAST: &str = "standing-lines-last-set.md";

struct View {
    desk: Entity<Desk>,
    folders: Folders,
    book: Book,
    /// The lines in the draft's block. The draft decides, so editing it by hand counts.
    on: Vec<String>,
    clashes: Vec<(String, String)>,
    /// The set last used in this project.
    last: Option<String>,
    editing: Option<edit::Editing>,
    text: Entity<InputState>,
    /// The name for a new set is being asked for.
    naming: bool,
    name: Entity<InputState>,
    /// Delete was pressed once on the set in use.
    sure: bool,
    note: Option<SharedString>,
    /// The files could not be read, so they must not be written over.
    unread: bool,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("One short sentence"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name, such as Careful"));
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| match event {
                DeskEvent::Draft => this.match_draft(cx),
                DeskEvent::Session => this.load(cx),
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe_in(&text, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_line(window, cx);
                }
            }),
            cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_set(window, cx);
                }
            }),
        ];
        let mut view = Self {
            folders: desk.read(cx).folders(cx),
            desk,
            book: Book::default(),
            on: Vec::new(),
            clashes: Vec::new(),
            last: None,
            editing: None,
            text,
            naming: false,
            name,
            sure: false,
            note: None,
            unread: false,
            saving: None,
            _subscriptions: subscriptions,
        };
        view.load(cx);
        view
    }

    /// Reads the files again: another project may be open, and they can be edited elsewhere.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.folders = self.desk.read(cx).folders(cx);
        self.editing = None;
        self.naming = false;
        self.sure = false;
        let (folders, waiting) = (self.folders.clone(), self.saving.take());
        let read = cx.background_executor().spawn(async move {
            if let Some(waiting) = waiting {
                waiting.await;
            }
            let shared = store::load(&folders.shared.join(FILE))?;
            let project = store::load(&folders.project.join(FILE))?;
            let last = store::load(&folders.shared.join(LAST))?.unwrap_or_default();
            std::io::Result::Ok((Book::open(shared.as_deref(), project.as_deref()), last))
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.unread = read.is_err();
                match read {
                    Ok((book, last)) => {
                        this.book = book;
                        let project = this.desk.read(cx).state.read(cx).directory.clone();
                        this.last = logic::last_used(&last, &project);
                    }
                    Err(error) => {
                        this.book = Book::starter();
                        this.note = Some(
                            format!("Your lines could not be read: {error}. These are the starters, and changes are not kept.")
                                .into(),
                        );
                    }
                }
                this.match_draft(cx);
            })
            .ok();
        })
        .detach();
    }

    fn match_draft(&mut self, cx: &mut Context<Self>) {
        self.on = self.book.on(&self.desk.read(cx).text(cx));
        self.clashes = logic::conflicts(&self.on);
        cx.notify();
    }

    /// Puts exactly these lines in the draft's block.
    fn put(&mut self, on: &[String], window: &mut Window, cx: &mut Context<Self>) {
        self.sure = false;
        let draft = self.desk.read(cx).text(cx);
        let next = self.book.put(&draft, on);
        if next != draft.as_ref() {
            self.desk.update(cx, |desk, cx| desk.set_text(next, window, cx));
        }
        self.match_draft(cx);
    }

    fn switch(&mut self, line: &str, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut lines = self.on.clone();
        lines.retain(|known| known != line);
        if on {
            lines.push(line.to_owned());
        }
        self.put(&lines, window, cx);
    }

    /// Writes the files that differ from what is on disk by this change.
    fn keep(&mut self, before: &Book, cx: &mut Context<Self>) {
        if self.unread {
            return;
        }
        let files: Vec<_> = [(Scope::Shared, &self.folders.shared), (Scope::Project, &self.folders.project)]
            .into_iter()
            .filter(|(scope, _)| before.to_file(*scope) != self.book.to_file(*scope))
            .map(|(scope, folder)| (folder.join(FILE), self.book.to_file(scope)))
            .collect();
        self.write(move || files.iter().try_for_each(|(path, text)| store::keep(path, text)), cx);
    }

    /// Runs one write after the other, so a quick second change cannot lose to the first.
    fn write(&mut self, job: impl FnOnce() -> std::io::Result<()> + Send + 'static, cx: &mut Context<Self>) {
        let waiting = self.saving.take();
        self.saving = Some(cx.spawn(async move |this, cx| {
            if let Some(waiting) = waiting {
                waiting.await;
            }
            let Err(error) = cx.background_executor().spawn(async move { job() }).await else { return };
            this.update(cx, |this, cx| {
                this.note = Some(format!("The change was not saved: {error}").into());
                cx.notify();
            })
            .ok();
        }));
    }

    fn use_set(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = self.book.sets.iter().find(|set| set.name == name) else { return };
        let lines = self.book.of_set(set);
        self.note = lines.is_empty().then(|| "None of the lines of this set exist any more.".into());
        self.put(&lines, window, cx);
        self.last_is(Some(name.to_owned()), cx);
    }

    fn last_is(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.last = name.clone();
        if self.unread {
            return;
        }
        let path = self.folders.shared.join(LAST);
        let project = self.desk.read(cx).state.read(cx).directory.clone();
        self.write(
            move || {
                let file = store::load(&path)?.unwrap_or_default();
                store::keep(&path, &logic::remember(&file, &project, name.as_deref()))
            },
            cx,
        );
    }

    fn save_set(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().split_whitespace().collect::<Vec<_>>().join(" ");
        let before = self.book.clone();
        match self.book.save_set(&name, &self.on.clone()) {
            Ok(scope) => {
                self.naming = false;
                self.note = (scope == Scope::Project)
                    .then(|| "The set is kept with this project, because it holds a line of the project.".into());
                self.name.update(cx, |name, cx| name.set_value("", window, cx));
                self.keep(&before, cx);
                self.last_is(Some(name), cx);
            }
            Err(why) => self.note = Some(why.into()),
        }
        cx.notify();
    }

    fn delete_set(&mut self, name: &str, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.sure, true) {
            return cx.notify();
        }
        self.sure = false;
        let before = self.book.clone();
        self.book.sets.retain(|set| set.name != name);
        self.keep(&before, cx);
        if self.last.as_deref() == Some(name) {
            self.last_is(None, cx);
        }
        cx.notify();
    }

    /// The set whose lines are exactly the ones switched on.
    fn current(&self) -> Option<SharedString> {
        if self.on.is_empty() {
            return None;
        }
        let set = self.book.sets.iter().find(|set| self.book.of_set(set) == self.on)?;
        Some(set.name.clone().into())
    }

    fn sets(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.current();
        let chips: Vec<_> = self
            .book
            .sets
            .iter()
            .enumerate()
            .map(|(ix, set)| {
                let name = SharedString::from(set.name.clone());
                let used = current.as_ref() == Some(&name);
                let last = self.last.as_deref() == Some(name.as_ref());
                let count = self.book.of_set(set).len();
                let tip = match (used, last) {
                    (true, _) => "Press to take these lines out of the draft".to_owned(),
                    (_, true) => format!("Last used in this project. Switches to these {count} lines"),
                    _ => format!("Switches to these {count} lines"),
                };
                Button::new(("line-set", ix))
                    .outline()
                    .small()
                    .max_w(px(220.))
                    .label(name.clone())
                    .selected(used)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if used {
                            return this.put(&[], window, cx);
                        }
                        this.use_set(&name, window, cx);
                    }))
            })
            .collect();
        let hint = match (&current, &self.last, self.on.len()) {
            (Some(_), ..) => None,
            (None, Some(last), 0) if self.book.sets.iter().any(|set| set.name == *last) => {
                Some(format!("Last used in this project: {last}."))
            }
            (None, _, 0) => Some("Press a set, or switch lines on one by one.".to_owned()),
            _ => None,
        };
        let savable = !self.on.is_empty() && current.is_none() && !self.naming;
        v_flex()
            .w_full()
            .gap_1()
            .child(
                kit::bar()
                    .pt_1()
                    .children(chips)
                    .when(savable, |bar| {
                        bar.child(
                            Button::new("save-set")
                                .ghost()
                                .small()
                                .icon(IconName::Plus)
                                .label("Save as a set")
                                .tooltip("Keep the lines that are on under a name")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.naming = true;
                                    this.note = None;
                                    this.name.update(cx, |name, cx| name.focus(window, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .when_some(current, |bar, name| {
                        bar.child(
                            Button::new("delete-set")
                                .ghost()
                                .small()
                                .label(if self.sure { "Really delete?" } else { "Delete set" })
                                .tooltip("The lines themselves stay in the list")
                                .on_click(cx.listener(move |this, _, _, cx| this.delete_set(&name, cx))),
                        )
                    }),
            )
            .children(hint.map(|hint| kit::small(hint, p)))
            .when(self.naming, |page| {
                page.child(
                    kit::bar()
                        .child(div().w(px(200.)).child(Input::new(&self.name).small().aria_label("Name of the set")))
                        .child(
                            Button::new("keep-set")
                                .primary()
                                .small()
                                .label("Save")
                                .on_click(cx.listener(|this, _, window, cx| this.save_set(window, cx))),
                        )
                        .child(Button::new("drop-set").ghost().small().label("Cancel").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.naming = false;
                                this.note = None;
                                cx.notify();
                            },
                        ))),
                )
                .child(kit::small("A set with a name you already use takes its place.", p))
            })
    }

    fn clash(&self, ix: usize, pair: &(String, String), p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let side = |id: &'static str, line: &str, cx: &mut Context<Self>| {
            let off = line.to_owned();
            h_flex()
                .w_full()
                .gap_2()
                .child(div().flex_1().min_w_0().text_sm().child(SharedString::from(line.to_owned())))
                .child(Button::new((id, ix)).outline().xsmall().label("Switch off").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.switch(&off, false, window, cx);
                    },
                )))
        };
        kit::card(p)
            .border_color(p.amber)
            .child(kit::small("These two ask for opposite things. Keep one.", p).text_color(p.amber))
            .child(side("clash-first", &pair.0, cx))
            .child(side("clash-second", &pair.1, cx))
            .into_any_element()
    }

    fn group(&self, when: When, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let adding = self.editing.as_ref().is_some_and(|editing| editing.old.is_none() && editing.from == when);
        let rows: Vec<_> = self
            .book
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.when == when)
            .map(|(ix, line)| {
                if self.editing.as_ref().is_some_and(|editing| editing.old.as_deref() == Some(&line.text)) {
                    return self.editor(p, cx);
                }
                self.row(ix, line, p, cx)
            })
            .collect();
        v_flex()
            .w_full()
            .min_w_0()
            .child(
                h_flex().child(kit::heading(when.title())).child(div().flex_1()).child(
                    Button::new(("add-standing-line", when as usize))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("Add a line of your own")
                        .on_click(cx.listener(move |this, _, window, cx| this.start(None, when, window, cx))),
                ),
            )
            .when(rows.is_empty() && !adding, |group| group.child(kit::small("No lines here.", p).text_color(p.faint)))
            .children(rows)
            .when(adding, |group| group.child(self.editor(p, cx)))
            .into_any_element()
    }

    fn row(&self, ix: usize, line: &Line, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let on = self.on.contains(&line.text);
        let text = SharedString::from(line.text.clone());
        let (switched, pressed, edited) = (text.clone(), text.clone(), line.clone());
        h_flex()
            .id(("standing-line", ix))
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .px_1()
            .py(px(3.))
            .rounded(px(6.))
            .hover(|row| row.bg(p.lifted))
            .child(
                div().flex_none().pt(px(1.)).child(
                    Switch::new(("line-on", ix)).small().checked(on).accessibility_label(text.clone()).on_click(
                        cx.listener(move |this, on: &bool, window, cx| this.switch(&switched, *on, window, cx)),
                    ),
                ),
            )
            .child(
                div()
                    .id(("line-text", ix))
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if on { p.text } else { p.muted })
                    .child(text)
                    .on_click(cx.listener(move |this, _, window, cx| this.switch(&pressed, !on, window, cx))),
            )
            .when(line.scope == Scope::Project, |row| row.child(kit::tag("Project", p.muted, p)))
            .child(
                Button::new(("line-more", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Ellipsis)
                    .tooltip("Edit, move or delete")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start(Some(edited.clone()), edited.when, window, cx);
                    })),
            )
            .into_any_element()
    }

    /// What the block costs in every message it goes with.
    fn total(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let block = self.book.put("", &self.on);
        let count = self.on.len();
        let text = match count {
            0 => "Nothing is switched on. Lines go to the end of the draft and leave your own words alone.".to_owned(),
            1 => format!("1 line at the end of the draft, {}.", Size::of(&block).label()),
            _ => format!("{count} lines at the end of the draft, under \"{HEADER}\" {}.", Size::of(&block).label()),
        };
        h_flex().w_full().flex_wrap().gap_2().child(kit::small(text, p).flex_1().min_w(px(180.))).child(
            Button::new("lines-off")
                .ghost()
                .xsmall()
                .label("Switch all off")
                .disabled(count == 0)
                .on_click(cx.listener(|this, _, window, cx| this.put(&[], window, cx))),
        )
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let clashes: Vec<_> = self.clashes.iter().enumerate().map(|(ix, pair)| self.clash(ix, pair, p, cx)).collect();
        kit::page("standing-lines")
            .child(self.sets(p, cx))
            .children(self.note.clone().map(|note| kit::small(note, p).text_color(p.amber)))
            .children(clashes)
            .children(When::ALL.map(|when| self.group(when, p, cx)))
            .child(self.total(p, cx))
    }
}
