//! One place: how it stands, what can be done with it, its commits and its files.

use banyan_client::change::LineKind;
use banyan_client::read::places::{Loose, Offer, Place, Places, Stash, Worktree, count_of, offers, short};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Hsla, Role, ScrollWheelEvent, SharedString, Stateful, div, px, uniform_list};

use super::list::drawing;
use super::{PlacesView, Row};
use crate::theme::Palette;
use crate::views::desk::parts::{self, chip};

/// Rows hold interface text as well as code, so they never get lower than this.
const LOWEST: f32 = 22.0;

struct About {
    title: String,
    chips: Vec<(String, Hsla)>,
    lines: Vec<String>,
}

fn about(places: &Places, place: &Place, p: Palette) -> Option<About> {
    match place {
        Place::Worktree(path) => places.worktree(path).map(|worktree| about_worktree(places, worktree, p)),
        Place::Branch(name) => about_branch(places, name, p),
        Place::Stash(commit) => places.stash(commit).map(|stash| about_stash(places, stash, p)),
        Place::Loose(commit) => places.left(commit).map(|loose| about_loose(places, loose, p)),
    }
}

fn about_worktree(places: &Places, worktree: &Worktree, p: Palette) -> About {
    let mut chips = Vec::new();
    if worktree.here {
        chips.push(("this folder".to_owned(), p.lime));
    }
    if worktree.locked {
        chips.push(("locked".to_owned(), p.muted));
    }
    let mut lines = vec![worktree.path.display().to_string()];
    if worktree.missing {
        lines.push("The folder no longer exists.".into());
        return About { title: worktree.name(), chips, lines };
    }
    if let Some(busy) = worktree.busy {
        chips.push((format!("in a {}", busy.name()), p.coral));
        lines.push(match worktree.conflicts {
            0 => format!("A {} is not finished, and no conflict is left. Continue it or abort it.", busy.name()),
            count => format!(
                "Stopped in a {} with {}. Solve them in the files, then continue or abort.",
                busy.name(),
                count_of(count, "conflict")
            ),
        });
    }
    let on = match &worktree.branch {
        Some(branch) => format!("On {branch}, at {}", short(&worktree.head)),
        None => format!("On no branch, at {}", short(&worktree.head)),
    };
    lines.push(match worktree.last {
        Some(at) => format!("{on}. Last touched {}.", places.ago(at)),
        None => format!("{on}."),
    });
    About { title: worktree.name(), chips, lines }
}

fn about_branch(places: &Places, name: &str, p: Palette) -> Option<About> {
    let branch = places.branch(name)?;
    let mut chips = Vec::new();
    let mut lines = Vec::new();
    match (&places.default, branch.apart) {
        _ if branch.default => {
            chips.push(("default branch".to_owned(), p.muted));
            lines.push("Every other branch is compared with this one.".to_owned());
        }
        (Some(default), Some((0, behind))) => {
            chips.push(("merged".to_owned(), p.leaf));
            let behind =
                if behind == 0 { String::new() } else { format!(" It is {} behind.", count_of(behind, "commit")) };
            lines.push(format!("Everything in it is in {default} too.{behind}"));
        }
        (Some(default), Some((ahead, behind))) => {
            lines.push(format!("{} ahead of {default}, {behind} behind.", count_of(ahead, "commit")));
        }
        _ => lines.push("There is no default branch to compare it with.".to_owned()),
    }
    if let Some(home) = places.home(name) {
        chips.push((if home.here { "checked out here".into() } else { format!("in {}", home.folder()) }, p.lime));
    }
    lines.push(match &branch.upstream {
        None => "It follows no remote branch, so its commits may only be on this computer.".to_owned(),
        Some(upstream) if upstream.gone => format!("Its remote branch {} was deleted.", upstream.name),
        Some(upstream) if upstream.ahead + upstream.behind == 0 => format!("Even with {}.", upstream.name),
        Some(upstream) => {
            format!("{} ahead of {}, {} behind.", count_of(upstream.ahead, "commit"), upstream.name, upstream.behind)
        }
    });
    lines.push(format!("Last commit {} by {}.", places.ago(branch.at), branch.author));
    Some(About { title: branch.name.clone(), chips, lines })
}

fn about_stash(places: &Places, stash: &Stash, p: Palette) -> About {
    let on = stash.branch.as_ref().map(|branch| format!(" on {branch}")).unwrap_or_default();
    About {
        title: stash.message.clone(),
        chips: vec![(stash.label.clone(), p.muted)],
        lines: vec![format!("Put aside {}{on}.", places.ago(stash.at))],
    }
}

fn about_loose(places: &Places, loose: &Loose, p: Palette) -> About {
    let mut lines = vec![format!("{} by {}, {}.", short(&loose.commit), loose.author, places.ago(loose.at))];
    if let Some(folder) = &loose.held {
        lines.push(format!("Checked out in {folder}, on no branch."));
    } else if let Some(why) = &loose.why {
        lines.push(format!("{why}. Git deletes such commits after some weeks."));
    } else {
        lines.push("Git deletes commits that nothing holds after some weeks.".into());
    }
    if let Some(branch) = &loose.newer {
        lines.push(format!(
            "{branch} has a commit with the same author and time, so this looks like an older version of it."
        ));
    }
    About { title: loose.subject.clone(), chips: vec![("on no branch".into(), p.amber)], lines }
}

impl PlacesView {
    pub(super) fn laid(&self) -> Vec<Row> {
        let (Some(places), Some(place), Some(Ok(shown))) = (&self.places, &self.at, &self.shown) else {
            return Vec::new();
        };
        let default = places.default.as_deref().unwrap_or("the default branch");
        let compared = match place {
            Place::Branch(name) => places.branch(name).is_some_and(|branch| !branch.default),
            Place::Worktree(path) => places
                .worktree(path)
                .and_then(|worktree| places.branch(worktree.branch.as_deref()?))
                .is_none_or(|branch| !branch.default),
            Place::Stash(_) | Place::Loose(_) => false,
        };
        let mut rows = Vec::new();
        let commits = shown.details.commits.len();
        if commits > 0 || compared {
            rows.push(Row::Head(match (place, commits) {
                (Place::Loose(_), _) => format!("{} on no branch", count_of(commits, "commit")).into(),
                (_, 0) => format!("No commits that {default} does not have").into(),
                _ => format!("{} that {default} does not have", count_of(commits, "commit")).into(),
            }));
            rows.extend((0..commits).map(Row::Commit));
            rows.push(Row::Gap);
        }
        rows.extend(shown.details.unread.iter().map(|why| Row::Say(why.clone().into())));
        let Some(diff) = self.diff() else {
            let why = self.picked.as_ref().and_then(|picked| picked.diff.as_ref().err().cloned());
            rows.push(Row::Head("Could not read this commit".into()));
            rows.extend(why.map(Row::Say));
            return rows;
        };
        let count = diff.files.len();
        let files = count_of(count, "file");
        let title = match (place, &self.picked) {
            (_, Some(picked)) => format!("{files} in \"{}\"", picked.subject),
            (Place::Worktree(_), _) if count == 0 => "Nothing uncommitted".to_owned(),
            (Place::Worktree(_), _) => format!("{files} not committed"),
            (Place::Branch(_), _) if !compared => return rows,
            (Place::Branch(_), _) if count == 0 => "No files changed".to_owned(),
            (Place::Branch(_), _) => format!("{files} changed since it left {default}"),
            (Place::Stash(_), _) => format!("{files} in the stash"),
            (Place::Loose(_), _) => format!("{files} changed by this"),
        };
        rows.push(Row::Head(title.into()));
        for (ix, file) in diff.files.iter().enumerate() {
            rows.push(Row::File(ix));
            if !self.unfolded.contains(&file.path) {
                continue;
            }
            if file.hunks.is_empty() {
                let why =
                    if file.binary { "Not a text file, so there are no lines to show." } else { "No lines changed." };
                rows.push(Row::Say(why.into()));
            }
            for (at, hunk) in file.hunks.iter().enumerate() {
                rows.push(Row::Hunk(ix, at));
                rows.extend((0..hunk.lines.len()).map(|line| Row::Line(ix, at, line)));
            }
        }
        rows
    }

    pub(super) fn detail(&mut self, places: &Places, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(place) = self.at.clone() else {
            return parts::message("Nothing selected", "Pick a place in the list to see what it holds.", p);
        };
        let Some(about) = about(places, &place, p) else {
            return parts::message("This place is gone", "Pick another one in the list.", p);
        };
        let ignored = match &self.shown {
            Some(Ok(shown)) => shown.details.ignored.as_slice(),
            _ => &[],
        };
        // Removing a folder is only offered once it is known what goes with it.
        let ready = !matches!(place, Place::Worktree(_)) || matches!(self.shown, Some(Ok(_)));
        let offered = if ready { offers(places, &place, ignored) } else { Vec::new() };
        let apart = match &place {
            Place::Branch(name) => places.branch(name).filter(|branch| !branch.default).and_then(|branch| branch.apart),
            _ => None,
        };
        let most = apart.map_or(0, |(ahead, behind)| ahead.max(behind));
        let narrow = self.narrow();
        let head = v_flex()
            .id("place-head")
            .flex_none()
            .w_full()
            .max_h(gpui_kit::relative(0.6))
            .overflow_y_scroll()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .when(narrow, |head| {
                head.child(h_flex().child(
                    Button::new("places-back").ghost().xsmall().icon(IconName::ArrowLeft).label("All places").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.inside = false;
                            cx.notify();
                        }),
                    ),
                ))
            })
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_x_2()
                    .gap_y_1()
                    .child(div().min_w_0().max_w_full().truncate().child(SharedString::from(about.title)))
                    .children(about.chips.into_iter().map(|(text, tone)| chip(text, tone, p)))
                    .when_some(apart, |row, (ahead, behind)| row.child(drawing(behind, ahead, most, p))),
            )
            .children(
                about
                    .lines
                    .into_iter()
                    .map(|line| div().w_full().text_xs().text_color(p.muted).child(SharedString::from(line))),
            )
            .children(offered.into_iter().enumerate().map(|(ix, offer)| self.offer(ix, offer, p, cx)));
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(head)
            .child(div().flex_1().min_h_0().w_full().child(self.contents(p, cx)))
            .into_any_element()
    }

    fn offer(&self, ix: usize, offer: Offer, p: Palette, cx: &mut Context<Self>) -> Div {
        let row = h_flex().w_full().items_start().gap_2().pt_1().text_xs();
        let (action, button, sentence, confirm, name) = match offer {
            Offer::Cannot(why) => return row.text_color(p.muted).child(div().flex_1().min_w_0().child(why)),
            Offer::Can { action, button, sentence, confirm, name } => (action, button, sentence, confirm, name),
        };
        if let Some(question) = confirm.clone().filter(|_| self.armed.as_ref() == Some(&action)) {
            // The question comes first, so a double press on the first button never confirms.
            return row
                .flex_wrap()
                .items_center()
                .child(div().min_w_0().text_color(p.coral).child(question))
                .child(
                    Button::new(("place-confirm", ix))
                        .danger()
                        .xsmall()
                        .label(button)
                        .on_click(cx.listener(move |this, _, _, cx| this.act(action.clone(), cx))),
                )
                .child(Button::new(("place-cancel", ix)).ghost().xsmall().label("Keep it").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.armed = None;
                        cx.notify();
                    },
                )));
        }
        let asks = confirm.is_some();
        let named = name.is_some();
        let press = Button::new(("place-act", ix)).outline().xsmall().label(button).disabled(self.working).on_click(
            cx.listener(move |this, _, _, cx| {
                if asks {
                    this.armed = Some(action.clone());
                    return cx.notify();
                }
                let typed = this.name.read(cx).value().to_string();
                this.act(if named { action.clone().named(&typed) } else { action.clone() }, cx);
            }),
        );
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(named, |words| words.child(div().w_full().max_w(px(300.)).child(Input::new(&self.name).xsmall())))
            .child(div().w_full().text_color(p.muted).child(SharedString::from(sentence)));
        row.child(div().flex_none().w(px(106.)).child(press)).child(words)
    }

    fn contents(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match &self.shown {
            None => {
                return div().p_3().text_sm().text_color(p.faint).child("Reading what is in it.").into_any_element();
            }
            Some(Err(why)) => return parts::message("Could not read this place", why.clone(), p),
            Some(Ok(_)) => {}
        }
        let height = parts::line_height(cx).max(LOWEST);
        div()
            .id("place-contents")
            .relative()
            .size_full()
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| this.shift(event, height, cx)))
            .vertical_scrollbar(&self.scroll)
            .child(
                uniform_list(
                    "place-rows",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| this.rows.get(ix).map(|row| this.row(ix, row, height, p, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .into_any_element()
    }

    /// Long lines move sideways while the line numbers and the other rows stay.
    fn shift(&mut self, event: &ScrollWheelEvent, height: f32, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(height));
        if delta.x.abs() <= delta.y.abs() {
            return;
        }
        let letter = crate::settings::Settings::get(cx).code_font_size * 0.62;
        let longest = self.diff().map_or(0, |diff| diff.longest) as f32 * letter;
        let next = (self.across - f32::from(delta.x)).clamp(0.0, (longest - 120.0).max(0.0));
        if next != self.across {
            self.across = next;
            cx.notify();
        }
    }

    fn row(&self, at: usize, row: &Row, height: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let plain = h_flex().h(px(height)).w_full().px_3().gap_2().overflow_hidden();
        match row {
            Row::Gap => plain.into_any_element(),
            Row::Head(text) => {
                let all = matches!(self.rows.get(at + 1), Some(Row::File(_))).then(|| self.head_buttons(cx));
                plain
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().flex_1().min_w_0().truncate().child(text.clone()))
                    .children(all)
                    .into_any_element()
            }
            Row::Say(text) => plain
                .text_sm()
                .text_color(p.faint)
                .child(div().flex_1().min_w_0().truncate().child(text.clone()))
                .into_any_element(),
            Row::Commit(ix) => self.commit(*ix, height, p, cx),
            Row::File(ix) => self.file(*ix, height, p, cx),
            Row::Hunk(file, hunk) => {
                let Some(hunk) = self.diff().and_then(|diff| diff.files.get(*file)?.hunks.get(*hunk)) else {
                    return plain.into_any_element();
                };
                let section = if hunk.section.is_empty() { String::new() } else { format!("  {}", hunk.section) };
                plain
                    .bg(p.raised)
                    .text_xs()
                    .text_color(p.faint)
                    .child(div().flex_1().min_w_0().truncate().child(format!("Line {}{section}", hunk.new_start)))
                    .into_any_element()
            }
            Row::Line(file, hunk, line) => self.line(*file, *hunk, *line, height, p, cx),
        }
    }

    fn head_buttons(&self, cx: &mut Context<Self>) -> Div {
        let unfolded = !self.unfolded.is_empty();
        h_flex()
            .flex_none()
            .gap_1()
            .when(self.picked.is_some(), |buttons| {
                buttons.child(
                    Button::new("place-all")
                        .ghost()
                        .xsmall()
                        .label("Show all files")
                        .on_click(cx.listener(|this, _, _, cx| this.unpick(cx))),
                )
            })
            .child(
                Button::new("place-fold")
                    .ghost()
                    .xsmall()
                    .label(if unfolded { "Fold all" } else { "Unfold all" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let paths = this.diff().map(|diff| diff.files.iter().map(|file| file.path.clone()).collect());
                        this.unfolded = if unfolded { Default::default() } else { paths.unwrap_or_default() };
                        this.lay();
                        cx.notify();
                    })),
            )
    }

    fn clickable(&self, row: Stateful<Div>, label: SharedString, height: f32, p: Palette) -> Stateful<Div> {
        row.role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .focus_visible(|row| row.bg(p.lifted))
            .h(px(height))
            .w_full()
            .px_3()
            .gap_2()
            .text_sm()
            .overflow_hidden()
            .cursor_pointer()
    }

    fn commit(&self, ix: usize, height: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (Some(Ok(shown)), Some(places)) = (&self.shown, &self.places) else { return div().into_any_element() };
        let Some(commit) = shown.details.commits.get(ix) else { return div().into_any_element() };
        let active = self.picked.as_ref().is_some_and(|picked| picked.commit == commit.hash);
        let default = places.default.clone().unwrap_or_default();
        let subject = SharedString::from(commit.subject.clone());
        self.clickable(h_flex().id(("place-commit", ix)), subject.clone(), height, p)
            .when(active, |row| row.bg(p.lifted))
            .when(!active, |row| row.hover(|row| row.bg(p.raised)))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(ix, cx)))
            .child(parts::code_font(cx).flex_none().text_xs().text_color(p.faint).child(short(&commit.hash).to_owned()))
            .child(div().flex_1().min_w_0().truncate().child(subject))
            .when(commit.copied, |row| row.child(chip(format!("a copy is in {default}"), p.leaf, p)))
            .when(!self.narrow(), |row| {
                row.child(div().flex_none().text_xs().text_color(p.faint).child(format!(
                    "{}, {}",
                    commit.author,
                    places.ago(commit.at)
                )))
            })
            .into_any_element()
    }

    fn file(&self, ix: usize, height: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(file) = self.diff().and_then(|diff| diff.files.get(ix)) else { return div().into_any_element() };
        let path = file.path.clone();
        let open = self.unfolded.contains(&path);
        let conflict = match &self.shown {
            Some(Ok(shown)) if self.picked.is_none() => shown.details.conflicts.contains(&path),
            _ => false,
        };
        let here = self.shares_files();
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let from = file.old_path.as_ref().map(|old| format!("from {old}"));
        self.clickable(h_flex().id(("place-file", ix)), path.clone().into(), height, p)
            .hover(|row| row.bg(p.raised))
            .child(
                gpui_kit::component::Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .xsmall()
                    .text_color(p.faint),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(10.))
                    .text_xs()
                    .text_color(parts::status_color(file.status, p))
                    .child(file.status.letter()),
            )
            .child(div().flex_none().max_w(px(200.)).truncate().child(SharedString::from(name.to_owned())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.faint)
                    .child(SharedString::from(from.unwrap_or_else(|| folder.to_owned()))),
            )
            .when(conflict, |row| row.child(chip("conflict", p.coral, p)))
            .child(div().flex_none().text_xs().text_color(p.leaf).child(format!("+{}", file.added())))
            .child(div().flex_none().text_xs().text_color(p.coral).child(format!("−{}", file.removed())))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.unfolded.remove(&path) {
                    this.unfolded.insert(path.clone());
                    if here {
                        this.desk.update(cx, |desk, cx| desk.open(path.clone(), None, cx));
                    }
                }
                this.lay();
                cx.notify();
            }))
            .into_any_element()
    }

    /// Whether the files shown are the ones other tools read: those on disk in this folder.
    fn shares_files(&self) -> bool {
        let (Some(places), Some(Place::Worktree(path)), None) = (&self.places, &self.at, &self.picked) else {
            return false;
        };
        places.worktree(path).is_some_and(|worktree| worktree.here)
    }

    fn line(&self, file: usize, hunk: usize, at: usize, height: f32, p: Palette, cx: &Context<Self>) -> AnyElement {
        let empty = || div().h(px(height)).into_any_element();
        let Some(diff) = self.diff() else { return empty() };
        let Some(line) = diff.files.get(file).and_then(|file| file.hunks.get(hunk)?.lines.get(at)) else {
            return empty();
        };
        let (sign, ground) = match line.kind {
            LineKind::Added => ("+", Some(p.added)),
            LineKind::Removed => ("−", Some(p.removed)),
            LineKind::Context => (" ", None),
        };
        let number = |number: Option<u32>| {
            div()
                .flex_none()
                .w(px(34.))
                .text_right()
                .text_color(p.faint)
                .child(number.map(|number| number.to_string()).unwrap_or_default())
        };
        let numbers =
            if self.narrow() { vec![number(line.new.or(line.old))] } else { vec![number(line.old), number(line.new)] };
        parts::code_font(cx)
            .flex()
            .items_center()
            .h(px(height))
            .w_full()
            .overflow_hidden()
            .when_some(ground, |row, ground| row.bg(ground))
            .children(numbers)
            .child(div().flex_none().w(px(22.)).text_center().text_color(p.muted).child(sign))
            .child(div().flex_1().min_w_0().overflow_hidden().child(div().ml(px(-self.across)).child(parts::code(
                &line.text,
                diff.colours(file, hunk, at),
                &[],
                p.lifted,
            ))))
            .into_any_element()
    }
}
