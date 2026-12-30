//! What happened in all sessions since the user last looked.

mod clock;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::insight::catchup::{Ask, Digest, Helper, Need, Row, State, digest, size, text};
use banyan_client::insight::story::Line;
use banyan_client::store::{Change, Store};
use banyan_client::{Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, ClipboardItem, Context, Div, Entity, FontWeight, Hsla, Role, SharedString, Subscription, Task,
    Window, div, px,
};
use rustc_hash::FxHashMap;

use super::{kit, study::Archive};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words::duration;

/// Sessions read, the most recently used first.
const SESSIONS: usize = 60;
/// Rows drawn before "Show more".
const PAGE: usize = 25;
const HOUR: Millis = 3_600_000.0;

/// Where "new" begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Since {
    LastLook,
    Hour,
    Today,
    Yesterday,
    ThreeDays,
}

impl Since {
    const ALL: [Self; 5] = [Self::LastLook, Self::Hour, Self::Today, Self::Yesterday, Self::ThreeDays];

    fn label(self) -> &'static str {
        match self {
            Self::LastLook => "Last look",
            Self::Hour => "1 hour",
            Self::Today => "Today",
            Self::Yesterday => "Since yesterday",
            Self::ThreeDays => "3 days",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::LastLook => "since you last looked",
            Self::Hour => "in the last hour",
            Self::Today => "today",
            Self::Yesterday => "since yesterday",
            Self::ThreeDays => "in the last 3 days",
        }
    }

    fn moment(self, now: Millis) -> Millis {
        match self {
            Self::Hour => now - HOUR,
            Self::Today => clock::midnight(now),
            // An hour short of a day, so a clock change does not skip one.
            Self::LastLook | Self::Yesterday => clock::midnight(clock::midnight(now) - HOUR),
            Self::ThreeDays => now - 72.0 * HOUR,
        }
    }
}

pub fn build(state: Entity<AppState>, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Catchup::new(state, cx)).into()
}

struct Catchup {
    state: Entity<AppState>,
    archive: Entity<Archive>,
    since: Since,
    /// Last looks as they were when this page opened, so reading a session here does not empty its row.
    viewed: FxHashMap<Id, Millis>,
    digest: Option<Arc<Digest>>,
    /// Sessions whose agents show.
    unfolded: HashSet<Id>,
    shown: usize,
    copied: bool,
    run: Option<Task<()>>,
    reload: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Catchup {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let archive = Archive::shared(&state, cx);
        let subscriptions = vec![
            cx.observe(&archive, |this, _, cx| this.count(cx)),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Permissions | Change::Forms) => this.count(cx),
                Signal::Store(Change::Sessions | Change::Session(_)) => this.reload_soon(cx),
                _ => {}
            }),
        ];
        let mut this = Self {
            state,
            archive,
            since: Since::LastLook,
            viewed: FxHashMap::default(),
            digest: None,
            unfolded: HashSet::new(),
            shown: PAGE,
            copied: false,
            run: None,
            reload: None,
            _subscriptions: subscriptions,
        };
        this.remember(cx);
        if this.viewed.is_empty() {
            this.since = Since::Yesterday;
        }
        this.archive.update(cx, |archive, cx| archive.load(SESSIONS, cx));
        this.count(cx);
        this
    }

    fn remember(&mut self, cx: &App) {
        let store = &self.state.read(cx).store;
        let looks = store.roots().into_iter().filter_map(|root| Some((root.info.id.clone(), root.info.time.viewed?)));
        self.viewed = looks.filter(|(_, at)| *at > 0.0).collect();
    }

    /// Running sessions change all the time. The list follows at a calm pace.
    fn reload_soon(&mut self, cx: &mut Context<Self>) {
        if self.reload.is_some() {
            return;
        }
        let wait = if self.state.read(cx).demo.is_some() { 1 } else { 10 };
        self.reload = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(wait)).await;
            this.update(cx, |this, cx| {
                this.reload = None;
                if this.viewed.is_empty() {
                    this.remember(cx);
                }
                this.archive.update(cx, |archive, cx| archive.load(SESSIONS, cx));
                this.count(cx);
            })
            .ok();
        }));
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        let cases = self.archive.read(cx).all();
        let store = &self.state.read(cx).store;
        let now = now();
        let live =
            store.sessions.values().filter(|session| session.run.is_live()).map(|session| session.info.id.clone());
        let ask = Ask {
            now,
            since: (self.since != Since::LastLook).then(|| self.since.moment(now)),
            viewed: self.viewed.clone(),
            fallback: self.since.moment(now),
            live: live.collect(),
            needs: needs(store),
        };
        let counted = cx.background_executor().spawn(async move { Arc::new(digest(&cases, &ask)) });
        self.run = Some(cx.spawn(async move |this, cx| {
            let digest = counted.await;
            this.update(cx, |this, cx| {
                this.digest = Some(digest);
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose(&mut self, since: Since, cx: &mut Context<Self>) {
        (self.since, self.shown, self.copied) = (since, PAGE, false);
        self.count(cx);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(digest) = &self.digest else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(text(digest, now(), self.since.words())));
        self.copied = true;
        cx.notify();
    }

    fn header(&self, digest: &Digest, p: Palette, cx: &mut Context<Self>) -> Div {
        let known = !self.viewed.is_empty();
        let chips = Since::ALL.into_iter().filter(|since| known || *since != Since::LastLook).map(|since| {
            let on = since == self.since;
            div()
                .id(since.label())
                .role(Role::Button)
                .aria_label(since.label())
                .aria_selected(on)
                .tab_index(0)
                .flex_none()
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(if on { p.line_strong } else { p.line })
                .when(on, |chip| chip.bg(p.lifted))
                .text_xs()
                .text_color(if on { p.text } else { p.muted })
                .cursor_pointer()
                .hover(|chip| chip.text_color(p.text).bg(p.lifted))
                .focus_visible(|chip| chip.text_color(p.text).bg(p.lifted).border_color(p.lime))
                .child(since.label())
                .on_click(cx.listener(move |this, _, _, cx| this.choose(since, cx)))
        });
        let archive = self.archive.read(cx);
        let mut notes: Vec<String> = Vec::new();
        if !known {
            notes.push("The server has no record of when you last looked, so pick a moment.".into());
        } else if digest.unknown > 0 {
            let verb = if digest.unknown == 1 { "session has" } else { "sessions have" };
            notes.push(format!("{} {verb} no last look on record and count from yesterday.", digest.unknown));
        }
        if archive.waiting > 0 {
            notes.push(format!("Still reading {} sessions.", archive.waiting));
        }
        if archive.failed > 0 {
            notes.push(format!("{} sessions could not be read.", archive.failed));
        }
        if archive.cases.len() >= SESSIONS {
            notes.push(format!("Looks at the {SESSIONS} most recent sessions."));
        }
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(p.muted).child(sentence_case(self.since.words())))
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(digest.headline.clone())),
            )
            .child(h_flex().gap_2().flex_wrap().children(chips).child(div().flex_1()).when(
                !digest.rows.is_empty(),
                |row| {
                    let label = if self.copied { "Copied" } else { "Copy as text" };
                    row.child(
                        Button::new("catchup-copy")
                            .small()
                            .label(label)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    )
                },
            ))
            .when(!notes.is_empty(), |head| head.child(kit::note(notes.join(" "), p).text_xs()))
    }

    fn open(&self, root: &Id, session: &Id, at: Option<Millis>, cx: &mut App) {
        kit::go_to(&self.state, root, session, at, cx);
    }

    fn row(&self, ix: usize, row: &Row, now: Millis, p: Palette, cx: &mut Context<Self>) -> Div {
        let tone = tint(row.state, p);
        let (session, at) = row.unseen.clone().map_or((row.session.clone(), None), |(id, at)| (id, Some(at)));
        // A session that runs is best met where it is now.
        let at = at.filter(|_| row.state != State::Running);
        let session = if at.is_none() { row.session.clone() } else { session };
        let root = row.session.clone();
        let open = self.unfolded.contains(&row.session);
        let failed = row.agents.iter().filter(|agent| agent.state == State::Failed).count();
        let mut facts: Vec<SharedString> = Vec::new();
        facts.extend(size(row).map(Into::into));
        if row.cost > 0.0 {
            facts.push(kit::money(row.cost).into());
        }
        if !row.folder.is_empty() {
            facts.push(row.folder.clone().into());
        }
        if row.partial {
            facts.push("older steps not read".into());
        }
        let toggle = row.session.clone();
        let agents = match (row.agents.len(), failed) {
            (0, _) => None,
            (1, 0) => Some("1 agent".to_owned()),
            (count, 0) => Some(format!("{count} agents")),
            (1, _) => Some("1 agent, failed".to_owned()),
            (count, failed) => Some(format!("{count} agents, {failed} failed")),
        };
        let place = if at.is_some() { "Open at the first thing you have not seen" } else { "Open where it is now" };
        let when = match row.state {
            State::Waiting | State::Running => "now".to_owned(),
            _ => format!("{} ago", ago(now - row.at)),
        };
        v_flex()
            .child(
                kit::row(("catchup-row", ix), row.title.clone(), p)
                    .items_start()
                    .py_2()
                    .tooltip(super::story::tip(place))
                    .child(div().pt(px(7.)).child(kit::dot(tone)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(row.title.clone()),
                                    )
                                    .child(div().flex_none().text_xs().text_color(p.muted).child(when)),
                            )
                            .children(
                                row.reasons
                                    .iter()
                                    .take(3)
                                    .map(|reason| div().text_sm().text_color(tone).child(reason.clone())),
                            )
                            .children(row.last.as_ref().map(|(text, who)| {
                                let who =
                                    who.as_ref().map(|who| format!("{}: ", sentence_case(who))).unwrap_or_default();
                                super::story::prose(&Line::new(format!("{who}\u{201c}{text}\u{201d}")), p, cx)
                                    .text_sm()
                                    .text_color(p.muted)
                            }))
                            .children(row.failing.as_ref().map(|command| {
                                div()
                                    .text_sm()
                                    .text_color(p.coral)
                                    .truncate()
                                    .child(format!("The last check failed: {command}"))
                            }))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .flex_wrap()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .children(facts.into_iter().map(|fact| div().child(fact)))
                                    .children(agents.map(|label| {
                                        div()
                                            .id(("catchup-agents", ix))
                                            .role(Role::Button)
                                            .aria_label(label.clone())
                                            .aria_expanded(open)
                                            .tab_index(0)
                                            .text_color(if failed > 0 { p.coral } else { p.muted })
                                            .hover(|link| link.text_color(p.text))
                                            .focus_visible(|link| link.text_color(p.text))
                                            .child(format!("{label} {}", if open { "\u{25b4}" } else { "\u{25be}" }))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if !this.unfolded.remove(&toggle) {
                                                    this.unfolded.insert(toggle.clone());
                                                }
                                                cx.notify();
                                            }))
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open(&root, &session, at, cx))),
            )
            .when(open, |col| {
                let agents = row.agents.iter().enumerate();
                col.child(
                    v_flex().ml(px(18.)).mb_2().pl_2().border_l_1().border_color(p.line).children(
                        agents.map(|(place, agent)| self.agent(ix * 1000 + place, &row.session, agent, p, cx)),
                    ),
                )
            })
    }

    fn agent(
        &self,
        id: usize,
        root: &Id,
        agent: &Helper,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tone = tint(agent.state, p);
        let root = root.clone();
        let (session, at) = (
            agent.session.clone(),
            agent.unseen.filter(|_| agent.state < State::Running && agent.state != State::Waiting),
        );
        let mut facts = vec![agent.state.word().to_owned()];
        if agent.files > 0 {
            facts.push(format!("{} file{}", agent.files, if agent.files == 1 { "" } else { "s" }));
        }
        if agent.cost > 0.0 {
            facts.push(kit::money(agent.cost));
        }
        kit::row(("catchup-agent", id), agent.title.clone(), p)
            .items_start()
            .text_sm()
            .child(div().pt(px(6.)).child(kit::dot(tone)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_none().text_color(p.muted).child(agent.agent.clone()))
                            .child(div().flex_1().min_w_0().truncate().child(agent.title.clone()))
                            .child(div().flex_none().text_xs().text_color(p.muted).child(facts.join(", "))),
                    )
                    .children(
                        agent
                            .last
                            .as_ref()
                            .map(|last| div().text_xs().text_color(p.muted).truncate().child(last.replace('`', ""))),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open(&root, &session, at, cx)))
    }
}

impl Render for Catchup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(digest) = self.digest.clone() else {
            return kit::empty("Reading your sessions.", p).into_any_element();
        };
        if digest.rows.is_empty() && digest.quiet == 0 && self.archive.read(cx).waiting == 0 {
            let text = "There are no sessions yet. Once there are, this page says what happened while you were away.";
            return kit::empty(text, p).into_any_element();
        }
        let now = now();
        let mut page = kit::page("catchup").child(self.header(&digest, p, cx));
        for state in State::ALL {
            let rows: Vec<(usize, &Row)> =
                digest.rows.iter().enumerate().take(self.shown).filter(|(_, row)| row.state == state).collect();
            if rows.is_empty() {
                continue;
            }
            let all = digest.rows.iter().filter(|row| row.state == state).count();
            page = page.child(
                v_flex()
                    .child(
                        h_flex()
                            .gap_2()
                            .px_2()
                            .pb_1()
                            .border_b_1()
                            .border_color(p.line)
                            .text_xs()
                            .child(div().text_color(tint(state, p)).child(state.heading()))
                            .child(div().text_color(p.faint).child(all.to_string())),
                    )
                    .children(rows.into_iter().map(|(ix, row)| self.row(ix, row, now, p, cx))),
            );
        }
        let more = digest.rows.len().saturating_sub(self.shown);
        if more > 0 {
            page = page.child(h_flex().child(
                Button::new("catchup-more").small().ghost().label(format!("Show {} more", more.min(PAGE))).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.shown += PAGE;
                        cx.notify();
                    }),
                ),
            ));
        }
        if digest.quiet > 0 {
            let text = match digest.quiet {
                1 => "1 other session has nothing new.".to_owned(),
                count => format!("{count} other sessions have nothing new."),
            };
            page = page.child(kit::note(text, p).text_xs());
        }
        page.into_any_element()
    }
}

/// Open permissions and questions, with the session each belongs to.
fn needs(store: &Store) -> Vec<Need> {
    let need = |session: &Id, text: String| {
        let root = store.root_of(session).map(|root| (root.info.id.clone(), root.info.title.clone()));
        let (root, title) = root.unwrap_or_else(|| (session.clone(), None));
        let title = title.filter(|title| !title.is_empty()).unwrap_or_else(|| "Untitled session".into());
        Need { session: session.clone(), root, title, text }
    };
    let permissions = store.permissions.iter().map(|ask| {
        let what = ask.resources.first().cloned().unwrap_or_else(|| ask.action.clone());
        let what = what.lines().next().unwrap_or_default().to_owned();
        need(&ask.session, format!("Asks for permission: {what}"))
    });
    let forms = store.forms.iter().map(|form| {
        let asked = form.fields.iter().find_map(|field| field.title.clone()).filter(|title| !title.is_empty());
        need(&form.session, format!("Asks: {}", asked.unwrap_or_else(|| form.title.clone())))
    });
    permissions.chain(forms).collect()
}

fn tint(state: State, p: Palette) -> Hsla {
    match state {
        State::Waiting | State::Asked => p.amber,
        State::Failed => p.coral,
        State::Stopped => p.bark,
        State::Finished => p.moss,
        State::Running => p.lime,
        State::Open => p.muted,
    }
}

/// "12m", "7h", "2d".
fn ago(ms: Millis) -> String {
    match ms {
        ms if ms < HOUR => duration(ms).split(' ').next().unwrap_or("0s").to_owned(),
        ms if ms < 48.0 * HOUR => format!("{:.0}h", ms / HOUR),
        ms => format!("{:.0}d", ms / (24.0 * HOUR)),
    }
}

fn sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().collect::<String>() + chars.as_str())
}
