//! Session outline: the open session as a table of contents.

use banyan_client::outline::{Line, outline, summary};
use banyan_client::{Millis, Place};
use gpui_kit::component::{StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, AnyView, App, Context, Div, KeyBinding, SharedString, Stateful, Window, actions, div};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::picker::{Picker, Row, Source, ranges};
use super::{Feature, Reach};
use crate::theme::Palette;
use crate::words;

actions!(banyan_find, [OpenOutline]);

pub const FEATURE: Feature = Feature {
    id: "outline",
    label: "Session outline",
    line: "The open session as a table of contents: your messages, and what was done about each.",
    action: || Box::new(OpenOutline),
    keys,
    make: |reach, _, cx| cx.new(|_| Outline { reach }).into(),
    listen,
};

/// Agents' work steps in by this much per level.
const INDENT: &str = "\u{2003}\u{2003}";

/// A title over what a filter found has one line, so it is cut to about its width.
const HEADER: usize = 64;

fn keys(cx: &mut App) {
    let open = if cfg!(target_os = "macos") { "cmd-shift-o" } else { "ctrl-shift-o" };
    cx.bind_keys([KeyBinding::new(open, OpenOutline, None)]);
}

fn listen(root: Stateful<Div>, view: &AnyView) -> Stateful<Div> {
    let Ok(view) = view.clone().downcast::<Outline>() else { return root };
    root.on_action(move |_: &OpenOutline, window, cx| {
        let reach = view.read(cx).reach.clone();
        if reach.state.read(cx).active.is_none() {
            return;
        }
        let contents = Contents { reach, lines: Vec::new(), shown: Vec::new(), matcher: Matcher::new(Config::DEFAULT) };
        Picker::open(contents, "", window, cx);
    })
}

struct Outline {
    reach: Reach,
}

impl Render for Outline {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct Contents {
    reach: Reach,
    lines: Vec<Line>,
    /// The lines in the list, in its order.
    shown: Vec<usize>,
    matcher: Matcher,
}

impl Contents {
    /// The message a line belongs to.
    fn section(&self, ix: usize) -> Option<usize> {
        self.lines[..=ix].iter().rposition(|line| line.depth == 0)
    }

    /// What was done until the user's next message.
    fn work(&self, ix: usize) -> &[Line] {
        let rest = &self.lines[ix + 1..];
        &rest[..rest.iter().position(|line| line.depth == 0).unwrap_or(rest.len())]
    }

    fn row(&self, ix: usize, picked: &[u32], now: Millis, p: Palette) -> Row {
        let line = &self.lines[ix];
        let side = ago(line.at, now).into();
        if line.depth == 0 {
            let detail = summary(self.work(ix)).into();
            return Row {
                label: line.text.clone().into(),
                marks: ranges(&line.text, picked),
                detail,
                side,
                ..Row::default()
            };
        }
        let indent = INDENT.repeat(line.depth - 1);
        let shift = |range: std::ops::Range<usize>| range.start + indent.len()..range.end + indent.len();
        let tone = match line.kind {
            _ if line.failed => p.coral,
            Some(kind) => p.tool(kind),
            None => p.moss,
        };
        Row {
            dot: Some(tone),
            label: format!("{indent}{}", line.text).into(),
            marks: ranges(&line.text, picked).into_iter().map(shift).collect(),
            side,
            ..Row::default()
        }
    }
}

impl Source for Contents {
    fn placeholder(&self) -> SharedString {
        "Find in the outline".into()
    }

    fn rows(&mut self, query: &str, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<Row> {
        let p = Palette::of(cx);
        let state = self.reach.state.read(cx);
        let now = state.moment();
        self.lines = match &state.active {
            Some(id) => outline(&state.store, id, state.playhead, &words::action),
            None => Vec::new(),
        };
        self.shown.clear();
        let query = query.trim();
        if query.is_empty() {
            self.shown.extend(0..self.lines.len());
            return self.shown.iter().map(|&ix| self.row(ix, &[], now, p)).collect();
        }
        let pattern = Pattern::new(query, CaseMatching::Smart, Normalization::Smart, AtomKind::Substring);
        let mut rows = Vec::new();
        let mut buffer = Vec::new();
        for ix in 0..self.lines.len() {
            let mut picked = Vec::new();
            let text = Utf32Str::new(&self.lines[ix].text, &mut buffer);
            if pattern.indices(text, &mut self.matcher, &mut picked).is_none() {
                continue;
            }
            // The message above a match says what the work was for.
            if let Some(section) = self.section(ix).filter(|section| *section != ix && !self.shown.contains(section)) {
                self.shown.push(section);
                let label = self.lines[section].text.chars().take(HEADER).collect::<String>().into();
                rows.push(Row { header: true, label, ..Row::default() });
            }
            self.shown.push(ix);
            rows.push(self.row(ix, &picked, now, p));
        }
        rows
    }

    fn pick(&mut self, ix: usize, _: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(line) = self.shown.get(ix).and_then(|&ix| self.lines.get(ix)) else { return };
        let place = Place {
            session: Some(line.session.clone()),
            message: Some(line.message.clone()),
            call: line.spot.clone(),
            at: self.reach.state.read(cx).playhead,
            ..Place::default()
        };
        self.reach.go(place, cx);
    }

    fn has_preview(&self) -> bool {
        true
    }

    fn preview(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let p = Palette::of(cx);
        let ix = *self.shown.get(ix)?;
        let line = self.lines.get(ix)?;
        let state = self.reach.state.read(cx);
        let who = state.store.session(&line.session).and_then(|session| session.info.agent.clone());
        let title = match line.depth {
            0 => "Your message".to_owned(),
            _ => who.map_or_else(|| "The agent".to_owned(), |agent| format!("By {agent}")),
        };
        let parts = if line.parts.is_empty() { vec![line.text.clone()] } else { line.parts.clone() };
        let asked = self.section(ix).filter(|section| *section != ix).map(|section| self.lines[section].text.clone());
        Some(
            v_flex()
                .gap_2()
                .text_sm()
                .child(div().text_xs().text_color(p.faint).child(title))
                .children(parts.into_iter().map(|part| div().w_full().child(part)))
                .children(asked.map(|asked| {
                    v_flex()
                        .gap_1()
                        .pt_2()
                        .border_t_1()
                        .border_color(p.line)
                        .child(div().text_xs().text_color(p.faint).font_medium().child("For your message"))
                        .child(div().text_color(p.muted).child(asked))
                }))
                .into_any_element(),
        )
    }

    fn hint(&self, cx: &App) -> SharedString {
        let state = self.reach.state.read(cx);
        let older = state.active.as_ref().and_then(|id| state.store.transcript(id)).is_some_and(|t| t.older.is_some());
        if older { "Enter goes there. Older messages are not loaded." } else { "Enter goes there." }.into()
    }

    fn empty(&self, query: &str) -> SharedString {
        if query.is_empty() { "Nothing has happened in this session yet." } else { "Nothing matches." }.into()
    }
}

fn ago(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}
