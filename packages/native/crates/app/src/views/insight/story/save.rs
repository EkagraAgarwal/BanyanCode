//! Saves the story as one HTML file.

use std::path::{Path, PathBuf};

use banyan_client::insight::story::{Story, page};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{ClipboardItem, Context, Div, Task, div, point, px};

use super::StoryView;
use crate::theme::Palette;
use crate::views::insight::kit;

#[derive(Default)]
pub(crate) struct Saving {
    /// The card with the warning is open.
    pub asking: bool,
    /// Diffs stay out of the page.
    bare: bool,
    pub result: Option<Result<Saved, String>>,
    pub run: Option<Task<()>>,
}

pub(crate) struct Saved {
    pub path: PathBuf,
    /// Values that looked like secrets.
    pub hidden: usize,
    /// No save dialog could be shown.
    pub chosen_for: bool,
}

impl Saving {
    pub fn ask(&mut self) {
        (self.asking, self.result) = (true, None);
    }

    pub(crate) fn close(&mut self) {
        (self.asking, self.result, self.run) = (false, None, None);
    }
}

impl StoryView {
    pub(super) fn save_card(&self, story: &Story, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if let Some(result) = &self.saving.result {
            let card = kit::card(p, cx).text_sm();
            return Some(match result {
                Ok(saved) => {
                    let path = saved.path.display().to_string();
                    let mut notes = Vec::new();
                    if saved.chosen_for {
                        notes.push("No save dialog could be opened, so this folder was used.".to_owned());
                    }
                    if saved.hidden > 0 {
                        notes.push(kept_out(saved.hidden));
                    }
                    let copy = path.clone();
                    card.child(div().child(format!("Saved to {path}")))
                        .when(!notes.is_empty(), |card| card.child(kit::note(notes.join(" "), p)))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Button::new("story-copy-path").small().label("Copy path").on_click(
                                    move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())),
                                ))
                                .child(self.close_button("Done", cx)),
                        )
                }
                Err(reason) => card
                    .child(div().text_color(p.coral).child(format!("Could not save the page: {reason}")))
                    .child(h_flex().child(self.close_button("Close", cx))),
            });
        }
        if !self.saving.asking {
            return None;
        }
        let code = !self.saving.bare;
        let warning = if code {
            "The page holds the prompts, code and paths of this session. Check it before you share it."
        } else {
            "The page holds the prompts, commands and paths of this session, but no diffs. Check it before you share it."
        };
        let back = self.state.read(cx).playhead.is_some();
        Some(
            kit::card(p, cx)
                .text_sm()
                .child(div().child(warning))
                .child(kit::note(
                    "Keys, tokens and passwords are left out where they can be recognised. That cannot catch them all.",
                    p,
                ))
                .when(back, |card| {
                    card.child(kit::note("You are looking back, so the page ends at the moment on screen.", p))
                })
                .when(!story.files.is_empty(), |card| {
                    card.child(
                        h_flex()
                            .gap_2()
                            .child({
                                let view = cx.entity().downgrade();
                                crate::theme::toggle(
                                    "story-code",
                                    "Include code changes",
                                    code,
                                    false,
                                    p,
                                    move |on, _, cx| {
                                        view.update(cx, |this, cx| {
                                            this.saving.bare = !on;
                                            cx.notify();
                                        })
                                        .ok();
                                    },
                                )
                            })
                            .child("Include code changes"),
                    )
                })
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("story-write")
                                .small()
                                .primary()
                                .label("Save as one HTML file")
                                .loading(self.saving.run.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        )
                        .child(self.close_button("Cancel", cx)),
                ),
        )
    }

    fn close_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("story-close").small().ghost().label(label).on_click(cx.listener(|this, _, _, cx| {
            this.saving.close();
            cx.notify();
        }))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(story) = self.study.read(cx).answer.clone() else { return };
        let code = !self.saving.bare;
        let folder = folder(&story.directory);
        let name = page::file_name(&story);
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        self.saving.run = Some(cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let (path, chosen_for) = match picked {
                Ok(Ok(Some(path))) => (Some(with_ending(path)), false),
                Ok(Ok(None)) => (None, false),
                _ => (Some(free_path(&folder, &name)), true),
            };
            let Some(path) = path else {
                this.update(cx, |this, cx| {
                    this.saving.run = None;
                    cx.notify();
                })
                .ok();
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let page = page::html(&story, code);
                    write_saved(path, page.html, page.hidden, chosen_for)
                })
                .await;
            this.update(cx, |this, cx| {
                (this.saving.run, this.saving.asking, this.saving.result) = (None, false, Some(result));
                this.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

/// Where a saved page goes by default: `directory` when it is a folder on this computer,
/// otherwise Documents, home, or the temp folder. A session may come from another computer,
/// where its folder has another name.
pub(crate) fn folder(directory: &str) -> PathBuf {
    let project = PathBuf::from(directory);
    (project.is_absolute() && project.is_dir())
        .then_some(project)
        .or_else(dirs::document_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
}

pub(crate) fn with_ending(path: PathBuf) -> PathBuf {
    if path.extension().is_some() { path } else { path.with_extension("html") }
}

/// Tells how many values were hidden in a saved page.
pub(crate) fn kept_out(hidden: usize) -> String {
    let values = if hidden == 1 { "value that looked" } else { "values that looked" };
    format!("{hidden} {values} like a secret stayed out.")
}

/// Writes `data` to `path` and says where it went, for the card that reports the save.
pub(crate) fn write_saved(path: PathBuf, data: String, hidden: usize, chosen_for: bool) -> Result<Saved, String> {
    std::fs::write(&path, data).map_err(|error| error.to_string())?;
    Ok(Saved { path, hidden, chosen_for })
}

/// A path that does not write over a page saved before.
pub(crate) fn free_path(folder: &Path, name: &str) -> PathBuf {
    let stem = name.trim_end_matches(".html");
    let more = (2..1000).map(|count| folder.join(format!("{stem}-{count}.html")));
    std::iter::once(folder.join(name)).chain(more).find(|path| !path.exists()).unwrap_or_else(|| folder.join(name))
}
