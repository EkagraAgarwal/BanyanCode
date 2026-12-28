//! Answers an agent's message point by point, and writes the reply from the answers.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use banyan_client::prompts::reply::{self as logic, Answers, Count, Kind, Point, Said, Verdict};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, kit};
use crate::state::{Signal, now};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "reply",
    name: "Answer in points",
    about: "Answer each point of an agent's message, and get one tidy reply.",
    group: super::Group::Next,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Text that streams in changes the points at most this often.
const SETTLE: Duration = Duration::from_millis(250);
const QUOTED: usize = 260;
const CODE_LINES: usize = 4;

/// The answers to one message. They are kept until the app closes.
#[derive(Default)]
struct Page {
    answers: Answers,
    leave_rest: bool,
    fields: HashMap<u64, Field>,
    open: HashSet<u64>,
    /// The reply as it was put in the draft, so writing again replaces it.
    written: Option<String>,
}

struct Field {
    input: Entity<TextareaState>,
    _subscription: Subscription,
}

pub struct View {
    desk: Entity<Desk>,
    said: Rc<Vec<Said>>,
    /// The message the user chose in each session. Without one it is the newest.
    picked: HashMap<Id, Id>,
    pages: HashMap<Id, Page>,
    current: Option<Id>,
    points: Rc<Vec<Point>>,
    order: Rc<Vec<usize>>,
    count: Count,
    /// The list of messages shows in place of the points.
    picking: bool,
    settling: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Session => {
                    this.picking = false;
                    this.refresh(window, cx);
                }
                DeskEvent::Handed(_) => {
                    if let Some(page) = this.current.as_ref().and_then(|id| this.pages.get_mut(id)) {
                        page.written = None;
                    }
                    cx.notify();
                }
                DeskEvent::Draft => {}
            }),
            cx.subscribe_in(&state, window, |this, state, signal, window, cx| match signal {
                Signal::Active | Signal::Focus | Signal::Playhead => this.refresh(window, cx),
                Signal::Store(Change::Transcript(session) | Change::Message { session, .. })
                    if state.read(cx).shown() == Some(session) =>
                {
                    this.refresh_soon(window, cx);
                }
                _ => {}
            }),
        ];
        let mut view = Self {
            desk,
            said: Rc::default(),
            picked: HashMap::new(),
            pages: HashMap::new(),
            current: None,
            points: Rc::default(),
            order: Rc::default(),
            count: Count::default(),
            picking: false,
            settling: None,
            _subscriptions: subscriptions,
        };
        view.refresh(window, cx);
        view
    }

    fn session(&self, cx: &App) -> Option<Id> {
        self.desk.read(cx).state.read(cx).shown().cloned()
    }

    fn refresh_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settling.is_some() {
            return;
        }
        self.settling = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update_in(cx, |this, window, cx| {
                this.settling = None;
                this.refresh(window, cx);
            })
            .ok();
        }));
    }

    /// Reads the open session again and shows the points of the chosen message.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session(cx);
        let said = {
            let state = self.desk.read(cx).state.read(cx);
            session
                .as_ref()
                .and_then(|session| state.store.transcript(session))
                .map(|transcript| logic::said(&transcript.messages, state.playhead.unwrap_or(f64::INFINITY)))
                .unwrap_or_default()
        };
        #[rustfmt::skip] let mut said = said;
        if let Ok(text) = std::env::var("WI_SAMPLE") {
            said.push(Said { id: "wi".into(), at: now(), text });
        } // TEMP
        let picked = session.and_then(|session| self.picked.get(&session));
        let shown = said.iter().find(|said| Some(&said.id) == picked).or(said.last());
        let (current, points) = match shown {
            Some(shown) => (Some(shown.id.clone()), logic::points(&shown.text)),
            None => (None, Vec::new()),
        };
        self.order = Rc::new(logic::asked_first(&points));
        self.points = Rc::new(points);
        self.current = current;
        self.said = Rc::new(said);
        let asked: Vec<u64> =
            self.points.iter().filter(|point| point.kind == Kind::Question).map(|point| point.key).collect();
        for key in asked {
            self.field(key, "Your answer", false, window, cx);
        }
        self.recount();
        cx.notify();
    }

    fn recount(&mut self) {
        let answers = self.current.as_ref().and_then(|id| self.pages.get(id)).map(|page| &page.answers);
        self.count = logic::count(&self.points, answers.unwrap_or(&Answers::default()));
    }

    /// Shows the box for words on a point, and makes it the first time.
    fn field(&mut self, key: u64, placeholder: &'static str, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.current.clone() else { return };
        let page = self.pages.entry(id.clone()).or_default();
        page.open.insert(key);
        let field = page.fields.entry(key).or_insert_with(|| {
            let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6).placeholder(placeholder));
            let subscription = cx.subscribe(&input, move |this, input, event, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let words = input.read(cx).value().to_string();
                this.change(&id, cx, |_, answers| answers.entry(key).or_default().words = words);
            });
            Field { input, _subscription: subscription }
        });
        if focus {
            field.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Changes the answers to a message, which from now on stays the one shown in its session.
    fn change(&mut self, id: &Id, cx: &mut Context<Self>, set: impl FnOnce(&[Point], &mut Answers)) {
        let points = self.points.clone();
        set(&points, &mut self.pages.entry(id.clone()).or_default().answers);
        if self.current.as_ref() == Some(id)
            && let Some(session) = self.session(cx)
        {
            self.picked.entry(session).or_insert_with(|| id.clone());
        }
        self.recount();
        cx.notify();
    }

    fn judge(&mut self, key: u64, verdict: Verdict, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.current.clone() else { return };
        let mut chosen = None;
        self.change(&id, cx, |_, answers| {
            let answer = answers.entry(key).or_default();
            answer.verdict = (answer.verdict != Some(verdict)).then_some(verdict);
            chosen = answer.verdict;
        });
        if chosen == Some(Verdict::Change) {
            self.field(key, "What should change", true, window, cx);
        }
    }

    fn comment(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.current.as_ref().and_then(|id| self.pages.get_mut(id)) else {
            return self.field(key, "Your comment", true, window, cx);
        };
        let words = page.answers.get(&key).is_some_and(|answer| !answer.words.trim().is_empty());
        if page.open.contains(&key) && !words {
            page.open.remove(&key);
        } else {
            self.field(key, "Your comment", true, window, cx);
        }
        cx.notify();
    }

    fn pick(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session(cx) {
            match id {
                Some(id) => self.picked.insert(session, id),
                None => self.picked.remove(&session),
            };
        }
        self.picking = false;
        self.refresh(window, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.current.clone() else { return };
        self.pages.remove(&id);
        if let Some(session) = self.session(cx).filter(|_| self.said.last().is_some_and(|last| last.id == id)) {
            self.picked.remove(&session);
        }
        self.refresh(window, cx);
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.current.as_ref().and_then(|id| self.pages.get_mut(id)) else { return };
        let reply = logic::write(&self.points, &page.answers, page.leave_rest);
        if reply.is_empty() {
            return;
        }
        let draft = logic::placed(&self.desk.read(cx).text(cx), page.written.as_deref(), &reply);
        page.written = Some(reply);
        self.desk.update(cx, |desk, cx| {
            desk.set_text(draft, window, cx);
            desk.say("The reply is in the draft.", cx);
        });
        cx.notify();
    }

    fn top(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = self.said.iter().find(|said| Some(&said.id) == self.current.as_ref());
        let newest = self.said.last().map(|said| &said.id) == self.current.as_ref();
        let label = match shown {
            Some(said) if newest => format!("The newest message, {}", ago(said.at)),
            Some(said) => format!("A message from {}", ago(said.at)),
            None => "No message".to_owned(),
        };
        kit::bar()
            .pt_2()
            .child(div().text_sm().text_color(p.muted).child("Answering"))
            .child(
                Button::new("reply-pick")
                    .outline()
                    .xsmall()
                    .label(label)
                    .dropdown_caret(true)
                    .selected(self.picking)
                    .tooltip("Answer another message of this session")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picking = !this.picking;
                        cx.notify();
                    })),
            )
            .when(!newest && !self.picking, |bar| {
                bar.child(
                    Button::new("reply-newest")
                        .ghost()
                        .xsmall()
                        .label("Go to the newest")
                        .on_click(cx.listener(|this, _, window, cx| this.pick(None, window, cx))),
                )
            })
    }

    fn messages(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = self
            .said
            .iter()
            .rev()
            .map(|said| {
                let id = said.id.clone();
                let answered = self
                    .pages
                    .get(&said.id)
                    .map_or(0, |page| page.answers.values().filter(|answer| answer.is_given()).count());
                kit::row(SharedString::from(format!("reply-message-{id}")), Some(&id) == self.current.as_ref(), p)
                    .child(div().flex_none().w(px(64.)).text_xs().text_color(p.muted).child(ago(said.at)))
                    .child(div().flex_1().min_w_0().truncate().child(opening(&said.text)))
                    .when(answered > 0, |row| row.child(kit::tag(format!("{answered} answered"), p.muted, p)))
                    .on_click(cx.listener(move |this, _, window, cx| this.pick(Some(id.clone()), window, cx)))
            })
            .collect();
        v_flex()
            .id("reply-messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(1.))
            .children(rows)
            .into_any_element()
    }

    fn list(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex().id("reply-points").flex_1().min_h_0().overflow_y_scroll();
        let mut above = None;
        for &ix in self.order.iter() {
            let point = &self.points[ix];
            let asked = point.kind == Kind::Question
                || (point.kind == Kind::Option
                    && self.points.iter().any(|q| q.kind == Kind::Question && q.set == point.set));
            let title: SharedString = match (asked, point.kind, &point.section) {
                (true, ..) => "Asked by the agent".into(),
                (_, Kind::Option, _) => "Take one of these".into(),
                (_, _, Some(section)) => section.clone().into(),
                _ => "In the message".into(),
            };
            if above.as_ref() != Some(&title) {
                list = list.child(
                    div()
                        .flex_none()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .pt_2()
                        .text_xs()
                        .text_color(p.muted)
                        .child(title.clone()),
                );
                above = Some(title);
            }
            list = list.child(self.point(ix, p, cx));
        }
        if self.points.len() == logic::MOST {
            list = list.child(kit::small(format!("Only the first {} points are shown.", logic::MOST), p).pt_2());
        }
        list.into_any_element()
    }

    fn point(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let point = &self.points[ix];
        let key = point.key;
        let page = self.current.as_ref().and_then(|id| self.pages.get(id));
        let answer = page.and_then(|page| page.answers.get(&key)).cloned().unwrap_or_default();
        let field = page.filter(|page| page.open.contains(&key)).and_then(|page| page.fields.get(&key));
        let id = |what: &str| SharedString::from(format!("reply-{what}-{ix}"));

        let verdict = |label: &'static str, verdict: Verdict, cx: &mut Context<Self>| {
            chosen(Button::new(id(label)), answer.verdict == Some(verdict))
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| this.judge(key, verdict, window, cx)))
        };
        let mut buttons = h_flex().flex_none().gap_1();
        if point.kind == Kind::Option {
            buttons =
                buttons.child(chosen(Button::new(id("take")), answer.taken).xsmall().label("Take this one").on_click(
                    cx.listener(move |this, _, _, cx| {
                        let Some(id) = this.current.clone() else { return };
                        this.change(&id, cx, |points, answers| logic::take(points, answers, key));
                    }),
                ));
        } else {
            buttons = buttons.child(verdict("Yes", Verdict::Yes, cx)).child(verdict("No", Verdict::No, cx));
        }
        if !matches!(point.kind, Kind::Question | Kind::Option) {
            buttons = buttons.child(verdict("Change", Verdict::Change, cx));
        }
        if point.kind != Kind::Question {
            buttons = buttons.child(
                Button::new(id("comment"))
                    .ghost()
                    .xsmall()
                    .label("Comment")
                    .tooltip("Say something about this point")
                    .selected(field.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| this.comment(key, window, cx))),
            );
        }

        let words: AnyElement = if point.kind == Kind::Code {
            let lines = point.text.lines().count();
            let head: Vec<&str> = point.text.lines().take(CODE_LINES).collect();
            v_flex()
                .min_w_0()
                .gap_1()
                .child(kit::quote(logic::clip(&head.join("\n"), QUOTED), p, cx).overflow_hidden())
                .when(lines > CODE_LINES, |code| code.child(kit::small(format!("{lines} lines of code"), p)))
                .into_any_element()
        } else {
            let text = logic::clip(&point.text, QUOTED);
            div().min_w_0().text_sm().child(styled(&text, cx)).into_any_element()
        };
        let mark = point.mark.as_ref().map(|mark| {
            let mark = if point.kind == Kind::Option { format!("Option {mark}") } else { format!("{mark}.") };
            div().flex_none().text_sm().text_color(p.muted).child(mark)
        });
        v_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .py(px(6.))
            .gap_1()
            .pl(px(point.depth.min(4) as f32 * 14.))
            .border_b_1()
            .border_color(p.line)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x_3()
                    .gap_y_1()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .flex_1()
                            .min_w(px(190.))
                            .children(mark)
                            .child(div().flex_1().min_w_0().child(words)),
                    )
                    .child(buttons),
            )
            .children(field.map(|field| {
                Textarea::new(&field.input).small().aria_label(if point.kind == Kind::Question {
                    "Your answer"
                } else {
                    "Your comment"
                })
            }))
            .into_any_element()
    }

    fn footer(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.current.as_ref().and_then(|id| self.pages.get(id));
        let leave = page.is_some_and(|page| page.leave_rest);
        let again = page.is_some_and(|page| page.written.is_some());
        let Count { answered, open, wordless } = self.count;
        let mut status = match answered {
            0 => "Nothing answered yet".to_owned(),
            _ => format!("{answered} answered"),
        };
        if open > 0 {
            status += &format!(", {open} {} open", if open == 1 { "question" } else { "questions" });
        }
        if wordless > 0 {
            status += &format!(", {wordless} to change without words");
        }
        let waiting = open > 0 || wordless > 0;
        kit::bar()
            .pt_1()
            .child(Checkbox::new("reply-rest").label("Leave the rest as planned").checked(leave).on_click(cx.listener(
                |this, &on, _, cx| {
                    if let Some(id) = this.current.clone() {
                        this.pages.entry(id).or_default().leave_rest = on;
                        cx.notify();
                    }
                },
            )))
            .child(
                div()
                    .flex_1()
                    .min_w(px(110.))
                    .truncate()
                    .text_xs()
                    .text_color(if waiting { p.amber } else { p.muted })
                    .child(status),
            )
            .when(answered > 0, |bar| {
                bar.child(
                    Button::new("reply-clear")
                        .ghost()
                        .small()
                        .label("Start over")
                        .tooltip("Take back every answer to this message")
                        .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                )
            })
            .child(
                Button::new("reply-write")
                    .outline()
                    .small()
                    .label(if again { "Update the reply" } else { "Write the reply" })
                    .tooltip("Put the reply in the draft below")
                    .disabled(answered == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.write(window, cx))),
            )
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.current.is_none() {
            let text = if self.session(cx).is_some() {
                "No agent has written in this session yet. Its next message shows here, point by point."
            } else {
                "Open a session to answer its agent point by point."
            };
            return kit::fixed().child(kit::empty(text, p));
        }
        let page = kit::fixed().child(self.top(p, cx));
        if self.picking {
            return page.child(self.messages(p, cx));
        }
        let list = self.list(p, cx);
        page.child(list).child(self.footer(p, cx))
    }
}

/// The answer that counts must stand out from the ones beside it.
fn chosen(button: Button, on: bool) -> Button {
    if on { button.primary().toggled(true) } else { button.outline().toggled(false) }
}

fn ago(at: Millis) -> String {
    let minutes = ((now() - at) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

/// The first words of a message, for the list of messages.
fn opening(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    logic::clip(&logic::plain(line.trim_start_matches(['#', ' '])), 160)
}

/// Code in the middle of a sentence keeps its font, and its marks go.
fn styled(text: &str, cx: &App) -> gpui_kit::StyledText {
    let mut shown = String::with_capacity(text.len());
    let mut runs = Vec::new();
    let mut pieces = text.split('`').peekable();
    let mut code = false;
    while let Some(piece) = pieces.next() {
        if code && pieces.peek().is_none() {
            shown.push('`');
        } else if code {
            runs.push(shown.len()..shown.len() + piece.len());
        }
        shown.push_str(piece);
        code = !code;
    }
    let font = cx.theme().mono_font_family.clone();
    let style = gpui_kit::HighlightStyle { background_color: Some(Palette::of(cx).lifted), ..Default::default() };
    runs.retain(|run: &std::ops::Range<usize>| !run.is_empty());
    gpui_kit::StyledText::new(shown)
        .with_highlights(runs.iter().cloned().map(|run| (run, style)))
        .with_font_family_overrides(runs.into_iter().map(|run| (run, font.clone())))
}
