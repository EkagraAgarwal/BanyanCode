//! The report: sentences first, then a ribbon for each session, then the files.

use banyan_client::lab::away::report::{Kind, Lane, Line, Report, Topic, length};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Hsla, SharedString, div, px, relative};

use super::{Away, Range, Tab, clock, mono, section};
use crate::state::now;
use crate::theme::Palette;

/// More rows than this push everything else out of sight.
const LANES: usize = 16;
const FOLDERS: usize = 14;

impl Away {
    pub(super) fn summary(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let report = self.report.clone();
        let quiet = report.lines.is_empty() && report.lanes.is_empty() && report.folders.is_empty();
        v_flex()
            .w_full()
            .gap_6()
            .child(self.ranges(p, cx))
            .child(self.headline(&report, p))
            .children(self.insight(&report, p, cx))
            .children(self.answered(p, cx))
            .children(quiet.then(|| {
                div().text_sm().text_color(p.muted).child(
                    "Pick a longer time above. The next report comes by itself when you return after three minutes or more.",
                )
            }))
            .children(self.lines(&report, p, cx))
            .when(!report.lanes.is_empty(), |page| page.child(self.ribbons(&report, p, cx)))
            .when(!report.folders.is_empty(), |page| page.child(self.files(&report, p)))
            .when(report.partial > 0, |page| {
                page.child(div().text_xs().text_color(p.muted).child(format!(
                    "Older steps of {} are not loaded here, so files and money may be higher.",
                    count(report.partial, "session")
                )))
            })
    }

    fn ranges(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let pick = |id: &'static str, label: SharedString, range: Range, on: bool, cx: &mut Context<Self>| {
            Button::new(id)
                .small()
                .outline()
                .selected(on)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.pick(range, cx)))
        };
        let away = self.absence.map(|span| {
            let label = format!("Since you left at {}", clock::at(span.from, now()));
            pick("range-away", label.into(), Range::Away(span), matches!(self.range, Range::Away(_)), cx)
        });
        let since = matches!(self.range, Range::Since(_));
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(away)
                    .child(pick("range-hour", "Last hour".into(), Range::Hour, self.range == Range::Hour, cx))
                    .child(pick(
                        "range-morning",
                        "Since this morning".into(),
                        Range::Morning,
                        self.range == Range::Morning,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().w(px(72.)).child(Input::new(&self.since).small().aria_label("Time")))
                            .child(
                                Button::new("range-since")
                                    .small()
                                    .outline()
                                    .selected(since)
                                    .label("Since this time")
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_since(cx))),
                            ),
                    ),
            )
            .children(self.problem.clone().map(|problem| div().text_xs().text_color(p.coral).child(problem)))
    }

    fn headline(&self, report: &Report, p: Palette) -> Div {
        let at = now();
        let mut facts = vec![format!(
            "{} to {}, {}",
            clock::at(report.span.from, at),
            clock::at(report.span.to, at),
            length(report.span.length())
        )];
        if report.files > 0 {
            facts.push(format!("{} changed", count(report.files, "file")));
        }
        if report.spent > 0.0 {
            facts.push(format!("${:.2} spent", report.spent));
        }
        v_flex()
            .gap_1()
            .child(div().text_xl().font_semibold().child(report.headline.clone()))
            .child(div().text_sm().text_color(p.muted).child(format!("{}.", facts.join(". "))))
    }

    /// Time lost while waiting, which no list of events shows.
    fn insight(&self, report: &Report, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if report.gap.is_none() && report.lost.is_none() {
            return None;
        }
        let blamed = report.gap.as_ref().is_some_and(|gap| gap.cause.is_some()) || report.lost.is_some();
        let gap = report.gap.as_ref().map(|gap| (gap.text.clone(), gap.cause.clone()));
        let lost = report.lost.clone().map(|(text, cause)| (text, Some(cause)));
        let rows = gap.into_iter().chain(lost).enumerate().map(|(ix, (text, cause))| {
            let row = h_flex()
                .id(("insight", ix))
                .w_full()
                .px_2()
                .py_1()
                .gap_3()
                .rounded(px(6.))
                .child(div().flex_1().min_w_0().when(ix == 0, |text| text.font_medium()).text_sm().child(text));
            match cause {
                Some(id) => row
                    .cursor_pointer()
                    .hover(|row| row.bg(p.lifted))
                    .child(Icon::empty().path("icons/chevron-right.svg").size(px(14.)).text_color(p.faint))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.open(id.clone(), cx));
                    })),
                None => row,
            }
        });
        let rows: Vec<_> = rows.collect();
        Some(
            h_flex()
                .w_full()
                .items_start()
                .gap_1()
                .p_2()
                .rounded(px(10.))
                .border_1()
                .border_color(if blamed { p.amber } else { p.line })
                .bg(p.raised)
                .child(div().flex_none().pt(px(6.)).pl_2().child(
                    Icon::empty().path("icons/hourglass.svg").size(px(16.)).text_color(if blamed {
                        p.amber
                    } else {
                        p.faint
                    }),
                ))
                .child(v_flex().flex_1().min_w_0().children(rows)),
        )
    }

    /// What unattended mode did in this time.
    fn answered(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let span = self.report.span;
        let recent = || self.memory.log.iter().filter(move |entry| entry.at >= span.from && entry.at <= span.to);
        let (allowed, held) = (recent().filter(|entry| entry.allowed).count(), recent().filter(|entry| !entry.allowed));
        let held = held.count();
        (allowed + held > 0).then(|| {
            h_flex()
                .gap_3()
                .text_sm()
                .child(
                    div().text_color(p.muted).child(format!(
                        "Unattended mode allowed {} and held {held} for you.",
                        count(allowed, "request")
                    )),
                )
                .child(Button::new("see-log").small().outline().label("See them").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.tab = Tab::Unattended;
                        cx.notify();
                    },
                )))
        })
    }

    fn lines(&self, report: &Report, p: Palette, cx: &mut Context<Self>) -> Vec<Div> {
        let groups: [(&str, &[Topic]); 5] = [
            ("Needs you", &[Topic::Waits]),
            ("Went wrong", &[Topic::Failed, Topic::Red]),
            ("Fixed", &[Topic::Green]),
            ("Done", &[Topic::Finished, Topic::Stopped]),
            ("Still going", &[Topic::Working]),
        ];
        let mut ix = 0;
        groups
            .into_iter()
            .filter_map(|(title, topics)| {
                let lines: Vec<&Line> = report.lines.iter().filter(|line| topics.contains(&line.topic)).collect();
                if lines.is_empty() {
                    return None;
                }
                let rows = lines.iter().map(|line| {
                    ix += 1;
                    self.line(ix, line, p, cx)
                });
                let rows: Vec<_> = rows.collect();
                Some(section(title, None, p).child(v_flex().w_full().children(rows)))
            })
            .collect()
    }

    fn line(&self, ix: usize, line: &Line, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = line.session.clone();
        let code = matches!(line.topic, Topic::Waits | Topic::Red | Topic::Green | Topic::Working);
        h_flex()
            .id(("away-line", ix))
            .w_full()
            .items_start()
            .gap_3()
            .px_2()
            .py(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .child(div().flex_none().mt(px(6.)).size(px(8.)).rounded_full().bg(tone(line.topic, p)))
            .child(v_flex().flex_1().min_w_0().gap(px(2.)).child(div().text_sm().child(line.text.clone())).children(
                line.detail.clone().map(|detail| {
                    let text = if code { mono(cx) } else { div().text_sm() };
                    text.w_full().truncate().text_color(p.muted).child(detail)
                }),
            ))
            .child(
                div()
                    .flex_none()
                    .mt(px(3.))
                    .child(Icon::empty().path("icons/chevron-right.svg").size(px(14.)).text_color(p.faint)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| state.open(id.clone(), cx));
            }))
    }

    fn ribbons(&self, report: &Report, p: Palette, cx: &mut Context<Self>) -> Div {
        let at = now();
        let more = report.lanes.len().saturating_sub(LANES);
        let rows: Vec<_> = report
            .lanes
            .iter()
            .take(LANES)
            .enumerate()
            .map(|(ix, lane)| self.ribbon(ix, lane, report, p, cx))
            .collect();
        let axis = [0.0, 0.5, 1.0].map(|share| clock::at(report.span.from + report.span.length() * share, at));
        let legend = [
            ("Working", Kind::Working),
            ("Waiting for you", Kind::Waiting),
            ("Failed", Kind::Failed),
            ("Idle", Kind::Idle),
        ];
        section("Where the time went", None, p)
            .child(h_flex().flex_wrap().gap_4().children(legend.map(|(label, kind)| {
                h_flex()
                    .gap(px(6.))
                    .text_xs()
                    .text_color(p.muted)
                    .child(
                        div()
                            .w(px(12.))
                            .h(if kind == Kind::Idle { px(3.) } else { px(9.) })
                            .rounded(px(2.))
                            .bg(paint(kind, p)),
                    )
                    .child(label)
            })))
            .child(v_flex().w_full().children(rows))
            .child(
                h_flex()
                    .w_full()
                    .px_2()
                    .gap_3()
                    .text_xs()
                    .text_color(p.faint)
                    .child(div().w(relative(0.34)).flex_none())
                    .child(h_flex().flex_1().justify_between().children(axis))
                    .child(div().w(px(58.)).flex_none()),
            )
            .when(more > 0, |section| {
                section
                    .child(div().px_2().text_xs().text_color(p.muted).child(format!("{} more", count(more, "session"))))
            })
    }

    fn ribbon(
        &self,
        ix: usize,
        lane: &Lane,
        report: &Report,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, total) = (lane.session.clone(), report.span.length().max(1.0));
        let blocks = lane.segments.iter().map(|segment| {
            let left = ((segment.span.from - report.span.from) / total) as f32;
            let wide = (segment.span.length() / total) as f32;
            let tall = if segment.kind == Kind::Idle { 3. } else { 12. };
            div()
                .absolute()
                .left(relative(left))
                .w(relative(wide))
                .min_w(px(2.))
                .top(px((16. - tall) / 2.))
                .h(px(tall))
                .rounded(px(2.))
                .bg(paint(segment.kind, p))
        });
        let blocks: Vec<_> = blocks.collect();
        h_flex()
            .id(("away-lane", ix))
            .w_full()
            .h(px(26.))
            .px_2()
            .gap_3()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .child(
                div()
                    .w(relative(0.34))
                    .flex_none()
                    .when(lane.child, |title| title.pl_4().text_color(p.muted))
                    .text_sm()
                    .truncate()
                    .child(lane.title.clone()),
            )
            .child(div().relative().flex_1().h(px(16.)).children(blocks))
            .child(
                div()
                    .w(px(58.))
                    .flex_none()
                    .text_xs()
                    .text_right()
                    .text_color(p.amber)
                    .when(lane.waited >= 1_000.0, |cell| cell.child(length(lane.waited))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| state.open(id.clone(), cx));
            }))
    }

    fn files(&self, report: &Report, p: Palette) -> Div {
        let more = report.folders.len().saturating_sub(FOLDERS);
        let rows = report.folders.iter().take(FOLDERS).map(|folder| {
            let (added, removed) =
                folder.files.iter().fold((0, 0), |sum, file| (sum.0 + file.added, sum.1 + file.removed));
            let names = folder.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>().join(", ");
            let place = if folder.path.is_empty() {
                folder.project.clone()
            } else {
                format!("{}/{}", folder.project, folder.path)
            };
            h_flex()
                .w_full()
                .px_2()
                .py(px(4.))
                .gap_3()
                .text_sm()
                .child(div().w(relative(0.34)).flex_none().truncate().child(place))
                .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(names))
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .text_xs()
                        .when(added > 0, |row| row.child(div().text_color(p.leaf).child(format!("+{added}"))))
                        .when(removed > 0, |row| row.child(div().text_color(p.coral).child(format!("-{removed}"))))
                        .child(
                            div().w(px(48.)).text_right().text_color(p.muted).child(count(folder.files.len(), "file")),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        section("Files changed", None, p).child(v_flex().w_full().children(rows)).when(more > 0, |section| {
            section.child(div().px_2().text_xs().text_color(p.muted).child(format!("{} more", count(more, "folder"))))
        })
    }
}

fn tone(topic: Topic, p: Palette) -> Hsla {
    match topic {
        Topic::Waits => p.amber,
        Topic::Failed | Topic::Red => p.coral,
        Topic::Green => p.leaf,
        Topic::Finished => p.moss,
        Topic::Stopped => p.faint,
        Topic::Working => p.lime,
    }
}

fn paint(kind: Kind, p: Palette) -> Hsla {
    match kind {
        Kind::Working => p.lime,
        Kind::Waiting => p.amber,
        Kind::Failed => p.coral,
        Kind::Idle => p.line_strong,
    }
}

pub(super) fn count(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}
