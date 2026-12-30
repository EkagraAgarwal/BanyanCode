//! How each transcript row looks.

use std::rc::Rc;

use banyan_client::{Id, MessageBody, Millis, Part, RunState, ToolKind, ToolState};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, ElementId, Hsla, SharedString, Stateful, StyleRefinement, Window, div, px,
    relative, size,
};

use super::picture::Preview;
use super::transcript::{Call, Delegation, Item, Kind, Tone, diff_lines, diff_text, group_label, ran_later};
use super::{Chat, MEASURE};
use crate::settings::Settings;
use crate::state::{AppState, PointedFile, Stage};
use crate::theme::Palette;
use crate::views::look;
use crate::words;

/// Output shown before "Show all".
const LINES: usize = 14;
const DIFF_LINES: usize = 40;
const CHARS: usize = 4_000;
/// The service names this command when Claude Code is signed out.
const CLAUDE_LOGIN: &str = "`claude auth login`";

impl Chat {
    pub(super) fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if ix < 3 {
            self.load_older(window, cx);
        }
        let p = Palette::of(cx);
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let key = row.key.clone();
        let content = match &row.kind {
            Kind::One(item) => {
                let item = item.clone();
                self.item(&item, key, ix, p, cx)
            }
            Kind::Group(items) => {
                let items = items.clone();
                self.group(&items, key, ix, p, cx)
            }
            Kind::End { text, files, tone } => {
                let (text, files, tone) = (text.clone(), files.clone(), *tone);
                let open = self.open(&key, false);
                v_flex()
                    .child(
                        fold(key.clone(), p)
                            .text_xs()
                            .text_color(tint(tone, p))
                            .child(div().min_w_0().truncate().child(text))
                            .when(!files.is_empty(), |line| {
                                line.on_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), ix, cx)))
                            }),
                    )
                    .when(open, |end| {
                        end.child(v_flex().pl_2().children(
                            files.into_iter().map(|file| mono(div(), cx).text_xs().text_color(p.muted).child(file)),
                        ))
                    })
                    .into_any_element()
            }
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(div().w_full().max_w(px(if self.reading { 640. } else { MEASURE })).min_w_0().child(content))
            .into_any_element()
    }

    fn load_older(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(id) = state.shown().cloned() else { return };
        if state.playhead.is_some() {
            return;
        }
        let Some(cursor) = state.store.transcript(&id).and_then(|known| known.older.clone()) else { return };
        if !self.top.ask(&cursor) {
            return;
        }
        let state = self.state.clone();
        window.defer(cx, move |_, cx| state.update(cx, |state, cx| state.load_older(&id, cx)));
    }

    fn item(&mut self, item: &Item, key: SharedString, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match item {
            Item::User { message, text, files, pictures } => {
                let actions = self.actions(key.clone(), message.clone(), text.clone(), true, p, cx);
                v_flex()
                    .group(key.clone())
                    .relative()
                    .items_end()
                    .gap_1()
                    .pt_2()
                    // Padding below the bubble gives the actions bar room inside the group.
                    .pb(px(16.))
                    .when(!text.is_empty(), |card| {
                        card.child(
                            div()
                                .max_w(relative(0.88))
                                .px_3()
                                .py_2()
                                .rounded(p.corners.large)
                                .bg(p.lifted)
                                .line_height(relative(1.55))
                                .when(self.reading, |bubble| bubble.text_size(px(16.)).line_height(relative(1.6)))
                                .child(text.clone()),
                        )
                    })
                    .when(!pictures.is_empty(), |card| {
                        card.child(h_flex().flex_wrap().justify_end().gap_1().children(
                            pictures.iter().enumerate().map(|(at, (name, image))| {
                                let id = SharedString::from(format!("{key}-picture-{at}"));
                                Preview::new(id, image.clone(), name.clone(), size(px(200.), px(132.)))
                            }),
                        ))
                    })
                    .when(!files.is_empty(), |card| {
                        card.child(
                            h_flex().flex_wrap().gap_1().children(files.iter().map(|file| chip(file.clone(), p))),
                        )
                    })
                    .child(actions)
                    .into_any_element()
            }
            Item::Text { message, text } => {
                let actions = self.actions(key.clone(), message.clone(), text.clone(), false, p, cx);
                div()
                    .group(key.clone())
                    .relative()
                    .w_full()
                    .line_height(relative(1.6))
                    // Padding below the text gives the actions bar room inside the group.
                    .pb(px(16.))
                    .child(
                        TextView::markdown(ElementId::from(key.clone()), text.clone())
                            // The kit draws header cells in the hint colour, which reads as disabled.
                            .style(TextViewStyle::default().table_head(StyleRefinement::default().text_color(p.text)))
                            .code_block_actions(|block, _, _| {
                                let at = block.span.map_or(0, |span| span.start);
                                Clipboard::new(("copy-code", at)).value(block.code())
                            })
                            .when(self.reading, |view| view.text_size(px(16.))),
                    )
                    .child(actions)
                    .into_any_element()
            }
            Item::Brief { title, text } => {
                let open = self.open(&key, false);
                let toggle = key.clone();
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .rounded(p.corners.large)
                    .border_1()
                    .border_color(p.line)
                    .child(
                        fold(key, p)
                            .text_sm()
                            .font_medium()
                            .child(title.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), ix, cx))),
                    )
                    .child(
                        div().text_sm().text_color(p.muted).when(!open, |body| body.line_clamp(2)).child(text.clone()),
                    )
                    .into_any_element()
            }
            Item::Thought { text, seconds, live } => {
                let open = self.open(&key, Settings::get(cx).expand_reasoning);
                let label = match seconds {
                    _ if *live => "Thinking".to_owned(),
                    Some(seconds) if *seconds < 0.5 => "Thought briefly".to_owned(),
                    Some(seconds) => format!("Thought for {}", super::transcript::duration(*seconds)),
                    None => "Thought".to_owned(),
                };
                let toggle = key.clone();
                v_flex()
                    .child(
                        fold(key, p)
                            .text_sm()
                            .text_color(p.faint)
                            .when(*live, |line| line.child(working(p.faint, cx)))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), ix, cx))),
                    )
                    .when(open, |thought| {
                        thought.child(
                            div()
                                .ml_1()
                                .pl_3()
                                .border_l_1()
                                .border_color(p.line_strong)
                                .text_sm()
                                .text_color(p.muted)
                                .line_height(relative(1.55))
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }
            Item::Tool(call) => self.call_row(call, key, ix, p, cx),
            Item::Agent(delegation) => self.card(delegation, key, p, cx),
            Item::Note { text, detail, tone } => {
                let open = self.open(&key, false);
                let toggle = key.clone();
                let sign_in = *tone == Tone::Error && text.contains(CLAUDE_LOGIN);
                v_flex()
                    .child(
                        fold(key, p)
                            .text_sm()
                            .text_color(tint(*tone, p))
                            .child(div().min_w_0().child(text.clone()))
                            .when(detail.is_some(), |line| {
                                line.on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), ix, cx)))
                            }),
                    )
                    .when_some(detail.clone().filter(|_| open), |note, detail| {
                        note.child(div().pl_2().text_xs().text_color(p.muted).child(capped(&detail, LINES).0))
                    })
                    .when(sign_in, |note| {
                        note.child(h_flex().pt_1().child(
                            Button::new(("claude-sign-in", ix)).small().label("Sign in to Claude").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |state, cx| state.sign_in_to_claude(cx))
                                }),
                            ),
                        ))
                    })
                    .into_any_element()
            }
        }
    }

    /// Small actions over a message. They sit in the padding below it, inside the group,
    /// so hover and clicks stay on this message instead of the next row.
    fn actions(
        &self,
        group: SharedString,
        message: Id,
        text: SharedString,
        user: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let button = |name: &'static str, label: &'static str| {
            Button::new(SharedString::from(format!("{group}:{name}"))).ghost().xsmall().label(label)
        };
        let fork = message.clone();
        h_flex()
            .absolute()
            .bottom(px(2.))
            .when(user, |bar| bar.right_0())
            .when(!user, |bar| bar.left_0())
            .rounded(p.corners.normal)
            .bg(p.bg)
            .border_1()
            .border_color(p.line)
            .invisible()
            .group_hover(group.clone(), |bar| bar.visible())
            .child(
                button("copy", "Copy")
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))),
            )
            .when(user, |bar| {
                bar.child(button("fork", "Fork from here").on_click(cx.listener(move |this, _, _, cx| {
                    let message = fork.clone();
                    this.state.update(cx, |state, cx| {
                        let Some(session) = state.shown().cloned() else { return };
                        state.call_then(
                            "fork the session",
                            cx,
                            |api| api.fork_session(&session, Some(message)),
                            |state, info, cx| {
                                let id = info.id.clone();
                                state.store.put_session(info);
                                state.open(id, cx);
                            },
                        );
                    });
                })))
                .child(button("back", "Go back to here").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let message = message.clone();
                        this.state.update(cx, |state, cx| {
                            let Some(session) = state.shown().cloned() else { return };
                            state.call("go back", cx, |api| api.stage_revert(&session, &message, true));
                        });
                    },
                )))
            })
    }

    fn call_row(
        &mut self,
        call: &Call,
        key: SharedString,
        ix: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open(&key, false);
        let toggle = key.clone();
        let color = if call.failed.is_some() { p.coral } else { p.tool(call.kind) };
        let looks = matches!(call.kind, ToolKind::Read | ToolKind::Edit) && !call.target.is_empty();
        let line = fold(key.clone(), p)
            .text_sm()
            .when(looks, |line| {
                let (message, id, path) = (call.message.clone(), call.id.clone(), call.target.clone());
                line.on_hover(look::pointing(&self.state, move |state| pointed_file(state, &message, &id, &path)))
            })
            .child(marker(call.live, color, cx))
            .child(
                div()
                    .flex_none()
                    .text_color(if call.failed.is_some() { p.coral } else { p.muted })
                    .child(call.verb.clone()),
            )
            .child(if call.plans { div() } else { mono(div(), cx) }.min_w_0().truncate().child(call.target.clone()))
            .when(call.plans && call.failed.is_none(), |line| {
                line.child(div().flex_1()).child(
                    Button::new(SharedString::from(format!("{key}:open-plan")))
                        .ghost()
                        .xsmall()
                        .label("Open")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |state, cx| state.show(Stage::Plan, cx))
                        })),
                )
            })
            .when_some(call.stats, |line, (added, removed)| {
                line.child(mono(div(), cx).flex_none().text_color(p.leaf).child(format!("+{added}")))
                    .child(mono(div(), cx).flex_none().text_color(p.coral).child(format!("-{removed}")))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), ix, cx)));
        v_flex()
            .child(line)
            .when_some(call.failed.clone(), |row, reason| {
                row.child(div().pl_5().text_xs().text_color(p.coral).truncate().child(reason))
            })
            .when(open, |row| row.child(self.detail(call, key, ix, p, cx)))
            .into_any_element()
    }

    /// Input and output of a call, read from the store only while it is open.
    fn detail(&self, call: &Call, key: SharedString, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let part = state.shown().and_then(|id| state.store.transcript(id)).and_then(|known| {
            let message = known.get(&call.message)?;
            match &message.body {
                banyan_client::MessageBody::Assistant(assistant) => {
                    assistant.content.iter().find_map(|part| match part {
                        banyan_client::Part::Tool(tool) if tool.id == call.id => Some(tool.state.clone()),
                        _ => None,
                    })
                }
                banyan_client::MessageBody::Shell { output, command, .. } => Some(ToolState::Completed {
                    input: serde_json::json!({ "command": command }),
                    content: vec![banyan_client::ToolContent::Text {
                        text: output.as_ref().map(|output| output.output.clone()).unwrap_or_default(),
                    }],
                    metadata: serde_json::Value::Null,
                }),
                _ => None,
            }
        });
        let Some(part) = part else { return div().into_any_element() };
        let whole = self.whole.contains(&key);
        let diff = (call.kind == ToolKind::Edit).then(|| diff_text(part.input(), part.metadata())).flatten();
        let input = match (&diff, part.input()) {
            (None, Some(input)) => match input.get("command").and_then(serde_json::Value::as_str) {
                Some(command) => Some(command.to_owned()),
                None => serde_json::to_string_pretty(input).ok(),
            },
            (None, None) => match &part {
                ToolState::Streaming { input } => Some(input.clone()),
                _ => None,
            },
            (Some(_), _) => None,
        };
        // A call still running at the moment looked at must not show its later output.
        let output = match &part {
            _ if call.live => String::new(),
            ToolState::Error { error, .. } => format!("{}\n{}", error.message, part.text()).trim().to_owned(),
            _ => part.text(),
        };
        let limit = |lines: usize| if whole { usize::MAX } else { lines };
        let mut cut = false;
        let block = || {
            v_flex()
                .w_full()
                .min_w_0()
                .px_2()
                .py_1()
                .rounded(p.corners.normal)
                .bg(p.raised)
                .border_1()
                .border_color(p.line)
                .text_xs()
                .line_height(relative(1.55))
        };
        let mut body = v_flex().pl_5().pt_1().gap_1();
        if let Some(diff) = diff {
            let lines = diff_lines(&diff);
            cut |= lines.len() > DIFF_LINES && !whole;
            body =
                body.child(mono(block(), cx).px_0().children(lines.into_iter().take(limit(DIFF_LINES)).map(|line| {
                    let (back, fore) = match line.as_bytes().first() {
                        Some(b'+') => (Some(p.added), p.text),
                        Some(b'-') => (Some(p.removed), p.text),
                        Some(b'@') => (None, p.faint),
                        _ => (None, p.muted),
                    };
                    div()
                        .px_2()
                        .w_full()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_color(fore)
                        .when_some(back, |row, back| row.bg(back))
                        .child(if line.is_empty() { " ".to_owned() } else { line.to_owned() })
                })));
        }
        for (text, color) in input.into_iter().map(|text| (text, p.muted)).chain([(output, p.text)]) {
            if text.is_empty() {
                continue;
            }
            let (shown, more) = if whole { (text, false) } else { capped(&text, LINES) };
            cut |= more;
            body = body.child(mono(block(), cx).text_color(color).child(shown));
        }
        body.when(cut, |body| {
            let key = key.clone();
            body.child(h_flex().child(
                Button::new(SharedString::from(format!("{key}:all"))).ghost().xsmall().label("Show all").on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.whole.insert(key.clone());
                        this.remeasure(ix, cx);
                    }),
                ),
            ))
        })
        .into_any_element()
    }

    fn group(
        &mut self,
        items: &[Rc<Item>],
        key: SharedString,
        ix: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open(&key, false);
        let toggle = key.clone();
        let live = items.iter().any(|item| matches!(&**item, Item::Tool(call) if call.live));
        let mut group = v_flex().child(
            fold(key.clone(), p)
                .text_sm()
                .child(marker(live, p.sky, cx))
                .child(div().text_color(p.muted).child(group_label(items)))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), ix, cx))),
        );
        if open {
            let calls: Vec<AnyElement> = items
                .iter()
                .enumerate()
                .filter_map(|(at, item)| match &**item {
                    Item::Tool(call) => Some(self.call_row(call, format!("{key}/{at}").into(), ix, p, cx)),
                    _ => None,
                })
                .collect();
            group = group.child(v_flex().pl_4().children(calls));
        }
        group.into_any_element()
    }

    /// A subagent in one line: its title, and what it is doing, has done, or waits on.
    /// Adjacent rows keep the list's 10px row gap: the scroller owns the space between rows,
    /// so joining their borders would take plumbing the row model does not have.
    fn card(&self, delegation: &Delegation, key: SharedString, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let child = delegation.child.as_deref().and_then(|id| state.store.session(id));
        let at = state.playhead;
        let run = child.filter(|_| at.is_none()).map(|child| child.run);
        let needs_you = delegation.child.as_ref().is_some_and(|id| super::asks::waiting_on(state, id));
        let failed = delegation.call.failed.is_some() || matches!(run, Some(RunState::Failed));
        let (steps, last) = match delegation.child.as_deref().and_then(|id| state.store.transcript(id)) {
            Some(known) => (steps(&known.messages, at), last_action(&known.messages, at)),
            None => (0, "No steps yet".to_owned()),
        };
        let (right, right_color) = if needs_you {
            ("Needs you".to_owned(), p.amber)
        } else if failed {
            (if child.is_some() { "Failed" } else { "Could not start" }.to_owned(), p.coral)
        } else if matches!(run, Some(RunState::Interrupted)) {
            ("Stopped".to_owned(), p.muted)
        } else if run.is_some_and(|run| run.is_live()) {
            (last, p.muted)
        } else if steps > 0 {
            (format!("Done, {} {}", steps, if steps == 1 { "step" } else { "steps" }), p.muted)
        } else {
            (last, p.muted)
        };
        let color = if needs_you {
            p.amber
        } else if failed {
            p.coral
        } else {
            run.map_or(p.moss, |run| p.run(run))
        };
        let title = child
            .and_then(|session| session.info.title.clone())
            .filter(|title| !title.trim().is_empty())
            .map(SharedString::from)
            .unwrap_or_else(|| {
                if !delegation.task.is_empty() {
                    delegation.task.clone()
                } else if delegation.agent.is_empty() || delegation.agent == "agent" {
                    "Agent".into()
                } else {
                    delegation.agent.clone()
                }
            });
        let target = delegation.child.clone().filter(|id| state.store.session(id).is_some());
        h_flex()
            .id(ElementId::from(key))
            .min_h(px(32.))
            .gap_2()
            .items_center()
            .px_3()
            .py_1()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .child(div().size(px(8.)).flex_none().rounded_full().bg(color))
            .child(div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(title))
            .child(div().flex_none().max_w(relative(0.48)).truncate().text_xs().text_color(right_color).child(right))
            .when_some(target, |card, id| {
                card.tab_index(0)
                    .cursor_pointer()
                    .hover(|card| card.bg(p.lifted))
                    .focus_visible(|card| card.bg(p.lifted).border_color(p.lime))
                    .when(state.pointed.as_ref() == Some(&id), |card| card.bg(p.lifted))
                    .on_hover(crate::views::pointing(&self.state, id.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.state.update(cx, |state, cx| state.focus_on(Some(id), cx))
                    }))
            })
            .into_any_element()
    }
}

/// What a session was last seen doing, at the moment being looked at.
pub(super) fn last_action(messages: &[banyan_client::Message], at: Option<Millis>) -> String {
    messages
        .iter()
        .rev()
        .find_map(|message| match &message.body {
            banyan_client::MessageBody::Assistant(assistant) => {
                assistant.content.iter().rev().find_map(|part| match part {
                    banyan_client::Part::Tool(tool) if at.is_none_or(|at| tool.time.created <= at) => {
                        let (verb, target) = words::describe(
                            &tool.name,
                            tool.state.input(),
                            ran_later(tool, at) || tool.state.is_live(),
                        );
                        let target = if target.is_empty() { words::changed(tool.state.metadata()) } else { target };
                        // Before its input arrives, a tool has nothing to name yet.
                        Some(if target.is_empty() {
                            verb.trim_end_matches(" for").to_owned()
                        } else {
                            format!("{verb} {target}")
                        })
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .unwrap_or_else(|| "No steps yet".to_owned())
}

/// How many tool calls a transcript holds, up to the moment looked at.
fn steps(messages: &[banyan_client::Message], at: Option<Millis>) -> usize {
    messages
        .iter()
        .flat_map(|message| match &message.body {
            banyan_client::MessageBody::Assistant(assistant) => &assistant.content[..],
            _ => &[],
        })
        .filter(|part| matches!(part, banyan_client::Part::Tool(tool) if at.is_none_or(|at| tool.time.created <= at)))
        .count()
}

/// A one-line row that can be clicked or reached with the keyboard.
fn fold(key: SharedString, p: Palette) -> Stateful<gpui_kit::Div> {
    h_flex()
        .id(ElementId::from(key))
        .w_full()
        .min_w_0()
        .gap_2()
        .min_h(px(24.))
        .px_1()
        .rounded(p.corners.normal)
        .tab_index(0)
        .cursor_pointer()
        .hover(|row| row.bg(p.raised))
        .focus_visible(|row| row.bg(p.lifted))
}

/// The file a call read or changed, and which lines of it.
fn pointed_file(state: &AppState, message: &Id, call: &str, path: &str) -> Option<PointedFile> {
    let session = state.shown()?;
    let part = state.store.transcript(session)?.get(message).and_then(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.iter().find_map(|part| match part {
            Part::Tool(tool) if tool.id == call => Some(tool),
            _ => None,
        }),
        _ => None,
    });
    let input = part.and_then(|tool| tool.state.input());
    let number = |key: &str| Some(input?.get(key)?.as_u64()? as u32);
    let lines = match number("offset") {
        Some(from) => Some((from, from + number("limit").unwrap_or(1).max(1) - 1)),
        None => part.and_then(|tool| changed_lines(&diff_text(input, tool.state.metadata())?)),
    };
    Some(PointedFile { folder: state.directory_of(session)?, path: path.to_owned(), lines })
}

/// The first lines a diff added, as the file has them after it.
fn changed_lines(diff: &str) -> Option<(u32, u32)> {
    let mut lines = diff.lines().skip_while(|line| !line.starts_with("@@"));
    let start = lines.next()?.split('+').nth(1)?.split([',', ' ']).next()?.parse::<u32>().ok()?;
    let before = lines.clone().take_while(|line| line.starts_with(' ')).count() as u32;
    let added = lines.skip(before as usize).skip_while(|line| line.starts_with('-'));
    let added = added.take_while(|line| line.starts_with('+')).count() as u32;
    Some((start + before, start + before + added.max(1) - 1))
}

pub(super) fn mono<E: Styled>(element: E, cx: &App) -> E {
    element.font_family(cx.theme().mono_font_family.clone()).text_size(px(12.5))
}

pub(super) fn chip(text: SharedString, p: Palette) -> gpui_kit::Div {
    div().px_2().rounded(p.corners.normal).border_1().border_color(p.line).text_xs().text_color(p.muted).child(text)
}

fn working(color: Hsla, _cx: &App) -> AnyElement {
    // A still ring, not a spinning one: a repeating GPUI animation forces a
    // frame redraw of the whole window for as long as it is on screen.
    div().size(px(8.)).rounded_full().border_2().border_color(color).into_any_element()
}

fn marker(live: bool, color: Hsla, cx: &App) -> AnyElement {
    let p = Palette::of(cx);
    div()
        .w(px(12.))
        .flex_none()
        .flex()
        .justify_center()
        .child(if live {
            working(color, cx)
        } else {
            div().size(px(7.)).rounded(p.corners.small).bg(color).into_any_element()
        })
        .into_any_element()
}

fn tint(tone: Tone, p: Palette) -> Hsla {
    match tone {
        Tone::Quiet => p.faint,
        Tone::Warn => p.amber,
        Tone::Error => p.coral,
    }
}

/// The first lines of a long text, and whether anything was left out.
pub(super) fn capped(text: &str, lines: usize) -> (String, bool) {
    let by_line = text.match_indices('\n').nth(lines - 1).map_or(text.len(), |(at, _)| at);
    let mut end = by_line.min(CHARS);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), end < text.trim_end().len())
}

/// The local time of day, as `14:05`.
pub(super) fn clock(at: Millis) -> String {
    let local = (at / 1000.0) as i64 + (words::local_offset(at) / 1000.0) as i64;
    let minutes = local.div_euclid(60).rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::{capped, changed_lines};

    #[test]
    fn long_output_is_cut_by_lines_and_length() {
        assert_eq!(capped("a\nb\nc", 2), ("a\nb".to_owned(), true));
        assert_eq!(capped("a\nb\n", 5), ("a\nb\n".to_owned(), false));
        assert!(capped(&"é".repeat(4_000), 5).1);
    }

    #[test]
    fn an_edit_points_at_the_lines_it_added() {
        let diff = "--- a/x.rs\n+++ b/x.rs\n@@ -10,4 +12,5 @@ fn x()\n one\n two\n-old\n+new\n+newer\n three\n@@ -40 +44 @@\n+z";
        assert_eq!(changed_lines(diff), Some((14, 15)));
        assert_eq!(changed_lines("@@ -3,3 +3,2 @@\n a\n-b\n c"), Some((4, 4)), "only removed");
        assert_eq!(changed_lines("@@\n-a\n+b"), None);
    }
}
