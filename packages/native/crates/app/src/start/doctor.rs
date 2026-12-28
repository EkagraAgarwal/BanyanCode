//! Check my setup: what BanyanCode needs on this computer, what is wrong and how to fix it.

use std::rc::Rc;

use banyan_client::checkup::{self, Check, Fix, Group, Mark};
use gpui_kit::component::button::Button;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, FontWeight, Hsla, SharedString, Task, Window, div, px};

use super::{Command, Piece};
use crate::state::AppState;
use crate::theme::Palette;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Check my setup",
        about: "Looks at the command, git, the service, your providers and the project folder, and says how to fix what is wrong.",
        run: open,
    }],
    ..Piece::new("doctor", "Setup check", "Finds what is missing or broken on this computer, with a command to copy for each fix.")
});

pub struct Doctor {
    state: Entity<AppState>,
    checks: Rc<Vec<Check>>,
    home: Option<String>,
    /// The check that runs now. None once its result shows.
    running: Option<Task<()>>,
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let mut doctor = Doctor { state: state.clone(), checks: Rc::default(), home: checkup::home(), running: None };
        doctor.run(cx);
        doctor
    });
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(620.));
        dialog
            .title("Check my setup")
            .w((size.width - px(48.)).min(px(680.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

impl Doctor {
    fn run(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let facts = checkup::gather(state.directory.clone(), state.demo.is_some());
        self.running = Some(cx.spawn(async move |this, cx| {
            let checks = checkup::judge(&facts.await);
            this.update(cx, |this, cx| {
                this.checks = Rc::new(checks);
                this.running = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn row(&self, check: &Check, p: Palette, cx: &App) -> AnyElement {
        let tone = tone(check.mark, p);
        let title = h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().text_sm().font_weight(FontWeight::MEDIUM).child(check.title))
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .text_sm()
                    .text_color(tone)
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(tone))
                    .child(check.mark.word()),
            );
        v_flex()
            .id(check.id)
            .py_3()
            .gap_1()
            .border_t_1()
            .border_color(p.line)
            .child(title)
            .child(
                div().text_sm().text_color(p.muted).child(checkup::tidy(&check.finding, self.home.as_deref())),
            )
            .children(check.fix.as_ref().map(|fix| advice(check.id, fix, p, cx)))
            .into_any_element()
    }
}

pub fn tone(mark: Mark, p: Palette) -> Hsla {
    match mark {
        Mark::Good => p.leaf,
        Mark::Attention => p.amber,
        Mark::Problem => p.coral,
        Mark::Unknown => p.faint,
    }
}

/// What to do about a finding, with the command to copy.
pub fn advice(id: &'static str, fix: &Fix, p: Palette, cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .gap_2()
        .pt_1()
        .child(div().text_sm().child(fix.text.clone()))
        .children(fix.command.clone().map(|line| command(id, line, p, cx)))
}

/// A terminal command with a copy button.
pub fn command(id: &'static str, line: impl Into<SharedString>, p: Palette, cx: &App) -> impl IntoElement + use<> {
    let line = line.into();
    h_flex()
        .w_full()
        .pl_3()
        .pr_1()
        .py_1()
        .gap_2()
        .rounded(px(7.))
        .border_1()
        .border_color(p.line)
        .bg(p.lifted)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(px(12.5))
                .child(line.clone()),
        )
        .child(
            Clipboard::new(SharedString::from(format!("copy-{id}")))
                .small()
                .label("Copy")
                .accessibility_label(format!("Copy {line}"))
                .value(line),
        )
}

impl Render for Doctor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let running = self.running.is_some();
        let summary = if running { "Checking. This can take a few seconds.".into() } else { checkup::summary(&self.checks) };
        let groups = Group::ALL.into_iter().filter_map(|group| {
            let rows: Vec<_> =
                self.checks.iter().filter(|check| check.group == group).map(|check| self.row(check, p, cx)).collect();
            (!rows.is_empty()).then(|| {
                v_flex()
                    .child(
                        div()
                            .pb_2()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.faint)
                            .child(group.title()),
                    )
                    .children(rows)
            })
        });
        let (checks, home) = (self.checks.clone(), self.home.clone());
        v_flex()
            .size_full()
            .gap_3()
            .child(div().text_sm().child(summary))
            .child(
                v_flex()
                    .id("setup-checks")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pr_3()
                    .gap_4()
                    .when(running, |list| list.opacity(0.55))
                    .children(groups),
            )
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("check-again")
                            .small()
                            .icon(IconName::RefreshCw)
                            .label("Check again")
                            .disabled(running)
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                    )
                    .when(!self.checks.is_empty(), |row| {
                        row.child(
                            Clipboard::new("copy-report")
                                .small()
                                .label("Copy report")
                                .tooltip("Plain text for a bug report. It holds no password, and your home folder is written as ~.")
                                .value_fn(move |_, _| {
                                    checkup::report(&checks, env!("CARGO_PKG_VERSION"), home.as_deref()).into()
                                }),
                        )
                    }),
            )
    }
}
