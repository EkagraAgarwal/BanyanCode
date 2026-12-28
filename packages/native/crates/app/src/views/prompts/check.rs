//! Points out what the draft leaves open, while it is written.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use banyan_client::prompts::check::{self as rules, Around, Asks, Finding, Fix, Kind, Off, Report, Seen};
use banyan_client::prompts::{load, save};
use banyan_client::{Api, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, HighlightStyle, SharedString, StyledText, Subscription, Task, Window,
    div, px,
};

use super::{Desk, DeskEvent, kit};
use crate::state::Signal;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "check",
    name: "Check",
    about: "Points out what the draft leaves open, as you type. No model reads it.",
    group: super::Group::Check,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

const PAUSE: Duration = Duration::from_millis(250);
/// Agents make files while a draft is written, so what is known of one gets old.
const FRESH: Duration = Duration::from_secs(30);
const SHOWN: usize = 6;

struct View {
    desk: Entity<Desk>,
    /// The text the findings are about.
    text: SharedString,
    report: Report,
    files: HashMap<String, (Seen, Instant)>,
    folder: String,
    /// The project's file search did not answer.
    blind: bool,
    off: Off,
    /// Dismissed findings, for each session's draft.
    dismissed: HashMap<Option<Id>, HashSet<String>>,
    /// The draft before and after the last fix.
    undo: Option<(SharedString, SharedString)>,
    all: bool,
    choosing: bool,
    error: Option<SharedString>,
    checking: Option<Task<()>>,
    looking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| match event {
                DeskEvent::Draft => this.check(PAUSE, cx),
                DeskEvent::Session => {
                    this.all = false;
                    this.undo = None;
                    this.check(Duration::ZERO, cx);
                }
                DeskEvent::Handed(_) => {
                    let id = this.session(cx);
                    this.dismissed.remove(&id);
                    this.undo = None;
                }
            }),
            cx.subscribe(&state, |this, _, signal, cx| {
                if matches!(signal, Signal::Active | Signal::Focus | Signal::Connection) {
                    this.check(PAUSE, cx);
                }
            }),
        ];
        let mut view = Self {
            desk,
            text: SharedString::default(),
            report: Report::default(),
            files: HashMap::new(),
            folder: String::new(),
            blind: false,
            off: Off::default(),
            dismissed: HashMap::new(),
            undo: None,
            all: false,
            choosing: false,
            error: None,
            checking: None,
            looking: None,
            _subscriptions: subscriptions,
        };
        view.load(cx);
        view
    }

    fn file(&self, cx: &App) -> PathBuf {
        self.desk.read(cx).folders(cx).shared.join("check.json")
    }

    fn session(&self, cx: &App) -> Option<Id> {
        self.desk.read(cx).state.read(cx).shown().cloned()
    }

    /// Reads which checks are off, then looks at the draft for the first time.
    fn load(&mut self, cx: &mut Context<Self>) {
        let path = self.file(cx);
        let read = cx.background_executor().spawn(async move {
            let text = load(&path).map_err(|error| error.to_string())?;
            text.map_or_else(|| Ok(Off::default()), |text| Off::parse(&text))
        });
        cx.spawn(async move |this, cx| {
            let off = read.await;
            this.update(cx, |this, cx| {
                match off {
                    Ok(off) => this.off = off,
                    Err(error) => {
                        this.error =
                            Some(format!("Which checks are off could not be read, so all are on: {error}").into());
                    }
                }
                this.check(Duration::ZERO, cx);
            })
            .ok();
        })
        .detach();
    }

    fn switch(&mut self, kind: Kind, on: bool, cx: &mut Context<Self>) {
        if on {
            self.off.off.remove(&kind);
        } else {
            self.off.off.insert(kind);
        }
        self.error = None;
        let (path, text) = (self.file(cx), self.off.text());
        let written = cx.background_executor().spawn(async move { save(&path, &text) });
        cx.spawn(async move |this, cx| {
            let Err(error) = written.await else { return };
            this.update(cx, |this, cx| {
                this.error = Some(format!("The choice holds until the app closes. It was not saved: {error}").into());
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.check(Duration::ZERO, cx);
        cx.notify();
    }

    /// Looks at the draft again once typing pauses. A newer call replaces the waiting one.
    fn check(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.checking = Some(cx.spawn(async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let Ok((text, around, off)) = this.update(cx, |this, cx| this.input(cx)) else { return };
            let read = text.clone();
            let (report, paths) = cx
                .background_executor()
                .spawn(async move { (rules::check(&read, &around, &off.off), rules::paths(&read)) })
                .await;
            this.update(cx, |this, cx| {
                this.text = text;
                this.report = report;
                let paths = paths.into_iter().filter(|named| !named.new).map(|named| named.path).collect();
                this.look(paths, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn input(&mut self, cx: &mut Context<Self>) -> (SharedString, Around, Off) {
        let desk = self.desk.read(cx);
        let state = desk.state.read(cx);
        if state.directory != self.folder {
            self.folder.clone_from(&state.directory);
            self.files.clear();
        }
        let talking = state
            .shown()
            .and_then(|id| state.store.transcript(id))
            .is_some_and(|transcript| !transcript.messages.is_empty());
        let files = self.files.iter().map(|(path, (seen, _))| (path.clone(), seen.clone())).collect();
        (desk.text(cx), Around { talking, files }, self.off.clone())
    }

    /// Asks the project for the named files it was not asked for lately.
    fn look(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let mut paths: Vec<String> =
            paths.into_iter().filter(|path| self.files.get(path).is_none_or(|(_, at)| at.elapsed() > FRESH)).collect();
        paths.dedup();
        if paths.is_empty() {
            self.looking = None;
            return;
        }
        let state = self.desk.read(cx).state.read(cx);
        if let Some(seed) = &state.demo {
            let files: Vec<String> = seed
                .files
                .iter()
                .map(|file| &file.path)
                .chain(seed.diffs.iter().map(|diff| &diff.file))
                .cloned()
                .collect();
            let found = paths.into_iter().map(|path| (rules::look(&path, &files), path)).collect();
            return self.found(found, cx);
        }
        let Some(api) = state.api.clone() else {
            self.blind = true;
            return;
        };
        let folder = self.folder.clone();
        self.looking = Some(cx.spawn(async move |this, cx| {
            let mut found = Vec::new();
            let mut blind = false;
            for path in paths {
                match search(&api, &folder, &path).await {
                    Some(seen) => found.push((seen, path)),
                    None => blind = true,
                }
            }
            this.update(cx, |this, cx| {
                if this.folder != folder {
                    return;
                }
                this.blind = blind;
                if found.is_empty() {
                    return cx.notify();
                }
                this.found(found, cx);
            })
            .ok();
        }));
    }

    fn found(&mut self, found: Vec<(Seen, String)>, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.files.extend(found.into_iter().map(|(seen, path)| (path, (seen, now))));
        self.check(Duration::ZERO, cx);
    }

    fn fix(&mut self, fix: &Fix, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.desk.read(cx).text(cx);
        // Typing in the last moment may have moved the words.
        let after = if before == self.text { fix.apply(&before) } else { None };
        let Some(after) = after.map(SharedString::from) else { return self.check(Duration::ZERO, cx) };
        self.put(after.clone(), window, cx);
        self.undo = Some((before, after));
    }

    fn put(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| desk.set_text(text, window, cx));
        self.check(Duration::ZERO, cx);
    }

    fn head(&self, open: usize, hidden: usize, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = match (self.text.trim().is_empty(), open) {
            (true, _) => "Nothing to check yet".to_owned(),
            (_, 0) => "Nothing is left open".to_owned(),
            (_, 1) => "One thing is left open".to_owned(),
            (_, many) => format!("{many} things are left open"),
        };
        let undo = self.undo.clone().filter(|(_, after)| *after == self.desk.read(cx).text(cx));
        kit::bar()
            .pt_1()
            .child(kit::name(title).flex_1().min_w(px(120.)))
            .when(hidden > 0, |bar| {
                bar.child(
                    Button::new("check-dismissed").ghost().xsmall().label(format!("Show {hidden} dismissed")).on_click(
                        cx.listener(|this, _, _, cx| {
                            let id = this.session(cx);
                            this.dismissed.remove(&id);
                            cx.notify();
                        }),
                    ),
                )
            })
            .when_some(undo, |bar, (before, _)| {
                bar.child(
                    Button::new("check-undo")
                        .ghost()
                        .xsmall()
                        .label("Undo the change")
                        .tooltip("Put the draft back as it was before the last fix")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.undo = None;
                            this.put(before.clone(), window, cx);
                        })),
                )
            })
            .child(
                Button::new("check-choose")
                    .ghost()
                    .xsmall()
                    .label("Choose checks")
                    .selected(self.choosing)
                    .tooltip("Switch single checks on and off")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.choosing = !this.choosing;
                        cx.notify();
                    })),
            )
            .text_color(p.text)
    }

    fn choices(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_2()
            .child(kit::hint("A check that is off here stays off in every draft.", p))
            .children(Kind::ALL.into_iter().map(|(kind, label)| {
                Checkbox::new(SharedString::from(format!("check-{kind:?}")))
                    .label(label)
                    .checked(!self.off.off.contains(&kind))
                    .on_click(cx.listener(move |this, &on, _, cx| this.switch(kind, on, cx)))
            }))
            .into_any_element()
    }

    fn card(&self, ix: usize, finding: &Finding, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let color = match finding.kind {
            Kind::Secret => p.coral,
            kind if kind.costly() => p.amber,
            _ => p.muted,
        };
        let mark = finding.before.len()..finding.before.len() + finding.quote.len();
        let words =
            StyledText::new(format!("{}{}{}", finding.before, finding.quote, finding.after)).with_highlights([(
                mark,
                HighlightStyle {
                    color: Some(p.text),
                    background_color: Some(p.lifted),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )]);
        let many = self.text.lines().nth(1).is_some();
        let (key, kind) = (finding.key(), finding.kind);
        kit::card(p)
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(kind.label()))
                    .when(many, |row| row.child(kit::small(format!("Line {}", finding.line), p).flex_none())),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(p.muted)
                    .child(words),
            )
            .child(div().text_sm().child(finding.says.clone()))
            .child(
                kit::bar()
                    .pt_1()
                    .children(finding.fixes.iter().enumerate().map(|(n, fix)| {
                        let press = fix.clone();
                        Button::new(SharedString::from(format!("check-fix-{ix}-{n}")))
                            .outline()
                            .xsmall()
                            .max_w_full()
                            .label(fix.label.clone())
                            .on_click(cx.listener(move |this, _, window, cx| this.fix(&press, window, cx)))
                    }))
                    .child(div().flex_1())
                    .child(
                        Button::new(SharedString::from(format!("check-dismiss-{ix}")))
                            .ghost()
                            .xsmall()
                            .label("Dismiss")
                            .tooltip("Leave this as it is, in this draft")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = this.session(cx);
                                this.dismissed.entry(id).or_default().insert(key.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("check-off-{ix}")))
                            .ghost()
                            .xsmall()
                            .label("Switch off")
                            .tooltip("Stop this check in every draft. Choose checks brings it back.")
                            .on_click(cx.listener(move |this, _, _, cx| this.switch(kind, false, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// Asks the project's file search, more loosely each time, until something fits. `None` when it does not answer.
async fn search(api: &Api, folder: &str, path: &str) -> Option<Seen> {
    let mut files = Vec::new();
    for query in rules::searches(path) {
        let answer = api.fs_find(folder, &query, 50).await.ok()?;
        files.extend(answer.into_iter().map(|file| file.path));
        let seen = rules::look(path, &files);
        if !matches!(seen, Seen::Missing(None)) {
            return Some(seen);
        }
    }
    Some(Seen::Missing(None))
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let dismissed = self.dismissed.get(&self.session(cx));
        let is_dismissed = |finding: &&Finding| dismissed.is_some_and(|keys| keys.contains(&finding.key()));
        let open: Vec<Finding> =
            self.report.findings.iter().filter(|finding| !is_dismissed(finding)).cloned().collect();
        let hidden = self.report.findings.len() - open.len();
        let head = self.head(open.len(), hidden, p, cx);
        let shown = if self.all { open.len() } else { open.len().min(SHOWN) };
        let rest = open.len() - shown;
        let quiet = match self.report.asks {
            _ if self.text.trim().is_empty() => {
                "Write the prompt below. What it leaves open shows here as you type, with a fix to press."
            }
            Asks::Answer => "This reads as a question, and it says what an agent needs to answer it.",
            _ => "An agent has a place to start and a way to tell when it is done.",
        };
        let body = if self.choosing {
            self.choices(p, cx)
        } else if open.is_empty() {
            kit::hint(quiet, p).into_any_element()
        } else {
            v_flex()
                .gap_2()
                .children(open.iter().take(shown).enumerate().map(|(ix, finding)| self.card(ix, finding, p, cx)))
                .when(rest > 0, |list| {
                    list.child(
                        Button::new("check-rest").ghost().small().label(format!("Show the rest ({rest})")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.all = true;
                                cx.notify();
                            }),
                        ),
                    )
                })
                .into_any_element()
        };
        let blind = self.blind && !self.choosing;
        kit::page("check-page")
            .child(head)
            .children(self.error.clone().map(|error| div().text_sm().text_color(p.coral).child(error)))
            .child(body)
            .when(blind, |page| {
                page.child(kit::small("The project's files could not be searched, so file names are not checked.", p))
            })
            .when(!self.choosing, |page| {
                page.child(kit::small("Checked by simple rules on this computer. No model has read it.", p))
            })
    }
}
