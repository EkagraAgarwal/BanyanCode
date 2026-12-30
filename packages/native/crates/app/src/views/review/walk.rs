//! A guided walk through the changed files, one at a time in reading order.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::rc::Rc;
use std::time::Instant;

use banyan_scene::anim::{Follow, frame_dt};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Focusable, Window, canvas, div, fill, point, px, size};

use super::Review;
use super::patch::Status;
use super::ready::BreakState;
use crate::settings::Settings;
use crate::theme::Palette;
use crate::words;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChangedFile {
    pub(super) path: String,
    pub(super) lines_changed: usize,
    pub(super) is_new: bool,
    pub(super) deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stop {
    pub(super) file: usize,
    pub(super) reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ordinary,
    Test,
    Generated,
}

/// Among the files free to go next: most users first, then most lines
/// changed, then by path.
type Ready<'a> = (usize, usize, Reverse<&'a str>, Reverse<usize>);

/// Puts the changed files in reading order. `uses` holds (user, used) pairs
/// between changed files. A file comes after the changed files it uses.
pub(super) fn order(files: &[ChangedFile], uses: &[(usize, usize)]) -> Vec<Stop> {
    let n = files.len();
    if n == 0 {
        return Vec::new();
    }
    // A deleted file uses nothing in the tree that is left, so its pairs do
    // not hold the files it once used in place.
    let mut pairs: Vec<(usize, usize)> = uses
        .iter()
        .copied()
        .filter(|&(user, used)| user < n && used < n && user != used && !files[user].deleted)
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    let mut uses_of: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut users_count = vec![0usize; n];
    for &(user, used) in &pairs {
        uses_of[user].push(used);
        users_count[used] += 1;
    }
    let kind: Vec<Kind> = files
        .iter()
        .map(|file| {
            if generated(&file.path) {
                Kind::Generated
            } else if words::is_test(&file.path) {
                Kind::Test
            } else {
                Kind::Ordinary
            }
        })
        .collect();
    let seq =
        if pairs.is_empty() { no_graph_order(files, &kind) } else { graph_order(files, &uses_of, &users_count, &kind) };
    let mut pos = vec![usize::MAX; n];
    for (at, &ix) in seq.iter().enumerate() {
        pos[ix] = at;
    }
    seq.into_iter()
        .enumerate()
        .map(|(at, ix)| Stop { file: ix, reason: reason_for(files, &uses_of, &users_count, &kind, &pos, at, ix) })
        .collect()
}

fn generated(path: &str) -> bool {
    let lower = path.to_ascii_lowercase().replace('\\', "/");
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    let locks = [
        "bun.lock",
        "bun.lockb",
        "cargo.lock",
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "poetry.lock",
        "composer.lock",
        "gemfile.lock",
        "pipfile.lock",
    ];
    if locks.contains(&base)
        || base.ends_with(".lock")
        || base.ends_with(".snap")
        || base.contains(".generated.")
        || base.ends_with(".generated")
    {
        return true;
    }
    let parts: Vec<&str> = lower.split('/').collect();
    parts[..parts.len().saturating_sub(1)].iter().any(|part| matches!(*part, "generated" | "gen" | "__snapshots__"))
}

fn base_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    if name.is_empty() { trimmed } else { name }
}

fn by_folder(files: &[ChangedFile], mut indices: Vec<usize>) -> Vec<usize> {
    indices.sort_by(|&a, &b| {
        super::files::order(&files[a].path, &files[b].path)
            .then_with(|| files[a].path.cmp(&files[b].path))
            .then_with(|| a.cmp(&b))
    });
    indices
}

fn no_graph_order(files: &[ChangedFile], kind: &[Kind]) -> Vec<usize> {
    let mut seq = Vec::with_capacity(files.len());
    for wanted in [Kind::Ordinary, Kind::Test, Kind::Generated] {
        let indices: Vec<usize> = (0..files.len()).filter(|&ix| kind[ix] == wanted).collect();
        seq.extend(by_folder(files, indices));
    }
    seq
}

fn push_ready<'a>(heap: &mut BinaryHeap<Ready<'a>>, files: &'a [ChangedFile], users_count: &[usize], ix: usize) {
    heap.push((users_count[ix], files[ix].lines_changed, Reverse(files[ix].path.as_str()), Reverse(ix)));
}

fn pop_ready(heap: &mut BinaryHeap<Ready<'_>>, placed: &[bool]) -> Option<usize> {
    while let Some((_, _, _, Reverse(ix))) = heap.pop() {
        if !placed[ix] {
            return Some(ix);
        }
    }
    None
}

/// The fixed way out of a cycle: the remaining file with the most users
/// inside the change, then by path.
fn cycle_victim(
    files: &[ChangedFile],
    users_count: &[usize],
    kind: &[Kind],
    placed: &[bool],
    wanted: Kind,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    for cand in 0..files.len() {
        if kind[cand] != wanted || placed[cand] {
            continue;
        }
        let better = match best {
            None => true,
            Some(cur) => {
                users_count[cand] > users_count[cur]
                    || (users_count[cand] == users_count[cur] && files[cand].path < files[cur].path)
                    || (users_count[cand] == users_count[cur] && files[cand].path == files[cur].path && cand < cur)
            }
        };
        if better {
            best = Some(cand);
        }
    }
    best
}

fn graph_order(files: &[ChangedFile], uses_of: &[Vec<usize>], users_count: &[usize], kind: &[Kind]) -> Vec<usize> {
    let n = files.len();
    let mut seq: Vec<usize> = Vec::with_capacity(n);
    let mut placed = vec![false; n];
    // Only ordinary files hold ordinary files in place. Tests are placed
    // after the files they use, and generated files always come last, so
    // neither can block the files around them.
    let mut ord_left = vec![0usize; n];
    let mut ord_dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut test_left = vec![0usize; n];
    let mut test_dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    for user in 0..n {
        match kind[user] {
            Kind::Ordinary => {
                for &used in &uses_of[user] {
                    if kind[used] == Kind::Ordinary {
                        ord_left[user] += 1;
                        ord_dependents[used].push(user);
                    }
                }
            }
            Kind::Test => {
                for &used in &uses_of[user] {
                    if kind[used] != Kind::Generated {
                        test_left[user] += 1;
                        test_dependents[used].push(user);
                    }
                }
            }
            Kind::Generated => {}
        }
    }
    let ordinary_count = kind.iter().filter(|&&wanted| wanted == Kind::Ordinary).count();
    let mut ready_ord: BinaryHeap<Ready<'_>> = BinaryHeap::new();
    for ix in 0..n {
        if kind[ix] == Kind::Ordinary && ord_left[ix] == 0 {
            push_ready(&mut ready_ord, files, users_count, ix);
        }
    }
    let mut ready_test: BinaryHeap<Ready<'_>> = BinaryHeap::new();
    let mut placed_ordinary = 0usize;
    while placed_ordinary < ordinary_count {
        let ix = match pop_ready(&mut ready_ord, &placed)
            .or_else(|| cycle_victim(files, users_count, kind, &placed, Kind::Ordinary))
        {
            Some(ix) => ix,
            None => break,
        };
        placed[ix] = true;
        placed_ordinary += 1;
        seq.push(ix);
        for &dep in &ord_dependents[ix] {
            if placed[dep] {
                continue;
            }
            ord_left[dep] = ord_left[dep].saturating_sub(1);
            if ord_left[dep] == 0 {
                push_ready(&mut ready_ord, files, users_count, dep);
            }
        }
        for &test_ix in &test_dependents[ix] {
            if placed[test_ix] {
                continue;
            }
            test_left[test_ix] = test_left[test_ix].saturating_sub(1);
            if test_left[test_ix] == 0 {
                push_ready(&mut ready_test, files, users_count, test_ix);
            }
        }
        // Tests that are now free to go next come right after this file.
        drain_tests(&mut ready_test, files, users_count, &test_dependents, &mut test_left, &mut placed, &mut seq);
    }
    // Tests that use none of the changed files, and any test left in a
    // cycle, go at the end of the files that are not generated.
    for ix in 0..n {
        if kind[ix] == Kind::Test && !placed[ix] && test_left[ix] == 0 {
            push_ready(&mut ready_test, files, users_count, ix);
        }
    }
    while let Some(ix) =
        pop_ready(&mut ready_test, &placed).or_else(|| cycle_victim(files, users_count, kind, &placed, Kind::Test))
    {
        placed[ix] = true;
        seq.push(ix);
        for &dep in &test_dependents[ix] {
            if placed[dep] {
                continue;
            }
            test_left[dep] = test_left[dep].saturating_sub(1);
            if test_left[dep] == 0 {
                push_ready(&mut ready_test, files, users_count, dep);
            }
        }
        drain_tests(&mut ready_test, files, users_count, &test_dependents, &mut test_left, &mut placed, &mut seq);
    }
    let generated_indices: Vec<usize> = (0..n).filter(|&ix| kind[ix] == Kind::Generated).collect();
    seq.extend(by_folder(files, generated_indices));
    seq
}

fn drain_tests<'a>(
    ready_test: &mut BinaryHeap<Ready<'a>>,
    files: &'a [ChangedFile],
    users_count: &[usize],
    test_dependents: &[Vec<usize>],
    test_left: &mut [usize],
    placed: &mut [bool],
    seq: &mut Vec<usize>,
) {
    while let Some(ix) = pop_ready(ready_test, placed) {
        placed[ix] = true;
        seq.push(ix);
        for &dep in &test_dependents[ix] {
            if placed[dep] {
                continue;
            }
            test_left[dep] = test_left[dep].saturating_sub(1);
            if test_left[dep] == 0 {
                push_ready(ready_test, files, users_count, dep);
            }
        }
    }
}

fn reason_for(
    files: &[ChangedFile],
    uses_of: &[Vec<usize>],
    users_count: &[usize],
    kind: &[Kind],
    pos: &[usize],
    at: usize,
    ix: usize,
) -> String {
    let users = users_count[ix];
    if at == 0 && users > 0 {
        if users == 1 {
            return "Start here. 1 other changed file uses it".to_owned();
        }
        return format!("Start here. {users} other changed files use it");
    }
    if users > 0 {
        if users == 1 {
            return "Used by 1 other changed file".to_owned();
        }
        return format!("Used by {users} other changed files");
    }
    let mut recent: Option<usize> = None;
    for &used in &uses_of[ix] {
        if pos[used] < at && recent.is_none_or(|cur| pos[used] > pos[cur]) {
            recent = Some(used);
        }
    }
    if kind[ix] == Kind::Test
        && let Some(used) = recent
    {
        return format!("Tests {}", base_name(&files[used].path));
    }
    if let Some(used) = recent {
        return format!("Uses {}, which you have just seen", base_name(&files[used].path));
    }
    if files[ix].is_new {
        return "New file".to_owned();
    }
    if kind[ix] == Kind::Generated {
        return "Generated, usually safe to skim".to_owned();
    }
    "Not connected to the other files".to_owned()
}

#[derive(Clone, Debug)]
pub(super) struct Walk {
    pub(super) stops: Vec<Stop>,
    pub(super) at: usize,
    /// The open file's path. It survives a reload, when indices move.
    pub(super) path: String,
}

#[derive(Default)]
struct WalkLineInner {
    follow: Option<Follow>,
    last: Option<Instant>,
}

/// The progress line under the walk bar. It slides with `Follow` while it
/// moves, and jumps straight to its length when motion is off.
#[derive(Clone, Default)]
pub(super) struct WalkLine(Rc<RefCell<WalkLineInner>>);

impl WalkLine {
    pub(super) fn reset(&self) {
        *self.0.borrow_mut() = WalkLineInner::default();
    }

    fn line(&self, share: f32, motion: bool, p: Palette) -> impl IntoElement + use<> {
        let inner = self.0.clone();
        canvas(
            move |_, _, _| {},
            move |bounds, _, window, _| {
                let mut inner = inner.borrow_mut();
                let target = (f32::from(bounds.size.width) * share).clamp(0.0, f32::from(bounds.size.width));
                let dt = inner.last.replace(Instant::now()).map_or(0.0, |last| frame_dt(last.elapsed().as_secs_f32()));
                let follow = inner.follow.get_or_insert_with(|| Follow::at(target));
                follow.target = target;
                let dt = if motion { dt.min(1.0 / 30.0) } else { 10.0 };
                let moving = follow.step(dt, 22.0);
                let at = point(bounds.left(), bounds.bottom() - px(2.));
                window.paint_quad(fill(gpui_kit::Bounds::new(at, size(px(follow.value), px(2.))), p.text));
                if moving {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .size_full()
    }
}

impl Review {
    fn walk_stops(&self) -> Vec<Stop> {
        let changed: Vec<ChangedFile> = self
            .files
            .iter()
            .map(|file| ChangedFile {
                path: file.path.clone(),
                lines_changed: (file.additions + file.deletions) as usize,
                is_new: file.status == Status::Added,
                deleted: file.status == Status::Deleted,
            })
            .collect();
        let uses: &[(usize, usize)] = match &self.break_state {
            BreakState::Ready(_, pairs)
                if self.break_key.len() == self.files.len()
                    && self.break_key.iter().zip(self.files.iter()).all(|(key, file)| key == &file.path) =>
            {
                pairs.as_slice()
            }
            _ => &[],
        };
        order(&changed, uses)
    }

    /// Reworks the walk after the files or the graph answer change. The
    /// walk stays at the same path when that file is still there.
    pub(super) fn refresh_walk(&mut self) {
        let Some(old_path) = self.walk.as_ref().map(|walk| walk.path.clone()) else { return };
        let old_at = self.walk.as_ref().map_or(0, |walk| walk.at);
        if self.files.len() < 2 {
            self.walk = None;
            self.walk_line.reset();
            return;
        }
        let stops = self.walk_stops();
        if stops.len() < 2 {
            self.walk = None;
            self.walk_line.reset();
            return;
        }
        let at = stops
            .iter()
            .position(|stop| self.files.get(stop.file).is_some_and(|file| file.path == old_path))
            .unwrap_or_else(|| old_at.min(stops.len() - 1));
        let Some(stop) = stops.get(at) else { return };
        let Some(file) = self.files.get(stop.file) else { return };
        let path = file.path.clone();
        self.walk = Some(Walk { stops, at, path });
    }

    /// Moves the walk to a file opened by hand, so the bar always speaks
    /// of the file that is open.
    pub(super) fn sync_walk(&mut self, ix: usize) {
        if self.walk.is_none() {
            return;
        }
        let found = self.walk.as_ref().and_then(|walk| walk.stops.iter().position(|stop| stop.file == ix));
        if let Some(at) = found {
            let path = self.files.get(ix).map(|file| file.path.clone());
            let walk = self.walk.as_mut();
            if let Some(walk) = walk {
                walk.at = at;
                if let Some(path) = path {
                    walk.path = path;
                }
            }
            return;
        }
        if self.files.len() < 2 {
            self.walk = None;
            self.walk_line.reset();
            return;
        }
        let stops = self.walk_stops();
        let Some(at) = stops.iter().position(|stop| stop.file == ix) else {
            self.walk = None;
            self.walk_line.reset();
            return;
        };
        let Some(file) = self.files.get(ix) else { return };
        let path = file.path.clone();
        self.walk = Some(Walk { stops, at, path });
    }

    pub(super) fn end_walk(&mut self, cx: &mut Context<Self>) {
        self.walk = None;
        self.walk_line.reset();
        cx.notify();
    }

    /// Keys for the walk, handled here rather than as bindings so the
    /// arrows are left alone when no walk is up. The diff pane binds the
    /// arrows to scrolling, and this handler runs before those bindings.
    pub(super) fn walk_key(&mut self, event: &gpui_kit::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.filter.read(cx).focus_handle(cx).is_focused(window)
            || self.note_input.read(cx).focus_handle(cx).is_focused(window)
            || self.ship.message.read(cx).focus_handle(cx).is_focused(window);
        if typing {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "w" if !modifiers.shift => {
                self.toggle_walk(cx);
                cx.stop_propagation();
            }
            "right" if !modifiers.shift && self.walk.is_some() => {
                self.walk_next(cx);
                cx.stop_propagation();
            }
            "left" if !modifiers.shift && self.walk.is_some() => {
                self.walk_back(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(super) fn toggle_walk(&mut self, cx: &mut Context<Self>) {
        if self.walk.is_some() {
            return self.end_walk(cx);
        }
        if self.files.len() < 2 {
            return;
        }
        let stops = self.walk_stops();
        if stops.len() < 2 {
            return;
        }
        let at = stops
            .iter()
            .position(|stop| self.files.get(stop.file).is_some_and(|file| !self.is_seen(file)))
            .unwrap_or(0);
        let Some(stop) = stops.get(at) else { return };
        let Some(file) = self.files.get(stop.file) else { return };
        let (next_file, path) = (stop.file, file.path.clone());
        self.walk_line.reset();
        self.walk = Some(Walk { stops, at, path });
        self.open_file(next_file, cx);
    }

    fn mark_seen(&mut self, ix: usize) {
        let Some(file) = self.files.get(ix) else { return };
        if self.is_seen(file) {
            return;
        }
        let path = file.path.clone();
        let stamp = super::stamp(file);
        self.marks.seen.insert(path, stamp);
    }

    pub(super) fn walk_next(&mut self, cx: &mut Context<Self>) {
        let current = match &self.walk {
            Some(walk) => match walk.stops.get(walk.at) {
                Some(stop) => (walk.at, walk.stops.len(), stop.file),
                None => return,
            },
            None => return,
        };
        let (at, total, file) = current;
        self.mark_seen(file);
        if at + 1 >= total {
            return self.end_walk(cx);
        }
        let next = self.walk.as_ref().and_then(|walk| walk.stops.get(at + 1).map(|stop| stop.file));
        let Some(next_file) = next else {
            return self.end_walk(cx);
        };
        self.open_file(next_file, cx);
    }

    pub(super) fn walk_back(&mut self, cx: &mut Context<Self>) {
        let previous = match &self.walk {
            Some(walk) if walk.at > 0 => walk.stops.get(walk.at - 1).map(|stop| stop.file),
            _ => None,
        };
        let Some(file) = previous else { return };
        self.open_file(file, cx);
    }

    pub(super) fn walk_bar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(walk) = &self.walk else { return div().into_any_element() };
        let Some(stop) = walk.stops.get(walk.at) else { return div().into_any_element() };
        let Some(file) = self.files.get(stop.file) else { return div().into_any_element() };
        let total = walk.stops.len();
        if total == 0 {
            return div().into_any_element();
        }
        let last = walk.at + 1 >= total;
        let motion = Settings::get(cx).effects.motion;
        let share = (walk.at + 1) as f32 / total as f32;
        v_flex()
            .relative()
            .flex_none()
            .border_b_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(
                h_flex()
                    .h(px(36.))
                    .items_center()
                    .gap_2()
                    .px_3()
                    .child(div().flex_none().text_sm().text_color(p.muted).child(format!(
                        "{} of {}",
                        walk.at + 1,
                        total
                    )))
                    .child(
                        div()
                            .flex_none()
                            .min_w_0()
                            .max_w(px(300.))
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .text_color(p.text)
                            .child(base_name(&file.path).to_owned()),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(stop.reason.clone()))
                    .child(
                        Button::new("walk-back")
                            .ghost()
                            .xsmall()
                            .label("Back")
                            .disabled(walk.at == 0)
                            .tooltip("Go to the previous file (left)")
                            .on_click(cx.listener(|this, _, _, cx| this.walk_back(cx))),
                    )
                    .child(
                        Button::new("walk-next")
                            .primary()
                            .xsmall()
                            .label(if last { "Finish" } else { "Next" })
                            .tooltip(if last {
                                "Mark this file as seen and finish the walk (right)"
                            } else {
                                "Mark this file as seen and show the next file (right)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.walk_next(cx))),
                    )
                    .child(
                        Button::new("walk-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("End the walk (escape)")
                            .on_click(cx.listener(|this, _, _, cx| this.end_walk(cx))),
                    ),
            )
            .child(self.walk_line.line(share, motion, p))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, lines_changed: usize) -> ChangedFile {
        ChangedFile { path: path.to_owned(), lines_changed, is_new: false, deleted: false }
    }

    fn paths<'a>(stops: &[Stop], files: &'a [ChangedFile]) -> Vec<&'a str> {
        stops.iter().map(|stop| files[stop.file].path.as_str()).collect()
    }

    fn reason_of<'a>(stops: &'a [Stop], files: &[ChangedFile], path: &str) -> &'a str {
        stops.iter().find(|stop| files[stop.file].path == path).map(|stop| stop.reason.as_str()).unwrap_or_default()
    }

    #[test]
    fn used_files_come_before_their_users() {
        let files = [file("src/a.ts", 5), file("src/b.ts", 5), file("src/c.ts", 5)];
        let stops = order(&files, &[(1, 0), (2, 1)]);
        assert_eq!(paths(&stops, &files), ["src/a.ts", "src/b.ts", "src/c.ts"]);
    }

    #[test]
    fn a_cycle_gives_the_same_order_for_shuffled_input() {
        let files = [file("src/a.ts", 10), file("src/b.ts", 30), file("src/c.ts", 20)];
        let stops = order(&files, &[(0, 1), (1, 2), (2, 0)]);
        let shuffled = [file("src/c.ts", 20), file("src/a.ts", 10), file("src/b.ts", 30)];
        let shuffled_stops = order(&shuffled, &[(1, 2), (2, 0), (0, 1)]);
        assert_eq!(paths(&stops, &files), ["src/a.ts", "src/c.ts", "src/b.ts"]);
        assert_eq!(paths(&shuffled_stops, &shuffled), paths(&stops, &files));
    }

    #[test]
    fn tests_follow_what_they_test() {
        let files = [file("src/a.ts", 10), file("src/b.ts", 50), file("test/a.test.ts", 5)];
        let stops = order(&files, &[(2, 0)]);
        assert_eq!(paths(&stops, &files), ["src/a.ts", "test/a.test.ts", "src/b.ts"]);
        assert_eq!(reason_of(&stops, &files, "test/a.test.ts"), "Tests a.ts");

        let files = [file("src/a.ts", 1), file("src/b.ts", 1), file("src/c.ts", 90), file("test/a.test.ts", 5)];
        let stops = order(&files, &[(1, 0), (3, 0), (3, 1)]);
        assert_eq!(paths(&stops, &files), ["src/a.ts", "src/b.ts", "test/a.test.ts", "src/c.ts"]);
    }

    #[test]
    fn generated_files_are_last() {
        let files = [
            file("src/a.ts", 1),
            file("Cargo.lock", 1000),
            file("src/generated/gen.ts", 900),
            file("src/a.snap", 800),
            file("test/a.test.ts", 1),
        ];
        let stops = order(&files, &[(4, 0), (0, 1)]);
        let ordered = paths(&stops, &files);
        assert_eq!(&ordered[..2], ["src/a.ts", "test/a.test.ts"]);
        let mut last: Vec<&str> = ordered[2..].to_vec();
        last.sort_unstable();
        assert_eq!(last, ["Cargo.lock", "src/a.snap", "src/generated/gen.ts"]);
        assert_eq!(reason_of(&stops, &files, "src/a.snap"), "Generated, usually safe to skim");
    }

    #[test]
    fn with_no_graph_the_order_is_by_folder_with_tests_and_generated_last() {
        let files =
            [file("z.rs", 1), file("src/b.rs", 1), file("src/a/c.rs", 1), file("test/x.rs", 1), file("Cargo.lock", 1)];
        let stops = order(&files, &[]);
        assert_eq!(paths(&stops, &files), ["src/a/c.rs", "src/b.rs", "z.rs", "test/x.rs", "Cargo.lock"]);
    }

    #[test]
    fn reasons_name_users_in_singular_and_plural() {
        let one_user_files = [file("a.ts", 1), file("b.ts", 1), file("c.ts", 1)];
        let one_user = order(&one_user_files, &[(1, 0), (2, 1)]);
        assert_eq!(reason_of(&one_user, &one_user_files, "a.ts"), "Start here. 1 other changed file uses it");
        assert_eq!(reason_of(&one_user, &one_user_files, "b.ts"), "Used by 1 other changed file");
        assert_eq!(reason_of(&one_user, &one_user_files, "c.ts"), "Uses b.ts, which you have just seen");

        let hub_files = [file("hub.ts", 1), file("u1.ts", 1), file("u2.ts", 1), file("u3.ts", 1)];
        let hub = order(&hub_files, &[(1, 0), (2, 0), (3, 0)]);
        assert_eq!(reason_of(&hub, &hub_files, "hub.ts"), "Start here. 3 other changed files use it");

        let chain_files = [
            file("base.ts", 1),
            file("mid.ts", 1),
            file("u1.ts", 1),
            file("u2.ts", 1),
            file("u3.ts", 1),
            file("leaf.ts", 1),
        ];
        let chain = order(&chain_files, &[(1, 0), (2, 1), (3, 1), (4, 1), (5, 1)]);
        assert_eq!(reason_of(&chain, &chain_files, "mid.ts"), "Used by 4 other changed files");
        assert_eq!(reason_of(&chain, &chain_files, "leaf.ts"), "Uses mid.ts, which you have just seen");
    }

    #[test]
    fn quiet_reasons_cover_new_generated_and_unconnected_files() {
        let mut fresh = file("fresh.ts", 5);
        fresh.is_new = true;
        let files = [file("x.ts", 10), file("y.ts", 9), fresh, file("alone.ts", 1), file("Cargo.lock", 99)];
        let stops = order(&files, &[(1, 0)]);
        assert_eq!(reason_of(&stops, &files, "fresh.ts"), "New file");
        assert_eq!(reason_of(&stops, &files, "alone.ts"), "Not connected to the other files");
        assert_eq!(reason_of(&stops, &files, "Cargo.lock"), "Generated, usually safe to skim");
    }

    #[test]
    fn many_files_and_pairs_return_every_file_once() {
        let files: Vec<ChangedFile> = (0..2000)
            .map(|ix| {
                let path = if ix % 500 == 499 {
                    format!("snap{ix}.snap")
                } else if ix % 100 == 99 {
                    format!("tests/f{ix}.ts")
                } else {
                    format!("src/f{ix}.ts")
                };
                file(&path, ix * 7 % 113)
            })
            .collect();
        let uses: Vec<(usize, usize)> = (0..20_000)
            .filter_map(|k| {
                let user = (k * 37 + 11) % 2000;
                let used = (k * 91 + 13 + k / 2000) % 2000;
                (user != used).then_some((user, used))
            })
            .collect();
        let stops = order(&files, &uses);
        assert_eq!(stops.len(), files.len());
        let mut seen: Vec<usize> = stops.iter().map(|stop| stop.file).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..2000).collect::<Vec<usize>>());
    }
}
