//! The colour studio: make a scheme beside a still of the app, and see whether it can be read.

mod colour;
mod draft;
mod file;
mod preview;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, Context, Div, Entity, Global, KeyDownEvent, PathPromptOptions, Role, SharedString,
    Subscription, Window, div, px,
};

use crate::own::{Command, Feature};
use crate::settings::{CustomScheme, Settings};
use crate::state::{AppState, now};
use crate::theme::{self, Palette, SCHEMES};
use colour::{Hex, Vision};
use draft::{Check, Draft, History, SEEDS, known, label, origin, seed_of};
use file::Problem;

pub const FEATURE: Feature = Feature {
    key: "studio",
    name: "Colour studio",
    line: "Make a colour scheme beside a small picture of the app, with checks that everything can be read.",
    commands: &[Command { id: "studio.open", label: "Open the colour studio", run: open }],
    open: Some(open),
    ..Feature::EMPTY
};

/// Wide enough for the picture and the checks side by side.
const WIDE: f32 = 1180.0;
/// A scheme file is a few hundred bytes. Anything much larger is something else.
const LARGEST_FILE: u64 = 256 * 1024;

/// The studio stays as it was when its window is closed, so nothing is lost by a wrong key.
struct Kept(Entity<Studio>);

impl Global for Kept {}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let kept = cx.try_global::<Kept>().map(|kept| kept.0.clone()).filter(|kept| kept.read(cx).changed());
    let view = kept.unwrap_or_else(|| cx.new(|cx| Studio::new(window, cx)));
    cx.set_global(Kept(view.clone()));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(124.)).max(px(300.));
        dialog
            .title("Colour studio")
            .w(size.width - px(40.))
            .margin_top(px(20.))
            // Enter ends typing in a field. It must not close the studio.
            .on_ok(|_, _, _| false)
            .overlay_closable(false)
            .child(div().h(height).child(view.clone()))
    });
}

/// A colour that can be changed: its swatch and its hex field.
struct Row {
    role: &'static str,
    picker: Entity<ColorPickerState>,
    hex: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

struct Studio {
    draft: Draft,
    /// The draft as it was opened or last saved.
    saved: Draft,
    dark: bool,
    history: History<Draft>,
    rows: Vec<Row>,
    name: Entity<InputState>,
    vision: Vision,
    note: Option<SharedString>,
    problems: Vec<Problem>,
    /// The name the user was asked about before writing over a scheme.
    replace: Option<String>,
    /// The scheme this draft came from, when it is one of the user's own.
    source: Option<String>,
    tree: Option<Rc<preview::Still>>,
    /// The colour the user clicked in the picture.
    found: Option<&'static str>,
}

impl Studio {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::get(cx);
        let id = settings.scheme.clone();
        let draft =
            Draft::from_palettes(&theme::effective(settings, &id, true), &theme::effective(settings, &id, false));
        let source = settings.custom_schemes.iter().find(|own| own.id() == id).map(|own| own.name.clone());
        let title = source.clone().unwrap_or_else(|| free_name("My scheme", &settings.custom_schemes));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(title));
        cx.spawn(async move |this, cx| {
            let tree = cx.background_executor().spawn(async { preview::still() }).await;
            this.update(cx, |this, cx| {
                this.tree = Some(Rc::new(tree));
                cx.notify();
            })
            .ok();
        })
        .detach();
        let mut studio = Self {
            saved: draft.clone(),
            draft,
            dark: Palette::of(cx).dark,
            history: History::default(),
            rows: Vec::new(),
            name,
            vision: Vision::Normal,
            note: None,
            problems: Vec::new(),
            replace: None,
            source,
            tree: None,
            found: None,
        };
        studio.sync(window, cx);
        studio
    }

    fn changed(&self) -> bool {
        self.draft != self.saved
    }

    /// Changes the draft as one step that can be undone.
    fn edit(&mut self, what: &str, change: impl FnOnce(&mut Draft), window: &mut Window, cx: &mut Context<Self>) {
        let before = self.draft.clone();
        change(&mut self.draft);
        if self.draft == before {
            return;
        }
        self.history.keep(&before, &format!("{what}-{}", self.dark), now());
        self.note = None;
        self.problems.clear();
        self.replace = None;
        self.sync(window, cx);
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let to = if back { self.history.undo(&self.draft) } else { self.history.redo(&self.draft) };
        let Some(to) = to else { return };
        self.draft = to;
        self.note = None;
        self.problems.clear();
        self.sync(window, cx);
    }

    fn show(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dark = dark;
        self.sync(window, cx);
    }

    /// Brings the swatches and fields in line with the draft, and makes rows for colours set apart.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.draft.side(self.dark).clone();
        let wanted: Vec<&'static str> = (0..SEEDS.len()).map(row_role).chain(side.own.keys().copied()).collect();
        self.rows.retain(|row| wanted.contains(&row.role));
        for role in &wanted {
            if !self.rows.iter().any(|row| row.role == *role) {
                let row = Self::row(role, value(&side, role), window, cx);
                self.rows.push(row);
            }
        }
        self.rows.sort_by_key(|row| wanted.iter().position(|role| *role == row.role));
        for row in &self.rows {
            let hex = value(&side, row.role);
            if row.picker.read(cx).value().map(colour::hex) != Some(hex) {
                row.picker.update(cx, |picker, cx| picker.set_value(colour::hsla(hex), window, cx));
            }
            // Rewriting a field that already means this colour would move the typing cursor.
            if typed(&row.hex, cx) != Some(hex) {
                row.hex.update(cx, |input, cx| input.set_value(format!("#{hex:06x}"), window, cx));
            }
        }
        cx.notify();
    }

    fn row(role: &'static str, hex: Hex, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(colour::hsla(hex)));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(format!("#{hex:06x}")));
        let subscriptions = [
            cx.subscribe_in(&picker, window, move |this, _, event, window, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else { return };
                this.paint(role, colour::hex(*color), window, cx);
            }),
            cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let Some(hex) = typed(input, cx) else { return };
                    this.paint(role, hex, window, cx);
                }
                // What was left half typed goes back to the colour that counts.
                InputEvent::Blur => cx.defer_in(window, |this, window, cx| this.sync(window, cx)),
                _ => {}
            }),
        ];
        Row { role, picker, hex: input, _subscriptions: subscriptions }
    }

    fn paint(&mut self, role: &'static str, hex: Hex, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.dark;
        if value(self.draft.side(dark), role) == hex {
            return;
        }
        self.edit(role, |draft| put(draft.side_mut(dark), role, hex), window, cx);
    }

    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.dark;
        self.edit("fill", |draft| draft.side_mut(dark).fill(), window, cx);
        self.say("Filled the other colours from the window and the main action.", cx);
    }

    fn match_other(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.dark;
        self.edit("match", |draft| *draft.side_mut(!dark) = draft.side(dark).counterpart(), window, cx);
        let other = if dark { "light" } else { "dark" };
        self.say(format!("Made the {other} colours to match these. Switch above to see them."), cx);
    }

    fn shuffle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit("shuffle", |draft| *draft = Draft::shuffled((now() * 1000.0) as u64), window, cx);
        self.say("A new proposal for dark and light. Undo brings yours back.", cx);
    }

    fn fix(&mut self, check: &Check, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.dark;
        let mut done = false;
        self.edit("fix", |draft| done = draft.side_mut(dark).fix(check), window, cx);
        if !done {
            self.say("No lightness of that colour is enough here. Make the window darker or lighter first.", cx);
        }
    }

    fn fix_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.dark;
        let mut left = 0;
        self.edit("fix all", |draft| left = draft.side_mut(dark).fix_all(), window, cx);
        if left > 0 {
            self.say("Some colours still fail. Make the window darker or lighter, then try again.", cx);
        }
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.found = None;
        cx.notify();
    }

    fn start_from(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings::get(cx);
        let next = Draft::from_palettes(
            &theme::scheme_palette(settings, id, true),
            &theme::scheme_palette(settings, id, false),
        );
        let source = settings.custom_schemes.iter().find(|own| own.id() == id).map(|own| own.name.clone());
        let title = source.clone().unwrap_or_else(|| free_name("My scheme", &settings.custom_schemes));
        self.source = source;
        self.name.update(cx, |name, cx| name.set_value(title, window, cx));
        self.edit("start", |draft| *draft = next, window, cx);
        cx.notify();
    }

    fn save(&mut self, wear: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.name.update(cx, |name, cx| name.focus(window, cx));
            return self.say("Type a name first.", cx);
        }
        let exists = Settings::get(cx).custom_schemes.iter().any(|own| own.name == name);
        if exists && self.source.as_ref() != Some(&name) && self.replace.as_ref() != Some(&name) {
            self.replace = Some(name);
            return self.say("You already have a scheme with that name. Save again to replace it.", cx);
        }
        let own = self.draft.scheme(&name);
        Settings::change(cx, |s| {
            let id = own.id();
            match s.custom_schemes.iter_mut().find(|other| other.name == own.name) {
                Some(other) => *other = own,
                None => s.custom_schemes.push(own),
            }
            if wear {
                s.scheme.clone_from(&id);
            }
            // The edits are part of the saved colours now. On top of them they would hide later changes.
            if s.scheme == id {
                s.dark_colors.clear();
                s.light_colors.clear();
            }
        });
        self.saved = self.draft.clone();
        self.source = Some(name.clone());
        self.replace = None;
        let used = if wear { " The app uses it now." } else { " You find it with the other schemes." };
        self.say(format!("Saved \"{name}\".{used}"), cx);
    }

    fn text(&self, cx: &App) -> String {
        file::write(&self.draft, self.name.read(cx).value().as_ref())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.text(cx)));
        self.say("Copied the scheme as text.", cx);
    }

    fn take(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let read = match file::read(text) {
            Ok(read) => read,
            Err(reason) => return self.say(reason, cx),
        };
        let wanted = if read.name.is_empty() { "Imported" } else { &read.name };
        let name = free_name(wanted, &Settings::get(cx).custom_schemes);
        self.source = None;
        self.name.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
        self.edit("import", |draft| *draft = read.draft, window, cx);
        self.problems = read.problems;
        self.say(format!("Opened \"{name}\". It is not saved yet."), cx);
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        self.take(&text, window, cx);
    }

    fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let name = file_name(self.name.read(cx).value().as_ref());
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        let text = self.text(cx);
        cx.spawn_in(window, async move |this, cx| {
            let said = match picked.await {
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => format!("The file window did not open: {error}"),
                Ok(Ok(Some(path))) => {
                    let shown = shown(&path);
                    let done = cx.background_executor().spawn(async move { std::fs::write(&path, text) }).await;
                    done.map_or_else(
                        |error| format!("Could not write {shown}: {error}"),
                        |()| format!("Wrote {shown}."),
                    )
                }
            };
            this.update(cx, |this, cx| this.say(said, cx)).ok();
        })
        .detach();
    }

    fn open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    this.update(cx, |this, cx| this.say(format!("The file window did not open: {error}"), cx)).ok();
                    None
                }
            };
            let Some(path) = path else { return };
            let shown = shown(&path);
            let text = cx.background_executor().spawn(async move { load(&path) }).await;
            this.update_in(cx, |this, window, cx| match text {
                Ok(text) => this.take(&text, window, cx),
                Err(reason) => this.say(format!("Could not read {shown}: {reason}"), cx),
            })
            .ok();
        })
        .detach();
    }

    fn find(&mut self, role: &'static str, cx: &mut Context<Self>) {
        self.found = (self.found != Some(role)).then_some(role);
        cx.notify();
    }

    fn set_apart(&mut self, role: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.dark;
        let hex = self.draft.side(dark).get(role);
        self.edit("apart", |draft| draft.side_mut(dark).set(role, hex), window, cx);
        self.found = Some(role);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if !keys.modifiers.secondary(cx) {
            return;
        }
        let back = match keys.key.as_str() {
            "z" => !keys.modifiers.shift,
            "y" => false,
            _ => return,
        };
        cx.stop_propagation();
        self.step(back, window, cx);
    }

    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mode = |label: &'static str, dark: bool, cx: &mut Context<Self>| {
            let on = self.dark == dark;
            let button = Button::new(label).small().label(label).selected(on);
            let button = if on { button } else { button.ghost() };
            button.on_click(cx.listener(move |this, _, window, cx| this.show(dark, window, cx)))
        };
        let icon = |id: &'static str, path: &'static str, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::empty().path(path)).tooltip(tip)
        };
        let (starts, share) = (cx.entity().downgrade(), cx.entity().downgrade());
        let schemes: Vec<(String, SharedString)> = SCHEMES
            .iter()
            .map(|scheme| (scheme.id.to_owned(), scheme.name.into()))
            .chain(Settings::get(cx).custom_schemes.iter().map(|own| (own.id(), own.name.clone().into())))
            .collect();
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .child(div().w(px(190.)).child(Input::new(&self.name).small()))
            .child(
                Button::new("studio-start")
                    .small()
                    .ghost()
                    .label("Start from")
                    .dropdown_caret(true)
                    .tooltip("Load a scheme into the studio")
                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                        for (id, name) in &schemes {
                            let (view, id) = (starts.clone(), id.clone());
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.start_from(&id, window, cx)).ok();
                            }));
                        }
                        menu
                    }),
            )
            .child(
                h_flex()
                    .gap_1()
                    .p(px(2.))
                    .rounded(p.corners.large)
                    .border_1()
                    .border_color(p.line)
                    .child(mode("Dark", true, cx))
                    .child(mode("Light", false, cx)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        icon("studio-undo", "icons/undo-2.svg", "Undo")
                            .disabled(!self.history.can_undo())
                            .on_click(cx.listener(|this, _, window, cx| this.step(true, window, cx))),
                    )
                    .child(
                        icon("studio-redo", "icons/redo-2.svg", "Redo")
                            .disabled(!self.history.can_redo())
                            .on_click(cx.listener(|this, _, window, cx| this.step(false, window, cx))),
                    )
                    .child(
                        icon("studio-shuffle", "icons/shuffle.svg", "Shuffle: propose a readable scheme")
                            .on_click(cx.listener(|this, _, window, cx| this.shuffle(window, cx))),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("studio-share")
                    .small()
                    .ghost()
                    .label("Import and export")
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu: PopupMenu, _, _| {
                        let item = |label, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                            let view = share.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| run(this, window, cx)).ok();
                            })
                        };
                        menu.item(item("Copy as text", |this, _, cx| this.copy(cx)))
                            .item(item("Save to a file...", Self::save_file))
                            .separator()
                            .item(item("Paste from the clipboard", Self::paste))
                            .item(item("Open a file...", Self::open_file))
                    }),
            )
            .child(
                Button::new("studio-save")
                    .small()
                    .label("Save")
                    .on_click(cx.listener(|this, _, window, cx| this.save(false, window, cx))),
            )
            .child(
                Button::new("studio-use")
                    .small()
                    .primary()
                    .label("Save and use")
                    .on_click(cx.listener(|this, _, window, cx| this.save(true, window, cx))),
            )
    }

    /// What the reader of a file skipped.
    fn problems(&self, p: Palette) -> Option<Div> {
        if self.problems.is_empty() {
            return None;
        }
        let more = self.problems.len().saturating_sub(4);
        Some(
            v_flex()
                .flex_none()
                .px_3()
                .py_2()
                .gap_1()
                .rounded(p.corners.large)
                .border_1()
                .border_color(p.line)
                .bg(p.raised)
                .text_sm()
                .children(
                    self.problems.iter().take(4).map(|problem| div().text_color(p.amber).child(problem.to_string())),
                )
                .when(more > 0, |notes| notes.child(div().text_color(p.muted).child(format!("And {more} more.")))),
        )
    }

    /// One line at the bottom: what just happened, what was clicked, or what to look out for.
    fn status(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let line = h_flex().h(px(24.)).flex_none();
        if let Some(role) = self.found {
            return line.child(self.explain(role, p, cx));
        }
        if let Some(note) = &self.note {
            return line.child(div().min_w_0().truncate().text_sm().child(note.clone()));
        }
        if self.vision == Vision::Normal {
            return line.child(hint("Click a part of the picture to find its colour.", p));
        }
        let alike = self.draft.side(self.dark).lookalikes(self.vision);
        if alike.is_empty() {
            return line.child(hint("Edits, warnings and errors stay different from each other.", p));
        }
        let pairs: Vec<_> =
            alike.iter().map(|(a, b)| format!("{} and {}", label(a), label(b).to_lowercase())).collect();
        let text = format!("Hard to tell apart: {}. Make one lighter or darker.", pairs.join(", "));
        line.child(div().min_w_0().truncate().text_sm().text_color(p.amber).child(text))
    }

    fn colours(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let lit = self.found.map(|role| row_role(origin(role).0));
        let seeds = SEEDS.map(|seed| colour::hsla(value(self.draft.side(self.dark), row_role_of(seed.0)))).to_vec();
        let row = |row: &Row, title: &'static str, tip: &'static str, cx: &mut Context<Self>| {
            let role = row.role;
            let own = seed_of(role).is_none() && role != WOOD_SEED;
            h_flex()
                .id(SharedString::from(format!("studio-{role}")))
                .h(px(34.))
                .px_1p5()
                .gap_2()
                .rounded(p.corners.normal)
                .when(lit == Some(role) || self.found == Some(role), |row| row.bg(p.lifted))
                .child(div().flex_none().rounded_full().border_1().border_color(p.faint).child(
                    ColorPicker::new(&row.picker).small().accessibility_label(title).featured_colors(seeds.clone()),
                ))
                .child(
                    div()
                        .id(SharedString::from(format!("studio-name-{role}")))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .when(!tip.is_empty(), |name| {
                            name.tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                            })
                        })
                        .child(title),
                )
                .child(div().w(px(92.)).flex_none().child(Input::new(&row.hex).small()))
                .when(own, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("studio-mix-{role}")))
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit::component::IconName::Close)
                            .tooltip("Mix it from the others again")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let dark = this.dark;
                                let mix = |draft: &mut Draft| {
                                    draft.side_mut(dark).own.remove(role);
                                };
                                this.edit("mix", mix, window, cx);
                            })),
                    )
                })
        };
        let mut rows = self.rows.iter();
        let ten: Vec<_> = SEEDS.iter().zip(rows.by_ref()).map(|(seed, known)| row(known, seed.1, seed.3, cx)).collect();
        let apart: Vec<_> = rows.map(|known| row(known, label(known.role), origin(known.role).1, cx)).collect();
        let other = if self.dark { "Make light match" } else { "Make dark match" };
        v_flex()
            .gap_1()
            .child(heading(if self.dark { "Dark colours" } else { "Light colours" }))
            .children(ten)
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("studio-fill")
                            .small()
                            .label("Fill from two colours")
                            .tooltip("Makes the other eight from Window and Main action")
                            .on_click(cx.listener(|this, _, window, cx| this.fill(window, cx))),
                    )
                    .child(
                        Button::new("studio-match")
                            .small()
                            .label(other)
                            .tooltip("Makes the other mode from this one, with the same hues")
                            .on_click(cx.listener(|this, _, window, cx| this.match_other(window, cx))),
                    ),
            )
            .when(!apart.is_empty(), |list| {
                list.child(div().pt_3().child(heading("Set apart")))
                    .child(hint("Usually mixed from the ten above. These keep a colour of their own.", p))
                    .children(apart)
            })
            .child(h_flex().pt_2().child(self.more(cx)))
    }

    /// The mixed colours, for giving one a value of its own without the picture.
    fn more(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let side = self.draft.side(self.dark);
        let mixed: Vec<&'static str> = theme::ROLES
            .iter()
            .map(|(role, _)| *role)
            .filter(|role| seed_of(role).is_none() && !side.own.contains_key(role))
            .collect();
        let view = cx.entity().downgrade();
        Button::new("studio-more")
            .small()
            .ghost()
            .label("Set another colour apart")
            .dropdown_caret(true)
            .disabled(mixed.is_empty())
            .tooltip("Give a mixed colour a value of its own")
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                for role in &mixed {
                    let (view, role) = (view.clone(), *role);
                    menu = menu.item(PopupMenuItem::new(label(role)).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.set_apart(role, window, cx)).ok();
                    }));
                }
                menu
            })
    }

    fn picture(&self, compact: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let side = self.draft.side(self.dark);
        let view = cx.entity().downgrade();
        let still = preview::app(
            side,
            self.vision,
            self.tree.clone(),
            self.found,
            cx.theme().mono_font_family.clone(),
            compact,
            cx.theme().radius,
            move |role, _, cx| {
                view.update(cx, |this, cx| this.find(role, cx)).ok();
            },
        );
        let choices = Vision::ALL.map(|(vision, label, tip)| {
            let on = self.vision == vision;
            let button = Button::new(label).xsmall().label(label).selected(on).tooltip(tip);
            let button = if on { button } else { button.ghost() };
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.vision = vision;
                (this.note, this.found) = (None, None);
                cx.notify();
            }))
        });
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_1()
                    .child(div().pr_1().text_sm().text_color(p.muted).child("See it as"))
                    .children(choices),
            )
            .child(div().flex_1().min_h_0().child(still))
    }

    /// Says where a clicked colour comes from, and offers to give a mixed one its own.
    fn explain(&self, role: &'static str, p: Palette, cx: &mut Context<Self>) -> Div {
        let side = self.draft.side(self.dark);
        let mixed = role != WOOD_SEED && seed_of(role).is_none();
        let own = side.own.contains_key(role);
        let hex = side.get(role);
        let from = match (mixed, own) {
            (_, true) => "It is set apart, at the bottom of the list.",
            (true, _) => origin(role).1,
            _ => "It is one of the ten.",
        };
        h_flex()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .size(px(14.))
                    .flex_none()
                    .rounded(p.corners.small)
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(colour::hsla(hex)),
            )
            .child(div().flex_none().font_medium().child(label(role)))
            .child(div().min_w_0().truncate().text_color(p.muted).child(from))
            .when(mixed && !own, |line| {
                line.child(
                    Button::new("studio-apart")
                        .xsmall()
                        .label("Set apart")
                        .tooltip("Give this colour a value of its own")
                        .on_click(cx.listener(move |this, _, window, cx| this.set_apart(role, window, cx))),
                )
            })
    }

    fn contrast(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let side = self.draft.side(self.dark);
        let palette = side.palette();
        let (passing, failing): (Vec<_>, Vec<_>) = side.report().into_iter().partition(Check::passes);
        let row = |check: Check, cx: &mut Context<Self>| {
            let color = |role: &str| palette.get(role).unwrap_or(palette.text);
            let name = check.name();
            let passes = check.passes();
            h_flex()
                .h(px(30.))
                .gap_2()
                .child(
                    h_flex()
                        .w(px(30.))
                        .h(px(20.))
                        .flex_none()
                        .justify_center()
                        .rounded(p.corners.normal)
                        .border_1()
                        .border_color(p.line)
                        .bg(color(check.back))
                        .text_color(color(check.front))
                        .text_xs()
                        .font_medium()
                        .child("Aa"),
                )
                .child(div().flex_1().min_w_0().truncate().text_sm().child(name.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(if passes { p.muted } else { p.coral })
                        // Rounded down, so a failing 4.49 never reads as 4.5.
                        .child(format!("{:.1}", (check.ratio * 10.0).floor() / 10.0)),
                )
                .when(!passes, |row| {
                    let id = SharedString::from(format!("studio-fix-{}-{}", check.front, check.back));
                    row.child(
                        Button::new(id)
                            .xsmall()
                            .label("Fix")
                            .accessibility_label(SharedString::from(format!("Fix {name}")))
                            .tooltip(format!("Needs {:.1}. Changes only how light it is", check.goal))
                            .on_click(cx.listener(move |this, _, window, cx| this.fix(&check, window, cx))),
                    )
                })
        };
        let count = failing.len();
        let title = match count {
            0 => "Everything can be read".to_owned(),
            1 => "1 colour is hard to read".to_owned(),
            _ => format!("{count} are hard to read"),
        };
        let (bad, good): (Vec<_>, Vec<_>) = (
            failing.into_iter().map(|check| row(check, cx)).collect(),
            passing.into_iter().map(|check| row(check, cx)).collect(),
        );
        v_flex()
            .child(
                h_flex()
                    .h(px(26.))
                    .gap_2()
                    .child(
                        Icon::empty()
                            .path(if count == 0 { "icons/circle-check.svg" } else { "icons/triangle-alert.svg" })
                            .small()
                            .text_color(if count == 0 { p.leaf } else { p.amber }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(heading(title)))
                    .when(count > 0, |bar| {
                        bar.child(
                            Button::new("studio-fix-all")
                                .xsmall()
                                .label("Fix all")
                                .tooltip("Changes only how light the colours are")
                                .on_click(cx.listener(|this, _, window, cx| this.fix_all(window, cx))),
                        )
                    }),
            )
            .child(hint("Contrast. Words need 4.5, marks need 3.", p).pb_1())
            .children(bad)
            .when(count > 0, |list| list.child(div().my_2().h(px(1.)).bg(p.line)))
            .children(good)
    }
}

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let wide = window.viewport_size().width >= px(WIDE);
        let colours = div()
            .id("studio-colours")
            .w(px(if wide { 292. } else { 270. }))
            .h_full()
            .flex_none()
            .pr_3()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(p.line)
            .child(self.colours(p, cx).pb_4());
        let (picture, contrast) = (self.picture(!wide, p, cx), self.contrast(p, cx).pb_4());
        let rest = if wide {
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_stretch()
                .gap_4()
                .child(div().flex_1().min_w_0().child(picture))
                .child(
                    div()
                        .id("studio-contrast")
                        .w(px(322.))
                        .flex_none()
                        .h_full()
                        .pl_4()
                        .pr_2()
                        .border_l_1()
                        .border_color(p.line)
                        .overflow_y_scroll()
                        .child(contrast),
                )
                .into_any_element()
        } else {
            v_flex()
                .id("studio-rest")
                .flex_1()
                .min_w_0()
                .h_full()
                .pr_2()
                .gap_4()
                .overflow_y_scroll()
                .child(picture.h(px(470.)).flex_none())
                .child(contrast.flex_none())
                .into_any_element()
        };
        v_flex()
            .id("studio")
            .role(Role::Group)
            .aria_label("Colour studio")
            .size_full()
            .gap_3()
            .on_key_down(cx.listener(Self::key))
            .child(self.toolbar(p, cx))
            .children(self.problems(p))
            .child(h_flex().flex_1().min_h_0().items_stretch().gap_4().child(colours).child(rest))
            .child(self.status(p, cx))
    }
}

/// Rows are known by palette role. The wood seed has none of its own, because the wood is mixed from it.
const WOOD_SEED: &str = "wood_seed";

fn row_role(seed: usize) -> &'static str {
    let role = SEEDS.get(seed).map_or("bg", |seed| seed.2);
    if role == "wood" { WOOD_SEED } else { role }
}

fn row_role_of(key: &str) -> &'static str {
    row_role(SEEDS.iter().position(|seed| seed.0 == key).unwrap_or(0))
}

fn value(side: &draft::Side, role: &str) -> Hex {
    if role == WOOD_SEED { side.seeds[SEEDS.len() - 1] } else { side.get(role) }
}

fn put(side: &mut draft::Side, role: &'static str, hex: Hex) {
    if role == WOOD_SEED {
        side.seeds[SEEDS.len() - 1] = hex;
        return;
    }
    if known(role).is_some() {
        side.set(role, hex);
    }
}

fn typed(input: &Entity<InputState>, cx: &App) -> Option<Hex> {
    theme::parse_hex(input.read(cx).value().as_ref()).map(colour::hex)
}

fn free_name(wanted: &str, taken: &[CustomScheme]) -> String {
    let is_free = |name: &String| !taken.iter().any(|own| own.name == *name);
    std::iter::once(wanted.to_owned())
        .chain((2..).map(|n| format!("{wanted} {n}")))
        .find(is_free)
        .unwrap_or_else(|| wanted.to_owned())
}

/// A file name every system accepts.
fn file_name(name: &str) -> String {
    let safe: String =
        name.trim().chars().map(|one| if one.is_alphanumeric() || " -_".contains(one) { one } else { '-' }).collect();
    let safe = safe.trim_matches(['-', ' ']);
    format!("{}.colours.txt", if safe.is_empty() { "My scheme" } else { safe })
}

fn shown(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn load(path: &Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > LARGEST_FILE {
        return Err("it is too large to be a colour scheme.".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    String::from_utf8(bytes).map_err(|_| "it is not a text file.".to_owned())
}

fn heading(text: impl Into<SharedString>) -> Div {
    div().text_sm().font_medium().child(text.into())
}

fn hint(text: &'static str, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wood_seed_and_the_mixed_wood_stay_two_things() {
        let mut side = draft::Side::from_palette(&SCHEMES[0].palette(true));
        put(&mut side, row_role_of("wood"), 0x886644);
        assert_eq!((value(&side, WOOD_SEED), side.own.len()), (0x886644, 0));
        put(&mut side, "wood", 0x111111);
        assert_eq!((value(&side, WOOD_SEED), value(&side, "wood")), (0x886644, 0x111111));
    }

    #[test]
    fn names_are_free_and_safe_for_files() {
        let taken = [CustomScheme { name: "A".into(), ..Default::default() }];
        assert_eq!((free_name("A", &taken).as_str(), free_name("B", &taken).as_str()), ("A 2", "B"));
        assert_eq!(file_name("Night / day: 2"), "Night - day- 2.colours.txt");
        assert_eq!(file_name("../"), "My scheme.colours.txt");
    }

    #[test]
    fn a_file_that_is_no_text_is_refused_in_words() {
        let path = std::env::temp_dir().join(format!("banyan-studio-{}.txt", std::process::id()));
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(load(&path).unwrap_err(), "it is not a text file.");
        std::fs::write(&path, "[dark]\nwindow = #101010\n").unwrap();
        assert!(file::read(&load(&path).unwrap()).is_ok());
        std::fs::remove_file(&path).unwrap();
        assert!(load(&path).is_err());
    }
}
