//! Merge conflicts, with both sides explained by the commits they come from. Every choice lives in
//! memory until the person writes the file.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use banyan_client::git::Git;
use banyan_client::read::conflicts::lines::{Row, RowKind};
use banyan_client::read::conflicts::{self as logic, Block, Choice, Conflict, Place, Reading, Side, Unmerged, Where};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, Hsla, ListAlignment, ListHorizontalSizingBehavior, ListState,
    SharedString, Subscription, UniformListScrollHandle, Window, canvas, div, list, px, uniform_list,
};

use super::Tool;
use crate::state::now;
use crate::theme::Palette;
use crate::views::desk::data::DeskEvent;
use crate::views::desk::parts::{self, Colours};
use crate::views::desk::{Desk, parts::plural};

pub const TOOL: Tool = Tool {
    id: "conflicts",
    name: "Conflicts",
    line: "Explains each merge conflict by who changed what and why, and lets you pick a side before anything is written.",
    open,
};

fn open(desk: Entity<Desk>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Conflicts::new(desk, cx)).into()
}

const ROW: f32 = 26.0;
/// Files shown before their list scrolls.
const FILES: usize = 5;
/// From this width the two sides stand next to each other.
const BESIDE: f32 = 900.0;
/// Below this width the rows drop what can be read elsewhere.
const NARROW: f32 = 520.0;
/// Longer sides are cut until the person asks for all of them.
const LONG: usize = 60;
/// Lines of the file shown around a decided conflict.
const AROUND: usize = 2;

type Key = (PathBuf, String);

#[derive(Clone)]
enum Entry {
    Read(Arc<Reading>),
    /// Deleted on disk, not yet in git.
    Gone,
    Failed(SharedString),
}

/// One line of the file as it would be written.
struct Line {
    text: String,
    from: Where,
    conflict: Option<usize>,
}

/// What a write replaced, so it can be taken back.
struct Written {
    before: Option<String>,
    after: Option<String>,
}

struct Note {
    text: SharedString,
    failed: bool,
}

struct Conflicts {
    desk: Entity<Desk>,
    places: Option<Result<Arc<Vec<Place>>, SharedString>>,
    root: Option<PathBuf>,
    path: Option<String>,
    entries: HashMap<Key, Entry>,
    /// Choices for a file, with the text they were made on.
    choices: HashMap<Key, (String, Vec<Choice>)>,
    /// How many conflicts of a file were written to disk here.
    settled: HashMap<Key, usize>,
    written: HashMap<Key, Written>,
    colours: Option<(Key, Palette, Arc<Reading>, Arc<[Colours; 3]>)>,
    colouring: bool,
    /// The open file with the choices so far. Nothing when it would be deleted.
    result: Option<Arc<Vec<Line>>>,
    whole: bool,
    long: HashSet<usize>,
    busy: bool,
    note: Option<Note>,
    width: f32,
    cards: ListState,
    scroll: UniformListScrollHandle,
    /// Counts looks at the repository, so a slow answer for an earlier one is dropped.
    generation: u64,
    _subscription: Subscription,
}

impl Conflicts {
    fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&desk, |this, _, event, cx| match event {
            DeskEvent::Changes => this.look(cx),
            DeskEvent::File => {
                let shared = this.desk.read(cx).file.clone();
                if let Some(path) = shared.filter(|path| this.files().iter().any(|file| file.path == *path)) {
                    this.show(path, cx);
                }
            }
        });
        let mut this = Self {
            desk,
            places: None,
            root: None,
            path: None,
            entries: HashMap::new(),
            choices: HashMap::new(),
            settled: HashMap::new(),
            written: HashMap::new(),
            colours: None,
            colouring: false,
            result: None,
            whole: false,
            long: HashSet::new(),
            busy: false,
            note: None,
            width: 0.0,
            cards: ListState::new(0, ListAlignment::Top, px(400.)),
            scroll: UniformListScrollHandle::new(),
            generation: 0,
            _subscription: subscription,
        };
        this.look(cx);
        this
    }

    fn place(&self) -> Option<&Place> {
        let places = self.places.as_ref()?.as_ref().ok()?;
        places.iter().find(|place| Some(&place.git.root) == self.root.as_ref()).or(places.first())
    }

    fn files(&self) -> &[Unmerged] {
        self.place().map_or(&[], |place| &place.files)
    }

    fn key(&self) -> Option<Key> {
        Some((self.place()?.git.root.clone(), self.path.clone()?))
    }

    fn entry(&self) -> Option<&Entry> {
        self.entries.get(&self.key()?)
    }

    fn reading(&self) -> Option<Arc<Reading>> {
        match self.entry()? {
            Entry::Read(reading) => Some(reading.clone()),
            _ => None,
        }
    }

    fn chosen(&self, key: &Key) -> &[Choice] {
        self.choices.get(key).map_or(&[], |(_, choices)| choices)
    }

    /// Looks for worktrees with conflicts, then reads their files one after another, the open one first.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let Some(git) = self.desk.read(cx).git.clone() else {
            self.places = None;
            return cx.notify();
        };
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { logic::find(&git) }).await;
            let mut unread: HashSet<Key> = HashSet::new();
            let begun = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return false;
                }
                let places = found.map(Arc::new).map_err(SharedString::from);
                for place in places.iter().flat_map(|places| places.iter()) {
                    unread.extend(place.files.iter().map(|file| (place.git.root.clone(), file.path.clone())));
                }
                this.entries.retain(|key, _| unread.contains(key));
                this.choices.retain(|key, _| unread.contains(key));
                this.places = Some(places);
                this.root = this.place().map(|place| place.git.root.clone());
                if !this.files().iter().any(|file| Some(&file.path) == this.path.as_ref()) {
                    this.path = this.files().first().map(|file| file.path.clone());
                    this.whole = false;
                    this.long.clear();
                }
                this.refresh();
                cx.notify();
                true
            });
            if !begun.unwrap_or(false) {
                return;
            }
            while let Ok(Some((place, file))) = this.update(cx, |this, _| this.next(&unread)) {
                let key = (place.git.root.clone(), file.path.clone());
                unread.remove(&key);
                let entry = cx.background_executor().spawn(async move { read(&place, &file) }).await;
                let going = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return false;
                    }
                    this.install(key, entry, cx);
                    true
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The next file to read: the open one, then the others of its worktree, then the rest.
    fn next(&self, unread: &HashSet<Key>) -> Option<(Place, Unmerged)> {
        let places = self.places.as_ref()?.as_ref().ok()?;
        let all = places.iter().flat_map(|place| place.files.iter().map(move |file| (place, file)));
        let waiting = all.filter(|(place, file)| unread.contains(&(place.git.root.clone(), file.path.clone())));
        let (place, file) = waiting.min_by_key(|(place, file)| {
            let here = Some(&place.git.root) == self.root.as_ref();
            (!here, !(here && Some(&file.path) == self.path.as_ref()))
        })?;
        Some((place.clone(), file.clone()))
    }

    fn install(&mut self, key: Key, entry: Entry, cx: &mut Context<Self>) {
        let same = match (self.entries.get(&key), &entry) {
            (Some(Entry::Read(old)), Entry::Read(new)) => old == new,
            _ => false,
        };
        if same {
            return;
        }
        // Choices belong to the text they were made on.
        let text = if let Entry::Read(reading) = &entry { Some(reading.text()) } else { None };
        if self.choices.get(&key).is_some_and(|(made_on, _)| Some(made_on) != text.as_ref()) {
            self.choices.remove(&key);
        }
        self.entries.insert(key.clone(), entry);
        if self.key().as_ref() == Some(&key) {
            self.refresh();
        }
        cx.notify();
    }

    /// Works the result out again, and tells the list how many cards there are.
    fn refresh(&mut self) {
        let Some((key, reading)) = self.key().zip(self.reading()) else {
            self.result = None;
            self.cards.reset(0);
            return;
        };
        self.work_out(&key, &reading);
        self.cards.reset(reading.conflicts.len());
    }

    fn work_out(&mut self, key: &Key, reading: &Reading) {
        self.result = reading.result(self.chosen(key)).map(|pieces| {
            let line = |piece: logic::Piece| Line {
                text: logic::marks::bare(piece.text).to_owned(),
                from: piece.from,
                conflict: piece.conflict,
            };
            Arc::new(pieces.into_iter().map(line).collect())
        });
    }

    fn show(&mut self, path: String, cx: &mut Context<Self>) {
        if self.path.as_ref() == Some(&path) {
            return;
        }
        self.path = Some(path);
        self.long.clear();
        self.note = None;
        self.refresh();
        cx.notify();
    }

    fn pick_file(&mut self, path: String, cx: &mut Context<Self>) {
        // In another worktree the same path holds other text, so the other tools are left where they are.
        let shared = self.desk.read(cx).git.as_ref().map(|git| git.root.clone()) == self.root;
        self.show(path.clone(), cx);
        if shared {
            self.desk.update(cx, |desk, cx| desk.open(path, None, cx));
        }
    }

    fn pick_place(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.root = Some(root);
        self.path = None;
        if let Some(path) = self.files().first().map(|file| file.path.clone()) {
            self.show(path, cx);
        }
        self.refresh();
        cx.notify();
    }

    fn choose(&mut self, ix: usize, choice: Choice, cx: &mut Context<Self>) {
        let Some((key, reading)) = self.key().zip(self.reading()) else { return };
        let (_, choices) = self
            .choices
            .entry(key.clone())
            .or_insert_with(|| (reading.text(), vec![Choice::Leave; reading.conflicts.len()]));
        let Some(slot) = choices.get_mut(ix) else { return };
        *slot = choice;
        self.note = None;
        self.work_out(&key, &reading);
        // Only this card changes its height.
        self.cards.remeasure_items(ix..ix + 1);
        cx.notify();
    }

    /// Decided and all conflicts of the worktree, the ones already written included.
    fn progress(&self) -> (usize, usize) {
        let Some(place) = self.place() else { return (0, 0) };
        let mut sum = (0, 0);
        // Files that git took are gone from the list but were decided here all the same.
        let settled: usize =
            self.settled.iter().filter(|((root, _), _)| *root == place.git.root).map(|(_, count)| count).sum();
        sum = (sum.0 + settled, sum.1 + settled);
        for file in &place.files {
            let key = (place.git.root.clone(), file.path.clone());
            if let Some(Entry::Read(reading)) = self.entries.get(&key) {
                sum = (sum.0 + reading.decided(self.chosen(&key)), sum.1 + reading.conflicts.len());
            }
        }
        sum
    }

    /// Runs one change to the disk or to git, then reads the file again.
    fn act(
        &mut self,
        work: impl FnOnce(&Place, &Unmerged) -> Result<(), String> + Send + 'static,
        done: impl FnOnce(&mut Self, &Key, &Entry) -> Option<SharedString> + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((key, place)) = self.key().zip(self.place().cloned()) else { return };
        let Some(file) = place.files.iter().find(|file| file.path == key.1).cloned() else { return };
        if self.busy {
            return;
        }
        self.busy = true;
        self.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (outcome, entry) =
                cx.background_executor().spawn(async move { (work(&place, &file), read(&place, &file)) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                let worked = outcome.is_ok();
                this.note = match outcome {
                    Ok(()) => done(this, &key, &entry).map(|text| Note { text, failed: false }),
                    Err(error) => Some(Note { text: error.into(), failed: true }),
                };
                this.install(key, entry, cx);
                if worked {
                    this.look(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let Some((key, reading)) = self.key().zip(self.reading()) else { return };
        let (before, after) = (reading.text(), reading.result_text(self.chosen(&key)));
        let decided = reading.decided(self.chosen(&key));
        let kept = (Some(before.clone()), after.clone());
        self.act(
            move |place, file| logic::replace(&place.git, &file.path, Some(&before), after.as_deref()),
            move |this, key, entry| {
                *this.settled.entry(key.clone()).or_default() += decided;
                this.written.insert(key.clone(), Written { before: kept.0, after: kept.1 });
                let left = if let Entry::Read(reading) = entry { reading.conflicts.len() } else { 0 };
                let name = file_name(&key.1);
                Some(
                    match (entry, left) {
                        (Entry::Gone, _) => format!("Deleted {name}. Mark it as resolved when it should stay deleted."),
                        (_, 0) => format!("Wrote {name}. Mark it as resolved when it reads right."),
                        _ => format!("Wrote {name}. {} still to decide.", plural(left, "conflict")),
                    }
                    .into(),
                )
            },
            cx,
        );
    }

    fn take_back(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key() else { return };
        let Some(Written { before, after }) = self.written.get(&key) else { return };
        let (before, after) = (before.clone(), after.clone());
        self.act(
            move |place, file| logic::replace(&place.git, &file.path, after.as_deref(), before.as_deref()),
            |this, key, _| {
                this.written.remove(key);
                this.settled.remove(key);
                Some(format!("{} is back as it was before writing.", file_name(&key.1)).into())
            },
            cx,
        );
    }

    fn resolve(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key() else { return };
        let read = self.reading().map(|reading| reading.text());
        let decided = self.reading().map_or(0, |reading| reading.decided(self.chosen(&key)));
        self.act(
            move |place, file| logic::resolve(place, file, read.as_deref()),
            move |this, key, _| {
                *this.settled.entry(key.clone()).or_default() += decided;
                this.written.remove(key);
                Some(format!("Git has {} as resolved.", file_name(&key.1)).into())
            },
            cx,
        );
    }

    /// Syntax colours for the open file, worked out again when the file or the palette changes.
    fn colour(&mut self, p: Palette, cx: &mut Context<Self>) {
        let Some((key, reading)) = self.key().zip(self.reading()) else { return };
        let fits = |known: &(Key, Palette, Arc<Reading>, Arc<[Colours; 3]>)| {
            known.0 == key && known.1 == p && Arc::ptr_eq(&known.2, &reading)
        };
        if self.colouring || self.colours.as_ref().is_some_and(fits) {
            return;
        }
        self.colouring = true;
        cx.spawn(async move |this, cx| {
            let texts = reading.clone();
            let work = async move {
                [&texts.base, &texts.ours, &texts.theirs].map(|text| parts::colours(text, &texts.path, p))
            };
            let colours = cx.background_executor().spawn(work).await;
            this.update(cx, |this, cx| {
                this.colouring = false;
                this.colours = Some((key, p, reading, Arc::new(colours)));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn painter(&self, p: Palette) -> Painter {
        let key = self.key();
        let colours = self.colours.as_ref().filter(|known| Some(&known.0) == key.as_ref() && known.1 == p);
        let fresh = colours.filter(|known| self.reading().is_some_and(|reading| Arc::ptr_eq(&reading, &known.2)));
        Painter { p, colours: fresh.map(|known| known.3.clone()) }
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(place) = self.place() else { return div() };
        let folder = file_name(&place.git.root.display().to_string());
        let (decided, all) = self.progress();
        let places = self.places.as_ref().and_then(|places| places.as_ref().ok()).filter(|places| places.len() > 1);
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .children(places.map(|places| {
                h_flex().flex_wrap().gap_1().px_3().pt_1().children(places.iter().map(|other| {
                    let root = other.git.root.clone();
                    let name = file_name(&root.display().to_string());
                    Button::new(SharedString::from(format!("place-{}", root.display())))
                        .ghost()
                        .xsmall()
                        .label(name)
                        .tooltip(other.headline.clone())
                        .selected(other.git.root == place.git.root)
                        .on_click(cx.listener(move |this, _, _, cx| this.pick_place(root.clone(), cx)))
                }))
            }))
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .text_sm()
                    .child(div().min_w_0().truncate().child(SharedString::from(place.headline.clone())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(p.faint)
                            .when(self.width >= NARROW, |label| label.child(format!("in the worktree {folder}"))),
                    )
                    .when(all > 0, |row| {
                        let tone = if decided == all { p.leaf } else { p.muted };
                        let text = format!("{decided} of {all} decided");
                        row.child(div().flex_none().text_xs().text_color(tone).child(text))
                    }),
            )
    }

    fn file_list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = self.files().len();
        div().flex_none().border_b_1().border_color(p.line).h(px(ROW * count.min(FILES) as f32 + 1.)).child(
            uniform_list(
                "conflict-files",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range.filter_map(|ix| Some(this.file_row(ix, this.files().get(ix)?, p, cx))).collect::<Vec<_>>()
                }),
            )
            .size_full(),
        )
    }

    fn file_row(&self, ix: usize, file: &Unmerged, p: Palette, cx: &Context<Self>) -> AnyElement {
        let key = (self.root.clone().unwrap_or_default(), file.path.clone());
        let (state, tone) = match self.entries.get(&key) {
            None => ("Reading".to_owned(), p.faint),
            Some(Entry::Gone) => ("Deleted".to_owned(), p.leaf),
            Some(Entry::Failed(_)) => ("Needs a terminal".to_owned(), p.amber),
            Some(Entry::Read(reading)) if reading.conflicts.is_empty() && reading.is_clean() => {
                ("Not marked as resolved".to_owned(), p.leaf)
            }
            Some(Entry::Read(reading)) if reading.conflicts.is_empty() => ("Markers left".to_owned(), p.amber),
            Some(Entry::Read(reading)) => {
                let decided = reading.decided(self.chosen(&key));
                let tone = if decided == reading.conflicts.len() { p.leaf } else { p.amber };
                (format!("{decided} of {}", reading.conflicts.len()), tone)
            }
        };
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let active = Some(&file.path) == self.path.as_ref();
        let path = file.path.clone();
        h_flex()
            .id(("conflict-file", ix))
            .role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(format!("{}, {state}", file.path)))
            .h(px(ROW))
            .w_full()
            .gap_2()
            .px_3()
            .text_sm()
            .cursor_pointer()
            .when(active, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_file(path.clone(), cx)))
            .child(div().min_w_0().truncate().child(SharedString::from(name.to_owned())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.faint)
                    .child(SharedString::from(folder.to_owned())),
            )
            .child(div().flex_none().text_xs().text_color(tone).child(state))
            .into_any_element()
    }

    fn body(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.entry() else {
            return parts::message("Reading the conflicts", "Git is looking up who changed these lines.", p);
        };
        let reading = match entry {
            Entry::Read(reading) => reading.clone(),
            Entry::Gone => {
                let detail = "The file is gone on disk. Mark it as resolved to tell git that it stays deleted.";
                return parts::message("This file is deleted", detail, p);
            }
            Entry::Failed(why) => return parts::message("This one needs a terminal", why.clone(), p),
        };
        if self.whole || reading.conflicts.is_empty() {
            return self.result_pane(&reading, p, cx);
        }
        list(
            self.cards.clone(),
            cx.processor(move |this, ix: usize, _, cx| match reading.conflicts.get(ix) {
                Some(conflict) => this.card(ix, conflict, &reading, p, cx),
                None => div().into_any_element(),
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// The whole file with the choices so far.
    fn result_pane(&self, reading: &Reading, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(lines) = self.result.clone() else {
            let detail = "With this choice the file is deleted when you write it.";
            return parts::message("No file is left", detail, p);
        };
        let painter = self.painter(p);
        let widest = lines.iter().enumerate().max_by_key(|(_, line)| line.text.len()).map(|(ix, _)| ix);
        let count = lines.len();
        let label = if !reading.stray.is_empty() {
            Some(format!(
                "Line {} still looks like a conflict marker. Take it out in an editor, then read the repository again.",
                reading.stray[0] + 1
            ))
        } else if reading.conflicts.is_empty() {
            Some("No conflict markers are left. This is the file as it is on disk.".to_owned())
        } else {
            None
        };
        let rows = move |range: std::ops::Range<usize>, _: &mut Window, cx: &mut App| {
            range
                .filter_map(|ix| Some(painter.result_row(ix, lines.get(ix)?, cx).into_any_element()))
                .collect::<Vec<_>>()
        };
        v_flex()
            .size_full()
            .children(label.map(|label| {
                div().flex_none().px_3().py_1p5().text_xs().text_color(p.muted).whitespace_normal().child(label)
            }))
            .child(
                parts::code_font(cx).flex_1().min_h_0().w_full().child(
                    uniform_list("conflict-result", count, rows)
                        .with_width_from_item(widest)
                        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                        .track_scroll(&self.scroll)
                        .size_full(),
                ),
            )
            .into_any_element()
    }

    fn card(
        &self,
        ix: usize,
        conflict: &Conflict,
        reading: &Reading,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(place) = self.place() else { return div().into_any_element() };
        let count = reading.conflicts.len();
        let painter = self.painter(p);
        let beside = self.width >= BESIDE;
        let place_text = if conflict.whole {
            "The whole file".to_owned()
        } else {
            format!("Conflict {} of {count}, line {}", ix + 1, conflict.place.start + 1)
        };
        let base = conflict.base.as_ref().map_or(0, |base| base.start);
        let sides = [(&place.ours, &conflict.ours, true), (&place.theirs, &conflict.theirs, false)];
        let sides = sides.map(|(side, block, ours)| {
            div()
                .min_w_0()
                .border_t_1()
                .border_color(p.line)
                .when(beside, |half| half.w_1_2())
                .when(beside && !ours, |half| half.border_l_1())
                .child(self.side(ix, conflict, side, block, base, ours, &painter, cx))
        });
        div()
            .px_3()
            .pt_3()
            .when(ix + 1 == count, |card| card.pb_3())
            .child(
                v_flex()
                    .w_full()
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(6.))
                    .overflow_hidden()
                    .child(
                        v_flex().px_3().py_2().child(div().text_xs().text_color(p.faint).child(place_text)).child(
                            div().text_sm().whitespace_normal().child(SharedString::from(conflict.kind.clone())),
                        ),
                    )
                    .child(div().flex().when(!beside, |sides| sides.flex_col()).w_full().children(sides))
                    .child(self.choices_bar(ix, conflict, place, p, cx))
                    .children(self.outcome(ix, conflict, &painter, cx)),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments, reason = "everything here is needed to draw one side")]
    fn side(
        &self,
        ix: usize,
        conflict: &Conflict,
        side: &Side,
        block: &Block,
        base: usize,
        ours: bool,
        painter: &Painter,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = painter.p;
        let at = now();
        let first = block.origins.first().map(|origin| origin.words(at));
        let more = block.origins.len().saturating_sub(1);
        let heading = h_flex()
            .items_start()
            .flex_wrap()
            .gap_x_1p5()
            .px_3()
            .pt_2()
            .text_sm()
            .child(div().flex_none().text_color(painter.side(ours)).child(SharedString::from(side.title.clone())))
            .child(div().min_w_0().whitespace_normal().text_color(p.muted).child(match first {
                Some(first) => SharedString::from(first),
                None => "Git does not say which commit this comes from.".into(),
            }));
        let earlier = block.origins.iter().skip(1).take(2).map(|origin| {
            div().px_3().text_xs().text_color(p.faint).whitespace_normal().child(format!("also {}", origin.words(at)))
        });
        let gone = conflict.whole && block.lines.is_empty();
        let unknown = block.rows.is_empty() && !block.lines.is_empty();
        let plain: Vec<Row> = if unknown {
            let lines = block.lines.iter().enumerate();
            let row = |(new, text): (usize, &String)| Row {
                kind: RowKind::Same,
                text: logic::marks::bare(text).to_owned(),
                marks: Vec::new(),
                old: None,
                new: Some(new),
            };
            lines.map(row).collect()
        } else {
            Vec::new()
        };
        let rows = if unknown { &plain } else { &block.rows };
        let key = ix * 2 + usize::from(ours);
        let limit = if self.long.contains(&key) { usize::MAX } else { LONG };
        let hidden = rows.len().saturating_sub(limit);
        v_flex()
            .w_full()
            .child(heading)
            .children(earlier)
            .when(more > 2, |side| {
                side.child(div().px_3().text_xs().text_color(p.faint).child(format!("and {} earlier", more - 2)))
            })
            .when(gone, |side| {
                side.child(div().px_3().py_2().text_sm().text_color(p.coral).child("The file does not exist here."))
            })
            .when(!gone && rows.is_empty(), |side| {
                side.child(div().px_3().py_2().text_sm().text_color(p.faint).child("No lines here."))
            })
            .when(!rows.is_empty(), |side| {
                side.child(
                    parts::code_font(cx)
                        .id(("conflict-side", key))
                        .restrict_scroll_to_axis()
                        .overflow_x_scroll()
                        .w_full()
                        .mt_1p5()
                        .mb_1()
                        .child(v_flex().min_w_full().flex_none().children(
                            rows.iter().take(limit).map(|row| painter.change_row(row, block, base, ours, cx)),
                        )),
                )
            })
            .when(hidden > 0, |side| {
                side.child(
                    h_flex().px_2().pb_1().child(
                        Button::new(("conflict-more", key))
                            .ghost()
                            .xsmall()
                            .label(format!("Show {} more", plural(hidden, "line")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.long.insert(key);
                                this.cards.remeasure_items(ix..ix + 1);
                                cx.notify();
                            })),
                    ),
                )
            })
    }

    fn choices_bar(&self, ix: usize, conflict: &Conflict, place: &Place, p: Palette, cx: &mut Context<Self>) -> Div {
        let chosen = self.key().and_then(|key| self.chosen(&key).get(ix).copied()).unwrap_or_default();
        let (ours, theirs) = (place.ours.name.as_str(), place.theirs.name.as_str());
        let keep = |block: &Block, name: &str| match (conflict.whole, block.lines.is_empty()) {
            (true, true) => ("Delete the file".to_owned(), format!("Like {name}")),
            (true, false) => ("Keep the file".to_owned(), format!("Like {name}")),
            (false, true) => (format!("Keep {}", short(name)), format!("{name} has no lines here, so they all go")),
            (false, false) => (format!("Keep {}", short(name)), format!("Take the lines of {name}")),
        };
        let both = !conflict.whole && !conflict.ours.lines.is_empty() && !conflict.theirs.lines.is_empty();
        let mut options =
            vec![(Choice::Ours, keep(&conflict.ours, ours)), (Choice::Theirs, keep(&conflict.theirs, theirs))];
        if both {
            let order = |name: &str, next: &str| {
                (format!("Both, {} first", short(name)), format!("Lines of {name}, then lines of {next}"))
            };
            options.extend([(Choice::OursFirst, order(ours, theirs)), (Choice::TheirsFirst, order(theirs, ours))]);
        }
        options.push((Choice::Leave, ("Leave as it is".to_owned(), "Change nothing here".to_owned())));
        h_flex().flex_wrap().gap_1().px_2().py_1p5().border_t_1().border_color(p.line).bg(p.raised).children(
            options.into_iter().enumerate().map(|(n, (choice, (label, tooltip)))| {
                Button::new(SharedString::from(format!("choice-{ix}-{n}")))
                    .ghost()
                    .xsmall()
                    .label(label)
                    .tooltip(tooltip)
                    .selected(choice == chosen)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(ix, choice, cx)))
            }),
        )
    }

    /// How the file reads at this place with the choice made.
    fn outcome(&self, ix: usize, conflict: &Conflict, painter: &Painter, cx: &App) -> Option<AnyElement> {
        let p = painter.p;
        let chosen = self.key().and_then(|key| self.chosen(&key).get(ix).copied()).unwrap_or_default();
        if chosen == Choice::Leave || conflict.whole {
            return None;
        }
        let lines = self.result.clone()?;
        let mine = |line: &Line| line.conflict == Some(ix);
        // A choice without lines leaves a seam, which sits right after what came before the conflict.
        let start = lines.iter().position(mine).unwrap_or_else(|| {
            let before = conflict.ours.at;
            lines.iter().position(|line| matches!(line.from, Where::Common(at) if at >= before)).unwrap_or(lines.len())
        });
        let end = start + lines[start..].iter().take_while(|line| mine(line)).count();
        let range = start.saturating_sub(AROUND)..(end + AROUND).min(lines.len());
        let limited = range.start..range.end.min(range.start + LONG);
        let hidden = range.end - limited.end;
        Some(
            v_flex()
                .w_full()
                .border_t_1()
                .border_color(p.line)
                .child(div().px_3().pt_1p5().text_xs().text_color(p.faint).child("The file would read"))
                .child(
                    parts::code_font(cx)
                        .id(("conflict-outcome", ix))
                        .restrict_scroll_to_axis()
                        .overflow_x_scroll()
                        .w_full()
                        .my_1()
                        .child(
                            v_flex()
                                .min_w_full()
                                .flex_none()
                                .children(limited.map(|at| painter.result_row(at, &lines[at], cx))),
                        ),
                )
                .when(hidden > 0, |pane| {
                    let text = format!("{} more in the whole result", plural(hidden, "line"));
                    pane.child(div().px_3().pb_1p5().text_xs().text_color(p.faint).child(text))
                })
                .into_any_element(),
        )
    }

    fn footer(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let entry = self.entry();
        let reading = self.reading();
        let key = self.key();
        let decided = reading.as_ref().zip(key.as_ref()).map_or(0, |(reading, key)| reading.decided(self.chosen(key)));
        let cards = reading.as_ref().is_some_and(|reading| !reading.conflicts.is_empty());
        let clean = reading.as_ref().is_some_and(|reading| reading.is_clean());
        // Keeping a file that is still on disk leaves nothing to write.
        let differs = reading.as_ref().zip(key.as_ref()).is_some_and(|(reading, key)| {
            decided > 0 && (!reading.conflicts[0].whole || reading.result(self.chosen(key)).is_none())
        });
        let ready = (clean && !differs) || matches!(entry, Some(Entry::Gone));
        let views = [(false, "Conflicts"), (true, "Whole result")].map(|(value, label)| {
            Button::new(label).ghost().xsmall().label(label).selected(self.whole == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.whole = value;
                    cx.notify();
                },
            ))
        });
        let note = self.note.as_ref().map(|note| {
            let undo = !note.failed && key.as_ref().is_some_and(|key| self.written.contains_key(key));
            h_flex()
                .gap_2()
                .px_3()
                .pt_1p5()
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(if note.failed { p.coral } else { p.muted })
                        .child(note.text.clone()),
                )
                .when(undo, |row| {
                    row.child(
                        Button::new("conflict-undo")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Undo2)
                            .label("Undo the write")
                            .tooltip("Put the file back with its conflicts")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.take_back(cx))),
                    )
                })
        });
        v_flex().flex_none().border_t_1().border_color(p.line).children(note).child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .px_2()
                .py_1p5()
                .when(cards, |bar| bar.children(views))
                .child(div().flex_1())
                .child(
                    Button::new("conflict-write")
                        .xsmall()
                        .when(differs, |button| button.primary())
                        .label("Write the file")
                        .tooltip(if differs {
                            "Puts this result on disk, if the file has not changed there since it was read"
                        } else {
                            "Decide a conflict first"
                        })
                        .disabled(!differs || self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.write(cx))),
                )
                .child(
                    Button::new("conflict-resolve")
                        .xsmall()
                        .when(ready && !differs, |button| button.primary())
                        .label("Mark as resolved")
                        .tooltip(if ready {
                            "Runs git add for this file. Nothing is committed"
                        } else if differs {
                            "Write the file first"
                        } else {
                            "Conflict markers are left in the file on disk"
                        })
                        .disabled(!ready || self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.resolve(cx))),
                ),
        )
    }

    fn finished(&self, place: &Place, p: Palette) -> AnyElement {
        let folder = file_name(&place.git.root.display().to_string());
        let detail = match place.finish() {
            Some(command) => format!("Nothing is committed yet. Run {command} in {folder} to finish."),
            None => format!("Every file in {folder} is resolved."),
        };
        parts::message("No conflicts are left here", detail, p)
    }
}

/// Reads a file, or finds that it is gone. Runs git, so it belongs on the background executor.
fn read(place: &Place, file: &Unmerged) -> Entry {
    match logic::read(place, file) {
        Ok(reading) => Entry::Read(Arc::new(reading)),
        Err(_) if missing(&place.git, &file.path) => Entry::Gone,
        Err(error) => Entry::Failed(error.into()),
    }
}

fn missing(git: &Git, path: &str) -> bool {
    std::fs::symlink_metadata(git.root.join(path)).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

fn file_name(path: &str) -> String {
    crate::words::file_name(path)
}

/// Branch names can be long, and the buttons have to fit.
fn short(name: &str) -> String {
    if name.chars().count() <= 24 {
        return name.to_owned();
    }
    let start: String = name.chars().take(23).collect();
    format!("{start}…")
}

/// What it takes to draw a line of code here.
struct Painter {
    p: Palette,
    colours: Option<Arc<[Colours; 3]>>,
}

impl Painter {
    fn side(&self, ours: bool) -> Hsla {
        if ours { self.p.sky } else { self.p.violet }
    }

    fn spans(&self, view: usize, line: usize) -> &[(std::ops::Range<usize>, Hsla)] {
        self.colours.as_ref().and_then(|colours| colours[view].get(line)).map_or(&[], Vec::as_slice)
    }

    fn number(&self, number: Option<usize>) -> Div {
        div()
            .flex_none()
            .w(px(44.))
            .pr_2()
            .text_right()
            .text_color(self.p.faint)
            .children(number.map(|number| number.to_string()))
    }

    fn change_row(&self, row: &Row, block: &Block, base: usize, ours: bool, cx: &App) -> Div {
        let p = self.p;
        let line = h_flex().h(px(parts::line_height(cx))).min_w_full().flex_none();
        if let RowKind::Gap(count) = row.kind {
            let text = format!("{} the same", plural(count, "line"));
            return line.pl(px(60.)).text_xs().text_color(p.faint).child(text);
        }
        let old = row.old.map(|old| old + base);
        let view = if ours { 1 } else { 2 };
        let (sign, tone, back, mark) = match row.kind {
            RowKind::Added => ("+", p.leaf, Some(p.added), p.leaf.opacity(0.3)),
            RowKind::Removed => ("−", p.coral, Some(p.removed), p.coral.opacity(0.3)),
            _ => (" ", p.faint, None, p.lifted),
        };
        let (spans, number) = match (row.new, old) {
            (Some(new), _) => (self.spans(view, block.at + new), block.line.map(|line| line + new)),
            (None, Some(old)) => (self.spans(0, old), Some(old + 1)),
            _ => (self.spans(0, usize::MAX), None),
        };
        line.when_some(back, |line, back| line.bg(back))
            .child(self.number(number))
            .child(div().flex_none().w(px(16.)).text_color(tone).child(sign))
            .child(div().flex_none().pr_3().child(parts::code(&row.text, spans, &row.marks, mark)))
    }

    /// A line of the result, with a mark in the margin that says which side it came from.
    fn result_row(&self, ix: usize, line: &Line, cx: &App) -> Div {
        let p = self.p;
        let (spans, edge) = match line.from {
            Where::Common(at) => (self.spans(1, at), None),
            Where::Ours(at) => (self.spans(1, at), line.conflict.map(|_| self.side(true))),
            Where::Theirs(at) => (self.spans(2, at), line.conflict.map(|_| self.side(false))),
            Where::Marker => (self.spans(0, usize::MAX), Some(p.amber)),
        };
        h_flex()
            .h(px(parts::line_height(cx)))
            .min_w_full()
            .flex_none()
            .when(line.from == Where::Marker, |row| row.text_color(p.muted))
            .when(line.conflict.is_some(), |row| row.bg(p.raised))
            .child(self.number(Some(ix + 1)))
            .child(div().flex_none().w(px(3.)).h_full().when_some(edge, |edge_of, tone| edge_of.bg(tone)))
            .child(div().flex_none().pl(px(13.)).pr_3().child(parts::code(&line.text, spans, &[], p.lifted)))
    }
}

impl Render for Conflicts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.colour(p, cx);
        let content = match &self.places {
            None => parts::message("Looking for conflicts", "Every worktree of the repository is checked.", p),
            Some(Err(why)) => parts::message("Could not look for conflicts", why.clone(), p),
            Some(Ok(places)) if places.is_empty() => parts::message(
                "No conflicts",
                "When a merge, rebase, cherry-pick or stash stops in any worktree of this repository, it shows here.",
                p,
            ),
            Some(Ok(_)) => {
                let done = self.place().filter(|place| place.files.is_empty()).cloned();
                let header = self.header(p, cx);
                match done {
                    Some(place) => v_flex()
                        .size_full()
                        .child(header)
                        .child(div().flex_1().min_h_0().child(self.finished(&place, p)))
                        .into_any_element(),
                    None => v_flex()
                        .size_full()
                        .child(header)
                        .child(self.file_list(p, cx))
                        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(self.body(p, cx)))
                        .child(self.footer(p, cx))
                        .into_any_element(),
                }
            }
        };
        let view = cx.weak_entity();
        let known = self.width;
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let width = f32::from(bounds.size.width);
                        if (width - known).abs() < 1.0 {
                            return;
                        }
                        let view = view.clone();
                        cx.defer(move |cx| {
                            view.update(cx, |this: &mut Self, cx| {
                                this.width = width;
                                this.cards.remeasure();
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
            .child(content)
    }
}
