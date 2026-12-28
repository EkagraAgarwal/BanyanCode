//! The project's own words. Those the draft uses light up, and are explained in it with one press.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::prompts::terms::{
    Edit, FILE, Guess, List, Names, SAMPLE, Term, explain, explained, guesses, pasted,
};
use banyan_client::prompts::{keep, load};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, Div, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, Group, Tool, kit};
use crate::state::Signal;
use crate::theme::Palette;

pub const TOOL: Option<Tool> = Some(Tool {
    id: "terms",
    name: "Word list",
    about: "Keeps what your project's own words mean, and explains them in the prompt.",
    group: Group::Add,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Typing pauses this long before the draft is looked through again.
const PAUSE: Duration = Duration::from_millis(300);
/// Rows drawn at once. A longer list is searched.
const ROWS: usize = 200;

/// A word being written or changed.
struct Form {
    /// The word it had, when it is in the list already.
    old: Option<String>,
    word: Entity<InputState>,
    also: Entity<InputState>,
    meaning: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

struct View {
    desk: Entity<Desk>,
    path: PathBuf,
    directory: String,
    list: List,
    /// The file could not be read, so nothing may be written over it.
    broken: Option<SharedString>,
    names: Arc<Names>,
    /// Words of the list in the draft, and whether it explains them already.
    used: Vec<(Term, bool)>,
    guesses: Vec<Guess>,
    /// Guesses the user waved away, until the app closes.
    skipped: HashSet<String>,
    search: Entity<InputState>,
    form: Option<Form>,
    note: Option<SharedString>,
    removed: Option<Term>,
    writes: usize,
    writing: Option<Task<()>>,
    looking: Option<Task<()>>,
    reading: Option<Task<()>>,
    naming: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search words"));
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| match event {
                DeskEvent::Draft => this.look_later(cx),
                DeskEvent::Session => {
                    this.read(cx);
                    this.look_later(cx);
                }
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe(&state, |this, _, signal, cx| {
                if matches!(signal, Signal::Connection) && this.names.is_empty() {
                    this.read_names(cx);
                }
            }),
            cx.subscribe(&search, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut view = Self {
            desk,
            path: PathBuf::new(),
            directory: String::new(),
            list: List::default(),
            broken: None,
            names: Arc::default(),
            used: Vec::new(),
            guesses: Vec::new(),
            skipped: HashSet::new(),
            search,
            form: None,
            note: None,
            removed: None,
            writes: 0,
            writing: None,
            looking: None,
            reading: None,
            naming: None,
            _subscriptions: subscriptions,
        };
        view.read(cx);
        view
    }

    /// Reads the open project's file, and its names when the project is another one.
    fn read(&mut self, cx: &mut Context<Self>) {
        let desk = self.desk.read(cx);
        let (path, directory) = (desk.folders(cx).project.join(FILE), desk.state.read(cx).directory.clone());
        let demo = desk.state.read(cx).demo.is_some();
        if path != self.path {
            (self.list, self.form, self.note, self.removed) = (List::default(), None, None, None);
            self.path = path.clone();
        }
        if directory != self.directory || self.names.is_empty() {
            self.directory = directory;
            self.names = Arc::default();
            self.read_names(cx);
        }
        let read = cx.background_executor().spawn(async move { open(&path, demo) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok(list) => (this.list, this.broken) = (list, None),
                    Err(error) => {
                        this.broken = Some(format!("The word list could not be read: {error}").into());
                    }
                }
                this.look(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// The names in the project's code tell which words are its own.
    fn read_names(&mut self, cx: &mut Context<Self>) {
        let state = self.desk.read(cx).state.read(cx);
        let (seed, api, dir) = (state.demo.clone(), state.api.clone(), self.directory.clone());
        self.naming = Some(cx.spawn(async move |this, cx| {
            let names = if let Some(seed) = seed {
                cx.background_executor().spawn(async move { Names::new(&seed.files, &seed.nodes) }).await
            } else {
                let Some(api) = api else { return };
                // Without a code graph the shape of a word still says something, so a failure is no news here.
                let files = api.graph_files(&dir).await.unwrap_or_default();
                let nodes = api.graph_nodes(&dir, usize::MAX).await.unwrap_or_default();
                cx.background_executor().spawn(async move { Names::new(&files, &nodes) }).await
            };
            this.update(cx, |this, cx| {
                this.names = Arc::new(names);
                this.look(cx);
            })
            .ok();
        }));
    }

    fn look_later(&mut self, cx: &mut Context<Self>) {
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| this.look(cx)).ok();
        }));
    }

    /// Looks through the draft for words of the list, and for words it lacks.
    fn look(&mut self, cx: &mut Context<Self>) {
        let (draft, list, names) = (self.desk.read(cx).text(cx), self.list.clone(), self.names.clone());
        let found = cx.background_executor().spawn(async move {
            let used: Vec<(Term, bool)> =
                list.used(&draft).into_iter().map(|term| (term.clone(), explained(&draft, term))).collect();
            (used, guesses(&draft, &list, &names))
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let (used, guesses) = found.await;
            this.update(cx, |this, cx| {
                (this.used, this.guesses) = (used, guesses);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Changes the list here at once, and in the file as that is by then.
    fn change(&mut self, edit: Edit, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.list.apply(edit.clone());
        self.note = Some(note.into());
        self.writes += 1;
        let (before, turn, path) = (self.writing.take(), self.writes, self.path.clone());
        let demo = self.desk.read(cx).state.read(cx).demo.is_some();
        self.writing = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let file = path.clone();
            let written = cx.background_executor().spawn(async move {
                let mut list = open(&file, demo)?;
                list.apply(edit);
                keep(&file, &list.text()).map(|()| list)
            });
            let written = written.await;
            this.update(cx, |this, cx| {
                match written {
                    Ok(list) if this.writes == turn && this.path == path => this.list = list,
                    Ok(_) => {}
                    Err(error) => {
                        this.note = Some(
                            format!(
                                "The change was not saved: {error}. Check that you may write to the project folder."
                            )
                            .into(),
                        );
                    }
                }
                this.look(cx);
                cx.notify();
            })
            .ok();
        }));
        self.look(cx);
        cx.notify();
    }

    fn edit(&mut self, term: Term, old: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let word = cx.new(|cx| {
            InputState::new(window, cx).placeholder("The word, such as berth").default_value(term.word.clone())
        });
        let also = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Other names, with commas").default_value(term.also.join(", "))
        });
        let meaning = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What it means here, and where it is in the code")
                .default_value(term.meaning.clone())
        });
        let mut subscriptions = vec![cx.subscribe(&meaning, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        for input in [&word, &also] {
            subscriptions.push(cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } if this.typed(cx).is_some() => this.save(cx),
                InputEvent::PressEnter { .. } => {
                    if let Some(form) = &this.form {
                        form.meaning.update(cx, |meaning, cx| meaning.focus(window, cx));
                    }
                }
                _ => {}
            }));
        }
        if term.word.is_empty() {
            word.update(cx, |word, cx| word.focus(window, cx));
        } else {
            meaning.update(cx, |meaning, cx| meaning.focus(window, cx));
        }
        self.form = Some(Form { old, word, also, meaning, _subscriptions: subscriptions });
        self.note = None;
        cx.notify();
    }

    /// The word in the form, once it has a name and a meaning.
    fn typed(&self, cx: &Context<Self>) -> Option<Term> {
        let form = self.form.as_ref()?;
        let term = Term::new(&form.word.read(cx).value(), &form.also.read(cx).value(), &form.meaning.read(cx).value());
        (!term.word.is_empty() && !term.meaning.is_empty()).then_some(term)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(term) = self.typed(cx) else { return };
        let Some(form) = self.form.take() else { return };
        self.removed = None;
        let note = format!("Saved {}.", term.word);
        self.change(Edit::Put { old: form.old, term }, note, cx);
    }

    fn remove(&mut self, term: Term, cx: &mut Context<Self>) {
        let (word, note) = (term.word.clone(), format!("Removed {}.", term.word));
        self.removed = Some(term);
        self.change(Edit::Remove(word), note, cx);
    }

    fn explain(&mut self, words: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let terms: Vec<&Term> = self
            .used
            .iter()
            .filter(|(term, done)| !done && words.as_ref().is_none_or(|word| *word == term.word))
            .map(|(term, _)| term)
            .collect();
        let draft = self.desk.read(cx).text(cx);
        let text = explain(&draft, &terms);
        let said = match terms[..] {
            [] => return,
            [one] => format!("Explained {} in the prompt.", one.word),
            _ => format!("Explained {} words in the prompt.", terms.len()),
        };
        self.desk.update(cx, |desk, cx| {
            desk.set_text(text, window, cx);
            desk.say(said, cx);
        });
        self.look(cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.list.text()));
        self.note = Some(
            format!("Copied {}. Paste them into another project's word list.", count(self.list.terms.len())).into(),
        );
        self.removed = None;
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        self.removed = None;
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        let (terms, unread) = pasted(&text);
        if terms.is_empty() {
            self.note = Some(
                "The clipboard has no words. Copy lines such as \u{201c}berth: a mooring spot\u{201d} first.".into(),
            );
            return cx.notify();
        }
        let known = terms.iter().filter(|term| self.list.get(&term.word).is_some()).count();
        let mut note = format!("Added {}.", count(terms.len() - known));
        if known > 0 {
            note.push_str(&format!(" {} in the list already and stayed the same.", were(known)));
        }
        if unread > 0 {
            note.push_str(&format!(
                " Left out {} with no meaning.",
                if unread == 1 { "1 line".into() } else { format!("{unread} lines") }
            ));
        }
        self.change(Edit::Merge(terms), note, cx);
    }

    fn in_draft(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.used.is_empty() {
            return None;
        }
        let missing = self.used.iter().filter(|(_, done)| !done).count();
        let rows: Vec<_> = self
            .used
            .iter()
            .enumerate()
            .map(|(ix, (term, done))| {
                let word = term.word.clone();
                kit::card(p)
                    .when(!done, |card| card.border_color(p.accent))
                    .child(kit::bar().gap_y_1().child(name(term, p).flex_1().min_w(px(110.))).child(if *done {
                        kit::tag("In the prompt", p.muted, p).into_any_element()
                    } else {
                        Button::new(("explain-word", ix))
                            .xsmall()
                            .label("Explain in the prompt")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.explain(Some(word.clone()), window, cx);
                            }))
                            .into_any_element()
                    }))
                    .child(kit::hint(term.meaning.clone(), p))
            })
            .collect();
        Some(
            v_flex()
                .gap_2()
                .child(kit::bar().child(kit::heading("In your prompt").flex_1().min_w(px(110.))).when(
                    missing > 1,
                    |bar| {
                        bar.child(
                            Button::new("explain-all")
                                .primary()
                                .xsmall()
                                .label(format!("Explain all {missing}"))
                                .tooltip("Add a short list of these words to the end of the prompt")
                                .on_click(cx.listener(|this, _, window, cx| this.explain(None, window, cx))),
                        )
                    },
                ))
                .children(rows)
                .into_any_element(),
        )
    }

    fn lacking(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open: Vec<&Guess> = self.guesses.iter().filter(|guess| !self.skipped.contains(&guess.word)).collect();
        if open.is_empty() {
            return None;
        }
        let rows: Vec<_> = open
            .into_iter()
            .enumerate()
            .map(|(ix, guess)| {
                let (add, skip) = (guess.clone(), guess.word.clone());
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(kit::name(guess.word.clone()).flex_none().max_w_full())
                            .child(div().min_w_0().truncate().text_xs().text_color(p.muted).child(guess.why.clone())),
                    )
                    .child(Button::new(("add-guess", ix)).xsmall().label("Add").on_click(cx.listener(
                        move |this, _, window, cx| {
                            let term = Term { word: add.word.clone(), also: Vec::new(), meaning: add.start.clone() };
                            this.edit(term, None, window, cx);
                        },
                    )))
                    .child(
                        Button::new(("skip-guess", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("Do not suggest this word again until the app restarts")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.skipped.insert(skip.clone());
                                cx.notify();
                            })),
                    )
            })
            .collect();
        Some(v_flex().gap_1().child(kit::heading("Words you may want to explain")).children(rows).into_any_element())
    }

    fn all(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.search.read(cx).value();
        let shown = self.list.search(&query);
        let title = match query.trim() {
            "" => format!("All {}. Press one to change it.", count(shown.len())),
            _ => format!("{} of {} match", shown.len(), count(self.list.terms.len())),
        };
        let more = shown.len().saturating_sub(ROWS);
        let mut parts = vec![kit::small(title, p).pt_1().into_any_element()];
        parts.extend(shown.into_iter().take(ROWS).enumerate().map(|(ix, term)| {
            let (change, remove) = (term.clone(), term.clone());
            kit::row(("word", ix), false, p)
                .items_start()
                .aria_label(term.word.clone())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(name(term, p))
                        .child(div().line_clamp(2).text_sm().text_color(p.muted).child(term.meaning.clone())),
                )
                .child(
                    Button::new(("remove-word", ix))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Remove this word")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove(remove.clone(), cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.edit(change.clone(), Some(change.word.clone()), window, cx);
                }))
                .into_any_element()
        }));
        if more > 0 {
            parts.push(kit::small(format!("{} more. Search to find them.", count(more)), p).into_any_element());
        }
        parts
    }

    fn form(&self, form: &Form, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let typed = self.typed(cx);
        let word = Term::new(&form.word.read(cx).value(), "", "").word;
        let clash = self
            .list
            .get(&word)
            .filter(|known| form.old.as_ref().is_none_or(|old| old.to_lowercase() != known.word.to_lowercase()));
        let clash = clash.map(|known| {
            format!("{} is in the list already. Saving replaces its meaning: {}", known.word, known.meaning)
        });
        kit::page("word-form")
            .child(kit::heading(if form.old.is_some() { "Change a word" } else { "Add a word" }))
            .child(
                kit::bar()
                    .child(div().flex_1().min_w(px(150.)).child(Input::new(&form.word).small().aria_label("Word")))
                    .child(
                        div().flex_1().min_w(px(150.)).child(Input::new(&form.also).small().aria_label("Other names")),
                    ),
            )
            .child(div().flex_none().h(px(76.)).child(Textarea::new(&form.meaning).h_full().aria_label("Meaning")))
            .children(clash.map(|text| kit::small(text, p)))
            .child(
                kit::bar()
                    .child(
                        Button::new("save-word")
                            .primary()
                            .small()
                            .label("Save")
                            .disabled(typed.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(Button::new("cancel-word").ghost().small().label("Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.form = None;
                            cx.notify();
                        },
                    ))),
            )
            .children(typed.map(|term| {
                v_flex().gap_1().child(kit::small("In a prompt it reads", p)).child(kit::quote(
                    term.explanation(),
                    p,
                    cx,
                ))
            }))
            .into_any_element()
    }
}

/// Reads the list. The demo starts with a few words of its own.
fn open(path: &std::path::Path, demo: bool) -> std::io::Result<List> {
    let text = load(path)?.unwrap_or_else(|| if demo { SAMPLE.to_owned() } else { String::new() });
    Ok(List::parse(&text))
}

fn count(words: usize) -> String {
    if words == 1 { "1 word".into() } else { format!("{words} words") }
}

fn were(words: usize) -> String {
    if words == 1 { "1 was".into() } else { format!("{words} were") }
}

/// The word and its other names on one line.
fn name(term: &Term, p: Palette) -> Div {
    h_flex()
        .min_w_0()
        .gap_2()
        .child(div().flex_none().max_w_full().truncate().text_sm().font_medium().child(term.word.clone()))
        .when(!term.also.is_empty(), |row| {
            let also = format!("also {}", term.also.join(", "));
            row.child(div().min_w_0().truncate().text_xs().text_color(p.faint).child(also))
        })
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if let Some(reason) = &self.broken {
            return kit::fixed()
                .child(kit::empty(format!("{reason}. Close other programs that use it, then try again."), p))
                .child(
                    h_flex().justify_center().pb_3().child(
                        Button::new("read-words")
                            .small()
                            .label("Try again")
                            .on_click(cx.listener(|this, _, _, cx| this.read(cx))),
                    ),
                )
                .into_any_element();
        }
        if let Some(form) = &self.form {
            return self.form(form, p, cx);
        }
        let none = self.list.terms.is_empty();
        let searching = !self.search.read(cx).value().trim().is_empty();
        let bar = kit::bar()
            .child(
                div().flex_1().min_w(px(120.)).child(Input::new(&self.search).small().cleanable(true).disabled(none)),
            )
            .child(Button::new("add-word").small().icon(IconName::Plus).label("Add a word").on_click(cx.listener(
                |this, _, window, cx| {
                    // What was searched for and not found is most likely the word to add.
                    let word = this.search.read(cx).value().trim().to_owned();
                    let word = if this.list.search(&word).is_empty() { word } else { String::new() };
                    this.edit(Term { word, ..Term::default() }, None, window, cx);
                },
            )))
            .child(
                Button::new("paste-words")
                    .ghost()
                    .small()
                    .label("Paste")
                    .tooltip("Add words from the clipboard, one on each line")
                    .on_click(cx.listener(|this, _, _, cx| this.paste(cx))),
            )
            .child(
                Button::new("copy-words")
                    .ghost()
                    .small()
                    .label("Copy all")
                    .disabled(none)
                    .tooltip("Copy the whole list as Markdown")
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            );
        let note = self.note.clone().map(|note| {
            kit::bar().child(div().min_w_0().text_xs().text_color(p.muted).child(note)).children(
                self.removed.clone().map(|term| {
                    Button::new("undo-remove").xsmall().label("Undo").on_click(cx.listener(move |this, _, _, cx| {
                        this.removed = None;
                        let note = format!("{} is back.", term.word);
                        this.change(Edit::Put { old: None, term: term.clone() }, note, cx);
                    }))
                }),
            )
        });
        let mut page = v_flex().id("word-list").flex_1().min_h_0().overflow_y_scroll().gap_2();
        if !searching {
            page = page.children(self.in_draft(p, cx)).children(self.lacking(p, cx));
        }
        page = if none {
            page.child(kit::empty(
                "No words yet. Add names that only your project uses, such as a product term or a short form, so an agent does not have to guess.",
                p,
            ))
        } else {
            page.children(self.all(p, cx))
        };
        kit::fixed().child(bar).children(note).child(page).into_any_element()
    }
}
