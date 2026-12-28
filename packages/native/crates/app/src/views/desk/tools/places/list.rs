//! The short list on top and every place below it.

use std::rc::Rc;

use banyan_client::read::places::{Place, Places, Tone, count_of};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Hsla, Pixels, Role, SharedString, Size, div, px, size};

use super::PlacesView;
use crate::theme::Palette;

const HEAD: f32 = 28.0;
const ROW: f32 = 44.0;
const NOTE: f32 = 24.0;
/// Notes shown before the short list scrolls.
const NOTES: usize = 5;
/// Half the width of the ahead and behind drawing.
const HALF: f32 = 26.0;

#[derive(Clone, Debug)]
pub(super) enum Entry {
    Head(&'static str, usize),
    Say(&'static str),
    Place { place: Place, title: SharedString, line: SharedString, side: Side, quiet: bool },
}

/// What stands at the right of a row.
#[derive(Clone, Debug)]
pub(super) enum Side {
    None,
    Text(SharedString, Shade),
    /// Behind, ahead, and the most of either on any branch.
    Apart(usize, usize, usize),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Shade {
    Bad,
    Open,
    Quiet,
}

impl Shade {
    fn color(self, p: Palette) -> Hsla {
        match self {
            Self::Bad => p.coral,
            Self::Open => p.amber,
            Self::Quiet => p.faint,
        }
    }
}

pub(super) fn entries(places: &Places) -> (Rc<Vec<Entry>>, Rc<Vec<Size<Pixels>>>) {
    let mut entries = vec![Entry::Head("Worktrees", places.worktrees.len())];
    for worktree in &places.worktrees {
        let side = if worktree.conflicts > 0 {
            Side::Text(count_of(worktree.conflicts, "conflict").into(), Shade::Bad)
        } else if let Some(busy) = worktree.busy {
            Side::Text(format!("in a {}", busy.name()).into(), Shade::Bad)
        } else if worktree.missing {
            Side::Text("folder gone".into(), Shade::Bad)
        } else if worktree.failed.is_some() {
            Side::Text("not readable".into(), Shade::Bad)
        } else if worktree.changed > 0 {
            Side::Text(count_of(worktree.changed, "file").into(), Shade::Open)
        } else {
            Side::Text("clean".into(), Shade::Quiet)
        };
        let folder = if worktree.here { "this folder".to_owned() } else { worktree.folder() };
        entries.push(Entry::Place {
            place: Place::Worktree(worktree.path.clone()),
            title: worktree.name().into(),
            line: with_age(worktree.last.map(|at| places.ago(at)), &folder).into(),
            side,
            quiet: false,
        });
    }
    entries.push(Entry::Head("Branches", places.branches.len()));
    let most = places.branches.iter().filter_map(|branch| branch.apart).map(|(a, b)| a.max(b)).max().unwrap_or(0);
    for branch in &places.branches {
        let extra = if branch.default {
            "the default branch"
        } else if branch.merged() {
            "merged"
        } else if branch.upstream.as_ref().is_some_and(|upstream| upstream.gone) {
            "remote branch gone"
        } else {
            branch.author.as_str()
        };
        entries.push(Entry::Place {
            place: Place::Branch(branch.name.clone()),
            title: branch.name.clone().into(),
            line: with_age(Some(places.ago(branch.at)), extra).into(),
            side: match branch.apart.filter(|_| !branch.default) {
                Some((ahead, behind)) => Side::Apart(behind, ahead, most),
                None => Side::None,
            },
            quiet: branch.merged(),
        });
    }
    entries.push(Entry::Head("Stashes", places.stashes.len()));
    for stash in &places.stashes {
        let on = stash.branch.as_ref().map(|branch| format!("on {branch}")).unwrap_or_default();
        entries.push(Entry::Place {
            place: Place::Stash(stash.commit.clone()),
            title: stash.message.clone().into(),
            line: with_age(Some(places.ago(stash.at)), &on).into(),
            side: Side::Text(count_of(stash.files.len(), "file").into(), Shade::Quiet),
            quiet: false,
        });
    }
    entries.push(Entry::Head("On no branch", places.loose.len()));
    if places.loose.is_empty() {
        entries.push(Entry::Say("None in the last 14 days."));
    }
    for loose in &places.loose {
        let what = match (&loose.newer, &loose.why) {
            (Some(branch), _) => format!("newer version on {branch}"),
            (None, Some(why)) => why.to_lowercase(),
            (None, None) => loose.author.clone(),
        };
        entries.push(Entry::Place {
            place: Place::Loose(loose.commit.clone()),
            title: loose.subject.clone().into(),
            line: with_age(Some(places.ago(loose.at)), &what).into(),
            side: Side::Text(count_of(loose.count, "commit").into(), Shade::Quiet),
            quiet: loose.newer.is_some(),
        });
    }
    let sizes = entries
        .iter()
        .map(|entry| size(px(0.), px(if matches!(entry, Entry::Place { .. }) { ROW } else { HEAD })))
        .collect();
    (Rc::new(entries), Rc::new(sizes))
}

fn with_age(age: Option<String>, what: &str) -> String {
    match age {
        Some(age) if what.is_empty() => age,
        Some(age) => format!("{age} · {what}"),
        None => what.to_owned(),
    }
}

/// Widths of the two bars. Logarithmic, so one long branch does not flatten the others.
fn bars(behind: usize, ahead: usize, most: usize, half: f32) -> (f32, f32) {
    let width = |count: usize| {
        if count == 0 {
            return 0.0;
        }
        ((count as f32).ln_1p() / (most.max(1) as f32).ln_1p() * half).clamp(2.0, half)
    };
    (width(behind), width(ahead))
}

pub(super) fn drawing(behind: usize, ahead: usize, most: usize, p: Palette) -> Div {
    let (left, right) = bars(behind, ahead, most, HALF);
    let count = |count: usize, tone: Hsla| {
        div()
            .flex_none()
            .min_w(px(14.))
            .text_xs()
            .text_color(if count == 0 { p.faint } else { tone })
            .child(SharedString::from(count.to_string()))
    };
    let bar = |width: f32, tone: Hsla| div().h(px(6.)).w(px(width)).bg(tone);
    h_flex()
        .flex_none()
        .gap_1()
        .child(count(behind, p.muted).text_right())
        .child(
            h_flex()
                .flex_none()
                .child(h_flex().w(px(HALF)).justify_end().child(bar(left, p.muted)))
                .child(div().w(px(1.)).h(px(14.)).bg(p.line_strong))
                .child(h_flex().w(px(HALF)).child(bar(right, p.leaf))),
        )
        .child(count(ahead, p.leaf))
}

impl PlacesView {
    /// In a narrow window: the short list and every place, without details.
    pub(super) fn overview(&mut self, places: &Places, p: Palette, cx: &mut Context<Self>) -> Div {
        v_flex()
            .size_full()
            .child(self.worth(places, p, cx))
            .child(div().flex_1().min_h_0().w_full().child(self.list(cx)))
    }

    pub(super) fn worth(&self, places: &Places, p: Palette, cx: &mut Context<Self>) -> Div {
        let notes = places.notes();
        let calm = notes.is_empty() && places.unread.is_empty();
        let height = notes.len().min(NOTES) as f32 * NOTE + if notes.len() > NOTES { NOTE / 2.0 } else { 0.0 };
        let main = places.default.clone().unwrap_or_else(|| "the default branch".to_owned());
        v_flex()
            .flex_none()
            .w_full()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(div().px_3().py_1().text_xs().text_color(p.muted).child("Worth a look"))
            .when(calm, |list| {
                list.child(div().px_3().pb_1().text_sm().text_color(p.muted).child(format!(
                    "Nothing is waiting. No uncommitted files, no stashes and no commits outside {main}."
                )))
            })
            .children(
                places.unread.iter().map(|why| {
                    div().px_3().pb_1().text_sm().text_color(p.coral).child(SharedString::from(why.clone()))
                }),
            )
            .child(v_flex().id("places-notes").w_full().h(px(height)).overflow_y_scroll().children(
                notes.into_iter().enumerate().map(|(ix, note)| {
                    let tone = match note.tone {
                        Tone::Stuck => p.coral,
                        Tone::Unsaved => p.amber,
                        Tone::Info => p.sky,
                    };
                    let place = note.place.clone();
                    let text = SharedString::from(note.text);
                    h_flex()
                        .id(("places-note", ix))
                        .role(Role::Button)
                        .aria_label(text.clone())
                        .tab_index(0)
                        .focus_visible(|row| row.bg(p.lifted))
                        .flex_none()
                        .h(px(NOTE))
                        .w_full()
                        .gap_2()
                        .px_3()
                        .text_sm()
                        .cursor_pointer()
                        .hover(|row| row.bg(p.raised))
                        .on_click(cx.listener(move |this, _, _, cx| this.enter(place.clone(), cx)))
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(tone))
                        .child(div().flex_1().min_w_0().truncate().child(text))
                }),
            ))
    }

    /// Shows a place, and in a narrow window turns to it.
    pub(super) fn enter(&mut self, place: Place, cx: &mut Context<Self>) {
        self.inside = true;
        if let Some(ix) =
            self.entries.iter().position(|entry| matches!(entry, Entry::Place { place: p, .. } if *p == place))
        {
            self.list_scroll.scroll_to_item(ix, gpui_kit::ScrollStrategy::Nearest);
        }
        self.select(place, cx);
    }

    pub(super) fn list(&self, cx: &mut Context<Self>) -> Div {
        div().relative().size_full().vertical_scrollbar(&self.list_scroll).child(
            v_virtual_list(cx.entity(), "places-list", self.sizes.clone(), |this, range, _, cx| {
                let p = Palette::of(cx);
                range.map(|ix| this.entry(ix, p, cx)).collect()
            })
            .track_scroll(&self.list_scroll),
        )
    }

    fn entry(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.entries.get(ix).cloned() else { return div().into_any_element() };
        let (place, title, line, side, quiet) = match entry {
            Entry::Head(name, count) => {
                return h_flex()
                    .h(px(HEAD))
                    .w_full()
                    .px_3()
                    .gap_2()
                    .items_end()
                    .pb_1()
                    .text_xs()
                    .text_color(p.muted)
                    .child(name)
                    .child(div().text_color(p.faint).child(count.to_string()))
                    .into_any_element();
            }
            Entry::Say(text) => {
                return div().h(px(HEAD)).w_full().px_3().text_sm().text_color(p.faint).child(text).into_any_element();
            }
            Entry::Place { place, title, line, side, quiet } => (place, title, line, side, quiet),
        };
        let active = self.at.as_ref() == Some(&place) && !self.narrow();
        let side = match side {
            Side::None => None,
            Side::Text(text, shade) => {
                Some(div().flex_none().text_xs().text_color(shade.color(p)).child(text).into_any_element())
            }
            Side::Apart(behind, ahead, most) => Some(drawing(behind, ahead, most, p).into_any_element()),
        };
        h_flex()
            .id(("place", ix))
            .role(Role::Button)
            .aria_label(title.clone())
            .tab_index(0)
            .focus_visible(|row| row.bg(p.lifted))
            .h(px(ROW))
            .w_full()
            .gap_2()
            .pl_3()
            .pr(px(14.))
            .cursor_pointer()
            .when(active, |row| row.bg(p.lifted))
            .when(!active, |row| row.hover(|row| row.bg(p.raised)))
            .on_click(cx.listener(move |this, _, _, cx| this.enter(place.clone(), cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_sm()
                            .text_color(if quiet { p.muted } else { p.text })
                            .child(title),
                    )
                    .child(div().w_full().truncate().text_xs().text_color(p.faint).child(line)),
            )
            .children(side)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_show_every_count_and_never_overflow() {
        assert_eq!(bars(0, 0, 0, 30.0), (0.0, 0.0));
        let (behind, ahead) = bars(1, 900, 900, 30.0);
        assert!((2.0..10.0).contains(&behind) && (ahead - 30.0).abs() < 0.01);
        assert_eq!(bars(1, 0, 1, 30.0), (30.0, 0.0));
    }
}
