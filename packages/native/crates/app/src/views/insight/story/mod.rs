//! The open session told in chapters, as a column to read.

mod save;

use std::collections::HashSet;
use std::sync::Arc;

use banyan_client::insight::case::Case;
use banyan_client::insight::story::{Change, Chapter, Line, Mark, Quote, Story, Tone, tell};
use banyan_client::{Id, Millis, Outcome};
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, FontWeight, HighlightStyle, Hsla, Role, ScrollHandle, SharedString,
    Stateful, StyledText, Subscription, Task, Window, div, px, relative,
};

use self::save::Saving;
use super::{kit, study::Study};
use crate::state::{AppState, now};
use crate::theme::Palette;
use crate::words::duration;

/// Lines of a diff shown in the column. The review desk shows the rest.
const DIFF_LINES: usize = 60;
const LANES: usize = 8;
const WIDTH: f32 = 680.;

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| StoryView::new(state, cx)).into()
}

pub(super) struct StoryView {
    state: Entity<AppState>,
    study: Entity<Study<Story>>,
    /// The story to its latest step. While the user looks back, its later chapters show as titles.
    whole: Option<Arc<Story>>,
    telling: Option<Task<()>>,
    scroll: ScrollHandle,
    /// Open diffs, by chapter and place in its files.
    unfolded: HashSet<(usize, usize)>,
    saving: Saving,
    _subscriptions: Vec<Subscription>,
}

impl StoryView {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let study = Study::new(state.clone(), cx, |case, moment| tell(&case, moment));
        let subscriptions = vec![cx.observe(&study, |this, study, cx| {
            let answer = study.read(cx).answer.clone();
            let looking_back = this.state.read(cx).playhead.is_some();
            if answer.is_none() {
                this.whole = None;
                this.unfolded.clear();
                this.saving = Saving::default();
            } else if !looking_back {
                this.whole = answer;
            } else if this.whole.is_none() {
                this.tell_whole(cx);
            }
            cx.notify();
        })];
        Self {
            state,
            study,
            whole: None,
            telling: None,
            scroll: ScrollHandle::new(),
            unfolded: HashSet::new(),
            saving: Saving::default(),
            _subscriptions: subscriptions,
        }
    }

    fn tell_whole(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(case) = state.active.as_ref().and_then(|id| Case::from_store(&state.store, id)) else { return };
        let told = cx.background_executor().spawn(async move { Arc::new(tell(&case, now())) });
        self.telling = Some(cx.spawn(async move |this, cx| {
            let whole = told.await;
            this.update(cx, |this, cx| {
                this.whole = Some(whole);
                cx.notify();
            })
            .ok();
        }));
    }

    fn go(&self, session: &Id, at: Option<Millis>, cx: &mut App) {
        kit::go_to(&self.state, session, at, cx);
    }

    fn header(&self, story: &Story, p: Palette, cx: &mut Context<Self>) -> Div {
        let (state, tone) = match story.outcome {
            _ if story.running => ("Running", p.lime),
            Some(Outcome::Succeeded) => ("Finished", p.moss),
            Some(Outcome::Failed) => ("Failed", p.coral),
            Some(Outcome::Interrupted) => ("Stopped", p.amber),
            None => ("No end reported", p.muted),
        };
        let facts = [
            duration(story.to - story.from),
            kit::money(story.cost),
            format!("{} agent{}", story.cast.len(), if story.cast.len() == 1 { "" } else { "s" }),
        ];
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(story.title.clone()))
                    .child(prose(&story.summary, p, cx).text_color(p.muted)),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .text_sm()
                    .text_color(p.muted)
                    .child(h_flex().gap_2().text_color(tone).child(kit::dot(tone)).child(state))
                    .children(facts.map(|fact| div().child(fact)))
                    .child(div().flex_1())
                    .when(!self.saving.asking, |row| {
                        row.child(Button::new("story-save").small().label("Save as a web page").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.saving.ask();
                                cx.notify();
                            },
                        )))
                    }),
            )
            .children(self.save_card(story, p, cx))
            .children(strip(story, p))
            .when(story.unplaced > 0.0, |head| {
                let rest = kit::money(story.unplaced);
                head.child(
                    kit::note(format!("{rest} of the cost belongs to no step that is loaded here."), p).text_xs(),
                )
            })
    }

    fn chapter(&self, story: &Story, ix: usize, chapter: &Chapter, p: Palette, cx: &mut Context<Self>) -> Div {
        let color = tint(chapter.tone, p);
        let who = chapter.who.iter().filter_map(|ix| story.cast.get(*ix));
        let names: Vec<&str> = who.clone().map(|actor| actor.name.as_str()).collect();
        let session = who.clone().next().map(|actor| actor.session.clone());
        let since = chapter.from - story.from;
        let start = if since < 1_000.0 { "at the start".into() } else { format!("{} in", duration(since)) };
        let took = match chapter.open {
            true => "still going".to_owned(),
            false => format!("took {}", duration(chapter.to - chapter.from)),
        };
        let mut facts = vec![start, took];
        facts.extend(chapter.cost.map(kit::money));
        facts.push(names.join(", "));
        let to = chapter.to;
        let title = div()
            .id(("story-title", ix))
            .role(Role::Button)
            .aria_label(format!("Go to {}", chapter.title))
            .tab_index(0)
            .cursor_pointer()
            .text_lg()
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|title| title.text_color(p.lime))
            .tooltip(tip("See this chapter in the chat"))
            .child(chapter.title.clone())
            .when_some(session, |title, session| {
                title.on_click(cx.listener(move |this, _, _, cx| this.go(&session, Some(to), cx)))
            });
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(p.muted)
                            .child(kit::dot(color))
                            .child(div().flex_none().text_color(color).child(chapter.tone.label()))
                            .child(div().min_w_0().truncate().child(facts.join("  \u{b7}  "))),
                    )
                    .child(title),
            )
            .children(chapter.asked.as_ref().map(|asked| self.quote(("story-asked", ix), asked, p.lime, p, cx)))
            .when(!chapter.prose.text.is_empty(), |col| col.child(prose(&chapter.prose, p, cx)))
            .children(
                chapter
                    .quotes
                    .iter()
                    .enumerate()
                    .map(|(place, quote)| self.quote(("story-quote", ix * 100 + place), quote, p.line_strong, p, cx)),
            )
            .children(chapter.turning.as_ref().map(|turning| {
                let (session, at) = (turning.session.clone(), turning.at);
                let line = Line::new("Turning point: ");
                let by = line.text.len();
                let mut line = line;
                line.text += &turning.text.text;
                line.marks = turning.text.marks.iter().map(|(r, mark)| (r.start + by..r.end + by, *mark)).collect();
                kit::row(("story-turn", ix), "Go to the turning point", p)
                    .border_1()
                    .border_color(p.line)
                    .py_2()
                    .tooltip(tip("Go to this step"))
                    .child(kit::dot(p.leaf))
                    .child(prose(&line, p, cx).flex_1().min_w_0())
                    .on_click(cx.listener(move |this, _, _, cx| this.go(&session, Some(at), cx)))
            }))
            .when(!chapter.files.is_empty(), |col| {
                let files = chapter.files.iter().enumerate();
                col.child(v_flex().children(files.map(|(place, file)| self.file(ix, place, file, p, cx))))
            })
    }

    fn quote(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        quote: &Quote,
        edge: Hsla,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (session, at) = (quote.session.clone(), quote.at);
        v_flex()
            .id(id)
            .role(Role::Button)
            .aria_label(format!("{} said: {}", quote.by, quote.text))
            .tab_index(0)
            .cursor_pointer()
            .pl_3()
            .py_1()
            .border_l_2()
            .border_color(edge)
            .hover(|quote| quote.bg(p.lifted))
            .tooltip(tip("Go to where this was written"))
            .child(div().text_xs().text_color(p.muted).child(quote.by.clone()))
            .child(prose(&Line::new(&quote.text), p, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.go(&session, Some(at), cx)))
    }

    fn file(&self, chapter: usize, place: usize, file: &Change, p: Palette, cx: &mut Context<Self>) -> Div {
        let key = (chapter, place);
        let open = self.unfolded.contains(&key);
        let (session, at) = (file.session.clone(), file.at);
        let known = !file.patches.is_empty();
        let id = chapter * 1000 + place;
        v_flex()
            .child(
                kit::row(("story-file", id), file.path.clone(), p)
                    .group("file")
                    .text_sm()
                    .aria_expanded(open)
                    .child(
                        Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                            .xsmall()
                            .text_color(if known { p.muted } else { p.line }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .child(file.path.clone()),
                    )
                    .when(file.additions > 0, |row| {
                        row.child(div().flex_none().text_color(p.leaf).child(format!("+{}", file.additions)))
                    })
                    .when(file.deletions > 0, |row| {
                        row.child(div().flex_none().text_color(p.coral).child(format!("\u{2212}{}", file.deletions)))
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(("story-step", id))
                            .role(Role::Button)
                            .aria_label("Go to the edit")
                            .tab_index(0)
                            .flex_none()
                            .text_xs()
                            .text_color(p.muted)
                            .hover(|link| link.text_color(p.text))
                            .child("Go to the edit")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.go(&session, Some(at), cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.unfolded.remove(&key) {
                            this.unfolded.insert(key);
                        }
                        cx.notify();
                    })),
            )
            .when(open, |col| col.child(diff(file, p, cx)))
    }

    /// One mark per chapter. The mark of the chapter being read is wider.
    fn rail(&self, titles: Vec<(String, Hsla, bool)>, p: Palette, cx: &mut Context<Self>) -> Div {
        let reading = self.scroll.top_item().checked_sub(1);
        let marks = titles.into_iter().enumerate().map(|(ix, (title, color, later))| {
            let here = reading == Some(ix);
            h_flex()
                .id(("story-mark", ix))
                .role(Role::Button)
                .aria_label(format!("Chapter {}: {title}", ix + 1))
                .tab_index(0)
                .flex_1()
                .max_h(px(26.))
                .min_h(px(8.))
                .w_full()
                .justify_center()
                .cursor_pointer()
                .rounded(px(4.))
                .hover(|mark| mark.bg(p.lifted))
                .tooltip(tip(format!("{}. {title}", ix + 1)))
                .child(div().h(px(4.)).w(px(if here { 22. } else { 12. })).rounded_full().bg(if later {
                    p.line_strong
                } else {
                    color
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scroll.scroll_to_top_of_item(ix + 1);
                    cx.notify();
                }))
        });
        v_flex().flex_none().w(px(36.)).h_full().pt_4().pb_2().px_1().border_r_1().border_color(p.line).children(marks)
    }
}

impl Render for StoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(story) = self.study.read(cx).answer.clone() else {
            let text = match self.state.read(cx).active {
                Some(_) => "Reading the session.",
                None => "Open a session to read its story.",
            };
            return kit::empty(text, p).into_any_element();
        };
        let looking_back = self.state.read(cx).playhead.is_some();
        let end = story.chapters.last().map_or(story.from, |chapter| chapter.from);
        let later: Vec<(String, Id, Millis)> = self
            .whole
            .iter()
            .filter(|_| looking_back)
            .flat_map(|whole| {
                whole
                    .chapters
                    .iter()
                    .filter(|chapter| chapter.from > end.max(story.to))
                    .map(move |chapter| (whole, chapter))
            })
            .filter_map(|(whole, chapter)| {
                let session = whole.cast.get(*chapter.who.first()?)?.session.clone();
                Some((chapter.title.clone(), session, chapter.to))
            })
            .collect();
        if story.chapters.is_empty() && later.is_empty() {
            let text = "There is nothing to tell yet. The story begins with the first message.";
            return kit::empty(text, p).into_any_element();
        }
        let marks = story.chapters.iter().map(|chapter| (chapter.title.clone(), tint(chapter.tone, p), false));
        let marks = marks.chain(later.iter().map(|(title, ..)| (title.clone(), p.faint, true))).collect();
        let column =
            |child: AnyElement| h_flex().w_full().justify_center().child(div().w_full().max_w(px(WIDTH)).child(child));
        let mut parts: Vec<AnyElement> = vec![self.header(&story, p, cx).into_any_element()];
        for (ix, chapter) in story.chapters.iter().enumerate() {
            parts.push(self.chapter(&story, ix, chapter, p, cx).into_any_element());
        }
        for (ix, (title, session, to)) in later.into_iter().enumerate() {
            let row = kit::row(("story-later", ix), title.clone(), p)
                .px_0()
                .text_color(p.faint)
                .tooltip(tip("Go on to this chapter"))
                .child(kit::dot(p.line_strong))
                .child(div().min_w_0().truncate().child(title))
                .on_click(cx.listener(move |this, _, _, cx| this.go(&session, Some(to), cx)));
            parts.push(row.into_any_element());
        }
        parts.push(self.ending(&story, looking_back, p, cx).into_any_element());
        h_flex()
            .size_full()
            .items_start()
            .child(self.rail(marks, p, cx))
            .child(
                v_flex()
                    .id("story-page")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_5()
                    .py_5()
                    .gap_6()
                    .children(parts.into_iter().map(column)),
            )
            .into_any_element()
    }
}

impl StoryView {
    fn ending(&self, story: &Story, looking_back: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let whole = story.ending.iter().cloned().fold(Line::default(), Line::join);
        let title = match (looking_back, story.running) {
            (true, _) => "Where it stood at this moment",
            (false, true) => "Where it stands",
            (false, false) => "How it ended",
        };
        v_flex()
            .pt_4()
            .pb_8()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(prose(&whole, p, cx))
            .when(looking_back, |end| {
                end.child(h_flex().child(
                    Button::new("story-now").small().label("Back to the latest step").on_click(
                        cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))),
                    ),
                ))
            })
    }
}

fn tint(tone: Tone, p: Palette) -> Hsla {
    match tone {
        Tone::Asked => p.lime,
        Tone::Looked => p.sky,
        Tone::Changed => p.leaf,
        Tone::Checked => p.moss,
        Tone::Recovered => p.amber,
        Tone::Failed => p.coral,
        Tone::Handed | Tone::Said => p.violet,
    }
}

pub(super) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// A paragraph with its code in the code font.
pub(super) fn prose(line: &Line, p: Palette, cx: &App) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let code = || line.marks.iter().filter(|(range, mark)| *mark == Mark::Code && !range.is_empty());
    let styles = code()
        .map(|(range, _)| (range.clone(), HighlightStyle { background_color: Some(p.lifted), ..Default::default() }));
    let fonts = code().map(|(range, _)| (range.clone(), mono.clone()));
    let text = StyledText::new(line.text.clone()).with_highlights(styles).with_font_family_overrides(fonts);
    div().line_height(relative(1.55)).child(text)
}

fn diff(file: &Change, p: Palette, cx: &App) -> Div {
    let header = |line: &&str| !["Index: ", "====", "--- ", "+++ "].iter().any(|start| line.starts_with(start));
    let lines: Vec<&str> = file.patches.iter().flat_map(|patch| patch.lines()).filter(header).collect();
    let more = lines.len().saturating_sub(DIFF_LINES);
    let rows = lines.iter().take(DIFF_LINES).map(|line| {
        let (text, back) = match line.chars().next() {
            Some('+') => (p.text, Some(p.added)),
            Some('-') => (p.text, Some(p.removed)),
            Some('@') => (p.faint, None),
            _ => (p.muted, None),
        };
        div()
            .px_3()
            .w_full()
            .truncate()
            .text_color(text)
            .when_some(back, |row, back| row.bg(back))
            .child(if line.is_empty() { " ".to_owned() } else { (*line).to_owned() })
    });
    v_flex()
        .my_1()
        .py_1()
        .rounded(px(6.))
        .border_1()
        .border_color(p.line)
        .overflow_hidden()
        .text_xs()
        .line_height(relative(1.6))
        .font_family(cx.theme().mono_font_family.clone())
        .children(rows)
        .when(file.patches.is_empty(), |card| card.child(div().px_3().child("The server sent no diff for this edit.")))
        .when(more > 0, |card| {
            card.child(
                div().px_3().text_color(p.muted).child(format!("{more} more lines. The Review stage shows them all.")),
            )
        })
}

/// Who was at work when, on a line where long silences are cut short.
fn strip(story: &Story, p: Palette) -> Option<Div> {
    let strip = &story.strip;
    if strip.lanes.is_empty() {
        return None;
    }
    let lanes = strip.lanes.iter().take(LANES).map(|lane| {
        let track = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(10.))
            .rounded(px(2.))
            .bg(p.lifted)
            .children(
                strip.cuts.iter().map(|at| div().absolute().top_0().h_full().w(px(1.)).bg(p.faint).left(relative(*at))),
            )
            .children(lane.spans.iter().map(|(from, to)| {
                let span = div().absolute().top(px(2.)).h(px(6.)).min_w(px(2.)).bg(p.sky);
                span.left(relative(*from)).w(relative(to - from))
            }))
            .children(
                lane.failures
                    .iter()
                    .map(|at| div().absolute().top_0().h_full().w(px(2.)).bg(p.coral).left(relative(at.min(0.995)))),
            );
        h_flex()
            .gap_3()
            .child(div().w(px(112.)).flex_none().truncate().text_xs().text_color(p.muted).child(lane.name.clone()))
            .child(track)
    });
    let failed = strip.lanes.iter().any(|lane| !lane.failures.is_empty());
    let more = strip.lanes.len().saturating_sub(LANES);
    let mut key = Vec::new();
    if failed {
        key.push("Red marks are calls that failed.".to_owned());
    }
    if !strip.cuts.is_empty() {
        key.push("Thin lines are long silences, cut short.".to_owned());
    }
    if more > 0 {
        key.push(format!("{more} more agents are not drawn."));
    }
    Some(
        v_flex()
            .gap_1()
            .children(lanes)
            .when(!key.is_empty(), |col| col.child(div().pt_1().text_xs().text_color(p.faint).child(key.join(" ")))),
    )
}
