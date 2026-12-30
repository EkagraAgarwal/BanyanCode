//! Named views of the map: the camera, the pick, break mode, the lines and the kinds,
//! kept per project folder in settings. A view is named from what the screen centres on.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use banyan_scene::Camera;
use banyan_scene::graph::Graph;
use banyan_scene::math::{V2, v2, v3};
use gpui_kit::Context;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;

use super::{CodeMap, LINK_KINDS, TILT, ZOOM, kind_from_name, kind_name, paths};
use crate::settings::{MapView, Settings};

/// How many views one project folder keeps. Saving stops at the cap until one is removed.
pub(super) const MAX_VIEWS: usize = 12;

impl CodeMap {
    /// The Views button beside Links: save this view, jump to a saved one, or remove one.
    pub(super) fn views_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let views = self.saved_views(cx);
        let at_limit = views.len() >= MAX_VIEWS;
        let names: Vec<String> = views.iter().map(|view| view.name.clone()).collect();
        let tooltip = if at_limit { "Remove a view first" } else { "Saved views for this folder" };

        Button::new("map-views").ghost().small().label("Views").dropdown_caret(true).tooltip(tooltip).dropdown_menu(
            move |mut menu: PopupMenu, _, _| {
                let save_view = view.clone();
                menu = menu.item(PopupMenuItem::new("Save this view").disabled(at_limit).on_click(move |_, _, cx| {
                    save_view.update(cx, |this, cx| this.save_this_view(cx)).ok();
                }));
                if !names.is_empty() {
                    menu = menu.separator();
                    for (at, name) in names.iter().enumerate() {
                        let open_view = view.clone();
                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                            open_view.update(cx, |this, cx| this.apply_view(at, cx)).ok();
                        }));
                    }
                    menu = menu.separator();
                    menu = menu.item(PopupMenuItem::label("Remove a view"));
                    for (at, name) in names.iter().enumerate() {
                        let remove_view = view.clone();
                        menu = menu.item(PopupMenuItem::new(format!("Remove {name}")).on_click(move |_, _, cx| {
                            remove_view.update(cx, |this, cx| this.remove_view(at, cx)).ok();
                        }));
                    }
                }
                menu
            },
        )
    }

    /// The settings key of the open project folder. The shared root is the folder, with the opened one as fallback.
    fn project_key(&self) -> String {
        let key = if self.root.is_empty() { &self.directory } else { &self.root };
        paths::resolve(key, "")
    }

    /// The saved views of this folder, in the order they were saved.
    fn saved_views(&self, cx: &mut Context<Self>) -> Vec<MapView> {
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
        let picked = self.selected.and_then(|ix| {
            let graph = self.graph.as_ref()?;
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
        Settings::change(cx, |settings| add_view_to(&mut settings.map_views, &key, view));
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
        Settings::change(cx, |settings| remove_view_from(&mut settings.map_views, &key, at));
        cx.notify();
    }

    /// Puts the camera where a saved view had it, at once when motion is off.
    fn restore_camera(&mut self, view: &MapView, cx: &mut Context<Self>) {
        if !view.focus.iter().all(|number| number.is_finite()) {
            return;
        }
        let motion = Settings::get(cx).effects.motion;
        place_camera(&mut self.camera, view, motion);
        self.fitted = true;
        self.fitted_to = Some(self.camera.viewport);
        self.fitted_on = None;
        self.hover_links = None;
    }
}

/// The name of the district holding `centre`, in ground coordinates, or none when the centre is in open ground.
/// A flat district holds it inside its rectangle; a round one inside its radius.
fn district_at(graph: &Graph, centre: V2) -> Option<String> {
    graph
        .clusters
        .iter()
        .find(|cluster| {
            let dx = centre.x - cluster.center.x;
            let dy = centre.y - cluster.center.y;
            if cluster.flat {
                dx.abs() <= cluster.half.x && dy.abs() <= cluster.half.y
            } else {
                dx * dx + dy * dy <= cluster.radius * cluster.radius
            }
        })
        .map(|cluster| cluster.label.clone())
}

/// A name for a saved view: the selected file first, then the district at the centre, then a plain fallback.
/// A name already taken by this folder gets a number until it is free.
fn view_name(selected: Option<&str>, district: Option<&str>, taken: &[MapView]) -> String {
    let base =
        [selected, district].into_iter().flatten().map(str::trim).find(|name| !name.is_empty()).unwrap_or("Map view");
    if taken.iter().all(|view| view.name != base) {
        return base.to_string();
    }
    let mut number = 2;
    loop {
        let name = format!("{base} {number}");
        if taken.iter().all(|view| view.name != name) {
            return name;
        }
        number += 1;
    }
}

/// The stored names of the kinds that are on, in menu order.
fn kinds_to_names(on: [bool; 4]) -> Vec<String> {
    LINK_KINDS.iter().zip(on).filter(|(_, enabled)| *enabled).map(|(kind, _)| kind_name(*kind).to_string()).collect()
}

/// Which kinds the stored `names` turn on. An unknown name turns nothing on, so a view written by a
/// newer version still restores; no names at all leaves every kind off.
fn kinds_from_names(names: &[String]) -> [bool; 4] {
    let mut on = [false; 4];
    for name in names {
        if let Some(kind) = kind_from_name(name.trim()) {
            on[kind as usize] = true;
        }
    }
    on
}

/// The file a saved view picked, looked up by the path it stored. A file that has gone picks nothing.
fn selected_in(graph: &Graph, selected: Option<&str>) -> Option<u32> {
    let path = selected?.trim();
    if path.is_empty() {
        return None;
    }
    graph.index_of(path)
}

/// Keeps `view` under `key`, newest last, unless the folder already keeps the most views allowed.
fn add_view_to(map: &mut BTreeMap<String, Vec<MapView>>, key: &str, view: MapView) {
    let list = map.entry(key.to_string()).or_default();
    if list.len() < MAX_VIEWS {
        list.push(view);
    }
}

/// Drops the view at `at` under `key`. A folder left with no views loses its key too.
fn remove_view_from(map: &mut BTreeMap<String, Vec<MapView>>, key: &str, at: usize) {
    let Some(list) = map.get_mut(key) else { return };
    if at >= list.len() {
        return;
    }
    list.remove(at);
    if list.is_empty() {
        map.remove(key);
    }
}

/// Puts `camera` where `view` had it. With motion off the camera snaps there at once; otherwise the
/// targets are set and the usual stepping travels there.
fn place_camera(camera: &mut Camera, view: &MapView, motion: bool) {
    camera.look_at(v3(view.focus[0], view.focus[1], view.focus[2]));
    if view.zoom.is_finite() && view.zoom > 0.0 {
        camera.zoom.target = view.zoom.clamp(ZOOM.0, ZOOM.1);
    }
    if view.yaw.is_finite() {
        // The short way round: the same angle near the one already showing.
        let mut yaw = view.yaw;
        while yaw - camera.yaw.target > PI {
            yaw -= TAU;
        }
        while camera.yaw.target - yaw > PI {
            yaw += TAU;
        }
        camera.yaw.target = yaw;
    }
    if view.pitch.is_finite() {
        camera.pitch.target = view.pitch.clamp(TILT.0, TILT.1);
    }
    if !motion {
        for follow in &mut camera.focus {
            let target = follow.target;
            follow.snap(target);
        }
        let zoom = camera.zoom.target;
        camera.zoom.snap(zoom);
        let yaw = camera.yaw.target;
        camera.yaw.snap(yaw);
        let pitch = camera.pitch.target;
        camera.pitch.snap(pitch);
    }
}

#[cfg(test)]
mod tests {
    use banyan_scene::graph::{EdgeInput, FileInput};

    use super::*;

    fn saved(name: &str) -> MapView {
        MapView { name: name.to_string(), ..MapView::default() }
    }

    fn small_city() -> Graph {
        let file = |path: &str| FileInput { path: path.to_string(), language: "ts".into(), symbols: 4, size: 0.0 };
        Graph::layout(
            vec![file("src/auth/session.ts"), file("src/auth/tokens.ts"), file("src/payments/invoices.ts")],
            vec![EdgeInput { from: 0, to: 1, weight: 1.0, kinds: [1, 0, 0, 0] }],
            2,
        )
    }

    #[test]
    fn kind_names_survive_a_round_trip_and_unknowns_are_ignored() {
        for on in [
            [true; 4],
            [false; 4],
            [true, false, false, false],
            [false, true, false, true],
            [false, false, true, false],
        ] {
            assert_eq!(kinds_from_names(&kinds_to_names(on)), on, "{on:?}");
        }
        assert_eq!(kinds_to_names([false, true, false, true]), ["calls", "references"]);
        assert_eq!(kinds_to_names([false; 4]), Vec::<String>::new());
        assert_eq!(
            kinds_from_names(&[
                "imports".to_string(),
                "wat".to_string(),
                String::new(),
                "calls".to_string(),
                "imports".to_string()
            ]),
            [true, true, false, false]
        );
        assert_eq!(kinds_from_names(&["wat".to_string()]), [false; 4]);
        assert_eq!(kinds_from_names(&[]), [false; 4]);
    }

    #[test]
    fn a_view_is_named_from_the_pick_then_the_district_then_plain_words() {
        assert_eq!(view_name(Some("session.ts"), Some("auth"), &[]), "session.ts");
        assert_eq!(view_name(None, Some("auth"), &[]), "auth");
        assert_eq!(view_name(Some(""), Some("auth"), &[]), "auth");
        assert_eq!(view_name(Some("  "), Some("payments"), &[]), "payments");
        assert_eq!(view_name(None, None, &[]), "Map view");
        assert_eq!(view_name(Some(""), Some(""), &[]), "Map view");
    }

    #[test]
    fn a_taken_view_name_gets_the_next_free_number() {
        assert_eq!(view_name(Some("session.ts"), None, &[saved("session.ts")]), "session.ts 2");
        assert_eq!(view_name(Some("session.ts"), None, &[saved("session.ts"), saved("session.ts 2")]), "session.ts 3");
        assert_eq!(view_name(None, Some("auth"), &[saved("auth"), saved("other")]), "auth 2");
        assert_eq!(view_name(None, None, &[saved("Map view")]), "Map view 2");
    }

    #[test]
    fn the_district_at_the_centre_is_the_one_holding_it() {
        let file = FileInput { path: "src/auth/session.ts".to_string(), language: "ts".into(), symbols: 4, size: 0.0 };
        let mut graph = Graph::layout(vec![file], Vec::new(), 2);
        let at = graph.clusters[0].center;
        assert_eq!(district_at(&graph, v2(at.x, at.y)), Some(graph.clusters[0].label.clone()));
        assert_eq!(district_at(&graph, v2(at.x + 1_000_000.0, at.y)), None);
        // A flat district holds the centre inside its rectangle, and not outside it.
        graph.clusters[0].flat = true;
        graph.clusters[0].half = v2(0.01, 0.01);
        assert_eq!(district_at(&graph, v2(at.x, at.y)), Some(graph.clusters[0].label.clone()));
        assert_eq!(district_at(&graph, v2(at.x + 0.05, at.y)), None);
    }

    #[test]
    fn a_saved_pick_that_has_gone_restores_without_a_selection() {
        let graph = small_city();
        let session = graph.index_of("src/auth/session.ts");
        assert_eq!(selected_in(&graph, Some("src/auth/session.ts")), session);
        assert_eq!(selected_in(&graph, Some("./src\\auth\\session.ts")), session);
        assert_eq!(selected_in(&graph, Some("src/gone.ts")), None);
        assert_eq!(selected_in(&graph, Some("")), None);
        assert_eq!(selected_in(&graph, None), None);
    }

    #[test]
    fn a_folder_keeps_at_most_twelve_views_and_loses_its_key_when_empty() {
        let mut map: BTreeMap<String, Vec<MapView>> = BTreeMap::new();
        for number in 0..12 {
            add_view_to(&mut map, "/work/harbor", saved(&format!("view {number}")));
        }
        add_view_to(&mut map, "/work/harbor", saved("one too many"));
        assert_eq!(map["/work/harbor"].len(), MAX_VIEWS);
        assert_eq!(map["/work/harbor"][0].name, "view 0");
        assert_eq!(map["/work/harbor"][11].name, "view 11");

        add_view_to(&mut map, "/work/other", saved("elsewhere"));
        remove_view_from(&mut map, "/work/harbor", 0);
        assert_eq!(map["/work/harbor"].len(), 11);
        assert_eq!(map["/work/harbor"][0].name, "view 1");
        remove_view_from(&mut map, "/work/other", 0);
        assert!(!map.contains_key("/work/other"));
        remove_view_from(&mut map, "/work/other", 0);
        remove_view_from(&mut map, "/work/harbor", 99);
        assert_eq!(map["/work/harbor"].len(), 11);
    }

    #[test]
    fn restoring_with_motion_off_puts_the_camera_there_at_once() {
        let view = MapView { focus: [10.0, 0.0, 20.0], zoom: 40.0, yaw: 0.5, pitch: 0.9, ..MapView::default() };
        let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 10.0);
        place_camera(&mut camera, &view, false);
        assert_eq!([camera.focus[0].value, camera.focus[1].value, camera.focus[2].value], view.focus);
        assert_eq!(camera.zoom.value, view.zoom);
        assert_eq!(camera.yaw.value, view.yaw);
        assert_eq!(camera.pitch.value, view.pitch);

        let mut travelling = Camera::new(v3(0.0, 0.0, 0.0), 10.0);
        place_camera(&mut travelling, &view, true);
        assert_eq!(travelling.focus[0].target, 10.0);
        assert_eq!(travelling.focus[0].value, 0.0);
        assert_eq!(travelling.zoom.target, view.zoom);
    }
}
