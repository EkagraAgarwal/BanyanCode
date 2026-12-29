//! Easing and springs. Every function is pure in time.

/// Starts fast, settles gently.
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Overshoots slightly before settling at 1, for things that sprout.
pub fn sprout(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        return 1.0;
    }
    1.0 - (-6.0 * t).exp() * (9.0 * t).cos()
}

/// Bell curve around zero.
pub fn bell(distance: f32, width: f32) -> f32 {
    if width <= 0.0 {
        return 0.0;
    }
    (-(distance * distance) / (2.0 * width * width)).exp()
}

/// 0 before `start`, 1 after `start + length`, linear between. All in seconds.
pub fn progress(now: f32, start: f32, length: f32) -> f32 {
    if length <= 0.0 {
        return if now >= start { 1.0 } else { 0.0 };
    }
    ((now - start) / length).clamp(0.0, 1.0)
}

/// The longest span one frame of animation may claim. Longer gaps (a hitch, a
/// window that stopped drawing) are not owed in full: a quarter of a second of
/// motion is enough to land smoothly when drawing resumes.
const MAX_FRAME_DT: f32 = 0.25;

/// How much real time a frame runs. Slow frames keep their full span (up to
/// [`MAX_FRAME_DT`]) so motion runs at the right speed however often the app
/// draws; negative and broken spans run nothing.
pub fn frame_dt(elapsed: f32) -> f32 {
    if elapsed.is_finite() { elapsed.clamp(0.0, MAX_FRAME_DT) } else { 0.0 }
}

/// A critically damped follower: moves toward its target without overshoot,
/// frame-rate independent, and says when it has arrived so the app can stop drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Follow {
    pub value: f32,
    pub target: f32,
    velocity: f32,
}

impl Follow {
    pub fn at(value: f32) -> Self {
        Self { value, target: value, velocity: 0.0 }
    }

    pub fn snap(&mut self, value: f32) {
        *self = Self::at(value);
    }

    /// Advances by `dt` seconds. `speed` is roughly how many times a second it closes the gap.
    /// Returns true while still moving.
    /// A long frame is stepped in slices no longer than a sixtieth of a second,
    /// so a slow frame lands where fast frames would have: the same easing over
    /// the same time, whatever the frame step.
    pub fn step(&mut self, dt: f32, speed: f32) -> bool {
        const SLICE: f32 = 1.0 / 60.0;
        let slices = if dt > SLICE { (dt / SLICE).ceil() as u32 } else { 1 };
        let slice = dt / slices as f32;
        let mut moving = true;
        for _ in 0..slices {
            moving = self.slice(slice, speed);
            if !moving {
                break;
            }
        }
        moving
    }

    fn slice(&mut self, dt: f32, speed: f32) -> bool {
        let gap = self.value - self.target;
        let push = (self.velocity + speed * gap) * dt;
        let decay = (-speed * dt).exp();
        self.velocity = (self.velocity - speed * push) * decay;
        self.value = self.target + (gap + push) * decay;
        let tolerance = 0.0005 * (self.target.abs() * 0.1).max(1.0);
        if (self.value - self.target).abs() < tolerance && self.velocity.abs() < tolerance * 10.0 {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follower_arrives_and_stops() {
        let mut follow = Follow::at(0.0);
        follow.target = 100.0;
        let steps = (0..600).take_while(|_| follow.step(1.0 / 60.0, 12.0)).count();
        assert_eq!(follow.value, 100.0);
        assert!(steps < 120, "took {steps} frames");
    }

    #[test]
    fn follower_does_not_jump_the_last_stretch() {
        for target in [1.0, 40.0, 700.0] {
            let mut follow = Follow::at(0.0);
            follow.target = target;
            let mut before = 0.0;
            while follow.step(1.0 / 60.0, 9.0) {
                before = follow.value;
            }
            assert!(target - before < target.max(40.0) * 0.0001, "jumped {} to {target}", target - before);
        }
    }

    #[test]
    fn follower_is_frame_rate_independent() {
        let run = |rate: usize| {
            let mut follow = Follow::at(0.0);
            follow.target = 1.0;
            (0..rate / 4).for_each(|_| {
                follow.step(1.0 / rate as f32, 10.0);
            });
            follow.value
        };
        assert!((run(60) - run(240)).abs() < 0.01);
    }

    #[test]
    fn follower_matches_at_a_slower_frame_step() {
        let run = |step: f32, time: f32, speed: f32| {
            let mut follow = Follow::at(0.0);
            follow.target = 1.0;
            let mut left = time;
            while left > 0.0 {
                follow.step(frame_dt(step.min(left)), speed);
                left -= step;
            }
            follow.value
        };
        for (time, speed) in [(0.5, 9.0), (1.0, 12.0), (2.0, 4.0)] {
            let fast = run(1.0 / 60.0, time, speed);
            let slow = run(0.1, time, speed);
            assert!((fast - slow).abs() < 0.01, "after {time}s at speed {speed}: 60 fps {fast}, slow {slow}");
        }
    }

    #[test]
    fn frame_dt_keeps_slow_frames_honest() {
        assert_eq!(frame_dt(1.0 / 60.0), 1.0 / 60.0);
        assert_eq!(frame_dt(0.1), 0.1);
        assert_eq!(frame_dt(5.0), 0.25);
        assert_eq!(frame_dt(-1.0), 0.0);
        assert_eq!(frame_dt(f32::NAN), 0.0);
    }
}
