//! One camera for flat and 3D views, so switching between them is a move, not a cut.

use crate::anim::Follow;
use crate::math::{V2, V3, v2};

/// World units are up-positive; screen units are down-positive pixels.
#[derive(Clone, Debug)]
pub struct Camera {
    /// World point at the centre of the view.
    pub focus: [Follow; 3],
    /// Turn around the vertical axis, radians.
    pub yaw: Follow,
    /// Tilt; positive looks down from above.
    pub pitch: Follow,
    /// Pixels per world unit at the focus.
    pub zoom: Follow,
    /// 0 is a flat drawing, 1 is full perspective.
    pub depth: Follow,
    /// Distance from eye to focus in world units, for perspective strength.
    pub distance: f32,
    pub viewport: V2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projected {
    pub at: V2,
    /// Pixels per world unit at this point's depth.
    pub scale: f32,
    /// Larger is farther. Sort descending to draw back to front.
    pub depth: f32,
}

impl Camera {
    pub fn new(focus: V3, zoom: f32) -> Self {
        Self {
            focus: [Follow::at(focus.x), Follow::at(focus.y), Follow::at(focus.z)],
            yaw: Follow::at(0.0),
            pitch: Follow::at(0.0),
            zoom: Follow::at(zoom),
            depth: Follow::at(0.0),
            distance: 14.0,
            viewport: v2(1.0, 1.0),
        }
    }

    pub fn project(&self, point: V3) -> Projected {
        let focus = V3 { x: self.focus[0].value, y: self.focus[1].value, z: self.focus[2].value };
        let view = (point - focus).rotate_y(self.yaw.value).rotate_x(self.pitch.value);
        let eye = self.distance.max(0.1);
        // Points at or behind the eye would flip; hold them just in front of it.
        let perspective = eye / (eye + view.z).max(eye * 0.05);
        let scale = self.zoom.value * (1.0 + (perspective - 1.0) * self.depth.value);
        Projected {
            at: v2(self.viewport.x * 0.5 + view.x * scale, self.viewport.y * 0.5 - view.y * scale),
            scale,
            depth: view.z,
        }
    }

    /// World point under a screen position, on the plane through the focus.
    pub fn unproject(&self, at: V2) -> V3 {
        let zoom = self.zoom.value.max(f32::EPSILON);
        let flat = V3 {
            x: (at.x - self.viewport.x * 0.5) / zoom,
            y: -(at.y - self.viewport.y * 0.5) / zoom,
            z: 0.0,
        };
        let turned = flat.rotate_x(-self.pitch.value).rotate_y(-self.yaw.value);
        turned + V3 { x: self.focus[0].value, y: self.focus[1].value, z: self.focus[2].value }
    }

    pub fn look_at(&mut self, point: V3) {
        self.focus[0].target = point.x;
        self.focus[1].target = point.y;
        self.focus[2].target = point.z;
    }

    /// Moves the view with the pointer: `by` is in pixels.
    pub fn pan(&mut self, by: V2) {
        let moved = self.unproject(v2(self.viewport.x * 0.5 - by.x, self.viewport.y * 0.5 - by.y));
        for (follow, value) in self.focus.iter_mut().zip([moved.x, moved.y, moved.z]) {
            follow.snap(value);
        }
    }

    pub fn orbit(&mut self, by: V2) {
        self.yaw.snap(self.yaw.value + by.x * 0.008);
        self.pitch.snap((self.pitch.value + by.y * 0.006).clamp(-0.35, 1.35));
    }

    /// Zooms so the world point under `at` stays under it.
    pub fn zoom_at(&mut self, at: V2, factor: f32, limits: (f32, f32)) {
        let before = self.unproject(at);
        self.zoom.snap((self.zoom.value * factor).clamp(limits.0, limits.1));
        let after = self.unproject(at);
        for (follow, by) in self.focus.iter_mut().zip([before.x - after.x, before.y - after.y, before.z - after.z]) {
            follow.snap(follow.value + by);
        }
    }

    /// Frames a box of world points with a margin, keeping the current angle.
    pub fn fit(&mut self, low: V3, high: V3, margin: f32) {
        self.look_at((low + high) * 0.5);
        let width = (high.x - low.x).max(0.001);
        let height = (high.y - low.y).max(0.001);
        let room = v2((self.viewport.x - margin * 2.0).max(40.0), (self.viewport.y - margin * 2.0).max(40.0));
        self.zoom.target = (room.x / width).min(room.y / height);
    }

    /// Advances every follower. Returns true while anything still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for follow in self.focus.iter_mut().chain([&mut self.yaw, &mut self.pitch, &mut self.zoom, &mut self.depth]) {
            moving |= follow.step(dt, 9.0);
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v3;

    fn camera() -> Camera {
        let mut camera = Camera::new(v3(1.0, 2.0, 0.5), 40.0);
        camera.viewport = v2(800.0, 600.0);
        camera
    }

    #[test]
    fn focus_is_centred_at_any_angle() {
        let mut camera = camera();
        camera.yaw.snap(0.7);
        camera.pitch.snap(0.4);
        camera.depth.snap(1.0);
        let centre = camera.project(v3(1.0, 2.0, 0.5));
        assert!(centre.at.distance(v2(400.0, 300.0)) < 0.01);
    }

    #[test]
    fn unproject_inverts_project_on_the_focus_plane() {
        let mut camera = camera();
        camera.yaw.snap(0.3);
        camera.pitch.snap(0.2);
        let point = camera.unproject(v2(520.0, 130.0));
        assert!(camera.project(point).at.distance(v2(520.0, 130.0)) < 0.05);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut camera = camera();
        let at = v2(610.0, 200.0);
        let before = camera.unproject(at);
        camera.zoom_at(at, 1.7, (1.0, 500.0));
        assert!(camera.project(before).at.distance(at) < 0.05);
    }
}
