//! New code that repeats code the repository already has, both places beside each other.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use banyan_client::read::copies::{self, Named, Pair, Place, Reach, Report, Seen};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardItem, Context, Entity, Hsla, ListAlignment, ListState, SharedString,
    Subscription, Task, Window, canvas, div, list, px,
};

use super::Tool;
use crate::theme::Palette;
use crate::views::desk::parts::{self, Colours, plural};
use crate::views::desk::{Desk, data::DeskEvent};

pub const TOOL: Tool = Tool {
    id: "copies",
    name: "Already written",
    line: "Finds new code that repeats code the repository already has, and shows both places side by side.",
    open,
};

fn open(desk: Entity<Desk>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Copies::new(desk, cx)).into()
}

/// Below this width the two places stand above each other.
const STACK_BELOW: f32 = 620.0;
/// Rows a pair shows before it is opened.
const FOLDED: usize = 14;
/// A pair this little longer than the fold is shown whole, so the button never hides two lines.
const SPARE: usize = 4;

const REACHES: [(Reach, &str, &str); 3] = [
    (Reach::Short, "Any length", "Also single lines. Finds more, and more of it is chance."),
    (Reach::Normal, "4 lines or more", "Repeats of 4 lines or more"),
    (Reach::Long, "10 lines or more", "Only the large ones"),
];

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Pair(usize),
    /// The title above the similar names.
    Names,
    Name(usize),
    Notes,
}

struct Copies {
    desk: Entity<Desk>,
    reach: Reach,
    report: Option<Arc<Report>>,
    error: Option<SharedString>,
    busy: bool,
    /// Counts searches, so a slow answer to an earlier one is dropped.
    generation: u64,
    /// Syntax colours of the new and the old place of each pair.
    colours: Vec<[Colours; 2]>,
    colours_for: Option<Palette>,
    /// Pairs the user called no problem. Kept while the app runs.
    fine: HashSet<u64>,
    show_fine: bool,
    unfolded: HashSet<u64>,
    copied: Option<u64>,
    rows: Vec<Row>,
    list: ListState,
    width: f32,
    painting: Option<Task<()>>,
    _subscription: Subscription,
}

impl Copies {
    fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&desk, |this: &mut Self, _, event, cx| {
            if *event == DeskEvent::Changes {
                this.search(cx);
            }
        });
        let mut this = Self {
            desk,
            reach: Reach::default(),
            report: None,
            error: None,
            busy: false,
            generation: 0,
            colours: Vec::new(),
            colours_for: None,
            fine: HashSet::new(),
            show_fine: false,
            unfolded: HashSet::new(),
            copied: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            width: 750.0,
            painting: None,
            _subscription: subscription,
        };
        this.search(cx);
        this
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let desk = self.desk.read(cx);
        let Some(git) = desk.git.clone() else { return };
        let (changes, reach) = (desk.changes.clone(), self.reach);
        self.busy = true;
        cx.notify();
        let work = cx.background_executor().spawn(async move { copies::find(&git, &changes, reach) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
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
        self.busy = false;
        cx.notify();
        let report = match found {
            Ok(report) => report,
            Err(why) => {
                self.report = None;
                self.error = Some(why.into());
                return;
            }
        };
        self.error = None;
        // The same answer again must not lose the place in the list.
        if self.report.as_deref() == Some(&report) {
            return;
        }
        self.report = Some(Arc::new(report));
        self.colours = Vec::new();
        self.colours_for = None;
        self.arrange();
    }

    /// Decides what the list holds.
    fn arrange(&mut self) {
        self.rows = self.report.as_ref().map_or_else(Vec::new, |report| {
            let shown = |pair: &Pair| self.show_fine || !self.fine.contains(&pair.key());
            let pairs = report.pairs.iter().enumerate().filter(|(_, pair)| shown(pair)).map(|(ix, _)| Row::Pair(ix));
            let mut rows: Vec<Row> = pairs.collect();
            if !report.names.is_empty() {
                rows.push(Row::Names);
                rows.extend((0..report.names.len()).map(Row::Name));
            }
            if !rows.is_empty() {
                rows.push(Row::Notes);
            }
            rows
        });
        self.list.reset(self.rows.len());
    }

    /// Colours come after the search, and again when the palette changes.
    fn paint(&mut self, p: Palette, cx: &mut Context<Self>) {
        let Some(report) = self.report.clone() else { return };
        if self.colours_for == Some(p) {
            return;
        }
        self.colours_for = Some(p);
        let work = cx.background_executor().spawn(async move {
            let colours = |place: &Place| {
                let text = place.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n");
                parts::colours(&text, &place.path, p)
            };
            report.pairs.iter().map(|pair| [colours(&pair.new), colours(&pair.old)]).collect::<Vec<_>>()
        });
        self.painting = Some(cx.spawn(async move |this, cx| {
            let colours = work.await;
            this.update(cx, |this, cx| {
                this.colours = colours;
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_reach(&mut self, reach: Reach, cx: &mut Context<Self>) {
        if self.reach != reach {
            self.reach = reach;
            self.search(cx);
        }
    }

    fn set_fine(&mut self, key: u64, fine: bool, cx: &mut Context<Self>) {
        if fine {
            self.fine.insert(key);
        } else {
            self.fine.remove(&key);
        }
        self.show_fine &= !self.fine.is_empty();
        let top = self.list.logical_scroll_top();
        self.arrange();
        self.list.scroll_to(top);
        cx.notify();
    }

    fn unfold(&mut self, ix: usize, key: u64, cx: &mut Context<Self>) {
        if !self.unfolded.remove(&key) {
            self.unfolded.insert(key);
        }
        if let Some(at) = self.rows.iter().position(|row| *row == Row::Pair(ix)) {
            self.list.remeasure_items(at..at + 1);
        }
        cx.notify();
    }

    fn copy(&mut self, pair: &Pair, key: u64, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(note(pair)));
        self.copied = Some(key);
        cx.notify();
    }

    fn go(&self, path: &str, line: u32, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| desk.open(path, Some(line), cx));
    }

    fn hidden(&self) -> usize {
        let Some(report) = &self.report else { return 0 };
        report.pairs.iter().filter(|pair| self.fine.contains(&pair.key())).count()
    }

    fn bar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let hidden = self.hidden();
        let count = self.report.as_ref().map_or(0, |report| report.pairs.len() + report.left_out);
        let said = match (&self.report, self.busy) {
            (_, true) => "Comparing with the repository".to_owned(),
            (Some(_), _) if hidden > 0 => format!("{}, {hidden} hidden", plural(count, "repeat")),
            (Some(_), _) => plural(count, "repeat"),
            (None, _) => String::new(),
        };
        let reaches = REACHES.map(|(reach, label, tip)| {
            Button::new(label)
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(tip)
                .selected(self.reach == reach)
                .on_click(cx.listener(move |this, _, _, cx| this.set_reach(reach, cx)))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(h_flex().flex_wrap().gap_1().children(reaches))
            .child(div().flex_1())
            .child(div().text_xs().text_color(p.muted).child(SharedString::from(said)))
            .when(hidden > 0, |bar| {
                bar.child(
                    Button::new("copies-hidden")
                        .ghost()
                        .xsmall()
                        .label(if self.show_fine { "Hide them" } else { "Show them" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_fine = !this.show_fine;
                            this.arrange();
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    fn row(&mut self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (Some(report), Some(row)) = (self.report.clone(), self.rows.get(ix).cloned()) else {
            return div().into_any_element();
        };
        let body = match row {
            Row::Pair(ix) => match report.pairs.get(ix) {
                Some(pair) => self.pair(ix, pair, p, cx),
                None => return div().into_any_element(),
            },
            Row::Names => v_flex()
                .pt_2()
                .child(div().text_sm().text_color(p.text).child("Similar names"))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .child("New functions named much like one that exists. Only the names were compared."),
                )
                .into_any_element(),
            Row::Name(ix) => match report.names.get(ix) {
                Some(found) => self.name(ix, &found.new, &found.old, p, cx),
                None => return div().into_any_element(),
            },
            Row::Notes => v_flex()
                .gap_1()
                .pt_1()
                .pb_3()
                .text_xs()
                .text_color(p.muted)
                .children(notes(&report).into_iter().map(|line| div().child(SharedString::from(line))))
                .into_any_element(),
        };
        div().w_full().px_3().pt_2().child(body).into_any_element()
    }

    fn name(&self, ix: usize, new: &Named, old: &Named, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let side = |id: &'static str, label: &'static str, tone: Hsla, named: &Named, cx: &mut Context<Self>| {
            let (path, line) = (named.path.clone(), named.line);
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div().w(px(76.)).flex_none().text_xs().text_color(tone).child(label))
                .child(parts::code_font(cx).flex_none().max_w(px(260.)).truncate().child(named.name.clone()))
                .child(self.link((id, ix).into(), &path, line, line, p, cx))
        };
        v_flex()
            .when(self.width >= STACK_BELOW, |row| row.flex_row().items_center())
            .gap_x_3()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(side("name-new", "New", p.leaf, new, cx))
            .child(side("name-old", "Already there", p.sky, old, cx))
            .into_any_element()
    }

    /// A file name with its lines, which opens the file.
    fn link(
        &self,
        id: gpui_kit::ElementId,
        path: &str,
        first: u32,
        last: u32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let lines = if first == last { format!("{name}:{first}") } else { format!("{name}:{first}-{last}") };
        let target = path.to_owned();
        h_flex()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(format!("Open {path} at line {first}")))
            .min_w_0()
            .gap_2()
            .px_1()
            .rounded(px(4.))
            .text_xs()
            .cursor_pointer()
            .hover(|link| link.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| this.go(&target, first, cx)))
            .child(div().flex_none().max_w(px(240.)).truncate().text_color(p.text).child(SharedString::from(lines)))
            .child(div().min_w_0().truncate().text_color(p.faint).child(SharedString::from(folder.to_owned())))
            .into_any_element()
    }

    fn pair(&self, ix: usize, pair: &Pair, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = pair.key();
        let fine = self.fine.contains(&key);
        let whole = pair.rows.len() <= FOLDED + SPARE || self.unfolded.contains(&key);
        let rows = if whole { pair.rows.len() } else { FOLDED };
        let wide = self.width >= STACK_BELOW;
        let copied = self.copied == Some(key);
        let head = h_flex()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_2()
            .py_1()
            .bg(p.raised)
            .border_b_1()
            .border_color(p.line)
            .child(div().text_sm().text_color(p.text).child(SharedString::from(size(pair))))
            .when(pair.both_new, |head| head.child(parts::chip("Both are new", p.amber, p)))
            .child(div().flex_1())
            .child(
                Button::new(("copies-note", ix))
                    .ghost()
                    .xsmall()
                    .label(if copied { "Copied" } else { "Copy as a note" })
                    .tooltip("Copies one sentence with both places, to paste into the chat")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(report) = this.report.clone() else { return };
                        if let Some(pair) = report.pairs.get(ix) {
                            this.copy(pair, key, cx);
                        }
                    })),
            )
            .child(
                Button::new(("copies-fine", ix))
                    .ghost()
                    .xsmall()
                    .label(if fine { "Put back" } else { "Not a problem" })
                    .tooltip(if fine { "List this pair again" } else { "Hides this pair until the app closes" })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_fine(key, !fine, cx))),
            );
        let picks = |side: fn(&(Option<usize>, Option<usize>)) -> Option<usize>| -> Vec<Option<usize>> {
            let picks = pair.rows.iter().take(rows).map(side);
            // Blank rows only help when the other place is right beside them.
            picks.filter(|line| wide || line.is_some()).collect()
        };
        let empty: [Colours; 2] = Default::default();
        let [new_colours, old_colours] = self.colours.get(ix).unwrap_or(&empty);
        let new = self.place(("new", ix), "New", p.leaf, &pair.new, picks(|row| row.0), new_colours, p, cx);
        let old_label = if pair.both_new { "Also new" } else { "Already there" };
        let old = self.place(("old", ix), old_label, p.sky, &pair.old, picks(|row| row.1), old_colours, p, cx);
        let body = v_flex()
            .when(wide, |body| body.flex_row())
            .w_full()
            .child(new)
            .child(div().flex_none().bg(p.line).when_else(wide, |edge| edge.w(px(1.)), |edge| edge.h(px(1.))))
            .child(old);
        v_flex()
            .w_full()
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(p.line)
            .when(fine, |card| card.opacity(0.6))
            .child(head)
            .child(body)
            .when(!whole || pair.rows.len() > FOLDED + SPARE, |card| {
                let label = if whole { "Show less".to_owned() } else { format!("Show all {} rows", pair.rows.len()) };
                card.child(
                    div().px_1().py(px(2.)).border_t_1().border_color(p.line).child(
                        Button::new(("copies-fold", ix))
                            .ghost()
                            .xsmall()
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.unfold(ix, key, cx))),
                    ),
                )
            })
            .when(!pair.more.is_empty(), |card| card.child(self.more(ix, pair, p, cx)))
            .into_any_element()
    }

    fn more(&self, ix: usize, pair: &Pair, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        const NAMED: usize = 6;
        let rest = pair.more.len().saturating_sub(NAMED);
        h_flex()
            .flex_wrap()
            .gap_x_2()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(p.line)
            .child(div().text_xs().text_color(p.muted).child("Also at"))
            .children(pair.more.iter().take(NAMED).enumerate().map(|(at, spot)| {
                let id = SharedString::from(format!("copies-more-{ix}-{at}"));
                self.link(id.into(), &spot.path, spot.first, spot.last, p, cx)
            }))
            .when(rest > 0, |row| {
                row.child(div().text_xs().text_color(p.muted).child(format!("and {}", plural(rest, "other place"))))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments, reason = "one place of a pair, drawn from its parts")]
    fn place(
        &self,
        id: (&'static str, usize),
        label: &'static str,
        tone: Hsla,
        place: &Place,
        lines: Vec<Option<usize>>,
        colours: &Colours,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let height = px(parts::line_height(cx));
        let digits = place.last().to_string().len() as f32;
        let mark = p.amber.opacity(if p.dark { 0.28 } else { 0.22 });
        let row = || div().h(height).line_height(height);
        let numbers = lines.iter().map(|line| {
            let number = line.and_then(|line| place.lines.get(line)).map(|line| line.number.to_string());
            row().when(line.is_none(), |row| row.bg(p.raised)).px_2().text_right().children(number)
        });
        let code = lines.iter().map(|line| {
            let Some((ix, line)) = line.and_then(|ix| Some((ix, place.lines.get(ix)?))) else {
                return row().w_full().bg(p.raised);
            };
            let none: Vec<(Range<usize>, Hsla)> = Vec::new();
            let colours = colours.get(ix).unwrap_or(&none);
            row().pr_3().child(parts::code(&line.text, colours, &line.differs, mark))
        });
        let head = h_flex()
            .gap_2()
            .h(px(26.))
            .px_2()
            .min_w_0()
            .child(div().flex_none().text_xs().text_color(tone).child(label))
            .child(self.link(id.into(), &place.path, place.first(), place.last(), p, cx));
        v_flex()
            .flex_1()
            .min_w_0()
            .when(self.width < STACK_BELOW, |side| side.flex_none().w_full())
            .child(head)
            .child(
                h_flex()
                    .items_start()
                    .w_full()
                    .pb_1()
                    .child(
                        parts::code_font(cx).flex_none().w(px(18. + digits * 8.)).text_color(p.faint).children(numbers),
                    )
                    .child(
                        parts::code_font(cx)
                            .id(SharedString::from(format!("copies-code-{}-{}", id.0, id.1)))
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .children(code),
                    ),
            )
            .into_any_element()
    }

    fn nothing(&self, report: &Report, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let hidden = self.hidden();
        let (title, shorter) = match self.reach {
            _ if report.seen.new_lines == 0 => ("No new code to compare".to_owned(), false),
            _ if hidden > 0 => ("Every repeat is marked as no problem".to_owned(), false),
            Reach::Short => ("No repeats found".to_owned(), false),
            reach => (format!("No repeats of {} lines or more", reach.lines()), true),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_1()
            .p_4()
            .text_center()
            .child(div().text_color(p.text).child(SharedString::from(title)))
            .children(
                notes(report)
                    .into_iter()
                    .map(|line| div().max_w(px(520.)).text_sm().text_color(p.muted).child(SharedString::from(line))),
            )
            .when(shorter, |empty| {
                empty.child(
                    div().pt_2().child(
                        Button::new("copies-shorter")
                            .outline()
                            .small()
                            .label("Look for shorter repeats")
                            .on_click(cx.listener(|this, _, _, cx| this.set_reach(Reach::Short, cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

/// "14 lines, 87% alike".
fn size(pair: &Pair) -> String {
    let lines = pair.new.lines.iter().filter(|line| !line.text.trim().is_empty()).count();
    let lines = plural(lines, "line");
    if pair.percent() == 100 {
        format!("{lines}, word for word")
    } else {
        format!("{lines}, {}% alike", pair.percent())
    }
}

/// One sentence about a pair that makes sense without the picture.
fn note(pair: &Pair) -> String {
    let place = |place: &Place| {
        let name = place.function.as_ref().map(|name| format!(" ({name})")).unwrap_or_default();
        match (place.first(), place.last()) {
            (first, last) if first == last => format!("{}:{first}{name}", place.path),
            (first, last) => format!("{}:{first}-{last}{name}", place.path),
        }
    };
    let (new, old) = (place(&pair.new), place(&pair.old));
    if pair.both_new {
        return format!("{new} and {old} are nearly the same. Write that code once and use it in both places.");
    }
    format!("{new} repeats {old}. Use the existing code instead of a second copy, or say why it has to differ.")
}

/// What was compared and what was not, in sentences.
fn notes(report: &Report) -> Vec<String> {
    let Seen { files, lines, new_files, new_lines, data, generated, large, unreadable, beyond } = report.seen;
    let mut notes = Vec::new();
    if new_lines > 0 {
        notes.push(format!(
            "Compared {} of code in {} with {} in {}.",
            plural(new_lines, "new line"),
            plural(new_files, "file"),
            plural(lines, "line"),
            plural(files, "file"),
        ));
    }
    if report.moved > 0 {
        notes.push(match report.moved {
            1 => "1 block was moved from another place, so it does not count.".to_owned(),
            count => format!("{count} blocks were moved from other places, so they do not count."),
        });
    }
    let skipped: Vec<String> = [
        (data, "with data, settings or text"),
        (generated, "that tools generate"),
        (large, "too large to compare"),
        (unreadable, "not readable as text"),
        (beyond, "beyond the size limit of one search"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| format!("{count} {what}"))
    .collect();
    if !skipped.is_empty() {
        notes.push(format!("Files left out: {}.", skipped.join(", ")));
    }
    if report.left_out > 0 {
        notes.push(format!(
            "{} not listed. Look for longer ones to see fewer.",
            plural(report.left_out, "small repeat")
        ));
    }
    if let Some(path) = report.stale.first() {
        let count = report.stale.len() - 1;
        let others = if count > 0 { format!(" and {}", plural(count, "other file")) } else { String::new() };
        notes.push(format!("{path}{others} changed on disk since, so the lines come from the change itself."));
    }
    notes
}

impl Render for Copies {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.paint(p, cx);
        let width = self.width;
        let view = cx.weak_entity();
        let measure = canvas(
            move |bounds, _, cx| {
                let next = f32::from(bounds.size.width);
                if (next < STACK_BELOW) == (width < STACK_BELOW) {
                    return;
                }
                let view = view.clone();
                cx.defer(move |cx| {
                    view.update(cx, |this, cx| {
                        this.width = next;
                        this.list.remeasure();
                        cx.notify();
                    })
                    .ok();
                });
            },
            |_, _, _, _| {},
        );
        let body = match (&self.error, self.report.clone()) {
            (Some(why), _) => parts::message("Could not compare the code", why.clone(), p),
            (None, None) => parts::message("Comparing with the repository", "This takes a moment.", p),
            (None, Some(report)) if self.rows.is_empty() => self.nothing(&report, p, cx),
            (None, Some(_)) => div()
                .size_full()
                .child(
                    list(self.list.clone(), cx.processor(move |this, ix: usize, _, cx| this.row(ix, p, cx)))
                        .size_full(),
                )
                .vertical_scrollbar(&self.list)
                .into_any_element(),
        };
        v_flex()
            .relative()
            .size_full()
            .child(measure.absolute().size_full())
            .child(self.bar(p, cx))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use banyan_client::read::copies::Line;

    fn place(path: &str, first: u32, function: Option<&str>) -> Place {
        let lines =
            (first..first + 3).map(|number| Line { number, text: "a();".into(), differs: Vec::new() }).collect();
        Place { path: path.into(), lines, function: function.map(str::to_owned) }
    }

    #[test]
    fn a_note_names_both_places() {
        let mut pair = Pair {
            new: place("src/a.ts", 7, Some("clean")),
            old: place("src/b.ts", 1, None),
            both_new: false,
            rows: Vec::new(),
            tokens: 40,
            alike: 0.999,
            more: Vec::new(),
        };
        assert!(note(&pair).starts_with("src/a.ts:7-9 (clean) repeats src/b.ts:1-3."));
        assert_eq!(size(&pair), "3 lines, 99% alike");
        pair.alike = 1.0;
        assert_eq!(size(&pair), "3 lines, word for word");
    }

    #[test]
    fn notes_say_what_was_left_out() {
        let seen = Seen { files: 1, lines: 9, new_files: 1, new_lines: 1, data: 2, large: 1, ..Seen::default() };
        let report = Report { seen, moved: 1, ..Report::default() };
        assert_eq!(
            notes(&report),
            [
                "Compared 1 new line of code in 1 file with 9 lines in 1 file.",
                "1 block was moved from another place, so it does not count.",
                "Files left out: 2 with data, settings or text, 1 too large to compare.",
            ]
        );
    }
}
