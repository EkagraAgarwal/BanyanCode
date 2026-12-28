//! Every place where work sits: worktrees, branches, stashes and commits no branch holds.

mod detail;
mod list;

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use banyan_client::change::{FileChange, LineKind};
use banyan_client::git::Git;
use banyan_client::read::places::{self as read, Action, Details, Place, Places};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{IconName, Sizable, VirtualListScrollHandle, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Entity, Hsla, Pixels, SharedString, Size, Subscription, UniformListScrollHandle,
    Window, canvas, div, px,
};

use crate::state::now;
use crate::theme::Palette;
use crate::views::desk::data::DeskEvent;
use crate::views::desk::tools::Tool;
use crate::views::desk::{Desk, parts};

pub const TOOL: Tool = Tool {
    id: "places",
    name: "Places",
    line: "Shows every worktree, branch, stash and commit left on no branch, so no work gets lost.",
    open,
};

fn open(desk: Entity<Desk>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| PlacesView::new(desk, window, cx)).into()
}

/// Below this the list and the details take turns.
const TOGETHER: f32 = 620.0;
/// Longer diffs start folded, so the files can be seen first.
const UNFOLDED: usize = 160;
/// Past this many lines the diff is shown without colours.
const COLOURED: usize = 20_000;

/// A diff with its colours, by file, hunk and line.
struct Painted {
    files: Vec<FileChange>,
    colours: Vec<Vec<parts::Colours>>,
    longest: usize,
}

struct Shown {
    details: Details,
    diff: Painted,
}

struct Picked {
    commit: String,
    subject: SharedString,
    diff: Result<Painted, SharedString>,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Head(SharedString),
    Say(SharedString),
    Commit(usize),
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize, usize),
    Gap,
}

struct Outcome {
    failed: bool,
    text: SharedString,
    undo: Option<Action>,
}

struct PlacesView {
    desk: Entity<Desk>,
    places: Option<Arc<Places>>,
    failed: Option<SharedString>,
    generation: u64,

    at: Option<Place>,
    shown: Option<Result<Shown, SharedString>>,
    detail_generation: u64,
    picked: Option<Picked>,
    pick_generation: u64,
    unfolded: HashSet<String>,
    rows: Vec<Row>,

    name: Entity<InputState>,
    /// The name to put in the field when it is next drawn.
    suggest: Option<String>,
    /// Waits for a second press.
    armed: Option<Action>,
    working: bool,
    outcome: Option<Outcome>,

    entries: Rc<Vec<list::Entry>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    list_scroll: VirtualListScrollHandle,
    scroll: UniformListScrollHandle,
    /// How far code is moved to the left.
    across: f32,
    width: f32,
    /// In a narrow window: whether the details are up instead of the list.
    inside: bool,
    palette: Palette,
    _subscriptions: Vec<Subscription>,
}

impl PlacesView {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&desk, |this, _, event, cx| {
            if *event == DeskEvent::Changes {
                this.refresh(cx);
            }
        })];
        let mut this = Self {
            desk,
            places: None,
            failed: None,
            generation: 0,
            at: None,
            shown: None,
            detail_generation: 0,
            picked: None,
            pick_generation: 0,
            unfolded: HashSet::new(),
            rows: Vec::new(),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Branch name")),
            suggest: None,
            armed: None,
            working: false,
            outcome: None,
            entries: Rc::default(),
            sizes: Rc::default(),
            list_scroll: VirtualListScrollHandle::new(),
            scroll: UniformListScrollHandle::new(),
            across: 0.0,
            width: 0.0,
            inside: false,
            palette: Palette::of(cx),
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    fn git(&self, cx: &App) -> Option<Git> {
        self.desk.read(cx).git.clone()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(git) = self.git(cx) else { return };
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { read::read(&git, now()) }).await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.install(found, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn install(&mut self, found: Result<Places, String>, cx: &mut Context<Self>) {
        let places = match found {
            Ok(places) => Arc::new(places),
            Err(why) => {
                self.failed = Some(why.into());
                self.places = None;
                return cx.notify();
            }
        };
        self.failed = None;
        (self.entries, self.sizes) = list::entries(&places);
        let kept = self.at.clone().filter(|place| places.has(place));
        let first = places
            .notes()
            .first()
            .map(|note| note.place.clone())
            .or_else(|| places.worktrees.first().map(|worktree| Place::Worktree(worktree.path.clone())));
        self.places = Some(places);
        if kept.is_none() {
            self.inside = false;
            self.at = None;
            if let Some(first) = first {
                self.select(first, cx);
            }
            return cx.notify();
        }
        self.load(cx);
        cx.notify();
    }

    fn select(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.at.as_ref() != Some(&place) {
            self.at = Some(place);
            self.shown = None;
            self.drop_pick();
            self.unfolded.clear();
            self.rows.clear();
            self.armed = None;
            self.across = 0.0;
            self.scroll.scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
            self.suggest = Some(self.suggestion());
            self.load(cx);
        }
        cx.notify();
    }

    fn suggestion(&self) -> String {
        let (Some(places), Some(place)) = (&self.places, &self.at) else { return String::new() };
        read::offers(places, place, &[])
            .into_iter()
            .find_map(|offer| match offer {
                read::Offer::Can { name, .. } => name,
                read::Offer::Cannot(_) => None,
            })
            .unwrap_or_default()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (Some(git), Some(places), Some(place)) = (self.git(cx), self.places.clone(), self.at.clone()) else {
            return;
        };
        self.detail_generation += 1;
        let generation = self.detail_generation;
        let p = Palette::of(cx);
        self.palette = p;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let mut details = read::details(&git, &places, &place)?;
                    let diff = paint(std::mem::take(&mut details.files), p);
                    Ok::<_, String>(Shown { details, diff })
                })
                .await;
            this.update(cx, |this, cx| {
                if this.detail_generation != generation {
                    return;
                }
                let first = this.shown.is_none();
                let found = found.map_err(SharedString::from);
                if first && let Ok(shown) = &found {
                    this.unfold_short(&shown.diff);
                }
                this.shown = Some(found);
                this.lay();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn unfold_short(&mut self, diff: &Painted) {
        let lines: usize = diff.files.iter().map(|file| file.lines().count()).sum();
        self.unfolded =
            if lines <= UNFOLDED { diff.files.iter().map(|file| file.path.clone()).collect() } else { HashSet::new() };
    }

    fn drop_pick(&mut self) {
        self.picked = None;
        self.pick_generation += 1;
    }

    /// Shows the files of one commit in place of all files, or goes back to all.
    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Ok(shown)) = &self.shown else { return };
        let Some(commit) = shown.details.commits.get(ix) else { return };
        if self.picked.as_ref().is_some_and(|picked| picked.commit == commit.hash) {
            return self.unpick(cx);
        }
        let (hash, subject) = (commit.hash.clone(), SharedString::from(commit.subject.clone()));
        let Some(git) = self.git(cx) else { return };
        self.pick_generation += 1;
        let generation = self.pick_generation;
        let p = Palette::of(cx);
        cx.spawn(async move |this, cx| {
            let commit = hash.clone();
            let diff = cx
                .background_executor()
                .spawn(async move { read::commit_changes(&git, &commit).map(|files| paint(files, p)) })
                .await
                .map_err(SharedString::from);
            this.update(cx, |this, cx| {
                if this.pick_generation != generation {
                    return;
                }
                if let Ok(diff) = &diff {
                    this.unfold_short(diff);
                }
                this.picked = Some(Picked { commit: hash, subject, diff });
                this.across = 0.0;
                this.lay();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn unpick(&mut self, cx: &mut Context<Self>) {
        self.drop_pick();
        if let Some(Ok(shown)) = self.shown.take() {
            self.unfold_short(&shown.diff);
            self.shown = Some(Ok(shown));
        }
        self.lay();
        cx.notify();
    }

    fn diff(&self) -> Option<&Painted> {
        match (&self.picked, &self.shown) {
            (Some(picked), _) => picked.diff.as_ref().ok(),
            (None, Some(Ok(shown))) => Some(&shown.diff),
            _ => None,
        }
    }

    fn lay(&mut self) {
        self.rows = self.laid();
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(git) = self.git(cx).filter(|_| !self.working) else { return };
        self.working = true;
        self.armed = None;
        self.outcome = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = action.clone();
            let done = cx.background_executor().spawn(async move { read::perform(&git, &job) }).await;
            this.update(cx, |this, cx| {
                this.working = false;
                this.outcome = Some(match done {
                    Ok(done) => Outcome { failed: false, text: done.said.into(), undo: done.undo },
                    Err(why) => Outcome { failed: true, text: why.into(), undo: None },
                });
                // Other tools show files this may have changed. Their answer brings this one up to date too.
                this.desk.update(cx, |desk, cx| desk.reload(cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn outcome_bar(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let outcome = self.outcome.as_ref()?;
        let tone = if outcome.failed { p.coral } else { p.leaf };
        let lines = outcome.text.lines().filter(|line| !line.trim().is_empty());
        let undo = outcome.undo.clone();
        Some(
            h_flex()
                .flex_none()
                .items_start()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(p.line)
                .bg(p.raised)
                .text_sm()
                .child(div().flex_none().mt(px(7.)).size(px(6.)).rounded_full().bg(tone))
                .child(
                    v_flex().id("places-outcome").flex_1().min_w_0().max_h(px(110.)).overflow_y_scroll().children(
                        lines.map(|line| div().w_full().child(SharedString::from(line.trim_end().to_owned()))),
                    ),
                )
                .when_some(undo, |bar, action| {
                    bar.child(
                        Button::new("places-undo")
                            .ghost()
                            .xsmall()
                            .label("Undo")
                            .on_click(cx.listener(move |this, _, _, cx| this.act(action.clone(), cx))),
                    )
                })
                .child(
                    Button::new("places-dismiss").ghost().xsmall().icon(IconName::Close).tooltip("Dismiss").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.outcome = None;
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    fn narrow(&self) -> bool {
        self.width > 0.0 && self.width < TOGETHER
    }
}

impl Render for PlacesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if let Some(name) = self.suggest.take() {
            self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        if self.palette != p {
            self.palette = p;
            self.drop_pick();
            self.load(cx);
        }
        let measure = cx.weak_entity();
        let width = self.width;
        let frame = v_flex().relative().size_full().overflow_hidden().text_color(p.text).child(
            canvas(
                move |bounds, _, cx| {
                    let next = f32::from(bounds.size.width);
                    if (next - width).abs() < 0.5 {
                        return;
                    }
                    let measure = measure.clone();
                    cx.defer(move |cx| {
                        measure
                            .update(cx, |this, cx| {
                                this.width = next;
                                cx.notify();
                            })
                            .ok();
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        if let Some(why) = self.failed.clone() {
            return frame.child(parts::message("Could not read the repository", why, p));
        }
        let Some(places) = self.places.clone() else {
            return frame.child(parts::message("Looking for work", "Reading worktrees, branches and stashes.", p));
        };
        let frame = frame.children(self.outcome_bar(p, cx));
        if self.narrow() {
            let page = if self.inside {
                self.detail(&places, p, cx)
            } else {
                self.overview(&places, p, cx).into_any_element()
            };
            return frame.child(div().flex_1().min_h_0().child(page));
        }
        let left = (self.width * 0.38).clamp(230.0, 340.0);
        frame.child(self.worth(&places, p, cx)).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(div().w(px(left)).flex_none().h_full().border_r_1().border_color(p.line).child(self.list(cx)))
                .child(div().flex_1().min_w_0().h_full().child(self.detail(&places, p, cx))),
        )
    }
}

/// Colours a diff. Each side of a file is parsed as if its shown lines were the whole file.
fn paint(files: Vec<FileChange>, p: Palette) -> Painted {
    let longest = files.iter().flat_map(FileChange::lines).map(|line| line.text.chars().count()).max().unwrap_or(0);
    let plain = files.iter().map(|file| file.lines().count()).sum::<usize>() > COLOURED;
    let colours = files
        .iter()
        .map(|file| {
            if plain {
                return Vec::new();
            }
            let side = |skip: LineKind| {
                let text: Vec<&str> =
                    file.lines().filter(|line| line.kind != skip).map(|line| line.text.as_str()).collect();
                parts::colours(&text.join("\n"), &file.path, p).into_iter()
            };
            let (mut old, mut new) = (side(LineKind::Added), side(LineKind::Removed));
            file.hunks
                .iter()
                .map(|hunk| {
                    hunk.lines
                        .iter()
                        .map(|line| {
                            let before = (line.kind != LineKind::Added).then(|| old.next()).flatten();
                            let after = (line.kind != LineKind::Removed).then(|| new.next()).flatten();
                            after.or(before).unwrap_or_default()
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    Painted { files, colours, longest }
}

impl Painted {
    fn colours(&self, file: usize, hunk: usize, line: usize) -> &[(Range<usize>, Hsla)] {
        self.colours.get(file).and_then(|hunks| hunks.get(hunk)?.get(line)).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use banyan_client::change::parse;

    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn colours_follow_their_side_of_the_diff() {
        let p = SCHEMES[0].palette(true);
        let text = "--- a/a.ts\n+++ b/a.ts\n@@ -1,3 +1,3 @@\n const a = 1;\n-return \"x\";\n+// gone\n let b;\n";
        let diff = paint(parse(text), p);
        let first = |line| diff.colours(0, 0, line).first().map(|(_, color)| *color);
        assert_eq!([first(0), first(1), first(2), first(3)], [p.violet, p.violet, p.faint, p.violet].map(Some));
        assert_eq!(diff.longest, 12);
        assert!(diff.colours(0, 0, 9).is_empty() && diff.colours(4, 0, 0).is_empty());
    }
}
