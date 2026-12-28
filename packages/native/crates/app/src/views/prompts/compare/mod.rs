//! Two prompts side by side, and what each of them led to.

mod diff;

use std::ops::Range;
use std::time::Duration;

use banyan_client::prompts::compare::{self as pair, End, Run, Sent};
use banyan_client::{Change, Id, store::Store};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, Entity, HighlightStyle, Hsla, SharedString, StyledText, Subscription, Task, Window, div,
    px,
};

use self::diff::Diff;
use super::{Desk, DeskEvent, kit};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "compare",
    name: "Compare",
    about: "Two prompts side by side: which words differ, and what each one led to.",
    group: super::Group::Check,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const SETTLE: Duration = Duration::from_millis(300);
/// Characters shown and compared of each prompt, and shown of an answer.
const LONGEST: usize = 12_000;
/// With fewer words in common than this, marks would cover nearly everything and say nothing.
const RELATED: f64 = 0.35;
/// Files and tools named before the rest is only counted.
const NAMED: usize = 5;

/// What one side holds.
#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Draft,
    Sent(Id),
}

#[derive(Clone)]
struct Choice {
    pick: Pick,
    title: SharedString,
}

impl SearchableListItem for Choice {
    type Value = Pick;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Pick {
        &self.pick
    }
}

type Choices = Entity<SelectState<SearchableVec<Choice>>>;

/// One side, ready to draw.
#[derive(Clone, Default)]
struct Side {
    /// All of it, for putting it in the draft.
    whole: SharedString,
    text: SharedString,
    cut: bool,
    about: SharedString,
    /// None for the draft: it was never sent.
    sent: Option<Sent>,
    run: Option<Run>,
    answer: Option<SharedString>,
}

struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    /// Two more prompts to compare in the demo.
    samples: Option<Store>,
    menus: [Choices; 2],
    picks: [Option<Pick>; 2],
    /// The user picked, so a suggestion must not change it.
    chosen: bool,
    sent: Vec<Sent>,
    sides: [Side; 2],
    diff: Diff,
    alike: f64,
    /// The store changed since the page was made.
    stale: bool,
    work: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let menu = |cx: &mut Context<Self>, window: &mut Window| {
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true))
        };
        let menus = [menu(cx, window), menu(cx, window)];
        let picked = |side: usize| {
            move |this: &mut Self,
                  _: &Choices,
                  SelectEvent::Confirm(pick): &SelectEvent<SearchableVec<Choice>>,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                let Some(pick) = pick.clone() else { return };
                this.picks[side] = Some(pick);
                this.chosen = true;
                this.refresh(Duration::ZERO, window, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&menus[0], window, picked(0)),
            cx.subscribe_in(&menus[1], window, picked(1)),
            cx.subscribe(&desk, |this, _, event, cx| {
                let draft = *event == DeskEvent::Draft && this.picks.contains(&Some(Pick::Draft));
                if draft || *event == DeskEvent::Session {
                    this.outdated(cx);
                }
            }),
            cx.subscribe(&state, |this, _, signal, cx| {
                let changed = matches!(
                    signal,
                    Signal::Playhead | Signal::Store(Change::Sessions | Change::Session(_) | Change::Transcript(_))
                );
                if changed {
                    this.outdated(cx);
                }
            }),
        ];
        let mut this = Self {
            samples: state.read(cx).demo.is_some().then(|| pair::sample(now())),
            desk,
            state,
            menus,
            picks: [None, None],
            chosen: false,
            sent: Vec::new(),
            sides: Default::default(),
            diff: Diff::default(),
            alike: 0.,
            stale: false,
            work: None,
            _subscriptions: subscriptions,
        };
        this.refresh(Duration::ZERO, window, cx);
        this
    }

    /// The page is made again when it is next drawn, so a closed desk costs nothing.
    fn outdated(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.stale, true) {
            cx.notify();
        }
    }

    fn refresh(&mut self, wait: Duration, window: &mut Window, cx: &mut Context<Self>) {
        self.stale = false;
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let Ok((sent, chosen)) = this.update(cx, |this, cx| {
                let state = this.state.read(cx);
                let mut sent = pair::sent(&state.store, state.playhead);
                sent.extend(this.samples.iter().flat_map(|samples| pair::sent(samples, state.playhead)));
                sent.sort_by(|a, b| b.at.total_cmp(&a.at));
                (sent, this.chosen)
            }) else {
                return;
            };
            let (sent, suggested) = cx
                .background_executor()
                .spawn(async move {
                    let suggested = if chosen { None } else { pair::closest(&sent) };
                    (sent, suggested)
                })
                .await;
            let Ok(texts) = this.update_in(cx, |this, window, cx| {
                this.listed(sent, suggested, window, cx);
                this.sides = [this.side(0, cx), this.side(1, cx)];
                [this.sides[0].text.clone(), this.sides[1].text.clone()]
            }) else {
                return;
            };
            let (diff, alike) = cx
                .background_executor()
                .spawn(async move { (diff::words(&texts[0], &texts[1]), pair::likeness(&texts[0], &texts[1])) })
                .await;
            this.update(cx, |this, cx| {
                (this.diff, this.alike) = (diff, alike);
                this.work = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Takes a new list of prompts, and keeps or suggests what is picked.
    fn listed(
        &mut self,
        sent: Vec<Sent>,
        suggested: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let there = |pick: &Pick| match pick {
            Pick::Draft => true,
            Pick::Sent(id) => sent.iter().any(|sent| sent.message == *id),
        };
        for pick in &mut self.picks {
            pick.take_if(|pick| !there(pick));
        }
        if !self.chosen {
            self.picks = match suggested {
                Some((a, b)) => [a, b].map(|ix| Some(Pick::Sent(sent[ix].message.clone()))),
                None => [sent.first().map(|sent| Pick::Sent(sent.message.clone())), Some(Pick::Draft)],
            };
        }
        let fresh = self.sent != sent || self.sent.is_empty();
        self.sent = sent;
        for (side, menu) in self.menus.iter().enumerate() {
            let pick = self.picks[side].clone();
            let choices = fresh.then(|| self.choices(side));
            menu.update(cx, |menu, cx| {
                if let Some(choices) = choices {
                    menu.set_items(SearchableVec::new(choices), window, cx);
                }
                if menu.selected_value() != pick.as_ref() || fresh {
                    match &pick {
                        Some(pick) => menu.set_selected_value(pick, window, cx),
                        None => menu.set_selected_index(None, window, cx),
                    }
                }
            });
        }
    }

    /// The draft is offered on the second side only: comparing it with itself says nothing.
    fn choices(&self, side: usize) -> Vec<Choice> {
        let draft = (side == 1).then(|| Choice { pick: Pick::Draft, title: "The draft".into() });
        let sent =
            self.sent.iter().map(|sent| Choice { pick: Pick::Sent(sent.message.clone()), title: sent.label().into() });
        draft.into_iter().chain(sent).collect()
    }

    fn side(&self, side: usize, cx: &Context<Self>) -> Side {
        let state = self.state.read(cx);
        let sent = match &self.picks[side] {
            None => return Side::default(),
            Some(Pick::Draft) => None,
            Some(Pick::Sent(id)) => self.sent.iter().find(|sent| sent.message == *id).cloned(),
        };
        let whole: SharedString = match &sent {
            Some(sent) => sent.text.clone().into(),
            None => self.desk.read(cx).text(cx),
        };
        let about = match &sent {
            Some(sent) if sent.title.is_empty() => "From an untitled session".into(),
            Some(sent) => format!("From {}", sent.title).into(),
            None => "The draft below, as you write it".into(),
        };
        let stores = || std::iter::once(&state.store).chain(&self.samples);
        let run = sent.as_ref().and_then(|sent| stores().find_map(|store| pair::run(store, sent, state.playhead)));
        let answer = run.as_ref().and_then(|run| run.answer.as_deref()).map(|text| {
            let (text, cut) = shortened(text);
            if cut { format!("{text}\n\n…").into() } else { SharedString::from(text.to_owned()) }
        });
        let (text, cut) = shortened(&whole);
        Side { text: text.to_owned().into(), whole, cut, about, sent, run, answer }
    }

    fn suggest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = false;
        self.refresh(Duration::ZERO, window, cx);
    }

    /// The draft next to the sent prompt it is most like.
    fn against_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let near = pair::nearest(&self.sent, &self.desk.read(cx).text(cx));
        let near = near.and_then(|ix| self.sent.get(ix)).or(self.sent.first());
        self.picks = [near.map(|sent| Pick::Sent(sent.message.clone())), Some(Pick::Draft)];
        self.chosen = true;
        self.refresh(Duration::ZERO, window, cx);
    }

    fn take(&self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.sides[side].whole.clone();
        self.desk.update(cx, |desk, cx| {
            let fresh = desk.text(cx).trim().is_empty();
            desk.add(&text, window, cx);
            desk.say(if fresh { "It is in the draft." } else { "Added at the end of the draft." }, cx);
        });
    }

    fn text(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let side = &self.sides[ix];
        let (name, ranges, color) = if ix == 0 { ("A", &self.diff.a, p.removed) } else { ("B", &self.diff.b, p.added) };
        let empty = side.text.trim().is_empty();
        let body: AnyElement = if self.picks[ix].is_none() {
            kit::hint("Pick a prompt above.", p).into_any_element()
        } else if empty {
            kit::hint("The draft is empty. Write something below to compare it.", p).into_any_element()
        } else {
            // The marks may be a moment older than the text while a new comparison is made.
            let ranges = if self.alike < RELATED { &[][..] } else { ranges };
            let marks = ranges.iter().filter(|at| side.text.get((*at).clone()).is_some()).cloned();
            let marks = marks
                .map(|at: Range<usize>| (at, HighlightStyle { background_color: Some(color), ..Default::default() }));
            div().text_sm().child(StyledText::new(side.text.clone()).with_highlights(marks)).into_any_element()
        };
        let drafted = self.picks[ix] == Some(Pick::Draft);
        column(p)
            .child(
                h_flex()
                    .gap_2()
                    .child(kit::tag(name, p.text, p))
                    .child(kit::small(side.about.clone(), p).flex_1().min_w_0().truncate())
                    .when(!drafted && self.picks[ix].is_some(), |head| {
                        head.child(
                            Button::new(("compare-use", ix))
                                .ghost()
                                .xsmall()
                                .label(if ix == 0 { "Use A" } else { "Use B" })
                                .tooltip("Put this prompt in the draft")
                                .on_click(cx.listener(move |this, _, window, cx| this.take(ix, window, cx))),
                        )
                    }),
            )
            .child(div().id(("compare-text", ix)).w_full().max_h(px(220.)).overflow_y_scroll().child(body))
            .when(side.cut, |column| column.child(kit::small("Only the start is shown and compared.", p)))
    }

    /// One line of the table.
    fn line(&self, label: &'static str, p: Palette, value: impl Fn(&Run) -> Option<(SharedString, Hsla)>) -> Div {
        let cell = |side: &Side| {
            let known = side.run.as_ref().filter(|run| run.is_known()).and_then(&value);
            let (text, color) = known.unwrap_or(if side.sent.is_some() {
                ("Not known".into(), p.faint)
            } else {
                ("Not sent yet".into(), p.faint)
            });
            div().flex_1().min_w_0().text_sm().text_color(color).child(text)
        };
        h_flex()
            .w_full()
            .items_start()
            .gap_2()
            .py(px(3.))
            .border_t_1()
            .border_color(p.line)
            .child(div().w(px(84.)).flex_none().text_sm().text_color(p.muted).child(label))
            .child(cell(&self.sides[0]))
            .child(cell(&self.sides[1]))
    }

    fn table(&self, p: Palette) -> Div {
        let plain = |text: String| Some((SharedString::from(text), p.text));
        let head = |name: &'static str| div().flex_1().min_w_0().text_xs().text_color(p.muted).child(name);
        v_flex()
            .w_full()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .pb(px(3.))
                    .child(div().w(px(84.)).flex_none())
                    .child(head("A"))
                    .child(head("B")),
            )
            .child(self.line("Outcome", p, |run| {
                let end = run.end?;
                let color = match end {
                    End::Finished => p.leaf,
                    End::Failed => p.coral,
                    End::Running => p.lime,
                    End::Stopped | End::Continued => p.text,
                };
                let text = match &run.error {
                    Some(error) => format!("{}: {}", end.label(), error.chars().take(160).collect::<String>()),
                    None => end.label().to_owned(),
                };
                Some((text.into(), color))
            }))
            .child(self.line("Time", p, |run| match run.took {
                Some(took) => plain(words::duration(took)),
                None if run.end == Some(End::Running) => Some(("Not finished".into(), p.muted)),
                None => None,
            }))
            .child(self.line("Cost", p, |run| plain(format!("{}{}", pair::money(run.cost?), so_far(run)))))
            .child(self.line("Tokens", p, |run| {
                let tokens = run.tokens?;
                let fresh = tokens.input + tokens.output + tokens.reasoning;
                plain(format!(
                    "{} ({} new, the rest from the cache){}",
                    pair::count(tokens.total()),
                    pair::count(fresh),
                    so_far(run)
                ))
            }))
            .child(self.line("Steps", p, |run| {
                let agents = match run.agents {
                    0 => String::new(),
                    1 => ", with 1 subagent".to_owned(),
                    agents => format!(", with {agents} subagents"),
                };
                plain(format!("{}{agents}{}", run.steps, so_far(run)))
            }))
            .child(self.line("Model", p, |run| (!run.models.is_empty()).then(|| plain(run.models.join(", ")))?))
            .child(self.line("Tools", p, |run| {
                let total: usize = run.tools.values().sum();
                if total == 0 {
                    return Some(("None used".into(), p.muted));
                }
                let names = run.tools.iter().map(|(name, count)| match count {
                    1 => name.clone(),
                    _ => format!("{name} {count} times"),
                });
                plain(some(names.collect()))
            }))
            .child(self.line("Files", p, |run| {
                if run.files.is_empty() {
                    return Some(("None edited".into(), p.muted));
                }
                let names = some(run.files.iter().map(|path| words::file_name(path)).collect());
                plain(format!("{} edited: {names}", run.files.len()))
            }))
    }

    fn answer(&self, ix: usize, p: Palette) -> Div {
        let side = &self.sides[ix];
        let body = match (&side.answer, &side.sent) {
            (Some(answer), Some(sent)) => {
                let id = SharedString::from(format!("compare-answer-{ix}-{}", sent.message));
                div().text_sm().child(TextView::markdown(id, answer.clone())).into_any_element()
            }
            (None, Some(_)) => kit::hint("No answer is loaded.", p).into_any_element(),
            (_, None) => kit::hint("Not sent yet.", p).into_any_element(),
        };
        column(p)
            .child(h_flex().child(kit::tag(if ix == 0 { "A" } else { "B" }, p.text, p)))
            .child(div().id(("compare-said", ix)).w_full().max_h(px(260.)).overflow_y_scroll().child(body))
    }

    fn summary(&self, p: Palette) -> AnyElement {
        let [a, b] = &self.sides;
        if a.text.trim().is_empty() || b.text.trim().is_empty() {
            return div().into_any_element();
        }
        let text = if a.whole == b.whole {
            "The two prompts are the same.".to_owned()
        } else if self.diff == Diff::default() {
            "The two prompts differ only in spacing, or past the part shown.".to_owned()
        } else if self.alike < RELATED {
            let text = "These two have little in common, so the words that differ are not marked.";
            return kit::small(text, p).into_any_element();
        } else {
            format!("About {:.0}% of the words are in both.", self.alike * 100.)
        };
        let swatch = |color, label: &'static str| {
            h_flex()
                .gap(px(5.))
                .child(div().size(px(10.)).rounded(px(3.)).bg(color).border_1().border_color(p.line_strong))
                .child(kit::small(label, p))
        };
        h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .child(kit::small(text, p))
            .child(swatch(p.removed, "Only in A"))
            .child(swatch(p.added, "Only in B"))
            .into_any_element()
    }

    fn notes(&self, p: Palette) -> Vec<Div> {
        let mut notes = Vec::new();
        for (name, side) in ["A", "B"].into_iter().zip(&self.sides) {
            let Some(run) = &side.run else { continue };
            if run.unread > 0 {
                let agents =
                    if run.unread == 1 { "1 subagent".to_owned() } else { format!("{} subagents", run.unread) };
                notes.push(kit::small(format!("{name}: {agents} not loaded, so that work is not counted."), p));
            }
        }
        notes
    }
}

/// A half of the page that goes under the other one when there is no room beside it.
fn column(p: Palette) -> Div {
    kit::card(p).w_auto().flex_1().min_w(px(230.))
}

fn halves(a: Div, b: Div) -> Div {
    div().flex().flex_wrap().w_full().gap_2().child(a).child(b)
}

fn so_far(run: &Run) -> &'static str {
    if run.end == Some(End::Running) { " so far" } else { "" }
}

fn some(names: Vec<String>) -> String {
    let more = names.len().saturating_sub(NAMED);
    let mut text = names.into_iter().take(NAMED).collect::<Vec<_>>().join(", ");
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    text
}

/// The start of a text, and whether there was more.
fn shortened(text: &str) -> (&str, bool) {
    text.char_indices().nth(LONGEST).map_or((text, false), |(end, _)| (&text[..end], true))
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale {
            self.refresh(SETTLE, window, cx);
        }
        let p = Palette::of(cx);
        if self.sent.is_empty() {
            let text = if self.work.is_some() {
                "Reading your prompts."
            } else {
                "No sent prompts are loaded. Open a session you have written in, then come back."
            };
            return kit::fixed().child(kit::empty(text, p)).into_any_element();
        }
        let menu = |ix: usize| {
            h_flex().flex_1().min_w(px(230.)).gap_2().child(kit::tag(if ix == 0 { "A" } else { "B" }, p.text, p)).child(
                div().flex_1().min_w_0().child(
                    Select::new(&self.menus[ix])
                        .small()
                        .placeholder("Pick a prompt")
                        .search_placeholder("Search your prompts")
                        .accessibility_label(if ix == 0 { "Prompt A" } else { "Prompt B" }),
                ),
            )
        };
        let alone = self.sent.len() < 2;
        kit::page("compare-page")
            .child(
                kit::bar()
                    .child(
                        Button::new("compare-suggest")
                            .xsmall()
                            .label("Most alike")
                            .disabled(alone)
                            .tooltip("Pick the two sent prompts that share the most words")
                            .on_click(cx.listener(|this, _, window, cx| this.suggest(window, cx))),
                    )
                    .child(
                        Button::new("compare-draft")
                            .xsmall()
                            .label("The draft and its closest")
                            .tooltip("Compare the draft with the sent prompt most like it")
                            .on_click(cx.listener(|this, _, window, cx| this.against_draft(window, cx))),
                    )
                    .child(kit::small("From the sessions opened since the app started.", p)),
            )
            .child(div().flex().flex_wrap().w_full().gap_2().child(menu(0)).child(menu(1)))
            .child(self.summary(p))
            .child(halves(self.text(0, p, cx), self.text(1, p, cx)))
            .child(kit::heading("What each one led to"))
            .child(self.table(p))
            .children(self.notes(p))
            .child(kit::heading("The last answer"))
            .child(halves(self.answer(0, p), self.answer(1, p)))
            .into_any_element()
    }
}
