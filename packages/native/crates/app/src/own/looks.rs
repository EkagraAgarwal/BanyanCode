//! Whole looks: colours, sizes, shape, window and motion changed together with one click.

mod gallery;
mod setup;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, StyledExt, ThemeMode, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, Global, Hsla, PathPromptOptions, Pixels, Role, SharedString,
    Subscription, Window, div, px,
};
use serde::{Deserialize, Serialize};

use self::gallery::LOOKS;
use self::setup::{Change, Group, Origin};
use super::{Command, Feature};
use crate::settings::{Appearance, Density, Settings};
use crate::state::AppState;
use crate::theme::{self, Palette};

const KEY: &str = "looks";
/// More would not be looked through again.
const MOST_SAVED: usize = 24;

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Whole looks",
    line: "Change colours, sizes, shape and motion together, try before you keep, and share yours as a file.",
    commands: &[
        Command { id: "looks.open", label: "Choose a look", run: open },
        Command { id: "looks.surprise", label: "Surprise me with a look", run: open_surprised },
        Command { id: "looks.undo", label: "Undo the last look", run: |_, _, cx| undo(cx) },
    ],
    open: Some(open),
    ..Feature::EMPTY
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    /// The look before the last one was used.
    undo: Option<String>,
    saved: Vec<Saved>,
    /// Parts a surprise leaves alone.
    keep: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Saved {
    name: String,
    look: String,
}

fn options(cx: &App) -> Options {
    super::options(Settings::get(cx), KEY)
}

fn change_options(settings: &mut Settings, edit: impl FnOnce(&mut Options)) {
    let mut options: Options = super::options(settings, KEY);
    edit(&mut options);
    super::set_options(settings, KEY, &options);
}

struct Trial {
    name: SharedString,
    before: Settings,
}

/// The look being tried. It is in the `Settings` global but not in the file until it is kept.
#[derive(Default)]
struct Trying(Option<Trial>);

impl Global for Trying {}

fn trial(cx: &App) -> Option<&Trial> {
    cx.try_global::<Trying>()?.0.as_ref()
}

/// The user's own settings, also while a look is tried over them.
fn base(cx: &App) -> &Settings {
    trial(cx).map_or_else(|| Settings::get(cx), |trial| &trial.before)
}

fn try_on(name: SharedString, look: Settings, cx: &mut App) {
    let before = base(cx).clone();
    cx.set_global(Trying(Some(Trial { name, before })));
    cx.set_global(look);
    cx.refresh_windows();
}

fn put_back(cx: &mut App) {
    let Some(trial) = cx.default_global::<Trying>().0.take() else { return };
    // Only the look goes back: something else may have been changed while it was tried.
    Settings::change(cx, |s| setup::restore(&trial.before, s));
}

fn keep(cx: &mut App) {
    let Some(trial) = cx.default_global::<Trying>().0.take() else { return };
    let before = setup::write(&trial.before);
    Settings::change(cx, |s| change_options(s, |options| options.undo = Some(before)));
}

fn undo(cx: &mut App) {
    put_back(cx);
    let Some(before) = options(cx).undo else { return };
    Settings::change(cx, |s| {
        if let Ok(applied) = setup::apply(s, &before, Origin::Here) {
            *s = applied.settings;
        }
        change_options(s, |options| options.undo = None);
    });
}

pub fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    show(false, window, cx);
}

fn open_surprised(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    show(true, window, cx);
}

fn show(surprised: bool, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Looks::new(window, cx));
    if surprised {
        view.update(cx, |view, cx| view.surprise(cx));
    }
    // It sits at the bottom without dimming the app, so the look being tried can be seen.
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height * 0.5).clamp(px(300.), px(420.));
        dialog
            .w(wide(size.width))
            .margin_top((size.height - height - px(50.)).max(px(12.)))
            .overlay(false)
            .close_button(false)
            .on_close(|_, _, cx| put_back(cx))
            .child(div().h(height).child(view.clone()))
    });
}

fn wide(window: Pixels) -> Pixels {
    (window - px(32.)).min(px(1180.))
}

/// Cards share the whole row, so no gap is left at its end.
fn card_width(dialog: Pixels) -> Pixels {
    const GAP: f32 = 8.0;
    // Padding and border of the dialog.
    let room = f32::from(dialog) - 34.0;
    let count = ((room + GAP) / (196.0 + GAP)).floor().max(1.0);
    px(((room - GAP * (count - 1.0)) / count).floor())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Gallery,
    Share,
}

struct Card {
    name: SharedString,
    line: SharedString,
    look: Settings,
    palette: Palette,
    /// Place in the user's own list.
    saved: Option<usize>,
}

/// A file or text that was read and waits for a yes.
struct Offer {
    look: Settings,
    changes: Vec<Change>,
    skipped: Vec<String>,
}

struct Looks {
    page: Page,
    cards: Vec<Card>,
    name: Entity<InputState>,
    offer: Option<Offer>,
    note: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl Looks {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_global::<Settings>(|this, cx| {
                this.cards = cards(cx);
                cx.notify();
            }),
            // Another dialog can take this one's place without closing it first.
            cx.on_release(|_, cx| put_back(cx)),
        ];
        Self {
            page: Page::Gallery,
            cards: cards(cx),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name for this look")),
            offer: None,
            note: None,
            _subscriptions: subscriptions,
        }
    }

    fn surprise(&mut self, cx: &mut Context<Self>) {
        let seed = crate::state::now() as u64;
        let look = gallery::surprise(seed, base(cx), &options(cx).keep);
        self.note = None;
        try_on(gallery::name(seed).into(), look, cx);
    }

    fn turn(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.note = None;
        self.offer = None;
        cx.notify();
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name.read(cx).value().trim().chars().take(40).collect::<String>();
        let name = if typed.is_empty() { trial(cx).map(|trial| trial.name.to_string()) } else { Some(typed) };
        let Some(name) = name else { return self.say("Type a name first.", cx) };
        let look = setup::write(Settings::get(cx));
        let mut options = options(cx);
        let full = options.saved.len() >= MOST_SAVED;
        match options.saved.iter_mut().find(|saved| saved.name == name) {
            Some(saved) => saved.look = look,
            None if full => {
                return self.say(format!("{MOST_SAVED} looks is the most. Remove one first."), cx);
            }
            None => options.saved.push(Saved { name: name.clone(), look }),
        }
        Settings::change(cx, |s| super::set_options(s, KEY, &options));
        self.name.update(cx, |input, cx| input.set_value("", window, cx));
        self.say(format!("Saved {name}. It is at the end of the looks."), cx);
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let text = setup::share(Settings::get(cx));
        let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let asked = cx.prompt_for_new_path(&folder, Some("my look.txt"));
        cx.spawn(async move |this, cx| {
            let note = match asked.await {
                Ok(Ok(Some(path))) => {
                    let shown = file_name(&path);
                    let written = cx.background_executor().spawn(async move { std::fs::write(path, text) }).await;
                    match written {
                        Ok(()) => format!("Saved as {shown}."),
                        Err(error) => format!("The file was not saved: {error}."),
                    }
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(_)) => "The file window did not open. Copy the text instead.".into(),
            };
            this.update(cx, |this, cx| this.say(note, cx)).ok();
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let asked =
            cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let path = match asked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(_)) => {
                    let note = "The file window did not open. Copy the text and paste it here instead.";
                    this.update(cx, |this, cx| this.say(note, cx)).ok();
                    return;
                }
            };
            let Some(path) = path else { return };
            let read = cx.background_executor().spawn(async move { read(&path) }).await;
            this.update(cx, |this, cx| match read {
                Ok(text) => this.offer(&text, cx),
                Err(note) => this.say(note, cx),
            })
            .ok();
        })
        .detach();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return self.say("There is no text on the clipboard.", cx);
        };
        self.offer(&text, cx);
    }

    fn offer(&mut self, text: &str, cx: &mut Context<Self>) {
        put_back(cx);
        self.note = None;
        let settings = Settings::get(cx);
        match setup::apply(settings, text, Origin::Elsewhere) {
            Ok(applied) => {
                let changes = setup::changes(settings, &applied.settings);
                self.offer = Some(Offer { look: applied.settings, changes, skipped: applied.skipped });
                cx.notify();
            }
            Err(note) => {
                self.offer = None;
                self.say(note, cx);
            }
        }
    }

    fn top(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let kept = options(cx).keep;
        let tab = |id: &'static str, label: &'static str, page: Page, cx: &mut Context<Self>| {
            let button = Button::new(id)
                .small()
                .label(label)
                .selected(self.page == page)
                .on_click(cx.listener(move |this, _, _, cx| this.turn(page, cx)));
            if self.page == page { button } else { button.ghost() }
        };
        h_flex()
            .flex_none()
            .gap_2()
            .flex_wrap()
            .child(tab("looks-gallery", "Looks", Page::Gallery, cx))
            .child(tab("looks-share", "Save and share", Page::Share, cx))
            .child(div().flex_1())
            .when(self.page == Page::Gallery, |row| {
                row.child(div().text_sm().text_color(p.muted).child("Surprises keep my"))
                    .child(h_flex().gap_1().children(Group::ALL.map(|(group, label)| {
                        let on = kept.contains(&group);
                        Button::new(SharedString::from(format!("keep-{label}")))
                            .ghost()
                            .xsmall()
                            .when(on, |button| button.icon(Icon::empty().path("icons/lock.svg")))
                            .label(label.to_lowercase())
                            .selected(on)
                            .accessibility_label(format!("Keep my {}", label.to_lowercase()))
                            .on_click(move |_, _, cx| {
                                Settings::change(cx, |s| {
                                    change_options(s, |options| {
                                        options.keep.retain(|kept| *kept != group);
                                        if !on {
                                            options.keep.push(group);
                                        }
                                    })
                                });
                            })
                    })))
                    .child(
                        Button::new("looks-surprise")
                            .small()
                            .icon(Icon::empty().path("icons/dices.svg"))
                            .label("Surprise me")
                            .on_click(cx.listener(|this, _, _, cx| this.surprise(cx))),
                    )
            })
            .child(
                Button::new("looks-close")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/x.svg"))
                    .tooltip("Close")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
    }

    fn gallery(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let trying = trial(cx).map(|trial| trial.name.clone());
        let now = Settings::get(cx);
        let width = card_width(wide(window.viewport_size().width));
        let cards = self.cards.iter().enumerate().map(|(ix, card)| {
            let active = match &trying {
                Some(name) => *name == card.name,
                None => setup::changes(now, &card.look).is_empty(),
            };
            let id = SharedString::from(format!("look-{ix}"));
            v_flex()
                .id(id)
                .role(Role::Button)
                .aria_label(card.name.clone())
                .tab_index(0)
                .w(width)
                .p_1()
                .gap_1()
                .rounded(px(9.))
                .border_1()
                .border_color(if active { p.lime } else { p.line })
                .cursor_pointer()
                .hover(|card| card.bg(p.lifted).border_color(if active { p.lime } else { p.line_strong }))
                .focus_visible(|card| card.border_color(p.lime))
                .child(miniature(&card.look, card.palette))
                .child(
                    v_flex()
                        .px_1()
                        .pb_1()
                        .child(
                            h_flex()
                                .h(px(22.))
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.))
                                        .font_medium()
                                        .child(card.name.clone()),
                                )
                                .when_some(card.saved, |row, at| row.child(remove(at, &card.name))),
                        )
                        .child(
                            div()
                                .h(px(34.))
                                .overflow_hidden()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(p.muted)
                                .child(card.line.clone()),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(card) = this.cards.get(ix) else { return };
                    this.note = None;
                    try_on(card.name.clone(), card.look.clone(), cx);
                }))
        });
        div()
            .id("looks-cards")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(h_flex().flex_wrap().items_start().gap_2().pb_1().children(cards))
            .into_any_element()
    }

    fn share(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let title = |text: &'static str| div().text_sm().font_medium().child(text);
        let hint = |text: &'static str| div().text_sm().text_color(p.muted).child(text);
        let mine = v_flex()
            .flex_1()
            .min_w(px(280.))
            .gap_2()
            .child(title("Save what you see now"))
            .child(
                h_flex().gap_2().child(div().w(px(200.)).child(Input::new(&self.name).small())).child(
                    Button::new("looks-save")
                        .small()
                        .label("Save")
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
            .child(div().pt_2().child(title("Give it to someone")))
            .child(hint(
                "A short text with your colours, sizes, shape, window, motion and panels. It leaves out your projects \
                 and folders, recent things, names you gave, and the options of features that can hold them.",
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("looks-export")
                            .small()
                            .label("Save as a file")
                            .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                    )
                    .child(Button::new("looks-copy").small().label("Copy as text").on_click(cx.listener(
                        |this, _, _, cx| {
                            let text = setup::share(Settings::get(cx));
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            this.say("Copied.", cx);
                        },
                    ))),
            );
        let theirs = v_flex()
            .flex_1()
            .min_w(px(280.))
            .gap_2()
            .child(title("Bring one in"))
            .child(hint("You see what would change before anything does."))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("looks-import")
                            .small()
                            .label("Open a file")
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                    )
                    .child(
                        Button::new("looks-paste")
                            .small()
                            .label("Paste text")
                            .on_click(cx.listener(|this, _, _, cx| this.paste(cx))),
                    ),
            )
            .children(self.offer.as_ref().map(|offer| self.offered(offer, p, cx)));
        div()
            .id("looks-share-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(h_flex().flex_wrap().items_start().gap_6().pt_1().child(mine).child(theirs))
            .into_any_element()
    }

    fn offered(&self, offer: &Offer, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = offer.changes.len();
        let said = match count {
            0 => "You already have this look.".to_owned(),
            1 => "1 thing would change.".to_owned(),
            _ => format!("{count} things would change."),
        };
        let rows = offer.changes.iter().map(|change| {
            h_flex()
                .gap_2()
                .py(px(3.))
                .border_b_1()
                .border_color(p.line)
                .text_sm()
                .child(div().flex_1().min_w_0().truncate().child(change.label.clone()))
                .child(div().max_w(px(130.)).truncate().text_color(p.faint).child(change.from.clone()))
                .child(Icon::empty().path("icons/arrow-right.svg").xsmall().text_color(p.faint))
                .child(div().w(px(120.)).flex_none().truncate().child(change.to.clone()))
        });
        let answer = h_flex()
            .gap_2()
            .child(div().flex_1().text_sm().child(said))
            .child(
                Button::new("looks-drop-shared")
                    .small()
                    .ghost()
                    .label(if count > 0 { "Do not use it" } else { "Close" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.offer = None;
                        cx.notify();
                    })),
            )
            .when(count > 0, |row| {
                row.child(Button::new("looks-try-shared").small().primary().label("Try it on").on_click(cx.listener(
                    |this, _, _, cx| {
                        let Some(offer) = this.offer.take() else { return };
                        try_on("the look you brought in".into(), offer.look, cx);
                    },
                )))
            });
        v_flex().gap_1().child(answer.pt_1()).child(v_flex().children(rows)).when(!offer.skipped.is_empty(), |list| {
            list.child(
                div()
                    .pt_1()
                    .text_sm()
                    .text_color(p.amber)
                    .child(format!("Left out, because this app does not know it: {}.", offer.skipped.join(", "))),
            )
        })
    }

    fn bottom(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let trying = trial(cx).map(|trial| trial.name.clone());
        let can_undo = options(cx).undo.is_some();
        let text: SharedString = match (&self.note, &trying) {
            (Some(note), _) => note.clone(),
            (None, Some(name)) => format!("Trying {name}. Your own look comes back unless you use this one.").into(),
            (None, None) if self.page == Page::Share => SharedString::default(),
            (None, None) => "Click a look to try it on the whole app.".into(),
        };
        h_flex()
            .flex_none()
            .pt_2()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(text))
            .map(|row| {
                if trying.is_some() {
                    return row
                        .child(Button::new("looks-back").small().label("Put mine back").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.note = None;
                                put_back(cx);
                            },
                        )))
                        .child(Button::new("looks-use").small().primary().label("Use this look").on_click(
                            cx.listener(|this, _, _, cx| {
                                keep(cx);
                                this.say("Done. Undo brings back the look you had before.", cx);
                            }),
                        ));
                }
                row.child(Button::new("looks-undo").small().label("Undo the last look").disabled(!can_undo).on_click(
                    cx.listener(|this, _, _, cx| {
                        undo(cx);
                        this.say("Your look from before is back.", cx);
                    }),
                ))
            })
    }
}

impl Render for Looks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = match self.page {
            Page::Gallery => self.gallery(p, window, cx),
            Page::Share => self.share(p, cx),
        };
        v_flex().size_full().gap_3().child(self.top(p, cx)).child(body).child(self.bottom(p, cx))
    }
}

fn cards(cx: &App) -> Vec<Card> {
    let base = base(cx);
    let system_dark = ThemeMode::from(cx.window_appearance()).is_dark();
    let card = |name: SharedString, line: SharedString, look: Settings, saved| {
        let dark = match look.appearance {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        };
        Card { name, line, palette: theme::effective(&look, &look.scheme, dark), look, saved }
    };
    let built = LOOKS.iter().map(|look| card(look.name.into(), look.line.into(), look.over(base), None));
    let saved = options(cx).saved;
    let own = saved.into_iter().enumerate().filter_map(|(at, saved)| {
        let look = setup::apply(base, &saved.look, Origin::Here).ok()?.settings;
        Some(card(saved.name.into(), "Saved by you.".into(), look, Some(at)))
    });
    built.chain(own).collect()
}

fn remove(at: usize, name: &SharedString) -> Button {
    let label = format!("Remove {name}");
    let name = name.to_string();
    Button::new(("look-remove", at))
        .ghost()
        .xsmall()
        .icon(Icon::empty().path("icons/trash.svg"))
        .tooltip(label)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            Settings::change(cx, |s| {
                change_options(s, |options| {
                    if options.saved.get(at).is_some_and(|saved| saved.name == name) {
                        options.saved.remove(at);
                    }
                })
            });
        })
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn read(path: &Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|error| format!("The file could not be read: {error}."))?.len();
    if size > 64 * 1024 {
        return Err("That file is too large to be a look.".into());
    }
    std::fs::read_to_string(path).map_err(|_| "That file does not hold plain text.".into())
}

/// The app in a look, small: its colours, corners, text size, spacing and open panels.
fn miniature(look: &Settings, c: Palette) -> Div {
    let round = |share: f32| px((look.radius * share).min(9.0));
    let compact = look.density == Density::Compact;
    let step = if compact { 3.0 } else { 5.0 };
    let bar = |color: Hsla, width: f32, height: f32| div().h(px(height)).w(px(width)).rounded(px(1.)).bg(color);
    let letters = (look.font_size * 0.62).clamp(6.0, 12.0);
    let surface = |color: Hsla| color.opacity(look.window.surface_opacity());
    let rows = if compact { 7 } else { 5 };
    let sessions = v_flex()
        .w(px(44.))
        .flex_none()
        .p(px(5.))
        .gap(px(step))
        .bg(surface(c.raised))
        .border_r_1()
        .border_color(c.line)
        .children((0..rows).map(|ix| {
            let dot = if ix == 0 { c.lime } else { c.moss };
            h_flex()
                .gap(px(3.))
                .p(px(1.))
                .rounded(round(0.3))
                .when(ix == 0, |row| row.bg(c.lifted))
                .child(div().size(px(4.)).flex_none().rounded_full().bg(dot))
                .child(bar(if ix == 0 { c.text } else { c.muted }, [22., 16., 24., 13., 19., 22., 15.][ix], 2.))
        }));
    let cube = |color: Hsla| div().size(px(7.)).flex_none().bg(color);
    let line = |cubes: &[Hsla]| h_flex().children(cubes.iter().map(|color| cube(*color)));
    let tree = v_flex()
        .items_center()
        .child(line(&[c.foliage, c.lime, c.foliage]))
        .child(line(&[c.foliage, c.leaf, c.foliage, c.sky, c.foliage]))
        .child(line(&[c.violet, c.foliage, c.foliage, c.foliage, c.leaf]))
        .child(cube(c.wood))
        .child(cube(c.wood))
        .child(line(&[c.grass, c.grass, c.grass, c.grass, c.grass, c.grass, c.grass]));
    let small = || v_flex().items_center().child(div().size(px(5.)).bg(c.foliage)).child(div().size(px(3.)).bg(c.wood));
    let stage = v_flex()
        .flex_1()
        .min_w_0()
        .child(
            h_flex()
                .flex_1()
                .items_end()
                .justify_center()
                .gap(px(3.))
                .pb(px(5.))
                .when(look.effects.scenery, |row| row.child(small()))
                .child(tree)
                .when(look.effects.scenery, |row| row.child(small())),
        )
        .when(look.show_timeline, |stage| {
            stage.child(
                h_flex()
                    .h(px(13.))
                    .px(px(4.))
                    .gap(px(2.))
                    .border_t_1()
                    .border_color(c.line)
                    .bg(surface(c.raised))
                    .child(bar(c.leaf, 12., 4.))
                    .child(bar(c.sky, 7., 4.))
                    .child(bar(c.bark, 14., 4.))
                    .child(bar(c.coral, 4., 4.)),
            )
        });
    let chat = v_flex()
        .w(px((look.chat_width * 0.15).clamp(52.0, 88.0)))
        .flex_none()
        .p(px(5.))
        .gap(px(step))
        .border_l_1()
        .border_color(c.line)
        .child(div().text_size(px(letters)).line_height(px(letters + 2.0)).text_color(c.text).child("Aa"))
        .child(bar(c.muted, 38., 2.))
        .child(bar(c.muted, 30., 2.))
        .child(h_flex().gap(px(3.)).child(bar(c.added, 24., 5.)).child(bar(c.removed, 12., 5.)))
        .child(div().flex_1())
        .child(
            h_flex()
                .h(px(13.))
                .px(px(3.))
                .justify_between()
                .rounded(round(0.45))
                .border_1()
                .border_color(c.line_strong)
                .child(bar(c.faint, 16., 2.))
                .child(div().size(px(7.)).rounded(round(0.3)).bg(c.accent)),
        );
    h_flex()
        .h(px(100.))
        .w_full()
        .items_stretch()
        .overflow_hidden()
        .rounded(round(0.6))
        .border_1()
        .border_color(c.line_strong)
        .bg(surface(c.bg))
        .when(look.show_sessions, |row| row.child(sessions))
        .child(stage)
        .when(look.show_chat, |row| row.child(chat))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn damaged_options_mean_none_and_keep_the_switch() {
        let mut settings = Settings::default();
        settings.extras.insert(KEY.into(), json!({ "on": true, "saved": "x" }));
        assert_eq!(crate::own::options::<Options>(&settings, KEY), Options::default());
        change_options(&mut settings, |options| options.keep.push(Group::Text));
        assert!(crate::own::is_on(&settings, KEY));
        assert_eq!(crate::own::options::<Options>(&settings, KEY).keep, [Group::Text]);
    }

    #[test]
    fn cards_fill_the_row_at_every_width() {
        for window in (500..2600).step_by(7) {
            let dialog = wide(px(window as f32));
            let (room, card) = (f32::from(dialog) - 34.0, f32::from(card_width(dialog)));
            let count = ((room + 8.0) / (card + 8.0)).floor();
            let left = room - (count * (card + 8.0) - 8.0);
            assert!(count >= 1.0 && card >= 196.0 && (0.0..count + 1.0).contains(&left), "{window}: {card} {left}");
        }
    }

    #[test]
    fn the_look_before_comes_back_from_its_text() {
        let mut mine = LOOKS[8].over(&Settings::default());
        mine.recent.push("/a".into());
        mine.custom_schemes.push(theme::snapshot(&mine, "Mine"));
        mine.scheme = "own:Mine".into();
        let text = setup::write(&mine);
        let used = LOOKS[2].over(&mine);
        assert_ne!(used, mine);
        let back = setup::apply(&used, &text, Origin::Here).unwrap().settings;
        assert_eq!(setup::changes(&mine, &back), []);
        assert_eq!((back.recent, back.custom_schemes), (mine.recent, mine.custom_schemes));
    }
}
