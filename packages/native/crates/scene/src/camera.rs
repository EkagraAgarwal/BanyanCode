//! The camera for everything drawn in 3D: no perspective, so cubes keep their size and shape everywhere.

use crate::anim::Follow;
use crate::math::{V2, V3, v2, v3};

/// World units are up-positive; screen units are down-positive pixels.
#[derive(Clone, Debug)]
pub struct Camera {
    /// World point at the centre of the view.
    pub focus: [Follow; 3],
    /// Turn around the vertical axis, radians.
    pub yaw: Follow,
    /// Tilt; positive looks down from above.
    pub pitch: Follow,
    /// Pixels per world unit.
    pub zoom: Follow,
    pub viewport: V2,
}

impl Camera {
    pub fn new(focus: V3, zoom: f32) -> Self {
        Self {
            focus: [Follow::at(focus.x), Follow::at(focus.y), Follow::at(focus.z)],
            yaw: Follow::at(0.0),
            pitch: Follow::at(0.0),
            zoom: Follow::at(zoom),
            viewport: v2(1.0, 1.0),
        }
    }

    /// A point as seen from the camera: right, up and away, in world units.
    fn view(&self, point: V3) -> V3 {
        let focus = v3(self.focus[0].value, self.focus[1].value, self.focus[2].value);
        (point - focus).rotate_y(self.yaw.value).rotate_x(self.pitch.value)
    }

    pub fn project(&self, point: V3) -> V2 {
        let view = self.view(point);
        self.viewport * 0.5 + v2(view.x, -view.y) * self.zoom.value
    }

    /// Larger is farther. Sort descending to draw back to front.
    pub fn depth(&self, point: V3) -> f32 {
        -self.view(point).z
    }

    /// The point of the ground, where y is 0, under a screen position. The camera must look down at it.
    pub fn ground(&self, at: V2) -> V3 {
        let turn = |point: V3| point.rotate_x(-self.pitch.value).rotate_y(-self.yaw.value);
        let from = (at - self.viewport * 0.5) * (1.0 / self.zoom.value.max(f32::EPSILON));
        let away = turn(v3(0.0, 0.0, 1.0));
        let focus = v3(self.focus[0].value, self.focus[1].value, self.focus[2].value);
        let on_screen = turn(v3(from.x, -from.y, 0.0)) + focus;
        let down = if away.y.abs() < 0.01 { -0.01 } else { away.y };
        on_screen - away * (on_screen.y / down)
    }

    pub fn look_at(&mut self, point: V3) {
        self.focus[0].target = point.x;
        self.focus[1].target = point.y;
        self.focus[2].target = point.z;
    }

    /// Moves the ground with the pointer: `by` is in pixels.
    pub fn pan(&mut self, by: V2) {
        let centre = self.viewport * 0.5;
        self.shift(self.ground(centre - by) - self.ground(centre));
    }

    pub fn orbit(&mut self, by: V2, pitch: (f32, f32)) {
        self.yaw.snap(self.yaw.value + by.x * 0.008);
        self.pitch.snap((self.pitch.value + by.y * 0.006).clamp(pitch.0, pitch.1));
    }

    /// Zooms so the point of the ground under `at` stays under it.
    pub fn zoom_at(&mut self, at: V2, factor: f32, limits: (f32, f32)) {
        let before = self.ground(at);
        self.zoom.snap((self.zoom.value * factor).clamp(limits.0, limits.1));
        self.shift(before - self.ground(at));
    }

    /// Frames points at the angle the camera is turning to.
    pub fn fit(&mut self, points: impl IntoIterator<Item = V3>, margin: f32) {
        let mut plain = Self::new(v3(0.0, 0.0, 0.0), 1.0);
        plain.yaw.snap(self.yaw.target);
        plain.pitch.snap(self.pitch.target);
        plain.viewport = v2(0.0, 0.0);
        let (low, high) =
            points.into_iter().map(|point| plain.project(point)).fold(
                (v2(f32::INFINITY, f32::INFINITY), v2(f32::NEG_INFINITY, f32::NEG_INFINITY)),
                |(low, high), at| (v2(low.x.min(at.x), low.y.min(at.y)), v2(high.x.max(at.x), high.y.max(at.y))),
            );
        if low.x > high.x {
            return;
        }
        let room = self.viewport - v2(margin, margin) * 2.0;
        self.zoom.target =
            (room.x.max(40.0) / (high.x - low.x).max(0.001)).min(room.y.max(40.0) / (high.y - low.y).max(0.001));
        self.look_at(plain.ground((low + high) * 0.5));
    }

    /// Advances every follower. Returns true while anything still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        // Every follower steps even when one is still moving, so this cannot short-circuit.
        let followers = self.focus.iter_mut().chain([&mut self.yaw, &mut self.pitch, &mut self.zoom]);
        let mut moving = false;
        for follow in followers {
            moving |= follow.step(dt, 9.0);
        }
        moving
    }

    fn shift(&mut self, by: V3) {
        for (follow, by) in self.focus.iter_mut().zip([by.x, by.y, by.z]) {
            follow.snap(follow.value + by);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Camera {
        let mut camera = Camera::new(v3(1.0, 0.0, 0.5), 40.0);
        camera.viewport = v2(800.0, 600.0);
        camera.yaw.snap(0.7);
        camera.pitch.snap(0.6);
        camera
    }

    #[test]
    fn focus_is_centred_at_any_angle() {
        assert!(camera().project(v3(1.0, 0.0, 0.5)).distance(v2(400.0, 300.0)) < 0.01);
    }

    #[test]
    fn the_ground_under_a_pixel_lands_on_that_pixel() {
        let camera = camera();
        let point = camera.ground(v2(520.0, 130.0));
        assert!(point.y.abs() < 0.001, "{point:?}");
        assert!(camera.project(point).distance(v2(520.0, 130.0)) < 0.05);
    }

    #[test]
    fn what_is_lower_on_screen_or_higher_up_is_nearer() {
        for step in 0..12 {
            let mut camera = camera();
            camera.yaw.snap(step as f32 * 0.55);
            let (back, front) = (camera.ground(v2(400.0, 100.0)), camera.ground(v2(400.0, 500.0)));
            assert!(camera.depth(front) < camera.depth(back), "turned {step}");
            assert!(camera.depth(front + v3(0.0, 1.0, 0.0)) < camera.depth(front), "turned {step}");
        }
    }

    #[test]
    fn moving_and_zooming_keep_the_ground_under_the_pointer() {
        let mut camera = camera();
        let at = v2(610.0, 200.0);
        let point = camera.ground(at);
        camera.zoom_at(at, 1.7, (1.0, 500.0));
        assert!(camera.project(point).distance(at) < 0.05);
        camera.pan(v2(-40.0, 25.0));
        assert!(camera.project(point).distance(at + v2(-40.0, 25.0)) < 0.05);
        assert!(camera.focus[1].value.abs() < 0.001);
    }

    #[test]
    fn fitting_brings_every_point_into_view() {
        let mut camera = camera();
        let points = [v3(-30.0, 0.0, 4.0), v3(12.0, 3.0, 40.0), v3(5.0, 0.0, -20.0)];
        camera.fit(points, 50.0);
        camera.step(10.0);
        for at in points.map(|point| camera.project(point)) {
            assert!(at.x > 49.0 && at.x < 751.0 && at.y > 49.0 && at.y < 551.0, "{at:?}");
        }
    }
}
