//! What the finder shows beside the list: who worked on a file, what is in it, what an agent does.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::store::{Session, Store};
use banyan_client::{Id, MessageBody, Millis, Outcome, Part, RunState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Hsla, SharedString, Window, div, px};

use super::data::{SymbolInfo, Touch};
use super::{Finder, Target};
use crate::state::now;
use crate::theme::Palette;
use crate::views::find::picker::Picker;
use crate::words;

/// Lines of a file shown at a time.
const LINES: usize = 60;
/// Lines kept above the one that was asked for.
const LEAD: usize = 6;
const KEPT: usize = 8;
/// Longer lines are cut, so a packed file cannot slow the window down.
const WIDEST: usize = 220;
/// Moving quickly through the list reads only the file it stops at.
const REST: Duration = Duration::from_millis(80);

#[derive(Clone)]
pub enum Text {
    Reading,
    Lines(Arc<Vec<SharedString>>),
    Failed(SharedString),
}

pub fn title(session: &Session) -> String {
    let title = session.info.title.as_deref().map(str::trim).filter(|title| !title.is_empty());
    title.unwrap_or("Untitled session").to_owned()
}

pub fn folder(session: &Session) -> String {
    let directory = session.info.location.directory.trim_end_matches(['/', '\\']);
    directory.rsplit(['/', '\\']).next().unwrap_or_default().to_owned()
}

pub fn ago(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

/// `Edited 2m ago`, or `Editing now`.
pub fn did(touch: &Touch, moment: Millis) -> String {
    let edited = touch.edited.is_some_and(|at| at >= touch.read.unwrap_or(0.0)) || touch.read.is_none();
    if touch.live {
        return if edited { "Editing now" } else { "Reading now" }.to_owned();
    }
    // An edit says more than a later look at the same file.
    match touch.edited {
        Some(at) => format!("Edited {}", ago(at, moment)),
        None => format!("Read {}", ago(touch.last(), moment)),
    }
}

pub fn kind(kind: &str) -> String {
    let kind = kind.replace(['_', '-'], " ");
    let mut letters = kind.chars();
    letters
        .next()
        .map_or_else(|| "Symbol".to_owned(), |first| first.to_uppercase().collect::<String>() + letters.as_str())
}

fn language(name: &str) -> String {
    match name {
        "typescript" => "TypeScript".to_owned(),
        "javascript" => "JavaScript".to_owned(),
        "tsx" | "jsx" | "css" | "html" | "json" | "sql" | "yaml" | "toml" | "php" => name.to_uppercase(),
        "csharp" => "C#".to_owned(),
        "cpp" => "C++".to_owned(),
        _ => kind(name),
    }
}

/// One or two words for what an agent is up to.
pub fn doing(store: &Store, session: &Session) -> &'static str {
    let id = &session.info.id;
    if store.permissions.iter().any(|ask| ask.session == *id) || store.forms.iter().any(|form| form.session == *id) {
        return "Needs you";
    }
    match session.run {
        RunState::Thinking => "Thinking",
        RunState::Writing => "Writing",
        RunState::Working => "Working",
        RunState::Retrying => "Trying again",
        RunState::Failed => "Failed",
        RunState::Interrupted => "Stopped",
        RunState::Idle => match session.info.outcome.or_else(|| last_outcome(store, id)) {
            Some(Outcome::Succeeded) => "Finished",
            Some(Outcome::Failed) => "Failed",
            Some(Outcome::Interrupted) => "Stopped",
            None => "Not running",
        },
    }
}

fn last_outcome(store: &Store, id: &str) -> Option<Outcome> {
    store.transcript(id)?.messages.iter().rev().find_map(|message| match message.body {
        MessageBody::Idle { outcome, .. } => outcome,
        _ => None,
    })
}

fn size(bytes: f64) -> String {
    match bytes {
        ..1024.0 => format!("{bytes:.0} bytes"),
        ..1_048_576.0 => format!("{:.0} KB", bytes / 1024.0),
        _ => format!("{:.1} MB", bytes / 1_048_576.0),
    }
}

fn count(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// The first lines, or those around the one that was asked for.
fn window_of(total: usize, line: Option<u32>) -> Range<usize> {
    let Some(line) = line else { return 0..total.min(LINES) };
    let at = (line as usize).saturating_sub(1).min(total.saturating_sub(1));
    let from = at.saturating_sub(LEAD);
    from..total.min(from + LINES)
}

fn mono(p: Palette, cx: &App) -> Div {
    let theme = cx.theme();
    div().font_family(theme.mono_font_family.clone()).text_size(theme.mono_font_size * 0.94).text_color(p.text)
}

fn heading(text: impl Into<SharedString>, p: Palette) -> Div {
    div().pt_2().text_xs().text_color(p.faint).child(text.into())
}

/// The name and the quiet line under it.
fn head(name: SharedString, line: String, p: Palette) -> Div {
    v_flex()
        .gap(px(2.))
        .child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(name))
        .when(!line.is_empty(), |head| head.child(div().text_xs().text_color(p.muted).child(line)))
}

fn fact(label: &'static str, value: impl Into<SharedString>, p: Palette) -> Div {
    h_flex()
        .items_start()
        .gap_3()
        .text_xs()
        .child(div().w(px(72.)).flex_none().text_color(p.faint).child(label))
        .child(div().flex_1().min_w_0().text_color(p.text).child(value.into()))
}

/// Text cut to a few lines, for tasks and questions.
fn passage(text: &str, lines: usize, p: Palette) -> Div {
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    div().text_sm().text_color(p.text).line_clamp(lines).child(text)
}

impl Finder {
    pub(super) fn show(&mut self, ix: u32, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let pane = match self.target(ix)? {
            Target::File(path) => self.show_file(&path, window, cx),
            Target::Symbol { path, .. } => self.show_symbol(ix, &path, window, cx)?,
            Target::Agent(id) => self.show_agent(&id, cx)?,
            Target::Session(id) => self.show_session(&id, cx)?,
        };
        Some(pane.into_any_element())
    }

    fn show_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Div {
        let p = Palette::of(cx);
        let known = self.code.file(path).map(|ix| &self.code.files[ix as usize]);
        let mut facts = Vec::new();
        if let Some(file) = known {
            facts.extend((!file.language.is_empty()).then(|| language(&file.language)));
            facts.extend(file.size.map(size));
            facts.push(count(file.symbols.len(), "symbol", "symbols"));
            let uses: usize = self.code.symbols[file.symbols.clone()].iter().map(|symbol| symbol.uses as usize).sum();
            facts.push(match file.users {
                Some(users) => format!("used by {}", count(users, "file", "files")),
                None => format!("its symbols are used {}", count(uses, "time", "times")),
            });
        }
        let pane = v_flex()
            .gap_2()
            .child(head(words::file_name(path).into(), path.to_owned(), p))
            .when(!facts.is_empty(), |pane| pane.child(div().text_xs().text_color(p.muted).child(facts.join(", "))))
            .children(self.touched_by(path, p, cx))
            .children(self.change(path, p, cx));
        if self.state.read(cx).api.is_some() {
            let line = self.query.line;
            return pane.child(self.lines(path, line, line.map(|line| line..line + 1), p, window, cx));
        }
        pane.children(self.symbols_of(path, None, p))
    }

    fn show_symbol(&mut self, ix: u32, path: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<Div> {
        let p = Palette::of(cx);
        let SymbolInfo { name, kind: what, signature, start, end, uses, .. } = self.code.symbol_at(ix)?;
        let (from, to) = (*start, *end);
        let lines = if from == to { format!("line {from}") } else { format!("lines {from} to {to}") };
        let pane = v_flex()
            .gap_2()
            .child(head(name.clone().into(), format!("{} in {path}, {lines}", kind(what)), p))
            .when(!signature.is_empty(), |pane| {
                pane.child(mono(p, cx).p_2().rounded(px(6.)).bg(p.lifted).child(signature.clone()))
            })
            .child(div().text_xs().text_color(p.muted).child(match uses {
                0 => "Nothing in the code graph uses it".to_owned(),
                uses => format!("Used {} in the code", count(*uses as usize, "time", "times")),
            }))
            .children(self.touched_by(path, p, cx));
        if self.state.read(cx).api.is_some() {
            return Some(pane.child(self.lines(path, Some(from), Some(from..to + 1), p, window, cx)));
        }
        Some(pane.children(self.symbols_of(path, Some(ix), p)))
    }

    /// The agents of the open session that read or edited the file.
    fn touched_by(&self, path: &str, p: Palette, cx: &App) -> Option<Div> {
        let state = self.state.read(cx);
        let moment = state.moment();
        let touches = self.activity.get(path)?;
        let rows = touches.iter().take(5).map(|touch| {
            let who = state.store.session(&touch.session);
            let lead = who.is_some_and(|session| session.info.parent.is_none());
            let name = if lead { "The lead".to_owned() } else { who.map_or("An agent".to_owned(), title) };
            h_flex()
                .gap_2()
                .text_xs()
                .child(div().size(px(7.)).flex_none().rounded(px(2.)).bg(if touch.edited.is_some() {
                    p.leaf
                } else {
                    p.sky
                }))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    div().flex_none().text_color(if touch.live { p.lime } else { p.muted }).child(did(touch, moment)),
                )
        });
        Some(v_flex().gap_1().child(heading("Who worked on it", p)).children(rows).when(touches.len() > 5, |list| {
            list.child(div().text_xs().text_color(p.faint).child(format!("and {} more", touches.len() - 5)))
        }))
    }

    /// The change in the working tree, where it is already at hand.
    fn change(&self, path: &str, p: Palette, cx: &App) -> Option<Div> {
        let demo = self.state.read(cx).demo.clone()?;
        let diff = demo.diffs.iter().find(|diff| diff.file == path)?;
        let lines: Vec<&str> =
            diff.patch.lines().filter(|line| !line.starts_with("---") && !line.starts_with("+++")).collect();
        let rest = lines.len().saturating_sub(16);
        let rows = lines.into_iter().take(16).map(|line| {
            let (tone, back): (Hsla, Option<Hsla>) = match line.chars().next() {
                Some('+') => (p.text, Some(p.added)),
                Some('-') => (p.muted, Some(p.removed)),
                Some('@') => (p.faint, None),
                _ => (p.muted, None),
            };
            let line: String = line.chars().take(WIDEST).collect();
            div().px_1().whitespace_nowrap().text_color(tone).when_some(back, |row, back| row.bg(back)).child(line)
        });
        let title = format!("Not committed yet: {} added, {} removed", diff.additions, diff.deletions);
        Some(
            v_flex()
                .gap_1()
                .child(heading(title, p))
                .child(mono(p, cx).rounded(px(6.)).border_1().border_color(p.line).overflow_hidden().children(rows))
                .when(rest > 0, |list| {
                    list.child(
                        div().text_xs().text_color(p.faint).child(format!("and {} more", count(rest, "line", "lines"))),
                    )
                }),
        )
    }

    fn symbols_of(&self, path: &str, but: Option<u32>, p: Palette) -> Option<Div> {
        let file = &self.code.files[self.code.file(path)? as usize];
        let shown = but.map(|ix| ix as usize - self.code.files.len());
        let symbols: Vec<&SymbolInfo> =
            file.symbols.clone().filter(|ix| Some(*ix) != shown).map(|ix| &self.code.symbols[ix]).collect();
        if symbols.is_empty() {
            return None;
        }
        let rows = symbols.iter().take(12).map(|symbol| {
            h_flex()
                .gap_2()
                .text_xs()
                .child(div().w(px(28.)).flex_none().text_color(p.faint).child(symbol.start.to_string()))
                .child(div().flex_1().min_w_0().truncate().child(symbol.name.clone()))
                .child(div().flex_none().text_color(p.muted).child(kind(&symbol.kind)))
        });
        Some(
            v_flex()
                .gap_1()
                .child(heading(if but.is_some() { "Also in this file" } else { "In this file" }, p))
                .children(rows)
                .when(symbols.len() > 12, |list| {
                    list.child(div().text_xs().text_color(p.faint).child(format!("and {} more", symbols.len() - 12)))
                }),
        )
    }

    /// The file itself, from the service.
    fn lines(
        &mut self,
        path: &str,
        line: Option<u32>,
        marked: Option<Range<u32>>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> Div {
        let text = match self.texts.iter().find(|(known, _)| known == path) {
            Some((_, text)) => text.clone(),
            None => self.read_text(path, window, cx),
        };
        let quiet = |text: SharedString| div().pt_2().text_xs().text_color(p.faint).child(text);
        let lines = match text {
            Text::Reading => return quiet("Reading the file.".into()),
            Text::Failed(why) => return quiet(why),
            Text::Lines(lines) if lines.is_empty() => return quiet("The file is empty.".into()),
            Text::Lines(lines) => lines,
        };
        let shown = window_of(lines.len(), line);
        let digits = px(8. * shown.end.to_string().len().max(2) as f32 + 4.);
        let rest = lines.len() - shown.end;
        let rows = shown.map(|ix| {
            let on = marked.as_ref().is_some_and(|marked| marked.contains(&(ix as u32 + 1)));
            h_flex()
                .gap_3()
                .px_1()
                .when(on, |row| row.bg(p.lifted))
                .child(h_flex().w(digits).flex_none().justify_end().text_color(p.faint).child((ix + 1).to_string()))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(lines[ix].clone()))
        });
        v_flex().pt_2().child(mono(p, cx).children(rows)).when(rest > 0, |pane| {
            pane.child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(p.faint)
                    .child(format!("{} below", count(rest, "more line", "more lines"))),
            )
        })
    }

    fn read_text(&mut self, path: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Text {
        let Some(api) = self.state.read(cx).api.clone() else { return Text::Reading };
        let (path, folder) = (path.to_owned(), self.folder.clone());
        // Dropping the last read stops it, and its file may be asked for again.
        self.texts.retain(|(_, text)| !matches!(text, Text::Reading));
        self.texts.push((path.clone(), Text::Reading));
        self.texts.drain(..self.texts.len().saturating_sub(KEPT));
        let executor = cx.background_executor().clone();
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            executor.timer(REST).await;
            let text = match api.fs_read(&folder, &path).await {
                Ok(text) => executor.spawn(async move { split(&text) }).await,
                Err(error) => Text::Failed(format!("The file could not be read: {error}.").into()),
            };
            this.update(cx, |picker, cx| {
                if let Some(known) = picker.source.texts.iter_mut().find(|(known, _)| *known == path) {
                    known.1 = text;
                }
                cx.notify();
            })
            .ok();
        }));
        Text::Reading
    }

    fn show_agent(&self, id: &Id, cx: &App) -> Option<Div> {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let (store, moment) = (&state.store, state.moment());
        let session = store.session(id)?;
        let agent = session.info.agent.clone().unwrap_or_else(|| "agent".into());
        let model = session.info.model.as_ref().map(|model| model.id.clone());
        let line = [Some(kind(&agent)), model].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
        let messages = || messages.iter().filter(|message| message.time.created <= moment);
        let task = messages().find_map(|message| match &message.body {
            MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => Some(text),
            _ => None,
        });
        let parts = || {
            messages().rev().filter_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => Some(assistant.content.iter().rev()),
                _ => None,
            })
        };
        let tools = || {
            parts().flatten().filter_map(|part| match part {
                Part::Tool(tool) if tool.time.created <= moment => Some(tool),
                _ => None,
            })
        };
        let said = parts().flatten().find_map(|part| match part {
            Part::Text { text } if !text.trim().is_empty() => Some(text),
            _ => None,
        });
        let last = tools().next().map(|tool| (tool.state.is_live(), words::action(tool)));
        let files = self.files_of(id);
        let lead = store.root_of(id).filter(|root| root.info.id != *id).map(title);
        let loaded = store.transcript(id).is_some_and(|known| known.loaded) || state.demo.is_some();
        Some(
            v_flex()
                .gap_2()
                .child(head(title(session).into(), line, p))
                .child(
                    v_flex()
                        .gap_1()
                        .child(fact("State", doing(store, session), p))
                        .children(last.map(|(live, last)| fact(if live { "Now" } else { "Last step" }, last, p)))
                        .children(lead.map(|lead| fact("Works for", lead, p)))
                        .child(fact("Updated", ago(session.info.time.updated, now()), p))
                        .children((!files.is_empty()).then(|| fact("Files", files.join(", "), p))),
                )
                .children(task.map(|task| v_flex().gap_1().child(heading("Its task", p)).child(passage(task, 6, p))))
                .children(said.map(|said| v_flex().gap_1().child(heading("Said last", p)).child(passage(said, 7, p))))
                .when(!loaded, |pane| pane.child(heading("Open it to read its messages.", p))),
        )
    }

    fn show_session(&self, id: &Id, cx: &App) -> Option<Div> {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let store = &state.store;
        let session = store.session(id)?;
        let transcript = store.transcript(id);
        let messages = transcript.map(|known| known.messages.as_slice()).unwrap_or_default();
        let question = messages.iter().rev().find_map(|message| match &message.body {
            MessageBody::User { text, .. } => Some(text),
            _ => None,
        });
        let answer = messages.iter().rev().find_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.content.iter().rev().find_map(|part| match part {
                Part::Text { text } if !text.trim().is_empty() => Some(text),
                _ => None,
            }),
            _ => None,
        });
        let children = store.children(id);
        let loaded = transcript.is_some_and(|known| known.loaded);
        Some(
            v_flex()
                .gap_2()
                .child(head(title(session).into(), session.info.location.directory.clone(), p))
                .child(
                    v_flex()
                        .gap_1()
                        .child(fact("State", doing(store, session), p))
                        .child(fact("Updated", ago(session.info.time.updated, now()), p))
                        .child(fact("Started", ago(session.info.time.created, now()), p))
                        .when(session.info.cost > 0.0, |facts| {
                            facts.child(fact("Cost", format!("${:.2}", session.info.cost), p))
                        }),
                )
                .children(question.map(|question| {
                    v_flex().gap_1().child(heading("Your last message", p)).child(passage(question, 6, p))
                }))
                .children(
                    answer.map(|answer| v_flex().gap_1().child(heading("Last answer", p)).child(passage(answer, 6, p))),
                )
                .when(!children.is_empty(), |pane| {
                    pane.child(v_flex().gap_1().child(heading("Its agents", p)).children(children.iter().take(8).map(
                        |child| {
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .child(div().size(px(7.)).flex_none().rounded_full().bg(p.run(child.run)))
                                .child(div().flex_1().min_w_0().truncate().child(title(child)))
                                .child(div().flex_none().text_color(p.muted).child(doing(store, child)))
                        },
                    )))
                })
                .when(!loaded, |pane| pane.child(heading("Open it to read its messages.", p))),
        )
    }

    /// Names of the files an agent worked on, the latest first.
    fn files_of(&self, id: &Id) -> Vec<String> {
        let mut files: Vec<(Millis, &String)> = self
            .activity
            .iter()
            .filter_map(|(path, touches)| Some((touches.iter().find(|touch| touch.session == *id)?.last(), path)))
            .collect();
        files.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        files.into_iter().take(6).map(|(_, path)| words::file_name(path)).collect()
    }
}

fn split(text: &str) -> Text {
    if text.contains('\0') {
        return Text::Failed("This file is not text.".into());
    }
    // Tabs have no width of their own in a single line of text.
    let cut = |line: &str| line.chars().take(WIDEST).collect::<String>().replace('\t', "    ").into();
    Text::Lines(Arc::new(text.lines().map(cut).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_lines_around_the_one_asked_for() {
        assert_eq!(window_of(500, None), 0..60);
        assert_eq!(window_of(12, None), 0..12);
        assert_eq!(window_of(500, Some(42)), 35..95);
        assert_eq!(window_of(500, Some(3)), 0..60);
        assert_eq!(window_of(50, Some(9000)), 43..50);
        assert_eq!(window_of(0, Some(4)), 0..0);
    }

    #[test]
    fn says_what_an_agent_did() {
        let touch = |edited, read, live| Touch { session: "a".into(), edited, read, live };
        assert_eq!(did(&touch(Some(0.0), Some(60_000.0), false), 180_000.0), "Edited 3m ago");
        assert_eq!(did(&touch(None, Some(0.0), false), 7_200_000.0), "Read 2h ago");
        assert_eq!(did(&touch(Some(5.0), Some(1.0), true), 5.0), "Editing now");
        assert_eq!(did(&touch(None, Some(1.0), true), 5.0), "Reading now");
    }

    #[test]
    fn files_become_lines_or_a_reason() {
        assert!(matches!(split("a\0b"), Text::Failed(_)));
        let Text::Lines(lines) = split("one\n\ttwo\n") else { panic!("text has lines") };
        assert_eq!(lines.as_slice(), ["one", "    two"]);
        assert_eq!(kind("arrow_function"), "Arrow function");
        assert_eq!((size(800.0), size(20_480.0)), ("800 bytes".into(), "20 KB".into()));
    }
}
