//! Saves the open session as one web page for someone who does not have the app.

use std::path::{Path, PathBuf};

use banyan_client::page::{self, Counts, Options, Owner, Record};
use banyan_client::{Change, ToolPart};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, SharedString, Subscription, Window, div, px};

use super::{Command, Piece};
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::words;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Save this session as a page",
        about: "One HTML file with the agents, the conversation and the changed files, to read in any browser.",
        run: open,
    }],
    ..Piece::new(
        "export",
        "Session as a page",
        "Saves the open session as one HTML file. The file stays on this computer until you send it to someone.",
    )
});

enum Progress {
    Asking,
    Working,
    /// The system could not show its save window, so a known folder is offered instead.
    NoPicker(PathBuf),
    Failed(SharedString),
    Saved {
        path: PathBuf,
        hidden: usize,
    },
}

struct Export {
    state: Entity<AppState>,
    counts: Counts,
    options: Options,
    progress: Progress,
    _changes: Subscription,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(counts) = record(state.read(cx)).map(|record| record.counts()) else {
        return state.update(cx, |state, cx| state.notice("Open a session first, then save it as a page.", cx));
    };
    let view = cx.new(|cx| Export {
        counts,
        options: Options::default(),
        progress: Progress::Asking,
        _changes: cx.subscribe(state, |this: &mut Export, state, signal, cx| {
            // Older messages arrive as a whole transcript. Single messages would recount far too often.
            if matches!(signal, Signal::Store(Change::Transcript(_)) | Signal::Active) {
                this.counts = record(state.read(cx)).map(|record| record.counts()).unwrap_or_default();
                cx.notify();
            }
        }),
        state: state.clone(),
    });
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        dialog
            .title("Save this session as a page")
            .w((window.viewport_size().width - px(48.)).min(px(540.)))
            .margin_top(px(60.))
            .child(view.clone())
    });
}

fn record(state: &AppState) -> Option<Record> {
    Record::gather(&state.store, state.active.as_ref()?, state.demo.is_some())
}

fn owner() -> Owner {
    let home = dirs::home_dir();
    let user = ["USERNAME", "USER"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|user| !user.trim().is_empty()))
        .or_else(|| Some(home.as_ref()?.file_name()?.to_string_lossy().into_owned()));
    Owner { home: home.map(|home| home.display().to_string()), user }
}

fn usual_folder() -> PathBuf {
    dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir)
}

/// The picked path, as a web page. A name the user did not type never replaces a file.
fn page_path(picked: PathBuf) -> PathBuf {
    let is_page = picked.extension().is_some_and(|end| end.eq_ignore_ascii_case("html") || end.eq_ignore_ascii_case("htm"));
    if is_page {
        return picked;
    }
    let mut name = picked.file_name().unwrap_or_default().to_os_string();
    name.push(".html");
    free_path(picked.with_file_name(name))
}

/// This path, or the same name with a number when a file is already there.
fn free_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    (2..1000).map(|number| path.with_file_name(format!("{stem}-{number}.html"))).find(|path| !path.exists()).unwrap_or(path)
}

impl Export {
    fn pick(&mut self, cx: &mut Context<Self>) {
        let Some(name) = record(self.state.read(cx)).map(|record| record.file_name()) else { return };
        self.progress = Progress::Working;
        cx.notify();
        let picked = cx.prompt_for_new_path(&usual_folder(), Some(&name));
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(path))) => this.save(page_path(path), cx),
                Ok(Ok(None)) => this.settle(Progress::Asking, cx),
                _ => this.settle(Progress::NoPicker(free_path(usual_folder().join(name))), cx),
            })
            .ok();
        })
        .detach();
    }

    fn settle(&mut self, progress: Progress, cx: &mut Context<Self>) {
        self.progress = progress;
        cx.notify();
    }

    fn save(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(record) = record(self.state.read(cx)) else {
            return self.settle(Progress::Failed("The session is no longer open.".into()), cx);
        };
        self.settle(Progress::Working, cx);
        let options = self.options;
        let saved = cx.background_executor().spawn(async move {
            let page = page::write(&record, options, &owner(), describe);
            write(&path, &page.html).map(|()| Progress::Saved { path, hidden: page.hidden })
        });
        cx.spawn(async move |this, cx| {
            let progress = saved.await.unwrap_or_else(|error| {
                Progress::Failed(format!("The page was not saved: {error}. Choose another folder.").into())
            });
            this.update(cx, |this, cx| this.settle(progress, cx)).ok();
        })
        .detach();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            for id in state.family() {
                state.load_older(&id, cx);
            }
        });
    }

    fn option(
        &self,
        id: &'static str,
        about: &'static str,
        label: &'static str,
        on: bool,
        p: Palette,
        cx: &mut Context<Self>,
        set: fn(&mut Options, bool),
    ) -> Div {
        h_flex()
            .gap_3()
            .items_start()
            .child(Switch::new(id).checked(on).accessibility_label(label).on_click(cx.listener(
                move |this, on: &bool, _, cx| {
                    set(&mut this.options, *on);
                    cx.notify();
                },
            )))
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_sm().child(label))
                    .child(div().text_sm().text_color(p.muted).child(about)),
            )
    }

    fn asking(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let counts = self.counts;
        let line = |text: String| div().text_sm().text_color(p.muted).child(text);
        let working = matches!(self.progress, Progress::Working);
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(
                        "One file with the title, the agents, the conversation, their steps and the changed files. \
                         It opens in any browser and needs no internet.",
                    ))
                    .child(line(summary(counts))),
            )
            .child(self.option(
                "page-cost",
                "What the session cost and how many tokens it used.",
                "Cost and tokens",
                self.options.cost,
                p,
                cx,
                |options, on| options.cost = on,
            ))
            .child(self.option(
                "page-output",
                "File contents, command output and web pages. It can be long and can hold things you did not mean to share.",
                "What the tools printed",
                self.options.output,
                p,
                cx,
                |options, on| options.output = on,
            ))
            .child(line(
                "Your home folder and account name are replaced. Text that looks like a password, a key or an e-mail \
                 address is masked. This cannot catch everything, such as names in the chat, so read the page before \
                 you send it."
                    .into(),
            ))
            .when(counts.cut > 0, |view| {
                view.child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_1().min_w_0().text_sm().text_color(p.amber).child(
                            "Earlier messages are not loaded yet and would be missing from the page.",
                        ))
                        .child(
                            Button::new("page-older")
                                .small()
                                .label("Load earlier messages")
                                .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
                        ),
                )
            })
            .children(match &self.progress {
                Progress::Failed(reason) => {
                    Some(div().text_sm().text_color(p.coral).child(reason.clone()).into_any_element())
                }
                Progress::NoPicker(path) => {
                    let target = path.clone();
                    Some(
                        v_flex()
                            .gap_2()
                            .child(div().text_sm().text_color(p.amber).child(format!(
                                "The system could not show a window to choose a folder. The page can go here instead: {}",
                                path.display()
                            )))
                            .child(h_flex().child(
                                Button::new("page-save-here").small().label("Save it there").on_click(
                                    cx.listener(move |this, _, _, cx| this.save(target.clone(), cx)),
                                ),
                            ))
                            .into_any_element(),
                    )
                }
                _ => None,
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("page-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("page-save")
                            .primary()
                            .label("Choose where to save")
                            .loading(working)
                            .disabled(working)
                            .on_click(cx.listener(|this, _, _, cx| this.pick(cx))),
                    ),
            )
    }

    fn saved(&self, path: &Path, hidden: usize, p: Palette) -> Div {
        let (folder, file) = (path.to_owned(), path.to_owned());
        let masked = match hidden {
            0 => "Nothing looked like a password, a key or an e-mail address.".to_owned(),
            1 => "One thing that looked like a password, a key or an e-mail address was masked.".to_owned(),
            many => format!("{many} things that looked like passwords, keys or e-mail addresses were masked."),
        };
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().font_semibold().child("The page is saved."))
                    .child(div().text_sm().min_w_0().child(path.display().to_string())),
            )
            .child(div().text_sm().text_color(p.muted).child(format!("{masked} Read the page before you send it.")))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("page-show")
                            .label("Show in folder")
                            .on_click(move |_, _, cx| cx.reveal_path(&folder)),
                    )
                    .child(
                        Button::new("page-open")
                            .label("Open in browser")
                            .on_click(move |_, _, cx| cx.open_with_system(&file)),
                    )
                    .child(
                        Button::new("page-done")
                            .primary()
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}

fn summary(counts: Counts) -> String {
    let some = |number: usize, one: &str, many: &str| format!("{number} {}", if number == 1 { one } else { many });
    format!(
        "This session: {}, {}, {}, {}.",
        some(counts.agents, "agent", "agents"),
        some(counts.messages, "message", "messages"),
        some(counts.steps, "step", "steps"),
        some(counts.files, "changed file", "changed files"),
    )
}

fn describe(tool: &ToolPart) -> String {
    words::action(tool)
}

fn write(path: &Path, html: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, html)
}

impl Render for Export {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        match &self.progress {
            Progress::Saved { path, hidden } => self.saved(path, *hidden, p),
            _ => self.asking(p, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_always_ends_in_html() {
        let folder = std::env::temp_dir().join("banyan-page-that-is-not-there");
        assert_eq!(page_path(folder.join("a.HTML")), folder.join("a.HTML"));
        assert_eq!(page_path(folder.join("a.htm")), folder.join("a.htm"));
        assert_eq!(page_path(folder.join("v1.2 notes")), folder.join("v1.2 notes.html"));
    }

    #[test]
    fn a_name_the_app_made_never_replaces_a_file() {
        let folder = std::env::temp_dir().join(format!("banyan-page-{}", std::process::id()));
        let path = folder.join("session.html");
        write(&path, "one").unwrap();
        assert_eq!(free_path(path.clone()), folder.join("session-2.html"));
        assert_eq!(page_path(folder.join("session")), folder.join("session-2.html"));
        assert_eq!(free_path(folder.join("other.html")), folder.join("other.html"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn counts_read_as_a_sentence() {
        let counts = Counts { agents: 1, messages: 3, steps: 0, files: 1, cut: 0 };
        assert_eq!(summary(counts), "This session: 1 agent, 3 messages, 0 steps, 1 changed file.");
    }
}
