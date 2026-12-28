//! One lesson: the error, the way out, and what everybody paid for it.

use banyan_client::Id;
use banyan_client::lab::lessons::{FileFix, Lesson, Met, clip, short};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Hsla, SharedString, div, px, relative};

use super::{Lessons, MEASURE, ago, price};
use crate::state::now;
use crate::theme::Palette;

/// Lines of a fix shown on the card. The rest is in the session.
const LINES: usize = 6;

impl Lessons {
    pub(super) fn card(&mut self, lesson: &Lesson, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let waiting = self.report.matches.iter().any(|found| found.lesson == lesson.key);
        let (state, color) = match lesson {
            _ if waiting => ("Needed now", p.lime),
            _ if !lesson.solved() => ("Open", p.coral),
            _ if lesson.told() => ("Told", p.sky),
            _ => ("Solved", p.leaf),
        };
        let editing = self.editing.as_ref().filter(|editing| editing.key == lesson.key);
        let line: SharedString = lesson.signature.line.clone().into();
        v_flex()
            .w_full()
            .max_w(px(MEASURE))
            .rounded(px(10.))
            .border_1()
            .border_color(if waiting { p.lime } else { p.line })
            .bg(p.raised)
            .child(
                h_flex()
                    .px_4()
                    .pt_3()
                    .gap_3()
                    .child(chip(state, color))
                    .child(
                        mono(div(), cx)
                            .id(id("line", lesson))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(line.clone())
                            .tooltip(move |window, cx| Tooltip::new(line.clone()).build(window, cx)),
                    )
                    .child(self.tools(lesson, cx)),
            )
            .child(
                v_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .map(|body| match editing {
                        Some(editing) => body.child(
                            h_flex()
                                .gap_2()
                                .child(div().flex_1().min_w_0().child(Input::new(&editing.input).small()))
                                .child(
                                    Button::new("lesson-save")
                                        .primary()
                                        .small()
                                        .label("Save")
                                        .on_click(cx.listener(|this, _, _, cx| this.keep_edit(cx))),
                                )
                                .child(
                                    Button::new("lesson-cancel")
                                        .ghost()
                                        .small()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| this.drop_edit(cx))),
                                ),
                        ),
                        None => body.child(div().text_sm().child(answer(lesson))),
                    })
                    .children(lesson.fix.as_ref().and_then(|fix| fix.quote.clone()).map(|quote| {
                        div().text_sm().text_color(p.muted).child(format!("\"{}\"", quote.trim_matches('"')))
                    }))
                    .children(
                        lesson
                            .fix
                            .iter()
                            .filter(|_| lesson.advice.is_none())
                            .flat_map(|fix| fix.files.iter().take(2))
                            .map(|file| change(file, p, cx)),
                    ),
            )
            .child(self.ledger(lesson, p, cx))
            .child(self.actions(lesson, p, cx))
            .into_any_element()
    }

    fn tools(&self, lesson: &Lesson, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tool = |name: &str, icon: &str, tip: &'static str| {
            Button::new(id(name, lesson))
                .ghost()
                .xsmall()
                .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                .tooltip(tip)
                .accessibility_label(tip)
        };
        let key = || lesson.key.clone();
        let (pin, edit, throw) = (key(), key(), key());
        let tip =
            if lesson.pinned { "Unpin. It will not be kept after this session" } else { "Pin it for later sessions" };
        h_flex()
            .flex_none()
            .gap_1()
            .child(
                tool("pin", "pin", tip)
                    .selected(lesson.pinned)
                    .on_click(cx.listener(move |this, _, _, cx| this.pin(&pin, cx))),
            )
            .child(
                tool("edit", "pencil", "Change what works. This also pins it")
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(&edit, window, cx))),
            )
            .child(
                tool("throw", "trash", "Throw it away")
                    .on_click(cx.listener(move |this, _, _, cx| this.throw(&throw, cx))),
            )
    }

    /// Everybody who met the error, with a bar for the time it took them.
    fn ledger(&self, lesson: &Lesson, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let everyone = lesson.solver.iter().chain(&lesson.others);
        let most = everyone.clone().map(|met| met.spent).fold(1.0, f64::max);
        let rows: Vec<_> = everyone
            .enumerate()
            .map(|(ix, met)| {
                let solver = ix == 0 && lesson.solver.is_some();
                let color = match met {
                    _ if solver => p.leaf,
                    met if met.after => p.amber,
                    _ => p.coral,
                };
                self.person(lesson, met, solver, (met.spent / most) as f32, color, p, cx)
            })
            .collect();
        v_flex().mx_4().py_2().gap_1().border_t_1().border_color(p.line).children(rows)
    }

    #[allow(clippy::too_many_arguments)]
    fn person(
        &self,
        lesson: &Lesson,
        met: &Met,
        solver: bool,
        share: f32,
        color: Hsla,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let session = met.session.clone();
        let known = self.state.read(cx).store.session(&session).is_some();
        let tried = (!met.tried.is_empty() && met.stuck())
            .then(|| format!("Tried without luck: {}", clip(&met.tried.join(", "), 160)));
        let name = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(met.title.clone()))
                    .child(div().flex_none().text_xs().text_color(p.faint).child(met.project.clone())),
            )
            .child(div().truncate().text_xs().text_color(p.muted).child(story(met, solver)))
            .children(tried.map(|text| div().truncate().text_xs().text_color(p.muted).child(text)));
        h_flex()
            .id(id(&format!("met-{}", met.session), lesson))
            .gap_3()
            .px_2()
            .mx(px(-8.))
            .py_1()
            .rounded(px(6.))
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .map(|dot| if met.live { dot.bg(p.lime) } else { dot.border_1().border_color(p.faint) }),
            )
            .child(name)
            .child(
                v_flex()
                    .flex_none()
                    .w(px(120.))
                    .gap_1()
                    .child(div().text_xs().text_right().text_color(p.muted).child(price(met.spent, met.cost)))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.line)
                            .child(div().h_full().rounded_full().bg(color).w(relative(share.clamp(0.03, 1.0)))),
                    ),
            )
            .when(known, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(p.lifted))
                    .tooltip(|window, cx| Tooltip::new("Open this session").build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let session = session.clone();
                        this.state.update(cx, |state, cx| state.open(session, cx));
                    }))
            })
    }

    fn actions(&self, lesson: &Lesson, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let key = lesson.key.clone();
        let footer = h_flex().flex_wrap().px_4().pb_3().gap_2();
        if !lesson.solved() {
            return footer.child(
                Button::new(id("write", lesson))
                    .outline()
                    .small()
                    .label("Write down what works")
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(&key, window, cx))),
            );
        }
        let copied = self.copied.as_ref() == Some(&lesson.key);
        let (time, cost) = lesson.avoidable();
        let saving = (time > 0.0).then(|| format!("Knowing it could have saved {}", price(time, cost)));
        let stuck: Vec<Id> = self
            .report
            .matches
            .iter()
            .filter(|found| found.lesson == lesson.key)
            .map(|found| found.session.clone())
            .collect();
        let first = stuck.first().and_then(|session| {
            let title = lesson.others.iter().find(|met| met.session == *session)?.title.clone();
            let (key, session) = (key.clone(), session.clone());
            Some(
                Button::new(id("tell-first", lesson))
                    .primary()
                    .small()
                    .label(format!("Tell \"{}\"", clip(&title, 30)))
                    .on_click(cx.listener(move |this, _, _, cx| this.tell(&key, &session, cx))),
            )
        });
        footer
            .children(first)
            .child(self.picker(lesson, &stuck, cx))
            .child(
                Button::new(id("copy", lesson))
                    .ghost()
                    .small()
                    .label(if copied { "Copied" } else { "Tell the project" })
                    .tooltip("Copies a line for the project's AGENTS.md")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy(&key, cx))),
            )
            .child(div().flex_1())
            .children(saving.map(|text| div().text_xs().text_color(p.amber).child(text)))
    }

    /// Every running agent, the ones that need it first.
    fn picker(&self, lesson: &Lesson, stuck: &[Id], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let solver = lesson.solver.as_ref().map(|met| met.session.clone());
        let mut agents: Vec<(bool, String, Id)> = state
            .store
            .sessions
            .values()
            .filter(|session| session.run.is_live() && Some(&session.info.id) != solver.as_ref())
            .map(|session| {
                let id = session.info.id.clone();
                let title = clip(&banyan_client::lab::lessons::title_of(&state.store, &id), 40);
                let project = banyan_client::lab::lessons::project_of(&state.store, &id);
                (!stuck.contains(&id), format!("{title}, {project}"), id)
            })
            .collect();
        agents.sort();
        let (view, key) = (cx.entity().downgrade(), lesson.key.clone());
        Button::new(id("tell", lesson))
            .outline()
            .small()
            .label("Tell a running agent")
            .dropdown_caret(true)
            .disabled(agents.is_empty() || !state.is_live())
            .dropdown_menu(move |menu, _, _| {
                agents.iter().fold(menu.max_h(px(320.)).scrollable(true), |menu, (_, label, session)| {
                    let (view, key, session) = (view.clone(), key.clone(), session.clone());
                    menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.tell(&key, &session, cx)).ok();
                    }))
                })
            })
    }
}

fn id(name: &str, lesson: &Lesson) -> SharedString {
    format!("lesson-{name}-{}", lesson.key).into()
}

fn mono(element: Div, cx: &App) -> Div {
    element.font_family(cx.theme().mono_font_family.clone()).text_size(px(12.5))
}

fn chip(text: &'static str, color: Hsla) -> impl IntoElement {
    h_flex()
        .flex_none()
        .gap_1p5()
        .text_xs()
        .child(div().size(px(8.)).rounded(px(2.)).bg(color))
        .child(div().text_color(color).font_semibold().child(text))
}

/// The way out in one sentence.
fn answer(lesson: &Lesson) -> String {
    if !lesson.solved() {
        let count = lesson.others.len();
        return format!("{count} agents ran into this and nobody has solved it yet.");
    }
    let worked = lesson.worked();
    let mut letters = worked.chars();
    let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
    let dot = if worked.ends_with('.') { "" } else { "." };
    format!("{first}{}{dot}", letters.as_str())
}

/// "Solved it 9m ago after 1 failed run", "2 failed runs, still stuck".
fn story(met: &Met, solver: bool) -> String {
    let runs = format!("{} failed {}", met.failures, if met.failures == 1 { "run" } else { "runs" });
    let when = ago(met.solved.unwrap_or(met.last), now());
    match (met.solved.is_some(), met.told) {
        (true, _) if solver => format!("Solved it {when} after {runs}"),
        (true, Some(_)) => format!("Told, and solved it {when} after {runs}"),
        (true, None) if met.after => format!("Solved it again {when} after {runs}"),
        (true, None) => format!("Solved it too, {when} after {runs}"),
        (false, Some(told)) => format!("Told {}, {runs} so far", ago(told, now())),
        (false, None) if met.gone => format!("Got past it, {runs}"),
        (false, None) if met.live => format!("{runs}, last one {when}, still stuck"),
        (false, None) => format!("{runs}, last one {when}, never solved"),
    }
}

fn change(file: &FileFix, p: Palette, cx: &App) -> impl IntoElement + use<> {
    let removed = file.removed.iter().map(|line| ('-', line, p.removed));
    let lines: Vec<_> = removed.chain(file.added.iter().map(|line| ('+', line, p.added))).collect();
    let more = lines.len().saturating_sub(LINES);
    mono(v_flex(), cx)
        .rounded(px(6.))
        .border_1()
        .border_color(p.line)
        .bg(p.bg)
        .overflow_hidden()
        .child(
            div()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(p.line)
                .text_xs()
                .text_color(p.muted)
                .child(short(&file.file).to_owned()),
        )
        .child(v_flex().py_1().children(lines.into_iter().take(LINES).map(|(sign, line, color)| {
            h_flex()
                .px_3()
                .gap_2()
                .child(div().flex_none().text_color(color).child(sign.to_string()))
                .child(div().flex_1().min_w_0().truncate().text_color(color).child(line.trim_end().replace('\t', "  ")))
        })))
        .when(more > 0, |block| {
            block.child(div().px_3().pb_1().text_xs().text_color(p.faint).child(match more {
                1 => "1 more line".to_owned(),
                count => format!("{count} more lines"),
            }))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_tells_how_it_went() {
        let mut met = Met {
            session: Id::from("a"),
            title: "Parser".into(),
            project: "one".into(),
            first: 0.0,
            last: now(),
            failures: 2,
            spent: 1.0,
            cost: 0.0,
            live: true,
            solved: None,
            gone: false,
            tried: Vec::new(),
            after: true,
            told: None,
        };
        assert_eq!(story(&met, false), "2 failed runs, last one just now, still stuck");
        met.told = Some(now());
        assert_eq!(story(&met, false), "Told just now, 2 failed runs so far");
        met.solved = Some(now());
        met.failures = 1;
        assert_eq!(story(&met, false), "Told, and solved it just now after 1 failed run");
    }
}
