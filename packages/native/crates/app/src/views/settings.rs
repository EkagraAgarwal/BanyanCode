//! The settings window: sections on the left, one page of choices on the right.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable, IndexPath, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, SharedString, Size, Subscription, Window, div, px, rems,
};

use crate::settings::{
    Appearance, ArchiveAfter, Backdrop, CustomScheme, Density, Settings, TreeColours, TreeNames, TreeSeason, TreeShape,
};
use crate::state::{AppState, Connection};
use crate::theme::{self, Palette, ROLES, SCHEMES};
use crate::views::find::SHORTCUTS;
use crate::views::palette::ACTIONS;
use crate::views::settings_connections::{ConnectionsView, Part as ConnectionsPart};
use crate::views::update::UpdatesGlobal;

const SYSTEM_FONT: &str = "System font";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Agents,
    Engine,
    Connections(ConnectionsPart),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Appearance,
    Window,
    Text,
    Motion,
    Behaviour,
    Agents,
    Engine,
    Connections,
    Shortcuts,
    Own,
    About,
}

impl Section {
    const ALL: [(Self, &'static str); 11] = [
        (Self::Appearance, "Appearance"),
        (Self::Window, "Window"),
        (Self::Text, "Text and shape"),
        (Self::Motion, "Tree and motion"),
        (Self::Behaviour, "Behaviour"),
        (Self::Agents, "Agents"),
        (Self::Engine, "Engine"),
        (Self::Connections, "Connections"),
        (Self::Shortcuts, "Shortcuts"),
        (Self::Own, "Make it yours"),
        (Self::About, "About"),
    ];
}

type FontSelect = Entity<SelectState<SearchableVec<SharedString>>>;

/// One editable role: its swatch with a picker, and its hex field.
struct Role {
    key: &'static str,
    label: &'static str,
    picker: Entity<ColorPickerState>,
    hex: Entity<InputState>,
}

/// Built on first use, so opening another section costs nothing.
struct Colors {
    roles: Vec<Role>,
    _subscriptions: Vec<Subscription>,
}

struct Fonts {
    ui: FontSelect,
    code: FontSelect,
    _subscriptions: Vec<Subscription>,
}

pub struct SettingsView {
    state: Entity<AppState>,
    section: Section,
    editing_colors: bool,
    colors: Option<Colors>,
    fonts: Option<Fonts>,
    connections: Option<Entity<ConnectionsView>>,
    name: Entity<InputState>,
    /// Said under the scheme buttons after saving, importing and so on.
    note: Option<SharedString>,
    confirm_delete: bool,
    translucency: Entity<SliderState>,
    font_size: Entity<SliderState>,
    code_font_size: Entity<SliderState>,
    radius: Entity<SliderState>,
    service: Option<SharedString>,
    agents: Option<Entity<crate::views::settings_agents::AgentsPage>>,
    engine: Option<Entity<crate::views::settings_engine::EnginePage>>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    open_section(state, None, window, cx);
}

/// Opens settings straight on one of the pages the command palette names.
pub fn open_page(state: Entity<AppState>, page: Page, window: &mut Window, cx: &mut App) {
    open_section(state, Some(page), window, cx);
}

fn open_section(state: Entity<AppState>, page: Option<Page>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    // The window root is the kit's Root around the Shell, not the Shell itself.
    let shell = match window.root::<gpui_kit::base::Root>().flatten() {
        Some(root) => root.read(cx).view().clone().downcast::<crate::shell::Shell>().ok(),
        None => window.root::<crate::shell::Shell>().flatten(),
    };
    let Some(shell) = shell else {
        return;
    };
    // Callers include the Shell's own button and shortcut, whose update is still
    // running here, so the panel opens once it finishes.
    window.defer(cx, move |window, cx| {
        shell.update(cx, |shell, cx| {
            shell.settings.update(cx, |panel, cx| panel.open(state, page, window, cx));
        });
    });
}

/// The floating settings panel the Shell owns. Opening it replaces any view already
/// showing; closing it hands focus back to the Shell, so shortcuts keep working.
pub struct Panel {
    view: Option<Entity<SettingsView>>,
    /// Panel top-left in logical px. Kept across opens, so it reopens where it was left.
    at: Option<Point<Pixels>>,
    /// Pointer offset from the panel origin while the header is being dragged.
    grab: Option<Point<Pixels>>,
    focus: FocusHandle,
    shell_focus: FocusHandle,
}

impl Panel {
    pub fn new(shell_focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self { view: None, at: None, grab: None, focus: cx.focus_handle(), shell_focus }
    }

    pub fn open(&mut self, state: Entity<AppState>, page: Option<Page>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| SettingsView::new(state, window, cx));
        if let Some(page) = page {
            view.update(cx, |view, cx| match page {
                Page::Agents => view.show(Section::Agents, window, cx),
                Page::Engine => view.show(Section::Engine, window, cx),
                Page::Connections(part) => {
                    view.show(Section::Connections, window, cx);
                    if let Some(connections) = &view.connections {
                        connections.update(cx, |connections, cx| connections.show_part(part, cx));
                    }
                }
            });
        }
        self.view = Some(view);
        self.grab = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view.is_none() {
            return;
        }
        self.view = None;
        self.grab = None;
        self.shell_focus.focus(window, cx);
        cx.notify();
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grab) = self.grab else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.grab = None;
            cx.notify();
            return;
        }
        let viewport = window.viewport_size();
        let width = (viewport.width - px(48.)).min(px(900.));
        let height = (viewport.height - px(150.)).clamp(px(300.), px(640.));
        self.at = Some(placed(Some(event.position - grab), viewport, width, height));
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.grab = None;
        cx.notify();
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view.clone() else {
            return div().into_any_element();
        };
        let p = Palette::of(cx);
        let viewport = window.viewport_size();
        let width = (viewport.width - px(48.)).min(px(900.));
        let height = (viewport.height - px(150.)).clamp(px(300.), px(640.));
        let at = placed(self.at, viewport, width, height);
        let grip = div()
            .id("settings-grip")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.grab = Some(event.position - at);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.drag(event, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Settings"));
        v_flex()
            .id("settings-panel")
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(width)
            .h(height)
            .occlude()
            .overflow_hidden()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line_strong)
            .bg(Palette::sheer(p.raised, cx))
            .text_color(p.text)
            .track_focus(&self.focus)
            .tab_index(0)
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.close(window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            // The grip carries these too, but a drag dispatched against the last
            // frame can leave the grip behind; the root only acts while grabbed.
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.drag(event, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .child(
                h_flex()
                    .h(px(38.))
                    .flex_none()
                    .px_3()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.line)
                    .child(grip)
                    .child(
                        Button::new("settings-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().p_4().child(view))
            .into_any_element()
    }
}

/// Where the panel sits: centred until it is dragged, then kept inside the window
/// with a 12px margin, so a resize cannot strand it outside.
fn placed(at: Option<Point<Pixels>>, viewport: Size<Pixels>, width: Pixels, height: Pixels) -> Point<Pixels> {
    let at = at.unwrap_or(Point {
        x: (viewport.width - width) / 2.,
        y: ((viewport.height - height - px(90.)) / 2.).max(px(12.)),
    });
    let max_x = (viewport.width - width - px(12.)).max(px(12.));
    let max_y = (viewport.height - height - px(12.)).max(px(12.));
    Point { x: at.x.max(px(12.)).min(max_x), y: at.y.max(px(12.)).min(max_y) }
}

impl SettingsView {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::get(cx).clone();
        let mut subscriptions = vec![cx.observe_global_in::<Settings>(window, |this, window, cx| {
            this.confirm_delete = false;
            this.sync(window, cx);
            cx.notify();
        })];
        let translucency =
            slider(0.0, 70.0, 1.0, settings.window.translucency * 100.0, cx, &mut subscriptions, |s, v| {
                s.window.translucency = v / 100.0
            });
        let font_size = slider(11.0, 20.0, 0.5, settings.font_size, cx, &mut subscriptions, |s, v| s.font_size = v);
        let code_font_size =
            slider(10.0, 20.0, 0.5, settings.code_font_size, cx, &mut subscriptions, |s, v| s.code_font_size = v);
        let radius = slider(0.0, 16.0, 1.0, settings.radius, cx, &mut subscriptions, |s, v| s.radius = v);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name for your scheme"));
        subscriptions.push(cx.subscribe(&name, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_scheme(cx);
            }
        }));
        let mut this = Self {
            state,
            section: Section::Appearance,
            editing_colors: false,
            colors: None,
            fonts: None,
            connections: None,
            name,
            note: None,
            confirm_delete: false,
            translucency,
            font_size,
            code_font_size,
            radius,
            service: None,
            agents: None,
            engine: None,
            _subscriptions: subscriptions,
        };
        if let Some(updates) = cx.try_global::<UpdatesGlobal>().map(|updates| updates.0.clone()) {
            this._subscriptions.push(cx.observe(&updates, |_, _, cx| cx.notify()));
        }
        this.ask_service(cx);
        this
    }

    fn ask_service(&mut self, cx: &mut Context<Self>) {
        let Some(api) = &self.state.read(cx).api else { return };
        let (url, request) = (api.endpoint().url.clone(), api.info());
        cx.spawn(async move |this, cx| {
            let version = request.await.map_or_else(|_| "unknown version".to_owned(), |info| info.version);
            this.update(cx, |this, cx| {
                this.service = Some(format!("{version} at {url}").into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.note = None;
        self.confirm_delete = false;
        if section == Section::Text && self.fonts.is_none() {
            self.fonts = Some(Self::make_fonts(window, cx));
        }
        if section == Section::Agents && self.agents.is_none() {
            let state = self.state.clone();
            self.agents = Some(cx.new(|cx| crate::views::settings_agents::AgentsPage::new(state, window, cx)));
        }
        if section == Section::Engine && self.engine.is_none() {
            let state = self.state.clone();
            self.engine = Some(cx.new(|cx| crate::views::settings_engine::EnginePage::new(state, window, cx)));
        }
        if section == Section::Connections && self.connections.is_none() {
            let state = self.state.clone();
            self.connections = Some(cx.new(|cx| ConnectionsView::new(state, ConnectionsPart::Providers, window, cx)));
        }
        cx.notify();
    }

    fn make_fonts(window: &mut Window, cx: &mut Context<Self>) -> Fonts {
        let mut names: Vec<SharedString> = vec![SYSTEM_FONT.into()];
        names.extend(
            cx.text_system().all_font_names().into_iter().filter(|name| !name.starts_with('.')).map(SharedString::from),
        );
        let settings = Settings::get(cx).clone();
        let mut make = |chosen: &str, cx: &mut Context<Self>| {
            let at = names.iter().position(|name| name.as_ref() == chosen).unwrap_or(0);
            let items = SearchableVec::new(names.clone());
            cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(at)), window, cx).searchable(true))
        };
        let (ui, code) = (make(&settings.font, cx), make(&settings.code_font, cx));
        let chosen = |value: &Option<SharedString>| {
            value.as_ref().filter(|name| name.as_ref() != SYSTEM_FONT).map(ToString::to_string).unwrap_or_default()
        };
        let subscriptions = vec![
            cx.subscribe(&ui, move |_, _, SelectEvent::Confirm(value), cx| {
                Settings::change(cx, |s| s.font = chosen(value));
            }),
            cx.subscribe(&code, move |_, _, SelectEvent::Confirm(value), cx| {
                Settings::change(cx, |s| s.code_font = chosen(value));
            }),
        ];
        Fonts { ui, code, _subscriptions: subscriptions }
    }

    fn make_colors(window: &mut Window, cx: &mut Context<Self>) -> Colors {
        let palette = Palette::of(cx);
        let mut subscriptions = Vec::new();
        let roles = ROLES
            .iter()
            .map(|&(key, label)| {
                let color = palette.get(key).unwrap_or(palette.text);
                let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(color));
                let hex = cx.new(|cx| InputState::new(window, cx).default_value(theme::to_hex(color)));
                subscriptions.push(cx.subscribe_in(&picker, window, move |_, _, event, _, cx| {
                    let ColorPickerEvent::Change(Some(color)) = event else { return };
                    paint(key, *color, cx);
                }));
                subscriptions.push(cx.subscribe_in(&hex, window, move |_, input, event: &InputEvent, _, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let Some(color) = theme::parse_hex(input.read(cx).value().as_ref()) else { return };
                    paint(key, color, cx);
                }));
                Role { key, label, picker, hex }
            })
            .collect();
        Colors { roles, _subscriptions: subscriptions }
    }

    /// Brings the pickers and fields up to date after a change made elsewhere.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The theme is installed by another observer of the same change, maybe after this one.
        cx.defer_in(window, |this, window, cx| {
            let Some(colors) = &this.colors else { return };
            let palette = Palette::of(cx);
            for role in &colors.roles {
                let Some(color) = palette.get(role.key) else { continue };
                let hex = theme::to_hex(color);
                if role.picker.read(cx).value().map(theme::to_hex).as_ref() != Some(&hex) {
                    role.picker.update(cx, |picker, cx| picker.set_value(color, window, cx));
                }
                // Rewriting a field that already means this colour would move the typing cursor.
                let typed = theme::parse_hex(role.hex.read(cx).value().as_ref()).map(theme::to_hex);
                if typed.as_ref() != Some(&hex) {
                    role.hex.update(cx, |input, cx| input.set_value(hex, window, cx));
                }
            }
            cx.notify();
        });
    }

    fn own_scheme(cx: &App) -> Option<&CustomScheme> {
        let settings = Settings::get(cx);
        settings.custom_schemes.iter().find(|own| own.id() == settings.scheme)
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        cx.notify();
    }

    /// The typed name, when it can be used for a new scheme.
    fn new_name(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.say("Type a name first.", cx);
            return None;
        }
        if Settings::get(cx).custom_schemes.iter().any(|own| own.name == name) {
            self.say("You already have a scheme with that name.", cx);
            return None;
        }
        Some(name)
    }

    fn save_scheme(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.new_name(cx) else { return };
        let own = theme::snapshot(Settings::get(cx), &name);
        Settings::change(cx, |s| {
            s.scheme = own.id();
            s.custom_schemes.push(own);
            s.dark_colors.clear();
            s.light_colors.clear();
        });
        self.say(format!("Saved \"{name}\"."), cx);
    }

    fn rename_scheme(&mut self, cx: &mut Context<Self>) {
        let Some(old) = Self::own_scheme(cx).map(|own| own.name.clone()) else { return };
        let Some(name) = self.new_name(cx) else { return };
        Settings::change(cx, |s| {
            let Some(own) = s.custom_schemes.iter_mut().find(|own| own.name == old) else { return };
            own.name = name.clone();
            s.scheme = own.id();
        });
        self.say(format!("Renamed to \"{name}\"."), cx);
    }

    fn delete_scheme(&mut self, cx: &mut Context<Self>) {
        let Some(id) = Self::own_scheme(cx).map(CustomScheme::id) else { return };
        if !self.confirm_delete {
            self.confirm_delete = true;
            return cx.notify();
        }
        self.confirm_delete = false;
        Settings::change(cx, |s| {
            s.custom_schemes.retain(|own| own.id() != id);
            s.scheme = Settings::default().scheme;
        });
        self.say("Scheme deleted.", cx);
    }

    fn export_scheme(&mut self, cx: &mut Context<Self>) {
        let name = Self::own_scheme(cx).map_or_else(|| "My scheme".to_owned(), |own| own.name.clone());
        let own = theme::snapshot(Settings::get(cx), &name);
        cx.write_to_clipboard(ClipboardItem::new_string(serde_json::to_string_pretty(&own).unwrap_or_default()));
        self.say("Copied the current colours to the clipboard.", cx);
    }

    fn import_scheme(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        let own = match import(&text, &Settings::get(cx).custom_schemes) {
            Ok(own) => own,
            Err(reason) => return self.say(reason, cx),
        };
        let name = own.name.clone();
        Settings::change(cx, |s| {
            s.scheme = own.id();
            s.custom_schemes.push(own);
            s.dark_colors.clear();
            s.light_colors.clear();
        });
        self.say(format!("Imported \"{name}\"."), cx);
    }

    fn appearance(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let settings = Settings::get(cx).clone();
        let modes = [(Appearance::System, "System"), (Appearance::Light, "Light"), (Appearance::Dark, "Dark")];
        let schemes: Vec<(String, SharedString)> = SCHEMES
            .iter()
            .map(|scheme| (scheme.id.to_owned(), scheme.name.into()))
            .chain(settings.custom_schemes.iter().map(|own| (own.id(), own.name.clone().into())))
            .collect();
        let cards = schemes.into_iter().map(|(id, name)| {
            let preview = theme::scheme_palette(&settings, &id, p.dark);
            let active = id == settings.scheme;
            card(SharedString::from(format!("scheme-{id}")), name, preview, active, p)
                .on_click(move |_, _, cx| Settings::change(cx, |s| s.scheme = id.clone()))
        });
        let edits = settings.overrides(p.dark).len();
        let ratio = theme::contrast(p.text, p.bg);
        let own = Self::own_scheme(cx).is_some();
        let mode = if p.dark { "dark" } else { "light" };
        if self.editing_colors && self.colors.is_none() {
            self.colors = Some(Self::make_colors(window, cx));
        }
        page()
            .child(heading("Mode", p))
            .child(h_flex().gap_1().children(modes.map(|(value, label)| {
                choice(label, label, settings.appearance == value)
                    .on_click(move |_, _, cx| Settings::change(cx, |s| s.appearance = value))
            })))
            .child(heading("Colour scheme", p))
            .child(h_flex().flex_wrap().gap_2().children(cards))
            .when(edits > 0, |page| {
                let count = if edits == 1 { "1 colour".to_owned() } else { format!("{edits} colours") };
                page.child(hint(format!("Edited in {mode} mode: {count}. Edits stay on top of any scheme."), p))
            })
            .when(ratio < 4.5, |page| {
                page.child(div().text_sm().text_color(p.amber).child(format!(
                    "Text is hard to read on this window colour. Contrast is {ratio:.1}:1, aim for 4.5:1."
                )))
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("edit-colours")
                            .small()
                            .label(if self.editing_colors { "Hide colours" } else { "Edit colours" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing_colors = !this.editing_colors;
                                cx.notify();
                            })),
                    )
                    .child(Button::new("reset-colours").small().label("Reset all").disabled(edits == 0).on_click(
                        move |_, _, cx| {
                            let dark = p.dark;
                            Settings::change(cx, |s| colors_of(s, dark).clear());
                        },
                    )),
            )
            .children(self.colors.as_ref().filter(|_| self.editing_colors).map(|colors| {
                let rows = colors.roles.iter().map(|role| {
                    let edited = settings.overrides(p.dark).contains_key(role.key);
                    let key = role.key;
                    h_flex()
                        .gap_2()
                        .h(px(34.))
                        .child(
                            div()
                                .rounded(p.corners.normal)
                                .border_1()
                                .border_color(p.line_strong)
                                .child(ColorPicker::new(&role.picker).small()),
                        )
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(role.label))
                        .child(div().w(px(100.)).flex_none().child(Input::new(&role.hex).small()))
                        .child(
                            div().w(px(56.)).flex_none().child(
                                Button::new(SharedString::from(format!("reset-{key}")))
                                    .ghost()
                                    .xsmall()
                                    .label("Reset")
                                    .disabled(!edited)
                                    .on_click(move |_, _, cx| {
                                        let dark = p.dark;
                                        Settings::change(cx, |s| {
                                            colors_of(s, dark).remove(key);
                                        });
                                    }),
                            ),
                        )
                });
                v_flex()
                    .child(hint(format!("Editing the {mode} colours. Switch the mode above to edit the other."), p))
                    .children(rows)
            }))
            .child(heading("Your schemes", p))
            .child(hint("Save the colours you see now, in both modes, under a name.", p))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(div().w(px(220.)).child(Input::new(&self.name).small()))
                    .child(
                        Button::new("save-scheme")
                            .small()
                            .label("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_scheme(cx))),
                    )
                    .when(own, |row| {
                        row.child(
                            Button::new("rename-scheme")
                                .small()
                                .label("Rename")
                                .on_click(cx.listener(|this, _, _, cx| this.rename_scheme(cx))),
                        )
                        .child(
                            Button::new("delete-scheme")
                                .small()
                                .label(if self.confirm_delete { "Really delete?" } else { "Delete" })
                                .on_click(cx.listener(|this, _, _, cx| this.delete_scheme(cx))),
                        )
                    })
                    .child(
                        Button::new("export-scheme")
                            .small()
                            .label("Export")
                            .tooltip("Copy these colours as text")
                            .on_click(cx.listener(|this, _, _, cx| this.export_scheme(cx))),
                    )
                    .child(
                        Button::new("import-scheme")
                            .small()
                            .label("Import")
                            .tooltip("Read a scheme from the clipboard")
                            .on_click(cx.listener(|this, _, _, cx| this.import_scheme(cx))),
                    ),
            )
            .children(self.note.clone().map(|note| hint(note, p)))
    }

    fn window_page(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let style = Settings::get(cx).window;
        let off = style.backdrop == Backdrop::Off;
        let needs = match style.backdrop {
            Backdrop::Off => "A solid window. Works everywhere.",
            Backdrop::Clear => "Shows the desktop sharply. Needs transparency effects turned on in the system.",
            Backdrop::Blur => {
                "Blurs what is behind. Needs Windows 10 or later, macOS, or a Linux compositor with blur."
            }
            Backdrop::Mica => "Tints with the wallpaper. Needs Windows 11.",
            Backdrop::MicaAlt => "A stronger Mica tint. Needs Windows 11.",
        };
        let area = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Settings, bool)| {
            h_flex()
                .gap_2()
                .items_center()
                .child(theme::toggle(id, label, on, off, p, move |on, _, cx| {
                    Settings::change(cx, |s| set(s, on));
                }))
                .child(div().when(off, |line| line.opacity(0.45)).child(label))
        };
        page()
            .child(heading("Backdrop", p))
            .child(h_flex().gap_1().flex_wrap().children(Backdrop::ALL.map(|(value, label)| {
                choice(label, label, style.backdrop == value)
                    .on_click(move |_, _, cx| Settings::change(cx, |s| s.window.backdrop = value))
            })))
            .child(hint(needs, p))
            .child(heading("Translucency", p))
            .child(range(&self.translucency, format!("{:.0}%", style.translucency * 100.0), off, p))
            .child(heading("See-through areas", p))
            .child(area("see-stage", "Stage", style.see_stage, |s, on| s.window.see_stage = on))
            .child(area("see-chat", "Chat", style.see_chat, |s, on| s.window.see_chat = on))
            .child(area("see-sidebars", "Sidebar", style.see_sidebars, |s, on| s.window.see_sidebars = on))
    }

    fn text_page(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let settings = Settings::get(cx).clone();
        let fonts = self.fonts.as_ref().map(|fonts| {
            v_flex()
                .gap_2()
                .child(labelled("Interface", div().w(px(280.)).child(Select::new(&fonts.ui).small())))
                .child(labelled("Code", div().w(px(280.)).child(Select::new(&fonts.code).small())))
        });
        let densities = [(Density::Comfortable, "Comfortable"), (Density::Compact, "Compact")];
        page()
            .child(heading("Interface text size", p))
            .child(range(&self.font_size, format!("{} px", settings.font_size), false, p))
            .child(heading("Code text size", p))
            .child(range(&self.code_font_size, format!("{} px", settings.code_font_size), false, p))
            .child(heading("Fonts", p))
            .children(fonts)
            .child(heading("Corner roundness", p))
            .child(range(&self.radius, format!("{:.0} px", settings.radius), false, p))
            .child(heading("Density", p))
            .child(h_flex().gap_1().children(densities.map(|(value, label)| {
                choice(label, label, settings.density == value)
                    .on_click(move |_, _, cx| Settings::change(cx, |s| s.density = value))
            })))
            .child(hint("Compact fits more rows in lists.", p))
    }

    fn motion_page(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let effects = Settings::get(cx).effects;
        page()
            .child(toggle(
                "motion",
                "Motion",
                "Growing cubes, water that changes colour and smooth camera moves.",
                effects.motion,
                p,
                |s, on| s.effects.motion = on,
            ))
            .child(toggle(
                "three-d",
                "3D camera",
                "Drag to turn the tree. Drag with the right button to turn the code map.",
                effects.three_d,
                p,
                |s, on| s.effects.three_d = on,
            ))
            .child(toggle(
                "turning",
                "Turn the tree slowly",
                "It turns while agents work. The names turn with it.",
                effects.turning,
                p,
                |s, on| s.effects.turning = on,
            ))
            .child(toggle(
                "water-follows",
                "Water follows the work",
                "The water changes faster the more subagents are working.",
                effects.water_follows,
                p,
                |s, on| s.effects.water_follows = on,
            ))
            .child(toggle(
                "day-night",
                "Day and night",
                "The tree colours follow the time of day. The rest of the window stays the same.",
                effects.day_night,
                p,
                |s, on| s.effects.day_night = on,
            ))
            .child(toggle(
                "animals",
                "Animals",
                "Small animals sit on the islands. They stay still when motion is off.",
                effects.animals,
                p,
                |s, on| s.effects.animals = on,
            ))
            .child(choice_row(
                "tree-shapes",
                "Tree shape",
                "Banyan is wide with hanging roots. Layered stacks its leaves in tiers.",
                &["Banyan", "Layered"],
                &["banyan", "layered"],
                match effects.tree_shape {
                    TreeShape::Banyan => 0,
                    TreeShape::Layered => 1,
                },
                p,
                cx,
                |s, ix| s.effects.tree_shape = if ix == 0 { TreeShape::Banyan } else { TreeShape::Layered },
            ))
            .child(choice_row(
                "tree-colours-row",
                "Tree colours",
                "How the tree, its islands and the water are coloured.",
                &[
                    "Deep forest",
                    "Dark grass, light leaves",
                    "Light grass, dark leaves",
                    "Dark grass, warm leaves",
                    "Moss grass, deep leaves",
                    "Follow the colour scheme",
                ],
                &["deep-forest", "dark-grass", "light-grass", "golden", "moss", "scheme"],
                match effects.tree_colours {
                    TreeColours::DeepForest => 0,
                    TreeColours::DarkGrass => 1,
                    TreeColours::LightGrass => 2,
                    TreeColours::Golden => 3,
                    TreeColours::Moss => 4,
                    TreeColours::Scheme => 5,
                },
                p,
                cx,
                |s, ix| {
                    s.effects.tree_colours = match ix {
                        1 => TreeColours::DarkGrass,
                        2 => TreeColours::LightGrass,
                        3 => TreeColours::Golden,
                        4 => TreeColours::Moss,
                        5 => TreeColours::Scheme,
                        _ => TreeColours::DeepForest,
                    }
                },
            ))
            .child(choice_row(
                "tree-season-row",
                "Season",
                "A seasonal palette for the leaves and grass. Follow the date uses the northern calendar by month.",
                &["Off", "Follow the date", "Spring", "Summer", "Autumn", "Winter"],
                &["off", "date", "spring", "summer", "autumn", "winter"],
                match effects.tree_season {
                    TreeSeason::Off => 0,
                    TreeSeason::Date => 1,
                    TreeSeason::Spring => 2,
                    TreeSeason::Summer => 3,
                    TreeSeason::Autumn => 4,
                    TreeSeason::Winter => 5,
                },
                p,
                cx,
                |s, ix| {
                    s.effects.tree_season = match ix {
                        1 => TreeSeason::Date,
                        2 => TreeSeason::Spring,
                        3 => TreeSeason::Summer,
                        4 => TreeSeason::Autumn,
                        5 => TreeSeason::Winter,
                        _ => TreeSeason::Off,
                    }
                },
            ))
            .child(choice_row(
                "tree-names-row",
                "Island names",
                "Where the names of the islands show.",
                &["Under the island", "When you click", "Never"],
                &["under", "click", "never"],
                match effects.tree_names {
                    TreeNames::Under => 0,
                    TreeNames::Click => 1,
                    TreeNames::Never => 2,
                },
                p,
                cx,
                |s, ix| {
                    s.effects.tree_names = match ix {
                        1 => TreeNames::Click,
                        2 => TreeNames::Never,
                        _ => TreeNames::Under,
                    }
                },
            ))
    }

    fn behaviour_page(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let settings = Settings::get(cx);
        page()
            .child(toggle(
                "reasoning",
                "Open reasoning by default",
                "Show the model's thinking unfolded in the chat.",
                settings.expand_reasoning,
                p,
                |s, on| s.expand_reasoning = on,
            ))
            .child(toggle(
                "chat-strip",
                "Chat overview strip",
                "The whole chat beside the messages, one mark for each. Off shows a plain scroll bar.",
                settings.chat_strip,
                p,
                |s, on| s.chat_strip = on,
            ))
            .child(toggle(
                "notifications",
                "Notifications",
                "Tell me through the system when an agent finishes or needs me and the window is not in front.",
                settings.notifications,
                p,
                |s, on| s.notifications = on,
            ))
            .child(toggle(
                "auto-update",
                "Update by itself",
                "Install new versions while you work, then ask for a restart. For the app from the Windows setup.",
                settings.auto_update,
                p,
                |s, on| s.auto_update = on,
            ))
            .child(toggle(
                "timeline",
                "Show timeline",
                "The time machine under the stage.",
                settings.show_timeline,
                p,
                |s, on| s.show_timeline = on,
            ))
            .child(toggle(
                "sessions",
                "Show sessions list",
                "The list on the left.",
                settings.show_sessions,
                p,
                |s, on| s.show_sessions = on,
            ))
            .child(heading("Archive sessions after", p))
            .child(h_flex().gap_1().children(ArchiveAfter::ALL.iter().map(|(value, label)| {
                choice(label, label, settings.archive_after == *value)
                    .on_click(move |_, _, cx| Settings::change(cx, |s| s.archive_after = *value))
            })))
            .child(hint(
                "Sessions unused for longer than this show in the Archive group. Nothing is archived on the service.",
                p,
            ))
    }

    fn shortcuts_page(&self, p: Palette, window: &Window) -> Div {
        let line = |label: &'static str, make: fn() -> Box<dyn gpui_kit::Action>| {
            let action = make();
            h_flex()
                .justify_between()
                .h(px(32.))
                .border_b_1()
                .border_color(p.line)
                .child(div().text_sm().child(label))
                .children(Kbd::global_binding_for_action(action.as_ref(), window))
        };
        page()
            .children(ACTIONS.iter().map(|entry| line(entry.label, entry.action)))
            .children(SHORTCUTS.iter().map(|shortcut| line(shortcut.label, shortcut.action)))
    }

    fn about_page(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let service = match (&self.state.read(cx).connection, &self.service) {
            (Connection::Demo, _) => "Demo, no service".into(),
            (_, Some(service)) => service.clone(),
            (Connection::Live, None) => "Asking the service".into(),
            _ => "Not connected".into(),
        };
        let path = crate::settings::path();
        page()
            .child(labelled("App version", div().text_sm().child(env!("CARGO_PKG_VERSION"))))
            .child(labelled("Service", div().text_sm().min_w_0().child(service)))
            .children(cx.try_global::<UpdatesGlobal>().map(|updates| updates.0.clone()).map(|updates| {
                updates.update(cx, |updates, cx| {
                    labelled(
                        "Updates",
                        h_flex()
                            .gap_3()
                            .min_w_0()
                            .child(div().text_sm().min_w_0().child(updates.summary()))
                            .children(updates.button("about-update", cx))
                            .when(updates.try_again(), |row| {
                                row.child(
                                    Button::new("about-update-again")
                                        .small()
                                        .label("Try again")
                                        .on_click(cx.listener(|updates, _, _, cx| updates.retry(cx))),
                                )
                            }),
                    )
                })
            }))
            .child(heading("Settings file", p))
            .child(hint(path.as_ref().map_or_else(|| "No settings folder.".to_owned(), |p| p.display().to_string()), p))
            .children(path.map(|path| {
                h_flex().child(Button::new("reveal-settings").small().label("Show in folder").on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&path);
                    },
                ))
            }))
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let nav = Section::ALL.map(|(section, label)| {
            let button = Button::new(label)
                .small()
                .w_full()
                .accessibility_label(label)
                .selected(self.section == section)
                // A label of its own would be centred.
                .child(div().w_full().child(label))
                .on_click(cx.listener(move |this, _, window, cx| this.show(section, window, cx)));
            if self.section == section { button } else { button.ghost() }
        });
        let body: AnyElement = match self.section {
            Section::Appearance => self.appearance(p, window, cx).into_any_element(),
            Section::Window => self.window_page(p, cx).into_any_element(),
            Section::Text => self.text_page(p, cx).into_any_element(),
            Section::Motion => self.motion_page(p, cx).into_any_element(),
            Section::Behaviour => self.behaviour_page(p, cx).into_any_element(),
            Section::Agents => self
                .agents
                .as_ref()
                .map(|page| page.clone().into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            Section::Engine => self
                .engine
                .as_ref()
                .map(|page| page.clone().into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            Section::Connections => {
                self.connections.clone().map(|view| view.into_any_element()).unwrap_or_else(|| div().into_any_element())
            }
            Section::Shortcuts => self.shortcuts_page(p, window).into_any_element(),
            Section::Own => crate::own::hub::page(&self.state, p, cx).into_any_element(),
            Section::About => self.about_page(p, cx).into_any_element(),
        };
        h_flex()
            .size_full()
            .items_stretch()
            .gap_4()
            .child(v_flex().w(rems(10.7)).flex_none().gap_1().pr_3().border_r_1().border_color(p.line).children(nav))
            .child(
                div()
                    .id(("settings-body", self.section as usize))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

/// The user's edits for one mode.
fn colors_of(settings: &mut Settings, dark: bool) -> &mut std::collections::BTreeMap<String, String> {
    if dark { &mut settings.dark_colors } else { &mut settings.light_colors }
}

/// Stores one edited colour. Choosing the scheme's own colour removes the edit.
fn paint(role: &'static str, color: Hsla, cx: &mut App) {
    let dark = Palette::of(cx).dark;
    let settings = Settings::get(cx);
    let base = theme::scheme_palette(settings, &settings.scheme, dark).get(role).map(theme::to_hex);
    let hex = theme::to_hex(color);
    Settings::change(cx, |s| {
        if base.as_ref() == Some(&hex) {
            colors_of(s, dark).remove(role);
            return;
        }
        colors_of(s, dark).insert(role.to_owned(), hex);
    });
}

/// Reads a shared scheme, keeping only roles and colours this version knows.
fn import(text: &str, existing: &[CustomScheme]) -> Result<CustomScheme, &'static str> {
    let mut own: CustomScheme =
        serde_json::from_str(text).map_err(|_| "The clipboard does not hold a colour scheme.")?;
    for colors in [&mut own.dark, &mut own.light] {
        colors.retain(|role, hex| ROLES.iter().any(|(known, _)| known == role) && theme::parse_hex(hex).is_some());
    }
    if own.dark.is_empty() && own.light.is_empty() {
        return Err("That scheme has no colours this app can read.");
    }
    let wanted = if own.name.trim().is_empty() { "Imported".to_owned() } else { own.name.trim().to_owned() };
    let taken = |name: &str| existing.iter().any(|other| other.name == name);
    own.name = std::iter::once(wanted.clone())
        .chain((2..).map(|n| format!("{wanted} {n}")))
        .find(|name| !taken(name))
        .unwrap_or(wanted);
    Ok(own)
}

fn slider(
    min: f32,
    max: f32,
    step: f32,
    value: f32,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
    set: fn(&mut Settings, f32),
) -> Entity<SliderState> {
    let state = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(value));
    subscriptions.push(cx.subscribe(&state, move |_, _, event: &SliderEvent, cx| {
        let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
        let value = value.start();
        Settings::change(cx, |s| set(s, value));
    }));
    state
}

fn page() -> Div {
    v_flex().gap_2().pr_3().pb_4()
}

fn heading(text: &'static str, p: Palette) -> Div {
    div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(text)
}

fn hint(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}

fn choice(id: &'static str, label: &'static str, active: bool) -> Button {
    let button = Button::new(id).small().label(label).selected(active);
    if active { button } else { button.ghost() }
}

fn labelled(label: &'static str, value: impl IntoElement) -> Div {
    h_flex().gap_3().child(div().w(px(90.)).flex_none().text_sm().child(label)).child(value)
}

fn range(state: &Entity<SliderState>, value: String, disabled: bool, p: Palette) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(280.)).child(Slider::new(state).disabled(disabled)))
        .child(div().text_sm().text_color(if disabled { p.faint } else { p.muted }).child(value))
}

fn toggle(
    id: &'static str,
    label: &'static str,
    line: &'static str,
    on: bool,
    p: Palette,
    set: fn(&mut Settings, bool),
) -> Div {
    h_flex()
        .gap_3()
        .py_1()
        .child(theme::toggle(id, label, on, false, p, move |on, _, cx| {
            Settings::change(cx, |s| set(s, on));
        }))
        .child(v_flex().flex_1().min_w_0().child(div().text_sm().child(label)).child(hint(line, p)))
}

/// A row of choice buttons under a label, for the tree settings.
#[allow(clippy::too_many_arguments)]
fn choice_row(
    id: &'static str,
    label: &'static str,
    line: &'static str,
    labels: &'static [&'static str],
    ids: &'static [&'static str],
    selected: usize,
    p: Palette,
    cx: &mut Context<SettingsView>,
    set: fn(&mut Settings, usize),
) -> impl IntoElement + use<> {
    let mut row = h_flex().gap_2().flex_wrap();
    for (ix, name) in labels.iter().enumerate() {
        let button = choice(ids[ix], name, ix == selected).on_click(cx.listener(move |_, _, _, cx| {
            Settings::change(cx, |s| set(s, ix));
        }));
        row = row.child(button);
    }
    v_flex().id(id).gap_1().py_1().child(div().text_sm().child(label)).child(hint(line, p)).child(row)
}

/// A scheme drawn in its own colours: a tiny window with text and a few marks.
fn card(id: SharedString, name: SharedString, colors: Palette, active: bool, p: Palette) -> gpui_kit::Stateful<Div> {
    let bar = |color: Hsla, width: f32| div().h(px(4.)).w(px(width)).rounded(p.corners.small).bg(color);
    v_flex()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(name.clone())
        .w(px(118.))
        .p_1()
        .gap_1()
        .rounded(p.corners.large)
        .border_1()
        .border_color(if active { p.lime } else { p.line })
        .cursor_pointer()
        .when(!active, |card| card.hover(|card| card.border_color(p.line_strong)))
        .aria_selected(active)
        .tab_index(0)
        .focus_visible(|card| card.border_color(p.lime))
        .child(
            v_flex()
                .h(px(58.))
                .p_2()
                .gap(px(5.))
                .rounded(p.corners.normal)
                .bg(colors.bg)
                .border_1()
                .border_color(colors.line_strong)
                .child(bar(colors.text, 60.))
                .child(bar(colors.muted, 82.))
                .child(
                    h_flex().gap(px(4.)).children(
                        [colors.accent, colors.leaf, colors.lime, colors.sky, colors.violet, colors.coral]
                            .map(|color| div().size(px(8.)).rounded_full().bg(color)),
                    ),
                ),
        )
        .child(div().px_1().text_xs().truncate().child(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_cleans_the_colours_and_renames_a_clash() {
        let existing = [CustomScheme { name: "Mine".into(), ..Default::default() }];
        let text = r##"{"name":"Mine","dark":{"bg":"#000000","text":"nope","spare":"#ffffff"}}"##;
        let own = import(text, &existing).unwrap();
        assert_eq!(own.name, "Mine 2");
        assert_eq!(own.dark.keys().collect::<Vec<_>>(), ["bg"]);
        assert!(import("hello", &[]).is_err());
        assert!(import("{}", &[]).is_err());
    }
}
