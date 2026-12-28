//! Dresses the tree: its species, season, ground and proportions, for every project or just one.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use banyan_scene::camera::Camera;
use banyan_scene::math::{Rng, V2, v2, v3};
use banyan_scene::tree::{
    self, Detail, Facet, Ground, Growth, LeafInput, LimbInput, Look, Role, Season, Species, Tree, Voxels,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, Entity, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, SharedString, Subscription, Task, Window, canvas, div, px,
};
use serde::{Deserialize, Deserializer, Serialize};

use crate::own::{self, Command, Feature};
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, now};
use crate::theme::Palette;

const KEY: &str = "tree_look";

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Tree look",
    line: "Choose the tree's species, season, ground and shape. Every agent and tool call stays where you can see it.",
    commands: &[
        Command { id: "tree_look.open", label: "Change how the tree looks", run: open },
        Command { id: "tree_look.surprise", label: "Surprise me with a tree", run: |state, _, cx| surprise(state, cx) },
    ],
    open: Some(open),
    ..Feature::EMPTY
};

const SPECIES: [(Species, &str); 9] = [
    (Species::Banyan, "Banyan"),
    (Species::Pine, "Pine"),
    (Species::Birch, "Birch"),
    (Species::Maple, "Maple"),
    (Species::Willow, "Willow"),
    (Species::Cherry, "Cherry"),
    (Species::Acacia, "Acacia"),
    (Species::Palm, "Palm"),
    (Species::Bonsai, "Bonsai"),
];

const SEASONS: [(Season, &str); 4] = [
    (Season::Spring, "Spring"),
    (Season::Summer, "Summer"),
    (Season::Autumn, "Autumn"),
    (Season::Winter, "Winter"),
];

const GROUNDS: [(Ground, &str); 6] = [
    (Ground::Grass, "Grass"),
    (Ground::Sand, "Sand"),
    (Ground::Stone, "Stone"),
    (Ground::Water, "Shore"),
    (Ground::Floating, "Floating"),
    (Ground::Plate, "Plate"),
];

const DETAILS: [(Detail, &str); 5] = [
    (Detail::Rocks, "Rocks"),
    (Detail::Tufts, "Tufts"),
    (Detail::Flowers, "Flowers"),
    (Detail::Mushrooms, "Mushrooms"),
    (Detail::FallenLeaves, "Fallen leaves"),
];

fn find<T: Copy>(list: &[(T, &'static str)], name: Option<&String>) -> Option<T> {
    list.iter().find(|(_, known)| Some(*known) == name.map(String::as_str)).map(|(value, _)| *value)
}

fn name_of<T: Copy + PartialEq>(list: &[(T, &'static str)], value: T) -> &'static str {
    list.iter().find(|(known, _)| *known == value).map_or("", |(_, name)| name)
}

/// A look as the settings file keeps it. Every part is a name or a number that may be missing or unknown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    #[serde(deserialize_with = "lenient")]
    species: Option<String>,
    /// Nothing means the calendar decides.
    #[serde(deserialize_with = "lenient")]
    season: Option<String>,
    #[serde(deserialize_with = "lenient")]
    southern: bool,
    #[serde(deserialize_with = "lenient")]
    ground: Option<String>,
    #[serde(deserialize_with = "lenient")]
    density: Option<f32>,
    #[serde(deserialize_with = "lenient")]
    crown: Option<f32>,
    #[serde(deserialize_with = "lenient")]
    trunk: Option<f32>,
    #[serde(deserialize_with = "lenient")]
    details: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    #[serde(deserialize_with = "lenient")]
    look: Saved,
    /// Folders with a look of their own.
    #[serde(deserialize_with = "lenient")]
    projects: BTreeMap<String, Saved>,
}

/// A damaged value costs only itself, not the whole look.
fn lenient<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

impl Saved {
    fn look(&self, month: u32) -> Look {
        let look = Look {
            species: find(&SPECIES, self.species.as_ref()).unwrap_or_default(),
            season: find(&SEASONS, self.season.as_ref()).unwrap_or_else(|| Season::of_month(month, self.southern)),
            ground: find(&GROUNDS, self.ground.as_ref()).unwrap_or_default(),
            density: self.density.unwrap_or(1.0),
            crown: self.crown.unwrap_or(1.0),
            trunk: self.trunk.unwrap_or(1.0),
            ..Look::default()
        };
        let details = self.details.iter().filter_map(|name| find(&DETAILS, Some(name)));
        details.fold(look, Look::with).checked()
    }

    /// The tree as it looks without this feature.
    fn plain() -> Self {
        Self { season: Some("Summer".into()), ..Self::default() }
    }

    /// Another look for every `seed`, never of the same species twice in a row.
    fn random(&self, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let mut pick = |count: usize| (rng.next_u64() % count as u64) as usize;
        let species = loop {
            let species = SPECIES[pick(SPECIES.len())].1;
            if self.species.as_deref().unwrap_or(SPECIES[0].1) != species {
                break species;
            }
        };
        Self {
            species: Some(species.into()),
            season: Some(SEASONS[pick(SEASONS.len())].1.into()),
            southern: self.southern,
            ground: Some(GROUNDS[pick(GROUNDS.len())].1.into()),
            density: Some(0.6 + pick(9) as f32 * 0.05),
            crown: Some(0.85 + pick(8) as f32 * 0.05),
            trunk: Some(0.8 + pick(10) as f32 * 0.1),
            details: DETAILS.iter().filter(|_| pick(2) == 0).map(|(_, name)| (*name).to_owned()).collect(),
        }
    }
}

impl Options {
    fn of(settings: &Settings) -> Self {
        own::options(settings, KEY)
    }

    fn for_project(&self, project: &str) -> &Saved {
        self.projects.get(project).unwrap_or(&self.look)
    }

    fn for_project_mut(&mut self, project: &str) -> &mut Saved {
        self.projects.get_mut(project).unwrap_or(&mut self.look)
    }
}

/// The month of a moment in UTC, from 1 to 12.
fn month_of(millis: f64) -> u32 {
    let days = (millis / 86_400_000.0).floor() as i64;
    // Counting from the first of March puts the leap day at the end of the year.
    let of_era = (days + 719_468).rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    (if month < 10 { month + 3 } else { month - 9 }) as u32
}

/// How the open project's tree is dressed now.
pub fn current(state: &AppState, cx: &App) -> Look {
    let settings = Settings::get(cx);
    if !own::is_on(settings, KEY) {
        return Look::default();
    }
    Options::of(settings).for_project(&state.directory).look(month_of(now()))
}

fn change(project: &str, cx: &mut App, edit: impl FnOnce(&mut Saved)) {
    Settings::change(cx, |settings| {
        let mut options = Options::of(settings);
        edit(options.for_project_mut(project));
        own::set_options(settings, KEY, &options);
    });
}

fn surprise(state: &Entity<AppState>, cx: &mut App) {
    let project = state.read(cx).directory.clone();
    change(&project, cx, |saved| *saved = saved.random(now().to_bits()));
}

/// An invented session, so a look can be judged without one open.
fn sample(look: Look, agents: usize, calls: usize) -> Tree {
    const ROLES: [Role; 8] =
        [Role::Read, Role::Search, Role::Edit, Role::Read, Role::Shell, Role::Edit, Role::Verify, Role::Web];
    let limbs: Vec<_> = (0..=agents)
        .map(|ix| LimbInput {
            id: format!("sample-{ix}"),
            parent: (ix > 0).then_some(0),
            born: -60.0,
            ended: (ix == 2).then_some(-30.0),
            state: if ix == 2 { Growth::Done } else { Growth::Resting },
        })
        .collect();
    let leaves: Vec<_> = (0..calls)
        .map(|ix| LeafInput {
            key: format!("sample-call-{ix}"),
            limb: ix % limbs.len(),
            role: ROLES[ix % ROLES.len()],
            born: -20.0,
            failed: ix == 9,
            live: false,
        })
        .collect();
    let mut tree = Tree::new(-90.0);
    tree.wear(look);
    tree.sync(&limbs, &leaves);
    tree
}

/// Places the camera so the tree fills the view, with this much room around it. A `spread` of 1.8 fits any tree
/// however it is turned.
fn frame(camera: &mut Camera, voxels: &Voxels, room: f32, spread: f32) {
    let (reach, low, high) = voxels.extent();
    let size = camera.viewport;
    let height = high - low + 0.9;
    let zoom = ((size.x - room * 2.0) / (reach * spread)).min((size.y - room * 2.0) / (height * 0.95)).clamp(4.0, 170.0);
    camera.zoom.snap(zoom);
    camera.focus[1].snap((low + high) * 0.5);
}

const THUMB: (f32, f32) = (78.0, 72.0);

fn thumbnail(look: Look) -> Vec<Facet> {
    let tree = sample(look, 3, 24);
    let mut voxels = Voxels::default();
    voxels.sync(&tree);
    let mut camera = Camera::new(v3(0.0, 2.4, 0.0), 20.0);
    camera.viewport = v2(THUMB.0, THUMB.1);
    frame(&mut camera, &voxels, 2.0, 1.75);
    voxels.facets(&tree, 0.0, &camera, false).facets.to_vec()
}

struct Picker {
    state: Entity<AppState>,
    tree: Tree,
    voxels: Voxels,
    camera: Camera,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<Point<Pixels>>,
    /// One small tree per species in the season chosen.
    thumbs: Vec<Rc<Vec<Facet>>>,
    thumbs_for: Option<Season>,
    _drawing: Option<Task<()>>,
    density: Entity<SliderState>,
    crown: Entity<SliderState>,
    trunk: Entity<SliderState>,
    _subscriptions: Vec<Subscription>,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let view = cx.new(|cx| Picker::new(state.clone(), window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(130.)).clamp(px(300.), px(680.));
        dialog
            .title("Tree look")
            .w((size.width - px(48.)).min(px(1040.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

impl Picker {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe_global_in::<Settings>(window, Self::follow)];
        let look = current(state.read(cx), cx);
        let mut slider = |(least, most): (f32, f32), value: f32, set: fn(&mut Saved, f32)| {
            let slider = cx.new(|_| {
                SliderState::new().min(least * 100.0).max(most * 100.0).step(5.0).default_value(value * 100.0)
            });
            subscriptions.push(cx.subscribe(&slider, move |this: &mut Self, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let value = value.start() / 100.0;
                let project = this.project(cx);
                change(&project, cx, |saved| set(saved, value));
            }));
            slider
        };
        let density = slider(Look::DENSITY, look.density, |saved, value| saved.density = Some(value));
        let crown = slider(Look::CROWN, look.crown, |saved, value| saved.crown = Some(value));
        let trunk = slider(Look::TRUNK, look.trunk, |saved, value| saved.trunk = Some(value));
        let mut picker = Self {
            state,
            tree: sample(look, 4, 72),
            voxels: Voxels::default(),
            camera: Camera::new(v3(0.0, 2.4, 0.0), 60.0),
            bounds: Rc::default(),
            drag: None,
            thumbs: Vec::new(),
            thumbs_for: None,
            _drawing: None,
            density,
            crown,
            trunk,
            _subscriptions: subscriptions,
        };
        picker.draw_thumbs(cx);
        picker
    }

    fn project(&self, cx: &App) -> String {
        self.state.read(cx).directory.clone()
    }

    /// Brings the preview, the small trees and the sliders in line with the settings.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = current(self.state.read(cx), cx);
        if look != self.tree.look() {
            self.tree = sample(look, 4, 72);
        }
        for (slider, value) in [(&self.density, look.density), (&self.crown, look.crown), (&self.trunk, look.trunk)] {
            let value = value * 100.0;
            if (slider.read(cx).value().start() - value).abs() > 0.5 {
                slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
            }
        }
        self.draw_thumbs(cx);
        cx.notify();
    }

    fn draw_thumbs(&mut self, cx: &mut Context<Self>) {
        let season = self.tree.look().season;
        if self.thumbs_for == Some(season) {
            return;
        }
        self.thumbs_for = Some(season);
        let drawn = cx.background_executor().spawn(async move {
            Species::ALL.map(|species| thumbnail(Look { species, season, ..Look::default() })).to_vec()
        });
        self._drawing = Some(cx.spawn(async move |this, cx| {
            let drawn = drawn.await;
            this.update(cx, |this, cx| {
                this.thumbs = drawn.into_iter().map(Rc::new).collect();
                cx.notify();
            })
            .ok();
        }));
    }

    fn edit<F: Fn(&mut Saved) + 'static>(
        &self,
        edit: F,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + use<F> {
        let state = self.state.clone();
        move |_, _, cx| {
            let project = state.read(cx).directory.clone();
            change(&project, cx, &edit);
        }
    }

    fn preview(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let size = self.bounds.get().size;
        self.camera.viewport = v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        self.voxels.sync(&self.tree);
        frame(&mut self.camera, &self.voxels, 18.0, 1.5);
        self.voxels.facets(&self.tree, 0.0, &self.camera, false);
        let (known, this, view) = (self.bounds.clone(), cx.entity(), cx.entity());
        let scene = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            move |bounds, _, window, cx| {
                let mut shapes = Shapes::new(bounds.origin, p);
                view.read(cx).voxels.drawn().iter().for_each(|facet| shapes.facet(facet));
                shapes.paint(window);
            },
        )
        .size_full();
        let look = self.tree.look();
        let title = format!("{} in {}", name_of(&SPECIES, look.species), name_of(&SEASONS, look.season).to_lowercase());
        v_flex()
            .size_full()
            .gap_2()
            .child(
                div()
                    .id("tree-preview")
                    .aria_label("Preview")
                    .flex_1()
                    .min_h_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.bg)
                    .overflow_hidden()
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| this.drag = Some(event.position)),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let Some(last) = this.drag.filter(|_| event.dragging()) else { return };
                        let by: V2 = v2(f32::from(event.position.x - last.x), f32::from(event.position.y - last.y));
                        this.drag = Some(event.position);
                        tree::orbit(&mut this.camera, by);
                        cx.notify();
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                    .child(scene),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                            .child(div().text_xs().text_color(p.muted).child("A made-up session. Drag to turn it.")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("tree-plain")
                                    .small()
                                    .ghost()
                                    .label("Usual tree")
                                    .tooltip("Back to the plain summer banyan")
                                    .on_click(self.edit(|saved| *saved = Saved::plain())),
                            )
                            .child(Button::new("tree-surprise").small().label("Surprise me").on_click({
                                let state = self.state.clone();
                                move |_, _, cx| surprise(&state, cx)
                            })),
                    ),
            )
    }

    fn species(&self, p: Palette) -> Div {
        let chosen = self.tree.look().species;
        h_flex().flex_wrap().gap(px(6.)).children(SPECIES.iter().enumerate().map(|(ix, &(species, name))| {
            let drawn = self.thumbs.get(ix).cloned().unwrap_or_default();
            let active = species == chosen;
            v_flex()
                .id(name)
                .role(gpui_kit::Role::Button)
                .aria_label(name)
                .p_1()
                .gap_1()
                .items_center()
                .rounded(px(8.))
                .border_1()
                .border_color(if active { p.lime } else { p.line })
                .when(active, |card| card.bg(p.lifted))
                .cursor_pointer()
                .hover(|card| card.border_color(if active { p.lime } else { p.line_strong }).bg(p.lifted))
                .tab_index(0)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let mut shapes = Shapes::new(bounds.origin, p);
                            drawn.iter().for_each(|facet| shapes.facet(facet));
                            shapes.paint(window);
                        },
                    )
                    .w(px(THUMB.0))
                    .h(px(THUMB.1)),
                )
                .child(div().text_xs().child(name))
                .on_click(self.edit(move |saved| saved.species = Some(name.into())))
        }))
    }

    fn options(&self, p: Palette, cx: &App) -> Div {
        let project = self.project(cx);
        let options = Options::of(Settings::get(cx));
        let own = options.projects.contains_key(&project);
        let saved = options.for_project(&project).clone();
        let look = self.tree.look();
        let calendar = find(&SEASONS, saved.season.as_ref()).is_none();
        let seasons = SEASONS.iter().map(|&(season, name)| {
            choice(name, !calendar && season == look.season)
                .on_click(self.edit(move |saved| saved.season = Some(name.into())))
        });
        let grounds = GROUNDS.iter().map(|&(ground, name)| {
            choice(name, ground == look.ground).on_click(self.edit(move |saved| saved.ground = Some(name.into())))
        });
        let details = DETAILS.iter().map(|&(detail, name)| {
            let on = look.has(detail);
            let edit = self.edit(move |saved| {
                saved.details.retain(|known| known != name);
                if !on {
                    saved.details.push(name.into());
                }
            });
            Checkbox::new(name).label(name).checked(on).on_click(move |_, window, cx| {
                edit(&gpui_kit::ClickEvent::default(), window, cx);
            })
        });
        let folder = project.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("this project").to_owned();
        let state = self.state.clone();
        v_flex()
            .gap_2()
            .pr_3()
            .pb_4()
            .child(heading("Species"))
            .child(self.species(p))
            .child(heading("Season"))
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        choice("Follow the calendar", calendar).on_click(self.edit(|saved| saved.season = None)),
                    )
                    .children(seasons),
            )
            .when(calendar, |page| {
                page.child(
                    Switch::new("tree-southern")
                        .label("I live in the southern half of the world")
                        .checked(saved.southern)
                        .on_click({
                            let edit = self.edit(move |saved| saved.southern = !saved.southern);
                            move |_, window, cx| edit(&gpui_kit::ClickEvent::default(), window, cx)
                        }),
                )
            })
            .child(heading("Shape"))
            .child(range("Leaves", &self.density, look.density, p))
            .child(range("Crown", &self.crown, look.crown, p))
            .child(range("Trunk", &self.trunk, look.trunk, p))
            .child(heading("Ground"))
            .child(h_flex().gap_1().flex_wrap().children(grounds))
            .child(h_flex().pt_1().gap_x_4().gap_y_2().flex_wrap().children(details))
            .child(heading("Where it applies"))
            .child(
                Switch::new("tree-project")
                    .label(SharedString::from(format!("Keep this look for {folder} only")))
                    .checked(own)
                    .on_click(move |&on, _, cx| {
                        let project = state.read(cx).directory.clone();
                        Settings::change(cx, |settings| {
                            let mut options = Options::of(settings);
                            if on {
                                options.projects.insert(project, options.look.clone());
                            } else {
                                options.projects.remove(&project);
                            }
                            own::set_options(settings, KEY, &options);
                        });
                    }),
            )
            .child(div().text_sm().text_color(p.muted).child(if own {
                "Other projects keep the shared look. Turn this off to go back to it."
            } else {
                "This look is shared by every project without one of its own."
            }))
    }
}

fn choice(name: &'static str, active: bool) -> Button {
    let button = Button::new(name).small().label(name).selected(active);
    if active { button } else { button.ghost() }
}

fn heading(text: &'static str) -> Div {
    div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

fn range(label: &'static str, state: &Entity<SliderState>, value: f32, p: Palette) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(56.)).flex_none().text_sm().text_color(p.muted).child(label))
        .child(div().flex_1().max_w(px(300.)).child(Slider::new(state).accessibility_label(label)))
        .child(div().w(px(48.)).flex_none().text_sm().text_color(p.muted).child(format!("{:.0}%", value * 100.0)))
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if !own::is_on(Settings::get(cx), KEY) {
            return div()
                .text_sm()
                .text_color(p.muted)
                .child("Tree look is off. Turn it on under Settings, Make it yours.")
                .into_any_element();
        }
        let wide = window.viewport_size().width > px(1000.);
        let side = if wide { px(480.) } else { px(400.) };
        let options: AnyElement = div()
            .id("tree-options")
            .w(side)
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .child(self.options(p, cx))
            .into_any_element();
        h_flex()
            .size_full()
            .items_stretch()
            .gap_4()
            .child(div().flex_1().min_w_0().h_full().child(self.preview(p, cx)))
            .child(options)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn months_come_out_of_the_clock() {
        let day = 86_400_000.0;
        assert_eq!(month_of(0.0), 1);
        assert_eq!((month_of(day * 30.9), month_of(day * 31.0)), (1, 2));
        // The leap day of 2024 and the day after it.
        assert_eq!((month_of(1_709_164_800_000.0), month_of(1_709_251_200_000.0)), (2, 3));
        assert_eq!(month_of(1_798_416_000_000.0), 12);
    }

    #[test]
    fn damaged_options_cost_only_themselves() {
        let mut settings = Settings::default();
        settings.extras.insert(
            KEY.into(),
            json!({ "on": true, "look": { "species": "Oak", "season": 7, "ground": "Sand", "density": "x",
                "crown": 900, "details": ["Rocks", "Gnomes"] }, "projects": { "/a": { "species": "Pine" }, "/b": 3 } }),
        );
        let options = Options::of(&settings);
        let look = options.for_project("/elsewhere").look(4);
        assert_eq!((look.species, look.season, look.ground), (Species::Banyan, Season::Spring, Ground::Sand));
        assert_eq!((look.density, look.crown), (1.0, Look::CROWN.1));
        assert!(look.has(Detail::Rocks) && !look.has(Detail::Tufts));
        settings.extras.insert(KEY.into(), json!("nothing"));
        assert_eq!(Options::of(&settings), Options::default());
    }

    #[test]
    fn a_project_keeps_its_own_look() {
        let mut options = Options::default();
        options.projects.insert("/a".into(), Saved::plain());
        options.for_project_mut("/a").species = Some("Pine".into());
        options.for_project_mut("/b").species = Some("Willow".into());
        assert_eq!(options.for_project("/a").look(1).species, Species::Pine);
        assert_eq!(options.for_project("/b").look(1).species, Species::Willow);
        assert_eq!(options.for_project("/c").look(1).species, Species::Willow);
        let text = serde_json::to_value(&options).unwrap();
        assert_eq!(serde_json::from_value::<Options>(text).unwrap(), options);
    }

    #[test]
    fn the_usual_tree_is_the_default_look_and_names_cover_every_choice() {
        assert_eq!(Saved::plain().look(1), Look::default());
        assert!(Species::ALL.iter().zip(&SPECIES).all(|(known, (listed, _))| known == listed));
        assert!(Season::ALL.iter().zip(&SEASONS).all(|(known, (listed, _))| known == listed));
        assert!(Ground::ALL.iter().zip(&GROUNDS).all(|(known, (listed, _))| known == listed));
        assert!(Detail::ALL.iter().all(|detail| DETAILS.iter().any(|(listed, _)| listed == detail)));
    }

    #[test]
    fn a_surprise_is_another_species_and_survives_the_settings_file() {
        let mut saved = Saved::default();
        for seed in 0..60 {
            let next = saved.random(seed);
            assert_ne!(next.look(1).species, saved.look(1).species);
            assert_eq!(next.look(1), next.look(1).checked());
            saved = next;
        }
    }

    #[test]
    fn every_small_tree_fits_its_card() {
        for species in Species::ALL {
            let facets = thumbnail(Look { species, season: Season::Winter, ..Look::default() });
            assert!(facets.len() > 300);
            let out = facets
                .iter()
                .flat_map(|facet| facet.corners)
                .filter(|at| at.x < -1.0 || at.y < -1.0 || at.x > THUMB.0 + 1.0 || at.y > THUMB.1 + 1.0)
                .count();
            assert_eq!(out, 0, "{species:?}");
        }
    }
}
