//! Finds files and folders of the project while the user types where to work.

use std::time::Duration;

use gpui_kit::component::{Icon, IconName, Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Task, Window, div, px};

use super::View;
use crate::theme::Palette;
use crate::views::prompts::kit;

const PAUSE: Duration = Duration::from_millis(150);
const FOUND: usize = 6;

#[derive(Default)]
pub struct Places {
    /// The line the matches belong to.
    row: Option<usize>,
    /// Path, and whether it is a folder.
    found: Vec<(SharedString, bool)>,
    picked: Option<usize>,
    finding: Option<Task<()>>,
}

impl Places {
    pub fn close(&mut self, cx: &mut Context<View>) {
        if self.row.is_some() {
            *self = Self::default();
            cx.notify();
        }
    }

    pub fn focus(&mut self, row: usize, cx: &mut Context<View>) {
        if self.row != Some(row) {
            self.close(cx);
        }
    }

    pub fn open_for(&self, row: usize) -> bool {
        self.row == Some(row) && !self.found.is_empty()
    }

    pub fn picked(&self, row: usize) -> Option<SharedString> {
        if self.row != Some(row) {
            return None;
        }
        self.found.get(self.picked?).map(|(path, _)| path.clone())
    }

    pub fn step(&mut self, by: isize, cx: &mut Context<View>) {
        let count = self.found.len() as isize;
        if count == 0 {
            return;
        }
        let from = self.picked.map_or(if by > 0 { -1 } else { count }, |at| at as isize);
        self.picked = Some((from + by).rem_euclid(count) as usize);
        cx.notify();
    }
}

impl View {
    pub fn find(&mut self, row: usize, query: String, cx: &mut Context<Self>) {
        let query = query.trim().to_owned();
        self.places.row = Some(row);
        self.places.picked = None;
        self.places.finding = None;
        if query.chars().count() < 2 || query.contains(char::is_whitespace) {
            self.places.found.clear();
            return;
        }
        let state = self.desk.read(cx).state.read(cx);
        if let Some(seed) = &state.demo {
            let found = among(seed.files.iter().map(|file| file.path.as_str()), &query);
            return self.found(row, &query, found, cx);
        }
        let Some(api) = state.api.clone() else { return };
        let directory = state.directory.clone();
        self.places.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let answer = api.fs_find(&directory, &query, FOUND as u32).await;
            this.update(cx, |this, cx| match answer {
                Ok(files) => {
                    let found = files.into_iter().map(|file| (file.path.into(), file.kind == "directory")).collect();
                    this.found(row, &query, found, cx);
                }
                Err(error) => {
                    this.note =
                        Some(format!("Files could not be searched: {error}. Typing a place still works.").into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn found(&mut self, row: usize, query: &str, found: Vec<(SharedString, bool)>, cx: &mut Context<Self>) {
        if self.places.row != Some(row) {
            return;
        }
        // The text already is the one match, so there is nothing left to offer.
        let done = found.len() == 1 && found[0].0.as_ref() == query;
        self.places.found = if done { Vec::new() } else { found };
        cx.notify();
    }

    pub fn choose(&mut self, row: usize, path: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.places.close(cx);
        let Some(at) = self.at(row) else { return };
        self.rows[at].input.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.focus(window, cx);
        });
        self.changed(cx);
    }

    pub fn matches(&self, row: usize, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<_> = self
            .places
            .found
            .iter()
            .enumerate()
            .map(|(ix, (path, folder))| {
                let icon = if *folder { IconName::Folder } else { IconName::File };
                let chosen = path.clone();
                kit::row(("place", ix), self.places.picked == Some(ix), p)
                    .child(Icon::new(icon).xsmall().text_color(p.muted))
                    .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(row, chosen.clone(), window, cx)))
            })
            .collect();
        v_flex().w_full().min_w_0().p_1().rounded(px(6.)).border_1().border_color(p.line).bg(p.raised).children(rows)
    }
}

/// The demo has no server to search, only its list of files.
fn among<'a>(files: impl Iterator<Item = &'a str>, query: &str) -> Vec<(SharedString, bool)> {
    let query = query.to_lowercase();
    let mut folders: Vec<String> = Vec::new();
    let mut found: Vec<(SharedString, bool)> = Vec::new();
    for path in files {
        let cut = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
        let folder = &path[..cut];
        if folder.to_lowercase().contains(&query) && !folders.iter().any(|known| known == folder) {
            folders.push(folder.to_owned());
        }
        if path[cut..].to_lowercase().contains(&query) {
            found.push((path.to_owned().into(), false));
        }
    }
    folders.sort_by_key(String::len);
    found.truncate(FOUND);
    let room = (FOUND - found.len()).max(2);
    found.truncate(FOUND - room.min(folders.len()));
    folders.into_iter().take(room).map(|folder| (folder.into(), true)).chain(found).take(FOUND).collect()
}
