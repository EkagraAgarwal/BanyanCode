//! Why a line is the way it is: from the line back to the edit, the thinking and the request.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use banyan_client::Millis;
use banyan_client::insight::why::{Check, Edit, Fate, How, Origins, Row, Spot, State, Story, Trace, Verdict, origins};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FocusHandle, FontWeight, Hsla, KeyDownEvent, Role, ScrollHandle,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, canvas, div, px, relative,
    uniform_list,
};

use super::kit;
use super::study::Study;
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::words;

const ROW: f32 = 22.0;
const FILE: f32 = 40.0;
const HEAD: f32 = 34.0;
const NOTE: f32 = 24.0;
/// From this width on the story stands beside the code instead of below it.
const BESIDE: f32 = 880.0;
/// Below this width the file list becomes a strip.
const STRIP: f32 = 560.0;
const FILES: f32 = 176.0;
const FILES_WIDE: f32 = 210.0;
/// Share of the width the story gets beside the code, and the most height the code gets above it.
const BESIDE_SHARE: f32 = 0.42;
const ABOVE_SHARE: f32 = 0.45;
/// Lines of a step's text before it is cut.
const LINES: usize = 4;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Why::new(state, cx)).into()
}

struct Why {
    state: Entity<AppState>,
    study: Entity<Study<Origins>>,
    /// Path of the chosen file. None means the one changed last.
    file: Option<String>,
    /// The chosen line, as an index into the file's traces, and which of its versions is explained.
    line: Option<usize>,
    version: Option<usize>,
    /// What was on show when a step was followed, and the moment that step is at. Without it the
    /// story would vanish as soon as the window goes back to before the line was written.
    held: Option<(Arc<Origins>, Millis, Spot)>,
    /// Steps whose whole text shows.
    open: HashSet<usize>,
    width: f32,
    list: UniformListScrollHandle,
    chain: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// A stop on the way from the request to the line.
struct Step {
    label: String,
    text: String,
    /// Shown in the code font.
    code: Vec<(Hsla, String)>,
    tone: Hsla,
    spot: Spot,
}

impl Why {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let study = Study::new(state.clone(), cx, |case, _| origins(&case));
        let subscriptions = vec![
            cx.observe(&study, |_, _, cx| cx.notify()),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => {
                    (this.file, this.line, this.version, this.held) = (None, None, None, None);
                    this.rewind();
                    cx.notify();
                }
                Signal::Playhead => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            state,
            study,
            file: None,
            line: None,
            version: None,
            held: None,
            open: HashSet::new(),
            width: 0.0,
            list: UniformListScrollHandle::new(),
            chain: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// What to show, the moment being looked at, and the item that led there.
    fn shown(&self, cx: &App) -> Option<(Arc<Origins>, Option<Millis>, Option<Spot>)> {
        let playhead = self.state.read(cx).playhead;
        if let Some((answer, at, spot)) = &self.held
            && playhead == Some(*at)
        {
            return Some((answer.clone(), playhead, Some(spot.clone())));
        }
        self.study.read(cx).answer.clone().map(|answer| (answer, None, None))
    }

    fn story<'a>(&self, found: &'a Origins) -> Option<&'a Story> {
        let chosen = self.file.as_ref().and_then(|path| found.files.iter().find(|file| file.path == *path));
        chosen.or(found.files.first())
    }

    /// The chosen line, or the one with the most history.
    fn line(&self, story: &Story) -> Option<usize> {
        let lines = || traced(story).map(|(_, trace)| trace);
        self.line.filter(|line| lines().any(|known| known == *line)).or_else(|| {
            lines().rev().max_by_key(|ix| {
                let trace = &story.traces[*ix];
                (trace.versions.len(), trace.removed.is_none(), !trace.text().trim().is_empty())
            })
        })
    }

    fn go(&mut self, spot: &Spot, cx: &mut Context<Self>) {
        let Some((answer, _, _)) = self.shown(cx) else { return };
        let Some(agent) = answer.agents.get(spot.agent) else { return };
        let session = agent.session.clone();
        let root = answer.agents.first().map_or_else(|| session.clone(), |lead| lead.session.clone());
        self.held = Some((answer, spot.at, spot.clone()));
        kit::go_to(&self.state, &root, &session, Some(spot.at), cx);
        cx.notify();
    }

    /// A new story starts at its top, with nothing unfolded.
    fn rewind(&mut self) {
        self.open.clear();
        self.chain.set_offset(Default::default());
    }

    fn choose_file(&mut self, path: &str, cx: &mut Context<Self>) {
        (self.file, self.line, self.version) = (Some(path.to_owned()), None, None);
        self.rewind();
        self.list.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn choose_line(&mut self, line: usize, cx: &mut Context<Self>) {
        (self.line, self.version) = (Some(line), None);
        self.rewind();
        cx.notify();
    }

    fn step_line(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some((found, _, _)) = self.shown(cx) else { return };
        let Some(story) = self.story(&found) else { return };
        let lines: Vec<(usize, usize)> = traced(story).collect();
        let current = self.line(story);
        let at = lines.iter().position(|(_, trace)| Some(*trace) == current).unwrap_or(0);
        let Some((row, trace)) = lines.get(at.saturating_add_signed(by).min(lines.len().saturating_sub(1))) else {
            return;
        };
        // The chosen file must not change under the keyboard when another file is edited.
        self.file = Some(story.path.clone());
        self.list.scroll_to_item(*row, ScrollStrategy::Nearest);
        self.choose_line(*trace, cx);
    }

    fn step_file(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some((found, _, _)) = self.shown(cx) else { return };
        let Some(story) = self.story(&found) else { return };
        let at = found.files.iter().position(|file| file.path == story.path).unwrap_or(0);
        if let Some(file) = found.files.get(at.saturating_add_signed(by)) {
            self.choose_file(&file.path, cx);
        }
    }

    fn files(&self, found: &Arc<Origins>, chosen: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let answer = found.clone();
        let chosen = chosen.to_owned();
        uniform_list(
            "why-files",
            found.files.len(),
            cx.processor(move |_, range: Range<usize>, _, cx| {
                range
                    .filter_map(|ix| Some((ix, answer.files.get(ix)?)))
                    .map(|(ix, file)| {
                        let path = file.path.clone();
                        let (name, folder) = split(&file.path);
                        let tone = match file.fate {
                            Fate::New => p.leaf,
                            Fate::Deleted => p.coral,
                            Fate::Changed => p.text,
                        };
                        v_flex()
                            .id(("why-file", ix))
                            .role(Role::Button)
                            .aria_label(file.path.clone())
                            .tab_index(0)
                            .h(px(FILE))
                            .w_full()
                            .px_3()
                            .justify_center()
                            .cursor_pointer()
                            .when(file.path == chosen, |row| row.bg(p.lifted))
                            .hover(|row| row.bg(p.lifted))
                            .aria_selected(file.path == chosen)
                            .focus_visible(|row| row.bg(p.lifted))
                            .tooltip(tip(file_words(file)))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(tone).child(name))
                                    .child(self::agents(&answer, &file.agents, p))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(p.muted)
                                            .child(format!("{}", file.written + file.gone)),
                                    ),
                            )
                            .child(div().truncate().text_xs().text_color(p.faint).child(folder))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_file(&path, cx)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// The same list for narrow windows. It scrolls sideways.
    fn strip(&self, found: &Origins, chosen: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        const MOST: usize = 40;
        let more = found.files.len().saturating_sub(MOST);
        h_flex()
            .id("why-strip")
            .flex_none()
            .w_full()
            .px_3()
            .py_2()
            .gap_1()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(p.line)
            .children(found.files.iter().take(MOST).enumerate().map(|(ix, file)| {
                let path = file.path.clone();
                h_flex()
                    .id(("why-chip", ix))
                    .role(Role::Button)
                    .aria_label(file.path.clone())
                    .tab_index(0)
                    .flex_none()
                    .h(px(24.))
                    .px_2()
                    .rounded(p.corners.normal)
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if file.path == chosen { p.text } else { p.muted })
                    .when(file.path == chosen, |chip| chip.bg(p.lifted))
                    .hover(|chip| chip.text_color(p.text))
                    .aria_selected(file.path == chosen)
                    .focus_visible(|chip| chip.bg(p.lifted).text_color(p.text))
                    .tooltip(tip(format!("{}. {}", file.path, file_words(file))))
                    .child(split(&file.path).0)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_file(&path, cx)))
            }))
            .when(more > 0, |strip| {
                strip.child(kit::note(format!("{more} more in a wider window"), p).flex_none().text_xs())
            })
            .into_any_element()
    }

    fn code(&self, found: &Arc<Origins>, path: &str, past: Option<Millis>, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let Some(at) = found.files.iter().position(|file| file.path == path) else { return div().into_any_element() };
        let story = &found.files[at];
        let answer = found.clone();
        let chosen = self.line(story);
        let font = cx.theme().mono_font_family.clone();
        let head = h_flex()
            .flex_none()
            .h(px(HEAD))
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .id("why-path")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .tooltip(tip(file_words(story)))
                    .child(story.path.clone()),
            )
            .children(story.agents.iter().take(4).filter_map(|agent| {
                Some(
                    h_flex()
                        .flex_none()
                        .gap_1p5()
                        .text_xs()
                        .text_color(p.muted)
                        .child(kit::dot(agent_color(p, *agent)))
                        .child(found.agents.get(*agent)?.name.clone()),
                )
            }));
        let body: AnyElement = if story.rows.is_empty() {
            let text = if story.blind > 0 {
                "The server sent no diff for this file, so its lines are not known."
            } else {
                "Nothing is left of the changes to this file."
            };
            kit::empty(text, p).into_any_element()
        } else {
            uniform_list(
                "why-lines",
                story.rows.len(),
                cx.processor(move |_, range: Range<usize>, _, cx| {
                    let Some(story) = answer.files.get(at) else { return Vec::new() };
                    range
                        .filter_map(|ix| Some((ix, story.rows.get(ix)?)))
                        .map(|(ix, row)| code_row(ix, row, story, &answer, chosen, past, p, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.list)
            .flex_1()
            .min_h_0()
            .font_family(font)
            .into_any_element()
        };
        v_flex()
            .size_full()
            .min_w_0()
            .when(self.width >= STRIP, |pane| pane.child(head))
            .child(body)
            .when(story.blind > 0 && !story.rows.is_empty(), |pane| {
                let edits = plural(story.blind, "edit");
                pane.child(
                    div().flex_none().px_3().py_1().text_xs().text_color(p.amber).child(format!(
                        "The server sent no diff for {edits} here, so lines can be missing or look new."
                    )),
                )
            })
            .into_any_element()
    }

    fn chain(
        &self,
        found: &Origins,
        story: &Story,
        past: Option<Millis>,
        clicked: Option<Spot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::of(cx);
        let Some((line, trace)) = self.line(story).and_then(|line| Some((line, story.traces.get(line)?))) else {
            return kit::empty("Choose a changed line to read why it is there.", p).into_any_element();
        };
        let font = cx.theme().mono_font_family.clone();
        let last = trace.versions.len().saturating_sub(1);
        // While a line is gone, the story told first is the one of its removal.
        let version = self.version.filter(|version| *version <= last && !trace.versions.is_empty());
        let removal = trace.removed.filter(|_| version.is_none());
        let explained = version.unwrap_or(last);
        let edit = removal.or(trace.versions.get(explained).map(|version| version.edit));
        let Some(edit) = edit.and_then(|edit| found.edits.get(edit)) else {
            return kit::empty("No edit on record changed this line.", p).into_any_element();
        };
        let steps = steps(found, trace, edit, removal.is_some(), explained, p);
        let since = |at: Millis| format!("{} in", words::duration(at - found.start));
        // Nothing after the moment being looked at shows, except the clicked item and
        // the later check that belongs to the clicked edit, which stays marked later.
        let steps: Vec<Step> = steps
            .into_iter()
            .filter(|step| {
                !past.is_some_and(|past| step.spot.at > past)
                    || clicked.as_ref() == Some(&step.spot)
                    || clicked.as_ref() == Some(&edit.spot)
            })
            .collect();
        let later = |at: Millis| past.is_some_and(|past| at > past);
        let here = |at: Millis| past == Some(at);

        let text = match trace.versions.get(explained) {
            Some(version) if removal.is_none() => version.text.as_str(),
            _ => trace.text(),
        };
        let shown = if text.trim().is_empty() { "An empty line" } else { text.trim() };
        let question = SharedString::from(format!("About `{}` in @{}: ", shown.replace('`', "'"), story.path));
        let head = v_flex()
            .gap_1()
            .child(
                div()
                    .font_family(font.clone())
                    .text_sm()
                    .line_clamp(2)
                    .when(removal.is_some(), |text| text.line_through().text_color(p.muted))
                    .child(shown.to_owned()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        kit::note(headline(found, trace, version, removal), p).flex_1().min_w_0().truncate().text_xs(),
                    )
                    .child(
                        Button::new("why-ask")
                            .ghost()
                            .xsmall()
                            .label("Ask in chat")
                            .tooltip("Start a question about this line")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let question = question.clone();
                                this.state.update(cx, |_, cx| cx.emit(Signal::Ask(question)));
                            })),
                    ),
            )
            .when(trace.doubt(), |head| {
                let why = if trace.lost {
                    "A later edit no longer found this line, and no edit on record took it out."
                } else {
                    "The file did not look the way this edit's diff says, so what stood here before is a guess."
                };
                head.child(div().text_xs().text_color(p.amber).child(why))
            });

        let count = steps.len();
        let width = match self.width {
            width if width >= BESIDE => (width - FILES_WIDE) * BESIDE_SHARE,
            width if width >= STRIP => width - FILES,
            width => width,
        };
        // Roughly how much text the cut leaves whole, so "Show all" is only offered when it helps.
        let fits = ((width - 60.0) / 6.9).max(20.0) * LINES as f32 * 0.94;
        let rail = steps.into_iter().enumerate().map(|(ix, step)| {
            let long = step.text.chars().count() as f32 > fits;
            let open = self.open.contains(&ix);
            let spot = step.spot.clone();
            let now = here(step.spot.at);
            h_flex()
                .items_stretch()
                .gap_2()
                .when(later(step.spot.at), |row| row.opacity(0.5))
                .child(
                    v_flex()
                        .flex_none()
                        .w(px(9.))
                        .items_center()
                        .child(div().h(px(10.)).w(px(1.)).when(ix > 0, |line| line.bg(p.line_strong)))
                        .child(kit::dot(step.tone))
                        .child(div().flex_1().w(px(1.)).when(ix + 1 < count, |line| line.bg(p.line_strong))),
                )
                .child(
                    v_flex()
                        .id(("why-step", ix))
                        .role(Role::Button)
                        .aria_label(step.label.clone())
                        .tab_index(0)
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .mb_1()
                        .gap_0p5()
                        .rounded(p.corners.normal)
                        .cursor_pointer()
                        .when(now, |step| step.bg(p.lifted))
                        .hover(|step| step.bg(p.lifted))
                        .focus_visible(|step| step.bg(p.lifted))
                        .tooltip(tip("Go to this moment"))
                        .child(
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(step.label.clone()),
                                )
                                .child(div().flex_none().text_color(p.faint).child(since(step.spot.at))),
                        )
                        .when(!step.text.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_sm()
                                    .text_color(p.muted)
                                    .when(long && !open, |text| text.line_clamp(LINES))
                                    .child(step.text.clone()),
                            )
                        })
                        .when(long, |row| {
                            row.child(
                                div()
                                    .id(("why-more", ix))
                                    .role(Role::Button)
                                    .aria_label(if open { "Show less" } else { "Show all" })
                                    .aria_expanded(open)
                                    .tab_index(0)
                                    .text_xs()
                                    .text_color(p.sky)
                                    .hover(|link| link.text_color(p.text))
                                    .focus_visible(|link| link.text_color(p.text))
                                    .child(if open { "Show less" } else { "Show all" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if !this.open.remove(&ix) {
                                            this.open.insert(ix);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .children(step.code.into_iter().map(|(tone, line)| {
                            div().truncate().text_xs().font_family(font.clone()).text_color(tone).child(line)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(&spot, cx))),
                )
        });
        let rail: Vec<Div> = rail.collect();

        v_flex()
            .id("why-chain")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.chain)
            .p_3()
            .gap_3()
            .child(head)
            .child(v_flex().children(rail))
            .when(trace.versions.len() + usize::from(trace.original.is_some()) > 1, |pane| {
                pane.child(self.versions(
                    found,
                    trace,
                    line,
                    removal.is_none().then_some(explained),
                    past,
                    clicked.clone(),
                    p,
                    cx,
                ))
            })
            .child(
                kit::note("Read back from the diffs. Changes made by commands or by hand are not on record.", p)
                    .text_xs()
                    .text_color(p.faint),
            )
            .into_any_element()
    }

    /// Every text the line has had, newest first.
    #[allow(clippy::too_many_arguments)]
    fn versions(
        &self,
        found: &Origins,
        trace: &Trace,
        line: usize,
        explained: Option<usize>,
        past: Option<Millis>,
        clicked: Option<Spot>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let font = cx.theme().mono_font_family.clone();
        let text = move |text: &str, tone: Hsla| {
            let text = if text.trim().is_empty() { "An empty line".to_owned() } else { text.trim().to_owned() };
            div().min_w_0().truncate().text_xs().font_family(font.clone()).text_color(tone).child(text)
        };
        v_flex()
            .gap_1()
            .child(kit::title("Versions of this line", p))
            .children(trace.versions.iter().enumerate().rev().filter_map(|(ix, version)| {
                let edit = found.edits.get(version.edit)?;
                let spot = edit.spot.clone();
                // Versions after the moment being looked at do not show, except the clicked one.
                if past.is_some_and(|past| spot.at > past) && clicked.as_ref() != Some(&spot) {
                    return None;
                }
                let who = found.agents.get(edit.spot.agent)?.name.clone();
                Some(
                    h_flex()
                        .gap_1()
                        .when(past.is_some_and(|past| spot.at > past), |row| row.opacity(0.5))
                        .child(
                            kit::row(("why-version", ix), format!("Version {}", ix + 1), p)
                                .flex_1()
                                .min_w_0()
                                .tooltip(tip("Go to this moment"))
                                .child(kit::dot(agent_color(p, edit.spot.agent)))
                                .child(v_flex().flex_1().min_w_0().child(text(&version.text, p.text)).child(
                                    div().truncate().text_xs().text_color(p.faint).child(format!(
                                        "{who} {}, {} in",
                                        verb(version.how),
                                        words::duration(spot.at - found.start)
                                    )),
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| this.go(&spot, cx))),
                        )
                        .child(
                            Button::new(("why-explain", ix))
                                .ghost()
                                .xsmall()
                                .label("Why")
                                .selected(explained == Some(ix))
                                .tooltip("Read why this version was written")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    (this.line, this.version) = (Some(line), Some(ix));
                                    this.rewind();
                                    cx.notify();
                                })),
                        ),
                )
            }))
            .children(trace.original.as_ref().map(|original| {
                h_flex().gap_2().px_2().py_1().child(kit::dot(p.line_strong)).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(text(original, p.muted))
                        .child(div().text_xs().text_color(p.faint).child("There before the session")),
                )
            }))
    }
}

/// The rows that have a story, with their traces.
fn traced(story: &Story) -> impl DoubleEndedIterator<Item = (usize, usize)> + '_ {
    story.rows.iter().enumerate().filter_map(|(ix, row)| match row {
        Row::Line { state: State::Written(trace) | State::Gone(trace), .. } => Some((ix, *trace)),
        _ => None,
    })
}

#[allow(clippy::too_many_arguments)]
fn code_row(
    ix: usize,
    row: &Row,
    story: &Story,
    found: &Origins,
    chosen: Option<usize>,
    past: Option<Millis>,
    p: Palette,
    cx: &mut Context<Why>,
) -> AnyElement {
    let (number, text, state) = match row {
        Row::Region(range) => {
            let text = match range {
                Some((from, to)) if from == to => format!("Line {from}"),
                Some((from, to)) => format!("Lines {from} to {to}"),
                None => "Place in the file not known".into(),
            };
            return h_flex()
                .h(px(ROW))
                .w_full()
                .px_3()
                .bg(p.raised)
                .text_xs()
                .text_color(p.faint)
                .child(text)
                .into_any_element();
        }
        Row::Line { number, text, state } => (number, text, *state),
    };
    let (trace, mark) = match state {
        State::Same => (None, " "),
        State::Written(trace) => (Some(trace), "+"),
        State::Gone(trace) => (Some(trace), "-"),
    };
    let tint = match state {
        State::Same => None,
        State::Written(_) => Some(p.added),
        State::Gone(_) => Some(p.removed),
    };
    let known = trace.and_then(|ix| story.traces.get(ix));
    let edit = known.and_then(Trace::last_edit).and_then(|edit| found.edits.get(edit));
    let who = edit.map(|edit| edit.spot.agent);
    let later = edit.zip(past).is_some_and(|(edit, past)| edit.spot.at > past);
    // A line whose last edit is after the moment being looked at does not show yet.
    if later {
        return h_flex().h(px(ROW)).w_full().into_any_element();
    }
    let versions = known.map_or(0, |trace| trace.versions.len());
    let selected = trace.is_some() && trace == chosen;
    let line = h_flex()
        .h(px(ROW))
        .w_full()
        .pr_2()
        .text_xs()
        .border_1()
        .border_color(if selected { p.lime } else { gpui_kit::transparent_black() })
        .when_some(tint, |row, tint| row.bg(tint))
        .child(
            h_flex()
                .flex_none()
                .w(px(40.))
                .justify_end()
                .text_color(p.faint)
                .child(number.map_or_else(String::new, |number| number.to_string())),
        )
        .child(
            div()
                .flex_none()
                .ml_2()
                .w(px(3.))
                .h_full()
                .children(who.map(|who| div().size_full().bg(agent_color(p, who)))),
        )
        .child(
            div()
                .flex_none()
                .w(px(26.))
                .text_center()
                .text_color(p.muted)
                .when(versions > 1, |count| count.child(format!("{versions}x"))),
        )
        .child(div().flex_none().w(px(14.)).text_color(p.muted).child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(if trace.is_some() { p.text } else { p.muted })
                .child(SharedString::from(text.replace('\t', "    "))),
        );
    let (Some(trace), Some(known)) = (trace, known) else { return line.into_any_element() };
    line.id(("why-line", ix))
        .role(Role::Button)
        .aria_label(text.clone())
        .aria_selected(selected)
        .cursor_pointer()
        .hover(|row| row.border_color(p.line_strong))
        .tooltip(tip(line_words(found, known)))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            // Pinned, so a later edit elsewhere does not swap the file.
            if this.file.is_none() {
                let path = this.shown(cx).and_then(|(found, _, _)| Some(this.story(&found)?.path.clone()));
                this.file = path;
            }
            this.choose_line(trace, cx);
        }))
        .into_any_element()
}

fn steps(found: &Origins, trace: &Trace, edit: &Edit, removed: bool, version: usize, p: Palette) -> Vec<Step> {
    let name = |agent: usize| found.agents.get(agent).map_or("An agent", |agent| agent.name.as_str());
    let me = name(edit.spot.agent);
    let mut steps = Vec::new();
    if let Some(request) = &edit.request {
        steps.push(Step {
            label: "You asked".into(),
            text: request.text.clone(),
            code: Vec::new(),
            tone: p.accent,
            spot: request.spot.clone(),
        });
    }
    for (ix, brief) in edit.briefs.iter().enumerate() {
        let to = edit.briefs.get(ix + 1).map_or(edit.spot.agent, |next| next.spot.agent);
        let text = if brief.text.is_empty() { brief.title.clone() } else { format!("{}: {}", brief.title, brief.text) };
        steps.push(Step {
            label: format!("{} briefed {}", name(brief.spot.agent), name(to)),
            text,
            code: Vec::new(),
            tone: agent_color(p, brief.spot.agent),
            spot: brief.spot.clone(),
        });
    }
    if let Some(thought) = &edit.thought {
        steps.push(Step {
            label: format!("{me} {}", if thought.said { "said" } else { "thought" }),
            text: thought.text.clone(),
            code: Vec::new(),
            tone: agent_color(p, edit.spot.agent),
            spot: thought.spot.clone(),
        });
    }
    let mut code = Vec::new();
    if removed {
        code.push((p.coral, format!("- {}", trace.text().trim())));
    } else if let Some(now) = trace.versions.get(version) {
        let before = match version.checked_sub(1) {
            Some(before) => Some(trace.versions[before].text.as_str()),
            None => trace.original.as_deref(),
        };
        if now.how == How::Rewrote {
            code.extend(before.map(|before| (p.coral, format!("- {}", before.trim()))));
        }
        code.push((p.leaf, format!("+ {}", now.text.trim())));
    }
    let file = words::file_name(&edit.path);
    let size = format!("+{} \u{2212}{}", edit.additions, edit.deletions);
    steps.push(Step {
        label: if removed {
            format!("{me} took it out of {file}, {size}")
        } else {
            format!("{me} edited {file}, {size}")
        },
        text: if edit.thought.is_none() { "No thinking is on record before it.".into() } else { String::new() },
        code,
        tone: p.leaf,
        spot: edit.spot.clone(),
    });
    let mut check = |check: &Check, later: bool| {
        let (word, tone) = match (check.verdict, later) {
            (Verdict::Passed, true) => ("Later check passed", p.leaf),
            (Verdict::Passed, _) => ("Next check passed", p.leaf),
            (Verdict::Failed, _) => ("Next check failed", p.coral),
            (Verdict::Running, _) => ("Next check is running", p.lime),
        };
        let mut code = vec![(p.muted, format!("$ {}", check.command))];
        code.extend(check.output.lines().map(|line| (p.faint, line.to_owned())));
        steps.push(Step {
            label: format!("{word}, run by {}", name(check.spot.agent)),
            text: String::new(),
            code,
            tone,
            spot: check.spot.clone(),
        });
    };
    if let Some(first) = edit.check.and_then(|ix| found.checks.get(ix)) {
        check(first, false);
    }
    if let Some(passed) = edit.passed.and_then(|ix| found.checks.get(ix)) {
        check(passed, true);
    }
    if edit.check.is_none() {
        steps.push(Step {
            label: "Nothing has checked it yet".into(),
            text: "No test, type check, lint or build has run after this edit.".into(),
            code: Vec::new(),
            tone: p.amber,
            spot: edit.spot.clone(),
        });
    }
    steps
}

fn headline(found: &Origins, trace: &Trace, version: Option<usize>, removal: Option<usize>) -> String {
    let who = |edit: usize| {
        let edit = found.edits.get(edit)?;
        let name = &found.agents.get(edit.spot.agent)?.name;
        Some((name.clone(), words::duration(edit.spot.at - found.start)))
    };
    if let Some((name, at)) = removal.and_then(who) {
        return format!("Taken out by {name}, {at} in");
    }
    let total = trace.versions.len();
    let ix = version.unwrap_or(total.saturating_sub(1));
    let Some((version, (name, at))) = trace.versions.get(ix).and_then(|version| Some((version, who(version.edit)?)))
    else {
        return "There before the session".into();
    };
    let which = if total > 1 { format!("Version {} of {total}: ", ix + 1) } else { String::new() };
    let done = if version.how == How::Rewrote { "rewritten" } else { verb(version.how) };
    let text = format!("{which}{done} by {name}, {at} in");
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or(text)
}

fn verb(how: How) -> &'static str {
    match how {
        How::Added => "added",
        How::Rewrote => "rewrote",
        How::Moved => "moved",
        How::Restored => "put back",
    }
}

fn line_words(found: &Origins, trace: &Trace) -> String {
    let head = headline(found, trace, None, trace.removed);
    match trace.versions.len() {
        0 | 1 => head,
        n => format!("{head}. Written {n} times in this session."),
    }
}

fn file_words(file: &Story) -> String {
    let fate = match file.fate {
        Fate::New => "New file. ",
        Fate::Deleted => "Deleted. ",
        Fate::Changed => "",
    };
    let mut parts = vec![format!("{} written", plural(file.written, "line"))];
    if file.rewritten > 0 {
        parts.push(format!("{} of them more than once", file.rewritten));
    }
    if file.gone > 0 {
        parts.push(format!("{} taken out", file.gone));
    }
    format!("{fate}{} in {}", parts.join(", "), plural(file.edits.len(), "edit"))
}

fn plural(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// Name and folder of a path.
fn split(path: &str) -> (SharedString, SharedString) {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    (name.to_owned().into(), if folder.is_empty() { "Project folder".into() } else { folder.to_owned().into() })
}

fn agents(found: &Origins, who: &[usize], p: Palette) -> Div {
    h_flex().flex_none().gap_0p5().children(
        who.iter().filter(|agent| **agent < found.agents.len()).take(4).map(|who| kit::dot(agent_color(p, *who))),
    )
}

fn agent_color(p: Palette, slot: usize) -> Hsla {
    match slot % 8 {
        0 => p.lime,
        1 => p.sky,
        2 => p.violet,
        3 => p.amber,
        4 => p.leaf,
        5 => p.coral,
        6 => p.accent,
        _ => p.moss,
    }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

impl Render for Why {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let (live, chosen) = (state.is_live(), state.active.is_some());
        let Some((found, past, clicked)) = self.shown(cx) else {
            let text = if chosen { "Reading the session." } else { "Open a session to see where its lines came from." };
            return kit::empty(text, p).into_any_element();
        };
        let Some(story) = self.story(&found) else {
            let text = match (found.open > 0, live) {
                (true, _) => "An agent is writing the first edit. Its lines appear here when it is done.",
                (_, true) => "No agent has changed a file yet. Lines appear here after the first edit.",
                _ => "No file had been changed at this moment.",
            };
            return kit::empty(text, p).into_any_element();
        };
        let path = story.path.clone();
        let code = self.code(&found, &path, past, cx);
        let chain = self.chain(&found, story, past, clicked, cx);
        let (beside, strip) = (self.width >= BESIDE, self.width < STRIP);
        let split = if beside {
            h_flex()
                .size_full()
                .items_stretch()
                .child(div().flex_1().min_w_0().child(code))
                .child(div().flex_none().w(relative(BESIDE_SHARE)).border_l_1().border_color(p.line).child(chain))
                .into_any_element()
        } else {
            // A short file leaves its room to the story.
            let tall = story.rows.len().max(4) as f32 * ROW
                + if strip { 2.0 } else { HEAD + 2.0 }
                + if story.blind > 0 { NOTE } else { 0.0 };
            v_flex()
                .size_full()
                .child(div().h(px(tall)).max_h(relative(ABOVE_SHARE)).flex_none().min_h_0().child(code))
                .child(div().flex_1().min_h_0().border_t_1().border_color(p.line).child(chain))
                .into_any_element()
        };
        let body = if strip {
            v_flex()
                .size_full()
                .child(self.strip(&found, &path, p, cx))
                .child(div().flex_1().min_h_0().child(split))
                .into_any_element()
        } else {
            h_flex()
                .size_full()
                .items_stretch()
                .child(
                    div()
                        .flex_none()
                        .w(px(if beside { FILES_WIDE } else { FILES }))
                        .border_r_1()
                        .border_color(p.line)
                        .child(self.files(&found, &path, p, cx)),
                )
                .child(div().flex_1().min_w_0().child(split))
                .into_any_element()
        };
        let measure = cx.weak_entity();
        let width = self.width;
        v_flex()
            .id("why")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "up" => this.step_line(-1, cx),
                    "down" => this.step_line(1, cx),
                    "left" => this.step_file(-1, cx),
                    "right" => this.step_file(1, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width);
                        if (next - width).abs() > 0.5 {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        this.width = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(past.map(|past| {
                h_flex()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .gap_3()
                    .bg(p.lifted)
                    .text_xs()
                    .child(div().flex_1().min_w_0().child(format!(
                        "The window is at {} into the session. What came later is not shown here.",
                        words::duration(past - found.start)
                    )))
                    .child(Button::new("why-now").ghost().xsmall().label("Back to live").on_click(
                        cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))),
                    ))
            }))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
