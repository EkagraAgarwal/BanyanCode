//! The way one agent went through the code: the files it opened, joined in order.
//!
//! It shows while the pointer rests on that agent anywhere in the window.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use banyan_client::Id;
use banyan_scene::graph::Graph;
use banyan_scene::math::{V2, v2};

use super::city::{City, Shape};
use super::{CodeMap, Label, LabelKind, SIDE, agent_color, cached_width, cluster_color, cut_to};
use crate::theme::Palette;
use gpui_kit::Window;

/// Older stops are left out: past this the lines cover the map instead of explaining it.
const STOPS: usize = 40;
/// Pieces of one hop. Enough for a round arc at any zoom.
const PIECES: usize = 12;
const NAMES: usize = 12;
const HOP: Duration = Duration::from_millis(90);
const LONGEST: Duration = Duration::from_millis(900);

/// One agent's files in the order it opened them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Route {
    pub(super) stops: Vec<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stop {
    pub(super) node: u32,
    pub(super) edited: bool,
}

impl Route {
    /// Staying at a file is one stop, however many steps the agent took there.
    pub(super) fn visit(&mut self, node: u32, edited: bool) {
        match self.stops.last_mut() {
            Some(last) if last.node == node => last.edited |= edited,
            _ => self.stops.push(Stop { node, edited }),
        }
    }

    fn shown(&self) -> &[Stop] {
        &self.stops[self.stops.len().saturating_sub(STOPS)..]
    }

    /// How many hops are drawn after this long. The last one may be part of the way.
    fn hops(&self, since: Duration) -> f32 {
        let hops = self.shown().len().saturating_sub(1) as f32;
        let whole = (HOP.as_secs_f32() * hops).min(LONGEST.as_secs_f32());
        if whole <= 0.0 {
            return hops;
        }
        let t = (since.as_secs_f32() / whole).min(1.0);
        hops * (1.0 - (1.0 - t).powi(2))
    }

    fn settled(&self, since: Duration) -> bool {
        self.hops(since) >= self.shown().len().saturating_sub(1) as f32
    }
}

/// The agent under the pointer and since when.
pub(super) struct Pointed {
    pub(super) id: Id,
    pub(super) slot: usize,
    pub(super) since: Instant,
}

impl CodeMap {
    /// How far the pointed agent's route is drawn, and whether it still grows. None draws nothing.
    pub(super) fn route_reach(&self, motion: bool) -> Option<(f32, bool)> {
        let pointed = self.pointed.as_ref()?;
        let route = self.routes.get(pointed.id.as_ref())?;
        let since = if motion { pointed.since.elapsed() } else { Duration::MAX };
        Some((route.hops(since), !route.settled(since)))
    }

    pub(super) fn route_lines(&self, city: &mut City, graph: &Graph, p: &Palette, hops: f32) {
        let Some(pointed) = &self.pointed else { return };
        let Some(route) = self.routes.get(pointed.id.as_ref()) else { return };
        let color = agent_color(*p, pointed.slot);
        let zoom = self.built_cam.zoom.value;
        let roof = |ix: u32| {
            let node = &graph.nodes[ix as usize];
            let height = self.drawn_height(self.floors_at(ix), false, node.radius * SIDE * 0.5);
            (v2(node.at.x, node.at.y), height)
        };
        let stops = route.shown();
        // The files it opened keep their colour while the rest steps back. Far ones first, as in the city.
        let reached: HashSet<u32> = stops.iter().take(hops.floor() as usize + 1).map(|stop| stop.node).collect();
        for block in self.scene.blocks.iter().filter(|block| reached.contains(&block.ix)) {
            let node = &graph.nodes[block.ix as usize];
            let (at, height) = roof(block.ix);
            let own = match self.edited.contains(&block.ix) {
                true => p.coral,
                false => cluster_color(p, &graph.clusters[node.cluster as usize]),
            };
            city.tower_h(at, node.radius * SIDE * 0.5, 0.0, height, own, own);
        }
        for (ix, pair) in stops.windows(2).enumerate() {
            let part = (hops - ix as f32).clamp(0.0, 1.0);
            if part <= 0.0 {
                break;
            }
            let (from, to) = (roof(pair[0].node), roof(pair[1].node));
            let end = (part * PIECES as f32).ceil() as usize;
            let points: Vec<V2> = (0..=end)
                .map(|step| {
                    let (at, height) = arc(from, to, (step as f32 / PIECES as f32).min(part));
                    city.at(at, height)
                })
                .collect();
            for piece in points.windows(2) {
                city.shapes.push(Shape::Line(piece[0], piece[1], 1.8, color));
            }
        }
        // A cube on every roof the route has reached, larger where the agent changed the file.
        for stop in stops.iter().take(hops.floor() as usize + 1) {
            let size = if stop.edited { 4.5 } else { 2.5 } / zoom;
            let (at, height) = roof(stop.node);
            city.tower_h(at, size, height, height + size * 2.0, color, color);
        }
    }

    /// Names of the files the route has reached, the newest first. One that would cover another is left out.
    pub(super) fn route_names(
        &self,
        city: &City,
        graph: &Graph,
        hops: f32,
        cache: &mut HashMap<(String, bool), f32>,
        window: &Window,
    ) -> Vec<Label> {
        let route = self.pointed.as_ref().and_then(|pointed| self.routes.get(pointed.id.as_ref()));
        let mut labels: Vec<Label> = Vec::new();
        let mut seen = HashSet::new();
        let reached = route.map(Route::shown).unwrap_or_default().iter().take(hops.floor() as usize + 1);
        for stop in reached.rev().filter(|stop| seen.insert(stop.node)) {
            let node = &graph.nodes[stop.node as usize];
            let half = node.radius * SIDE * 0.5;
            let height = self.drawn_height(self.floors_at(stop.node), false, half);
            let rise = v2(0.0, half * self.built_cam.zoom.value * 0.7 + 14.0);
            let at = city.at(v2(node.at.x, node.at.y), height) - rise;
            let text = cut_to(window, cache, &node.name, true, 240.0);
            let wide = cached_width(window, cache, &text, true);
            let covers = |other: &Label| {
                (other.at.y - at.y).abs() < 19.0 && (other.at.x - at.x).abs() < (other.wide + wide) * 0.5 + 12.0
            };
            if labels.len() < NAMES && !labels.iter().any(covers) {
                labels.push(Label { at, text: text.into(), wide, kind: LabelKind::Backed });
            }
        }
        labels
    }
}

/// A point on the way between two roofs, higher in the middle the farther they are apart.
fn arc(from: (V2, f32), to: (V2, f32), t: f32) -> (V2, f32) {
    let rise = from.0.distance(to.0) * 0.22;
    (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t + rise * 4.0 * t * (1.0 - t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(nodes: &[u32]) -> Route {
        let mut route = Route::default();
        nodes.iter().for_each(|node| route.visit(*node, false));
        route
    }

    #[test]
    fn steps_at_one_file_are_one_stop() {
        let mut route = route(&[1, 1, 2, 1]);
        assert_eq!(route.stops.iter().map(|stop| stop.node).collect::<Vec<_>>(), [1, 2, 1]);
        route.visit(1, true);
        assert_eq!(route.stops.len(), 3);
        assert_eq!(route.stops.iter().map(|stop| stop.edited).collect::<Vec<_>>(), [false, false, true]);
    }

    #[test]
    fn a_route_grows_hop_by_hop_and_then_stands_still() {
        let route = route(&[1, 2, 3, 4]);
        assert_eq!(route.hops(Duration::ZERO), 0.0);
        let half = route.hops(HOP);
        assert!(half > 0.0 && half < 3.0, "{half}");
        assert!(!route.settled(HOP));
        assert_eq!(route.hops(Duration::MAX), 3.0);
        assert!(route.settled(LONGEST));
    }

    #[test]
    fn one_file_or_none_has_nothing_to_grow() {
        assert!(route(&[7]).settled(Duration::ZERO));
        assert!(route(&[]).settled(Duration::ZERO));
    }

    #[test]
    fn a_long_route_keeps_its_newest_stops_and_its_pace() {
        let nodes: Vec<u32> = (0..200).collect();
        let route = route(&nodes);
        assert_eq!(route.shown().len(), STOPS);
        assert_eq!(route.shown().last().map(|stop| stop.node), Some(199));
        assert!(route.settled(LONGEST));
    }

    #[test]
    fn an_arc_starts_and_ends_on_the_roofs() {
        let (from, to) = ((v2(0.0, 0.0), 1.0), (v2(10.0, 0.0), 3.0));
        assert_eq!(arc(from, to, 0.0).1, 1.0);
        assert_eq!(arc(from, to, 1.0).1, 3.0);
        assert!(arc(from, to, 0.5).1 > 3.0);
    }
}
