//! One search over sessions, messages, reasoning, tool calls and touched files.

mod library;

use std::sync::PoisonError;

use banyan_client::index::{self, Chip, Clock, Excerpt, Found, Hit, Kind, Query};
use banyan_client::{Millis, Place, ToolKind};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, HighlightStyle, Hsla, KeyBinding, SharedString, StyledText,
    Subscription, Task, WeakEntity, Window, actions, div, px,
};

pub use self::library::{Coverage, Filed, Library, clock};
use super::Feature;
use super::picker::{Picker, Row, Source};
use super::reach::Reach;
use crate::theme::Palette;
use crate::words;

actions!(banyan_find, [SearchEverything]);

const MAC: bool = cfg!(target_os = "macos");

pub const FEATURE: Feature = Feature {
    id: "search",
    label: "Search everything",
    line: "One search over sessions, messages, thinking, tool calls and files, with filters such as is:failed.",
    action: || Box::new(SearchEverything),
    keys: |cx| {
        cx.bind_keys([KeyBinding::new(if MAC { "cmd-shift-f" } else { "ctrl-shift-f" }, SearchEverything, None)])
    },
    make: |reach, _, cx| {
        let library = Library::shared(&reach.state, cx);
        cx.new(|_| Search::new(reach, library)).into()
    },
    listen: |root, view| {
        let Ok(view) = view.clone().downcast::<Search>() else { return root };
        root.on_action(move |_: &SearchEverything, window, cx| {
            view.update(cx, |search, cx| search.open(None, window, cx));
        })
    },
};

/// Keeps the index alive while the feature is on. It draws nothing itself: the search is a dialog.
pub struct Search {
    reach: Reach,
    library: Entity<Library>,
    /// What was searched last, offered again the next time.
    last: SharedString,
}

impl Search {
    pub fn new(reach: Reach, library: Entity<Library>) -> Self {
        Self { reach, library, last: SharedString::default() }
    }

    /// Opens the dialog with a query, or with the last one selected so that typing replaces it.
    pub fn open(&mut self, query: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let query = query.map_or_else(|| self.last.clone(), |query| query.to_owned().into());
        let finder = Finder {
            reach: self.reach.clone(),
            library: self.library.clone(),
            search: cx.weak_entity(),
            input: None,
            lines: Vec::new(),
            answer: Answer::default(),
            asked: None,
            preview: None,
            task: None,
            _subscriptions: Vec::new(),
        };
        // The finder reads this entity as it opens, which it cannot while it is being updated.
        window.defer(cx, move |window, cx| {
            let library = finder.library.clone();
            let picker = Picker::open(finder, &query, window, cx);
            picker.update(cx, |picker, cx| {
                let subscriptions = vec![
                    cx.subscribe_in(&library, window, |picker, _, _: &Filed, window, cx| {
                        // Rows that move under a selection the user made would send Enter elsewhere.
                        if picker.selected() <= 1 {
                            picker.source.asked = None;
                            picker.refresh(window, cx);
                        }
                    }),
                    cx.observe(&library, |_, _, cx| cx.notify()),
                ];
                picker.source._subscriptions = subscriptions;
                picker.source.input = Some(picker.input.clone());
            });
            let input = picker.read(cx).input.clone();
            input.update(cx, |input, cx| input.select_all(window, cx));
        });
    }
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// What came back for a query.
#[derive(Default)]
struct Answer {
    raw: String,
    query: Query,
    found: Found,
    chips: Vec<Chip>,
}

enum Line {
    Group(usize),
    Hit(usize, usize),
}

struct Finder {
    reach: Reach,
    library: Entity<Library>,
    search: WeakEntity<Search>,
    input: Option<Entity<InputState>>,
    lines: Vec<Line>,
    answer: Answer,
    /// The query being answered, or answered last. None asks again.
    asked: Option<String>,
    /// The hit whose surroundings are shown or on their way.
    preview: Option<((usize, usize), Vec<Excerpt>)>,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Finder {
    /// The text as typed. The picker trims it, but a space at the end means the last filter is finished.
    fn raw(&self, trimmed: &str, cx: &App) -> String {
        self.input.as_ref().map_or_else(|| trimmed.to_owned(), |input| input.read(cx).value().to_string())
    }

    fn ask(&mut self, raw: String, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.asked = Some(raw.clone());
        let index = self.library.read(cx).index();
        let clock = clock();
        let search = cx.background_executor().spawn(async move {
            let mut query = Query::parse(&raw, clock);
            if query.is_empty() && query.problems.is_empty() {
                query = Query::parse("from:me", clock);
            }
            let index = index.read().unwrap_or_else(PoisonError::into_inner);
            Answer { found: index.search(&query, clock.now), chips: index.chips(&raw), query, raw }
        });
        self.task = Some(cx.spawn_in(window, async move |picker, cx| {
            let answer = search.await;
            picker
                .update_in(cx, |picker, window, cx| {
                    picker.source.show(answer);
                    picker.refresh(window, cx);
                })
                .ok();
        }));
    }

    fn show(&mut self, answer: Answer) {
        self.lines = answer
            .found
            .groups
            .iter()
            .enumerate()
            .flat_map(|(group, found)| {
                std::iter::once(Line::Group(group)).chain((0..found.hits.len()).map(move |hit| Line::Hit(group, hit)))
            })
            .collect();
        self.answer = answer;
        self.preview = None;
    }

    fn hit(&self, line: usize) -> Option<((usize, usize), &Hit)> {
        let Line::Hit(group, hit) = *self.lines.get(line)? else { return None };
        Some(((group, hit), self.answer.found.groups.get(group)?.hits.get(hit)?))
    }

    fn row(&self, line: &Line, clock: Clock, p: Palette) -> Row {
        match *line {
            Line::Group(at) => {
                let group = &self.answer.found.groups[at];
                let title = match &group.parent {
                    Some(parent) => format!("{parent} › {}", group.title),
                    None => group.title.clone(),
                };
                let shown = group.hits.len();
                let count = match group.total {
                    1 => String::new(),
                    total if total > shown => format!("   {shown} of {total}"),
                    total => format!("   {total}"),
                };
                Row { header: true, label: format!("{title}{count}").into(), ..Row::default() }
            }
            Line::Hit(group, hit) => hit_row(&self.answer.found.groups[group].hits[hit], clock, p),
        }
    }

    fn toggle(picker: &mut Picker<Self>, filter: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        picker.input.update(cx, |input, cx| {
            let next = index::toggle(input.value().as_ref(), filter);
            input.replace_all(next, window, cx);
            input.focus(window, cx);
        });
    }

    fn status(&self, cx: &mut Context<Picker<Self>>) -> AnyElement {
        let p = Palette::of(cx);
        let found = &self.answer.found;
        let library = self.library.read(cx);
        let coverage = library.coverage(cx);
        let count = match (self.answer.raw.trim().is_empty(), found.total) {
            (true, _) => "Your latest messages".to_owned(),
            (false, 0) => "No matches".to_owned(),
            (false, total) => format!("{} in {}", counted(total, "match", "matches"), sessions(found.sessions)),
        };
        let count = match self.answer.query.problems.first() {
            Some(problem) => div().text_color(p.amber).child(problem.clone()),
            None => div().text_color(p.muted).child(count),
        };
        let rest = coverage.full < coverage.total;
        let button = |id: &'static str, label: &'static str| Button::new(id).ghost().xsmall().label(label);
        let raw = self.answer.raw.trim().to_owned();
        let can_save = super::is_on(super::saved::FEATURE.id, cx) && !raw.is_empty();
        h_flex()
            .px_2()
            .gap_3()
            .text_xs()
            .child(count.flex_1().min_w_0().truncate())
            .when(can_save, |line| {
                line.child(
                    button("find-save", "Save")
                        .tooltip("Keep this search by name")
                        .on_click(move |_, window, cx| super::saved::keep(raw.clone(), window, cx)),
                )
            })
            .child(div().flex_none().text_color(p.faint).child(reaches(coverage)))
            .when(rest && !coverage.reading, |line| {
                line.child(
                    button("find-read-rest", "Read the rest")
                        .tooltip("Loads the messages of the other sessions one by one, for this search only")
                        .on_click(cx.listener(|picker, _, _, cx| {
                            picker.source.library.update(cx, |library, cx| library.read_rest(cx));
                        })),
                )
            })
            .when(coverage.reading, |line| {
                line.child(button("find-stop-reading", "Stop").on_click(cx.listener(|picker, _, _, cx| {
                    picker.source.library.update(cx, |library, cx| library.stop_reading(cx));
                })))
            })
            .into_any_element()
    }
}

impl Source for Finder {
    fn placeholder(&self) -> SharedString {
        "Search sessions, messages, commands, errors and files".into()
    }

    fn rows(&mut self, query: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<Row> {
        let raw = self.raw(query, cx);
        if self.asked.as_ref() != Some(&raw) {
            self.ask(raw, window, cx);
        }
        let (p, clock) = (Palette::of(cx), clock());
        self.lines.iter().map(|line| self.row(line, clock, p)).collect()
    }

    fn pick(&mut self, ix: usize, second: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some((_, hit)) = self.hit(ix) else { return };
        let place = Place {
            message: hit.message.clone(),
            call: hit.call.clone(),
            at: second.then_some(hit.at),
            ..Place::session(hit.session.clone())
        };
        let last = self.answer.raw.trim().to_owned();
        self.search.update(cx, |search, _| search.last = last.into()).ok();
        self.reach.go(place, cx);
    }

    fn has_preview(&self) -> bool {
        true
    }

    fn preview(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let (at, hit) = self.hit(ix)?;
        if self.preview.as_ref().is_none_or(|(shown, _)| *shown != at) {
            let (hit, query, index) = (hit.clone(), self.answer.query.clone(), self.library.read(cx).index());
            // What is on screen stays until the next one is read, so moving through the list does not flicker.
            let old = self.preview.take().map_or_else(Vec::new, |(_, old)| old);
            self.preview = Some((at, old));
            let around = cx
                .background_executor()
                .spawn(async move { index.read().unwrap_or_else(PoisonError::into_inner).around(&hit, &query) });
            cx.spawn_in(window, async move |picker, cx| {
                let around = around.await;
                picker
                    .update(cx, |picker, cx| {
                        if let Some((shown, texts)) = &mut picker.source.preview
                            && *shown == at
                        {
                            *texts = around;
                            cx.notify();
                        }
                    })
                    .ok();
            })
            .detach();
        }
        let (_, texts) = self.preview.as_ref()?;
        let clock = clock();
        Some(v_flex().gap_4().children(texts.iter().map(|text| excerpt(text, clock, cx))).into_any_element())
    }

    fn above(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let chips = h_flex().px_1().gap_1().flex_wrap().children(self.answer.chips.iter().map(|chip| {
            let filter = chip.filter.clone();
            Button::new(SharedString::from(format!("find-chip-{filter}")))
                .xsmall()
                .label(filter.clone())
                .selected(chip.on)
                .outline()
                .on_click(cx.listener(move |picker, _, window, cx| Self::toggle(picker, &filter, window, cx)))
        }));
        Some(v_flex().gap_2().child(chips).child(self.status(cx)).into_any_element())
    }

    fn hint(&self, _: &App) -> SharedString {
        let key = if MAC { "Cmd" } else { "Ctrl" };
        format!("Enter goes there. {key}+Enter also takes the time machine to that moment. \"Quotes\" find exact text.")
            .into()
    }

    fn empty(&self, query: &str) -> SharedString {
        if query.is_empty() {
            return "Nothing is loaded yet. Open a session, or read the rest.".into();
        }
        "Nothing matches in the sessions that are loaded.".into()
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn sessions(count: usize) -> String {
    counted(count, "session", "sessions")
}

/// "Searching 4 of 23 sessions, and part of 2".
pub fn reaches(coverage: Coverage) -> String {
    let Coverage { full, part, total, missed, reading } = coverage;
    if reading {
        let missed = if missed > 0 { format!(", {missed} could not be read") } else { String::new() };
        return format!("Reading. {full} of {} so far{missed}", sessions(total));
    }
    if full >= total {
        return format!("Searching all {}", sessions(total));
    }
    let part = if part > 0 { format!(", and part of {part}") } else { String::new() };
    format!("Searching {full} of {}{part}", sessions(total))
}

fn who(mine: bool, agent: Option<&str>) -> String {
    match agent.filter(|_| !mine) {
        Some(agent) => agent.to_owned(),
        None if mine => "You".to_owned(),
        None => "BanyanCode".to_owned(),
    }
}

fn dot(kind: Kind, tool: Option<&str>, mine: bool, p: Palette) -> Hsla {
    match kind {
        Kind::Session => p.lime,
        Kind::Message if mine => p.text,
        Kind::Message => p.muted,
        Kind::Thinking => p.faint,
        Kind::Files => p.tool(ToolKind::Edit),
        Kind::Tool => p.tool(ToolKind::of(tool.unwrap_or_default())),
    }
}

/// What a match is, such as "Ran" or "Thinking". Empty for plain messages.
fn deed(kind: Kind, tool: Option<&str>, running: bool) -> String {
    match kind {
        Kind::Tool => words::describe(tool.unwrap_or_default(), None, running).0,
        Kind::Thinking => "Thinking".to_owned(),
        Kind::Files => "Changed files".to_owned(),
        Kind::Session => "Session".to_owned(),
        Kind::Message => String::new(),
    }
}

/// Text with a start put in front, and its marks moved along.
fn led(lead: &str, text: &str, marks: &[std::ops::Range<usize>]) -> (SharedString, Vec<std::ops::Range<usize>>) {
    let by = lead.len();
    let marks = marks.iter().map(|range| range.start + by..range.end + by).collect();
    (format!("{lead}{text}").into(), marks)
}

/// One row for a match: what matched, then who did it.
pub fn hit_row(hit: &Hit, clock: Clock, p: Palette) -> Row {
    let who = who(hit.mine, hit.agent.as_deref());
    let deed = deed(hit.kind, hit.tool.as_deref(), hit.running);
    let failed = if hit.failed { "Failed · " } else { "" };
    let ((label, marks), (detail, detail_marks)) = match hit.kind {
        Kind::Session => (led("", &hit.label, &hit.label_marks), {
            let agent = hit.agent.as_deref().map(|agent| format!("{agent} · ")).unwrap_or_default();
            led(&format!("Session · {agent}"), &hit.snippet, &hit.snippet_marks)
        }),
        Kind::Tool => {
            let start = if hit.label.is_empty() { deed } else { format!("{deed} ") };
            let lead = if hit.snippet.is_empty() { format!("{failed}{who}") } else { format!("{failed}{who} · ") };
            (led(&start, &hit.label, &hit.label_marks), led(&lead, &hit.snippet, &hit.snippet_marks))
        }
        Kind::Message | Kind::Files | Kind::Thinking => {
            let deed = if deed.is_empty() { deed } else { format!(" · {deed}") };
            (led("", &hit.snippet, &hit.snippet_marks), led(&format!("{failed}{who}{deed}"), "", &[]))
        }
    };
    Row {
        header: false,
        dot: Some(dot(hit.kind, hit.tool.as_deref(), hit.mine, p)),
        label,
        marks,
        detail,
        detail_marks,
        side: when(hit.at, clock).into(),
    }
}

/// "5m ago" today, "Dec 20" before that.
pub fn when(at: Millis, clock: Clock) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let minutes = ((clock.now - at) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => return "now".to_owned(),
        1..60 => return format!("{minutes}m ago"),
        60..1440 => return format!("{}h ago", minutes / 60),
        _ => {}
    }
    let (year, month, day) = index::date(at, clock);
    let month = MONTHS[usize::from(month.clamp(1, 12)) - 1];
    if year == index::date(clock.now, clock).0 { format!("{month} {day}") } else { format!("{month} {day}, {year}") }
}

fn excerpt(text: &Excerpt, clock: Clock, cx: &App) -> AnyElement {
    let p = Palette::of(cx);
    let marked = |text: &str, marks: &[std::ops::Range<usize>]| {
        let style = HighlightStyle {
            color: Some(p.lime),
            background_color: Some(p.lime.opacity(0.16)),
            ..HighlightStyle::default()
        };
        StyledText::new(text.to_owned()).with_highlights(marks.iter().cloned().map(|range| (range, style)))
    };
    let deed = deed(text.kind, text.tool.as_deref(), false);
    let mut title = who(text.mine, text.agent.as_deref());
    if !deed.is_empty() {
        title = format!("{title} · {deed}");
    }
    let mono = cx.theme().mono_font_family.clone();
    let code = matches!(text.kind, Kind::Tool | Kind::Files);
    v_flex()
        .gap_1()
        .when(!text.hit, |block| block.opacity(0.62))
        .child(
            h_flex()
                .gap_2()
                .text_xs()
                .child(div().size(px(7.)).flex_none().rounded_full().bg(dot(
                    text.kind,
                    text.tool.as_deref(),
                    text.mine,
                    p,
                )))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title))
                .when(text.failed, |line| line.child(div().flex_none().text_color(p.coral).child("Failed")))
                .child(div().flex_none().text_color(p.faint).child(when(text.at, clock))),
        )
        .when(!text.label.is_empty(), |block| {
            block.child(
                div()
                    .text_xs()
                    .font_family(mono.clone())
                    .text_color(p.text)
                    .child(marked(&text.label, &text.label_marks)),
            )
        })
        .when(!text.text.is_empty(), |block| {
            block.child(
                div()
                    .text_color(p.muted)
                    .when(text.hit && !code, |body| body.text_color(p.text))
                    .when(code, |body| body.text_xs().font_family(mono))
                    .when(!code, |body| body.text_sm())
                    .child(marked(&text.text, &text.marks)),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_much_it_can_find() {
        let coverage = |full, part, total| Coverage { full, part, total, ..Coverage::default() };
        assert_eq!(reaches(coverage(9, 0, 9)), "Searching all 9 sessions");
        assert_eq!(reaches(coverage(4, 0, 23)), "Searching 4 of 23 sessions");
        assert_eq!(reaches(coverage(4, 2, 23)), "Searching 4 of 23 sessions, and part of 2");
        let reading = Coverage { reading: true, missed: 1, ..coverage(5, 0, 23) };
        assert_eq!(reaches(reading), "Reading. 5 of 23 sessions so far, 1 could not be read");
    }

    #[test]
    fn dates_read_plainly() {
        let clock = Clock { now: 1_798_480_800_000.0, offset: 0.0 };
        assert_eq!(when(clock.now - 1_000.0, clock), "now");
        assert_eq!(when(clock.now - 7_200_000.0, clock), "2h ago");
        assert_eq!(when(clock.now - 8.0 * 86_400_000.0, clock), "Dec 20");
        assert_eq!(when(clock.now - 400.0 * 86_400_000.0, clock), "Nov 23, 2025");
    }
}
