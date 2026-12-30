//! Named views of the map: the camera, the pick, break mode, the lines and the kinds,
//! kept per project folder in settings. A view is named from what the screen centres on.

use std::f32::consts::{PI, TAU};

use banyan_scene::graph::{Cluster, Graph};
use banyan_scene::math::{V2, v2, v3};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::Sizable;
use gpui_kit::prelude::*;
use gpui_kit::Context;

use super::{CodeMap, LINK_KINDS, TILT, ZOOM, kind_from_name, kind_name, paths};
use crate::settings::{MapView, Settings};

/// How many views one project folder keeps. Saving stops at the cap until one is removed.
pub(super) const MAX_VIEWS: usize = 12;

impl CodeMap {
    /// The Views button beside Links: save this view, jump to a saved one, or remove one.
    pub(super) fn views_button(&self, cx: &mut Context<Self>>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let views = self.saved_views(cx);
        let at_limit = views.len() >= MAX_VIEWS;
        let names: Vec<String> = views.iter().map(|view| view.name.clone()).collect();
        let tooltip = if at_limit { "Remove a view first" } else { "Saved views for this folder" };

        Button::new("map-views")
            .ghost()
            .small()
            .label("Views")
            .dropdown_caret(true)
            .tooltip(tooltip)
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                let save_view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new("Save this view").disabled(at_limit).on_click(move |_, _, cx| {
                        save_view.update(cx, |this, cx| this.save_this_view(cx)).ok();
                    }),
                );
                if !names.is_empty() {
                    menu = menu.separator();
                    for (at, name) in names.iter().enumerate() {
                        let open_view = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                                open_view.update(cx, |this, cx| this.apply_view(at, cx)).ok();
                            }),
                        );
                    }
                    menu = menu.separator();
                    menu = menu.item(PopupMenuItem::label("Remove a view"));
                    for (at, name) in names.iter().enumerate() {
                        let remove_view = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("Remove {name}")).on_click(move |_, _, cx| {
                                remove_view.update(cx, |this, cx| this.remove_view(at, cx)).ok();
                            }),
                        );
                    }
                }
                menu
            })
    }

    /// The settings key of the open project folder. The shared root is the folder, with the opened one as fallback.
    fn project_key(&self) -> String {
        let key = if self.root.is_empty() { &self.directory } else { &self.root };
        paths::resolve(key, "")
    }

    /// The saved views of this folder, in the order they were saved.
    fn saved_views(&self, cx: &mut Context<Self>>) -> Vec<MapView> {
        let key = self.project_key();
        if key.is_empty() {
            return Vec::new();
        }
        Settings::get(cx).map_views.get(&key).cloned().unwrap_or_default()
    }

    /// The district under the middle of the screen, by name.
    fn district_at_centre(&self) -> Option<String> {
        let graph = self.graph.as_ref()?;
        let view = self.camera.viewport;
        if view.x <= 0.0 || view.y <= 0.0 {
            return None;
        }
        let centre = self.camera.ground(v2(view.x * 0.5, view.y * 0.5));
        district_at(graph, v2(centre.x, centre.z))
    }

    /// Stores the view as it stands now, unless the folder already keeps the most views allowed.
    fn save_this_view(&mut self, cx: &mut Context<Self>) {
        let key = self.project_key();
        if key.is_empty() {
            return;
        }
        let taken = Settings::get(cx).map_views.get(&key).cloned().unwrap_or_default();
        if taken.len() >= MAX_VIEWS {
            return;
        }
        let picked = self.selected.and_then(|ix| self.graph.as_ref()).and_then(|graph| {
            let node = graph.nodes.get(ix as usize)?;
            Some((node.name.clone(), node.path.clone()))
        });
        let (selected_name, selected_path) = match &picked {
            Some((name, path)) => (Some(name.as_str()), Some(path.clone())),
            None => (None, None),
        };
        let district = self.district_at_centre();
        let name = view_name(selected_name, district.as_deref(), &taken);
        let camera = &self.camera;
        let view = MapView {
            name,
            focus: [camera.focus[0].target, camera.focus[1].target, camera.focus[2].target],
            zoom: camera.zoom.target,
            yaw: camera.yaw.target,
            pitch: camera.pitch.target,
            selected: selected_path,
            breaks_on: self.break_on,
            lines_on: self.lines_on,
            kinds: kinds_to_names(self.kinds_on),
        };
        Settings::change(cx, |settings| {
            let list = settings.map_views.entry(key).or_default();
            if list.len() < MAX_VIEWS {
                list.push(view);
            }
        });
        cx.notify();
    }

    /// Restores a saved view: kinds and lines first, then the pick by path, break mode, last the camera.
    fn apply_view(&mut self, at: usize, cx: &mut Context<Self>) {
        let key = self.project_key();
        let Some(view) = Settings::get(cx).map_views.get(&key).and_then(|list| list.get(at)).cloned() else {
            return;
        };
        self.kinds_on = kinds_from_names(&view.kinds);
        self.lines_on = view.lines_on;
        self.rebuild_active_kinds(cx);
        let selected = self.graph.as_ref().and_then(|graph| selected_in(graph, view.selected.as_deref()));
        self.select(selected, cx);
        if view.breaks_on != self.break_on {
            self.toggle_break(cx);
        } else if view.breaks_on {
            self.recompute_blast();
        }
        self.restore_camera(&view, cx);
        self.sel_gen += 1;
        cx.notify();
    }

    /// Removes one saved view of this folder.
    fn remove_view(&mut self, at: usize, cx: &mut Context<Self>) {
        let key = self.project_key();
        Settings::change(cx, |settings| {
            let mut gone = false;
            if let Some(list) = settings.map_views.get_mut(&key) {
                if at < list.len() {
                    list.remove(at);
                }
                gone = list.is_empty();
            }
            if gone {
                settings.map_views.remove(&key);
            }
        });
        cx.notify();
    }

    /// Puts the camera where a saved view had it, at once when motion is off.
    fn restore_camera(&mut self, view: &MapView, cx: &mut Context<Self>) {
        if !view.focus.iter().all(|number| number.is_finite()) {
            return;
        }
        let motion = Settings::get(cx).effects.motion;
        let focus = v3(view.focus[0], view.focus[1], view.focus[2]);
        self.camera.look_at(focus);
        if view.zoom.is_finite() && view.zoom > 0.0 {
            self.camera.zoom.target = view.zoom.clamp(ZOOM.0, ZOOM.1);
        }
        if view.yaw.is_finite() {
            // The short way round: the same angle near the one already showing.
            let mut yaw = view.yaw;
            while yaw - self.camera.yaw.target > PI {
                yaw -= TAU;
            }
            while self.camera.yaw.target - yaw > PI {
                yaw += TAU;
            }
            self.camera.yaw.target = yaw;
        }
        if view.pitch.is_finite() {
            self.camera.pitch.target = view.pitch.clamp(TILT.0, TILT.1);
        }
        if !motion {
            for axis in 0..3 {
                let target = self.camera.focus[axis].target;
                self.camera.focus[axis].snap(target);
            }
            let zoom = self.camera.zoom.target;
            self.camera.zoom.snap(zoom);
            let yaw = self.camera.yaw.target;
            self.camera.yaw.snap(yaw);
            let pitch = self.camera.pitch.target;
            self.camera.pitch.snap(pitch);
        }
        self.fitted = true;
        self.fitted_to = Some(self.camera.viewport);
        self.fitted_on = None;
        self.hover_links = None;
    }
}
