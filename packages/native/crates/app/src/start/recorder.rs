//! Saves the open session as a demo file others can replay, and plays such files.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use banyan_client::Millis;
use banyan_client::demo::{Beat, Seed};
use banyan_client::recording::{EXTENSION, Family, MAX_BYTES, Owner, Recording, record};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, PathPromptOptions, SharedString, Subscription, Task,
    Window, div, px,
};

use super::player::{self, Reel, Show};
use super::{Command, Piece};
use crate::state::AppState;
use crate::theme::Palette;
use crate::words;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[
        Command {
            label: "Save this session as a demo",
            about: "Makes a file of the open session that others can replay, with private things taken out.",
            run: save,
        },
        Command {
            label: "Open a demo file",
            about: "Plays a .banyandemo.json file that you or someone else saved. No model runs.",
            run: open,
        },
    ],
    keys: None,
    begin: Some(player::begin),
    bar: Some(bar),
    ..Piece::new(
        "recorder",
        "Session recorder",
        "Turn a finished session into a demo file, without your folders, names and keys, and play such files.",
    )
});

/// The player draws its own bar when it is on.
fn bar(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if super::on("player", cx) {
        return None;
    }
    player::bar(state, window, cx)
}

impl Reel for Recording {
    fn title(&self) -> SharedString {
        self.title.clone().into()
    }

    fn note(&self) -> &'static str {
        "Replay of a recorded session, no model is running"
    }

    fn seed(&self, at: Millis) -> Seed {
        Recording::seed(self, at)
    }

    fn beats(&self, at: Millis) -> Vec<Beat> {
        Recording::beats(self, at)
    }
}

enum Made {
    Working,
    Ready { recording: Arc<Recording>, bytes: usize },
    Failed(SharedString),
}

struct Saver {
    family: Arc<Family>,
    title: Entity<InputState>,
    /// The title is the user's own once they typed one.
    typed: bool,
    leave_out: bool,
    made: Made,
    work: Option<Task<()>>,
    /// Where to save, asked for in words when the system has no file window.
    path: Option<Entity<InputState>>,
    problem: Option<SharedString>,
    _subscription: Subscription,
}

fn save(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let open = state.read(cx);
    let Some(family) = open.active.as_ref().and_then(|id| Family::gather(&open.store, id)) else {
        return state.update(cx, |state, cx| state.notice("Open a session first, then save it as a demo.", cx));
    };
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Saver::new(family, window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        dialog
            .title("Save this session as a demo")
            .w((size.width - px(48.)).min(px(560.)))
            .margin_top(px(50.))
            .child(div().id("save-demo").max_h(size.height - px(170.)).overflow_y_scroll().child(view.clone()))
    });
}

impl Saver {
    fn new(family: Family, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let subscription = cx.subscribe_in(&title, window, |saver, title, event, window, cx| {
            // The title filled in from the session also counts as a change, so only typing marks it.
            if matches!(event, InputEvent::Change) && title.read(cx).focus_handle(cx).is_focused(window) {
                saver.typed = true;
            }
        });
        let mut saver = Self {
            family: Arc::new(family),
            title,
            typed: false,
            leave_out: true,
            made: Made::Working,
            work: None,
            path: None,
            problem: None,
            _subscription: subscription,
        };
        saver.make(window, cx);
        saver
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.made = Made::Working;
        self.problem = None;
        let (family, leave_out) = (self.family.clone(), self.leave_out);
        let work = cx.background_executor().spawn(async move {
            let recording = record((*family).clone(), &Owner::current(), leave_out)?;
            let bytes = recording.write()?.len();
            Ok::<_, String>((recording, bytes))
        });
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            this.update_in(cx, |saver, window, cx| {
                saver.made = match made {
                    Ok((recording, bytes)) => {
                        if !saver.typed {
                            let title = recording.title.clone();
                            saver.title.update(cx, |input, cx| input.set_value(title, window, cx));
                        }
                        Made::Ready { recording: recording.into(), bytes }
                    }
                    Err(error) => Made::Failed(error.into()),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Made::Ready { recording, .. } = &self.made else { return };
        let mut recording = (**recording).clone();
        let title = self.title.read(cx).value().trim().to_owned();
        if !title.is_empty() {
            recording.title = title;
        }
        self.problem = None;
        if let Some(path) = &self.path {
            let path = PathBuf::from(path.read(cx).value().trim());
            return self.write(recording, path, window, cx);
        }
        let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
        let name = file_name(&recording.title);
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            this.update_in(cx, |saver, window, cx| match picked {
                Ok(Ok(Some(path))) => saver.write(recording, path, window, cx),
                Ok(Ok(None)) => {}
                _ => {
                    let path = folder.join(name).display().to_string();
                    saver.path = Some(cx.new(|cx| InputState::new(window, cx).default_value(path)));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn write(&mut self, recording: Recording, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = with_extension(path);
        let to = path.clone();
        let work = cx.background_executor().spawn(async move {
            let text = recording.write()?;
            std::fs::write(&to, text).map_err(|error| format!("Could not save to {}: {error}.", to.display()))
        });
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let saved = work.await;
            this.update_in(cx, |saver, window, cx| match saved {
                Ok(()) => {
                    window.close_all_dialogs(cx);
                    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                    let text = format!("Saved {name}. Read the file before you share it.");
                    let show = path.clone();
                    let done = Notification::success(text)
                        .on_click(move |_, _, cx| cx.reveal_path(&show))
                        .title("Demo saved. Click to show it in its folder.");
                    window.push_notification(done, cx);
                }
                Err(error) => {
                    saver.problem = Some(error.into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn preview(&self, p: Palette) -> AnyElement {
        let (recording, bytes) = match &self.made {
            Made::Working => {
                return div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Working out what goes in the file")
                    .into_any_element();
            }
            Made::Failed(reason) => {
                return div().text_sm().text_color(p.coral).child(reason.clone()).into_any_element();
            }
            Made::Ready { recording, bytes } => (recording, *bytes),
        };
        let agents = recording.messages.len();
        let line = format!(
            "Plays for {}, {agents} {}, {}",
            words::duration(recording.length() as f64),
            if agents == 1 { "agent" } else { "agents" },
            size(bytes),
        );
        let waits = recording.squeeze.waits_shortened;
        let shortened = (waits > 0).then(|| {
            format!(
                "{waits} {} shortened to {} seconds. The session itself took {} longer.",
                if waits == 1 { "wait was" } else { "waits were" },
                recording.squeeze.longest_wait_ms as f64 / 1000.0,
                words::duration(recording.squeeze.time_removed_ms as f64),
            )
        });
        let rows = recording.replaced.iter().map(|(kind, count)| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().w(px(44.)).flex_none().text_right().text_color(p.text).child(count.to_string()))
                .child(div().text_color(p.muted).child(kind.clone()))
        });
        v_flex()
            .gap_2()
            .child(div().text_sm().child(line))
            .children(shortened.map(|text| div().text_sm().text_color(p.muted).child(text)))
            .when(recording.incomplete, |list| {
                list.child(div().text_sm().text_color(p.amber).child(
                    "Some older messages are not loaded, so they are not in it. Scroll up in the chat to load them first.",
                ))
            })
            .child(div().pt_1().text_sm().font_weight(FontWeight::MEDIUM).child("Replaced or left out"))
            .child(if recording.replaced.is_empty() {
                div().text_sm().text_color(p.muted).child("Nothing was found to replace.")
            } else {
                v_flex().gap(px(2.)).children(rows)
            })
            .into_any_element()
    }
}

impl Render for Saver {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let ready = matches!(self.made, Made::Ready { .. });
        let label = |text: &'static str| div().text_sm().font_weight(FontWeight::MEDIUM).child(text);
        v_flex()
            .gap_3()
            .child(v_flex().gap_1().child(label("Title")).child(Input::new(&self.title)))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        Switch::new("leave-out-output")
                            .checked(self.leave_out)
                            .accessibility_label("Leave out tool output and file contents")
                            .on_click(cx.listener(|saver, &on, window, cx| {
                                saver.leave_out = on;
                                saver.make(window, cx);
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(label("Leave out tool output and file contents"))
                            .child(div().text_sm().text_color(p.muted).child(
                                "Keeps which files were read and which commands ran, not what was in them.",
                            )),
                    ),
            )
            .child(
                div().px_3().py_2().rounded(px(8.)).border_1().border_color(p.line).bg(p.lifted).child(self.preview(p)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .text_sm()
                    .child(
                        "Read the file before you share it. Everything you and the agents wrote is in it, with the names of files, projects and people that came up.",
                    )
                    .child(div().text_color(p.muted).child(
                        "Folders, your user name, email addresses and common kinds of keys are replaced. A secret in an unusual form can be missed. Questions, permission requests and the changed files are not in a saved session, so the demo does not show them.",
                    )),
            )
            .when_some(self.path.as_ref(), |form, path| {
                form.child(
                    v_flex()
                        .gap_1()
                        .child(label("Save to"))
                        .child(Input::new(path))
                        .child(div().text_sm().text_color(p.muted).child(
                            "The file window of this computer did not open. Check this path and press Save again.",
                        )),
                )
            })
            .children(self.problem.clone().map(|text| div().text_sm().text_color(p.coral).child(text)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-demo")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_all_dialogs(cx)),
                    )
                    .child(
                        Button::new("save-demo-file")
                            .primary()
                            .small()
                            .label("Save")
                            .disabled(!ready)
                            .on_click(cx.listener(|saver, _, window, cx| saver.save(window, cx))),
                    ),
            )
    }
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Play".into()),
    });
    let state = state.clone();
    window
        .spawn(cx, async move |cx| {
            let picked = picked.await;
            cx.update(|window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        load(path, state, window, cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => ask_path(state, window, cx),
            })
            .ok();
        })
        .detach();
}

/// For computers without a file window: the path in words.
fn ask_path(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Path of a .banyandemo.json file"));
    let field = input.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, cx| {
        let p = Palette::of(cx);
        let (input, state) = (input.clone(), state.clone());
        dialog
            .title("Open a demo file")
            .w((window.viewport_size().width - px(48.)).min(px(520.)))
            .margin_top(px(90.))
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.muted)
                            .child("The file window of this computer did not open. Type where the file is."),
                    )
                    .child(Input::new(&input))
                    .child(h_flex().justify_end().child(
                        Button::new("play-demo-file").primary().small().label("Play").on_click(move |_, window, cx| {
                            let path = PathBuf::from(input.read(cx).value().trim());
                            window.close_all_dialogs(cx);
                            load(path, state.clone(), window, cx);
                        }),
                    )),
            )
    });
    window.defer(cx, move |window, cx| field.update(cx, |input, cx| input.focus(window, cx)));
}

fn load(path: PathBuf, state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    let work = cx.background_executor().spawn(async move { read(&path) });
    window
        .spawn(cx, async move |cx| {
            let found = work.await;
            cx.update(|window, cx| match found {
                Ok(recording) => player::play(Show::Reel(Rc::new(recording)), &state, window, cx),
                Err(error) => state.update(cx, |state, cx| state.notice(error, cx)),
            })
            .ok();
        })
        .detach();
}

fn read(path: &Path) -> Result<Recording, String> {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    let failed = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("There is no file at {}.", path.display()),
        std::io::ErrorKind::InvalidData => format!("{name} is not a text file, so it is not a demo."),
        _ => format!("Could not read {name}: {error}."),
    };
    if std::fs::metadata(path).map_err(failed)?.len() > MAX_BYTES {
        return Err(format!("{name} is larger than {}, which is more than a demo can be.", size(MAX_BYTES as usize)));
    }
    let text = std::fs::read_to_string(path).map_err(failed)?;
    Recording::parse(&text).map_err(|error| format!("Could not open {name}. {error}"))
}

/// "Fix the login / part 2" becomes "fix-the-login-part-2.banyandemo.json".
fn file_name(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
        if name.chars().count() >= 48 {
            break;
        }
    }
    let name = name.trim_end_matches('-');
    format!("{}.{EXTENSION}", if name.is_empty() { "session" } else { name })
}

/// Some file windows drop the second half of a double extension.
fn with_extension(path: PathBuf) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if name.to_lowercase().ends_with(&format!(".{EXTENSION}")) {
        return path;
    }
    let stem = name.strip_suffix(".json").unwrap_or(&name);
    let stem = stem.strip_suffix(".banyandemo").unwrap_or(stem);
    path.with_file_name(format!("{stem}.{EXTENSION}"))
}

fn size(bytes: usize) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes.div_ceil(1_000)),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_fit_every_system() {
        assert_eq!(file_name("Fix the login / part 2: done?"), "fix-the-login-part-2-done.banyandemo.json");
        assert_eq!(file_name("///"), "session.banyandemo.json");
        assert_eq!(file_name("Größe ändern"), "größe-ändern.banyandemo.json");
        assert!(file_name(&"a".repeat(400)).len() < 70);
    }

    #[test]
    fn the_extension_is_put_back() {
        for name in ["x", "x.json", "x.banyandemo", "x.banyandemo.json"] {
            assert_eq!(with_extension(Path::new("folder").join(name)), Path::new("folder").join("x.banyandemo.json"));
        }
        assert_eq!(with_extension("a.b.banyandemo.json".into()), PathBuf::from("a.b.banyandemo.json"));
    }

    #[test]
    fn problems_with_a_file_are_said_in_words() {
        let missing = read(Path::new("no/such/file.banyandemo.json")).unwrap_err();
        assert!(missing.starts_with("There is no file at"));
    }

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(size(1), "1 KB");
        assert_eq!(size(512_300), "513 KB");
        assert_eq!(size(2_340_000), "2.3 MB");
    }
}
