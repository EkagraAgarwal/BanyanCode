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
    pub fn step(&mut self, dt: f32, speed: f32) -> bool {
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
}
