//! Camera handling every 3D lab view shares: turning, moving, zooming and telling a click from a drag.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use banyan_scene::Camera;
use banyan_scene::math::{V2, v2, v3};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Entity, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window, canvas, px,
};

/// The angle the code map rests at.
pub const YAW: f32 = 0.62;
pub const PITCH: f32 = 0.78;

pub struct Eye {
    pub camera: Camera,
    /// Tilt the user can reach, radians.
    pub tilt: (f32, f32),
    pub zoom: (f32, f32),
    bounds: Rc<Cell<Bounds<Pixels>>>,
    last: Instant,
    drag: Option<Drag>,
}

struct Drag {
    from: Point<Pixels>,
    last: Point<Pixels>,
    moved: bool,
}

impl Eye {
    pub fn new(yaw: f32, pitch: f32) -> Self {
        let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 80.0);
        camera.yaw.snap(yaw);
        camera.pitch.snap(pitch);
        Self {
            camera,
            tilt: (0.35, 1.45),
            zoom: (0.5, 2000.0),
            bounds: Rc::default(),
            last: Instant::now(),
            drag: None,
        }
    }

    /// False until the view was laid out once and its size is known.
    pub fn placed(&self) -> bool {
        self.bounds.get().size.width > px(10.0)
    }

    pub fn size(&self) -> V2 {
        self.camera.viewport
    }

    /// Call once per frame, first. Takes over the size of the view and gives the seconds since the last frame.
    pub fn tick(&mut self) -> f32 {
        let size = self.bounds.get().size;
        self.camera.viewport = v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        let passed = self.last.elapsed().as_secs_f32().min(0.05);
        self.last = Instant::now();
        passed
    }

    pub fn local(&self, at: Point<Pixels>) -> V2 {
        let origin = self.bounds.get().origin;
        v2(f32::from(at.x - origin.x), f32::from(at.y - origin.y))
    }

    pub fn dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.moved)
    }

    pub fn down(&mut self, event: &MouseDownEvent) {
        self.drag = Some(Drag { from: event.position, last: event.position, moved: false });
    }

    /// Turns the camera, or moves it with shift held or `turns` off. True when it changed.
    pub fn moved(&mut self, event: &MouseMoveEvent, turns: bool) -> bool {
        let Some(drag) = &mut self.drag else { return false };
        let (by, far) = (event.position - drag.last, event.position - drag.from);
        drag.moved |= f32::from(far.x).hypot(f32::from(far.y)) > 4.0;
        drag.last = event.position;
        if !drag.moved {
            return false;
        }
        let by = v2(f32::from(by.x), f32::from(by.y));
        if turns && !event.modifiers.shift {
            self.camera.orbit(by, self.tilt);
        } else {
            self.camera.pan(by);
        }
        true
    }

    /// Ends a drag. Gives the place when it was a click instead.
    pub fn up(&mut self, event: &MouseUpEvent) -> Option<V2> {
        let drag = self.drag.take()?;
        (!drag.moved).then(|| self.local(event.position))
    }

    pub fn cancel(&mut self) {
        self.drag = None;
    }

    pub fn scroll(&mut self, event: &ScrollEvent) {
        let by = f32::from(event.delta.pixel_delta(px(20.)).y);
        self.camera.zoom_at(self.local(event.position), (by * 0.004).exp(), self.zoom);
    }

    /// A canvas filling its parent that keeps track of its own size and draws the view again when that changes.
    pub fn canvas<V: 'static, F: FnOnce(Point<Pixels>, &mut Window, &mut App) + 'static>(
        &self,
        view: Entity<V>,
        paint: F,
    ) -> impl IntoElement + use<V, F> {
        let known = self.bounds.clone();
        canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| view.update(cx, |_, cx| cx.notify()));
                }
            },
            move |bounds, _, window, cx| paint(bounds.origin, window, cx),
        )
        .absolute()
        .size_full()
    }
}
