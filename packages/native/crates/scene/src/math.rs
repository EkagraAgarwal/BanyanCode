//! Small vector types and seeded noise.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v2(x: f32, y: f32) -> V2 {
    V2 { x, y }
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

macro_rules! vector {
    ($name:ident { $($field:ident),+ }) => {
        impl Add for $name {
            type Output = Self;
            fn add(self, other: Self) -> Self { Self { $($field: self.$field + other.$field),+ } }
        }
        impl Sub for $name {
            type Output = Self;
            fn sub(self, other: Self) -> Self { Self { $($field: self.$field - other.$field),+ } }
        }
        impl Mul<f32> for $name {
            type Output = Self;
            fn mul(self, by: f32) -> Self { Self { $($field: self.$field * by),+ } }
        }
        impl Div<f32> for $name {
            type Output = Self;
            fn div(self, by: f32) -> Self { Self { $($field: self.$field / by),+ } }
        }
        impl Neg for $name {
            type Output = Self;
            fn neg(self) -> Self { Self { $($field: -self.$field),+ } }
        }
        impl AddAssign for $name {
            fn add_assign(&mut self, other: Self) { $(self.$field += other.$field;)+ }
        }
        impl $name {
            pub fn dot(self, other: Self) -> f32 { 0.0 $(+ self.$field * other.$field)+ }
            pub fn length(self) -> f32 { self.dot(self).sqrt() }
            /// Unit vector, or zero when there is no direction.
            pub fn normalized(self) -> Self {
                let length = self.length();
                if length <= f32::EPSILON { return Self::default(); }
                self / length
            }
            pub fn lerp(self, to: Self, t: f32) -> Self { self + (to - self) * t }
            pub fn distance(self, other: Self) -> f32 { (self - other).length() }
        }
    };
}

vector!(V2 { x, y });
vector!(V3 { x, y, z });

impl V2 {
    /// Turned a quarter turn, for offsetting a line sideways.
    pub fn perp(self) -> Self {
        v2(-self.y, self.x)
    }
}

impl V3 {
    pub fn cross(self, other: Self) -> Self {
        v3(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    pub fn rotate_y(self, angle: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        v3(self.x * cos + self.z * sin, self.y, self.z * cos - self.x * sin)
    }

    pub fn rotate_x(self, angle: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        v3(self.x, self.y * cos - self.z * sin, self.y * sin + self.z * cos)
    }
}

/// A point on the cubic through four control points.
pub fn bezier(a: V3, b: V3, c: V3, d: V3, t: f32) -> V3 {
    let u = 1.0 - t;
    a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t)
}

pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// Small, fast, seeded generator (SplitMix64). The same seed always grows the same tree.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Seeded from text, so an id always looks the same.
    pub fn from_text(text: &str) -> Self {
        // FNV-1a, because the standard hasher is not stable between runs.
        Self(
            text.bytes()
                .fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)),
        )
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0 to 1.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        lerp(low, high, self.unit())
    }
}

/// Smooth value noise in -1 to 1, used for wind.
pub fn noise(x: f32, seed: f32) -> f32 {
    let cell = x.floor();
    let hash = |n: f32| ((n * 127.1 + seed * 311.7).sin() * 43_758.547).fract();
    let t = x - cell;
    lerp(hash(cell), hash(cell + 1.0), t * t * (3.0 - 2.0 * t)).clamp(-1.0, 1.0)
}
