//! How the tree is dressed: its species, season, ground and proportions.
//!
//! A look never changes what the tree says. Every agent keeps its limb and every tool call its cube.

/// Growth habit. All of them are drawn with the same cubes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Species {
    #[default]
    Banyan,
    Pine,
    Birch,
    Maple,
    Willow,
    Cherry,
    Acacia,
    Palm,
    Bonsai,
}

impl Species {
    pub const ALL: [Self; 9] = [
        Self::Banyan,
        Self::Pine,
        Self::Birch,
        Self::Maple,
        Self::Willow,
        Self::Cherry,
        Self::Acacia,
        Self::Palm,
        Self::Bonsai,
    ];

    /// Keeps its green leaves all year.
    pub fn evergreen(self) -> bool {
        matches!(self, Self::Pine | Self::Palm)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Season {
    Spring,
    /// The green the tree always had.
    #[default]
    Summer,
    Autumn,
    Winter,
}

impl Season {
    pub const ALL: [Self; 4] = [Self::Spring, Self::Summer, Self::Autumn, Self::Winter];

    /// `month` from 1 to 12.
    pub fn of_month(month: u32, southern: bool) -> Self {
        let month = if southern { month + 6 } else { month };
        Self::ALL[((month + 9) % 12 / 3) as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ground {
    #[default]
    Grass,
    Sand,
    Stone,
    /// A small shore with water around it.
    Water,
    /// A smaller island that ends in a point.
    Floating,
    /// A thin plain disc.
    Plate,
}

impl Ground {
    pub const ALL: [Self; 6] = [Self::Grass, Self::Sand, Self::Stone, Self::Water, Self::Floating, Self::Plate];
}

/// Small still things on the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Detail {
    Rocks,
    Tufts,
    Flowers,
    Mushrooms,
    FallenLeaves,
}

impl Detail {
    pub const ALL: [Self; 5] = [Self::Rocks, Self::Tufts, Self::Flowers, Self::Mushrooms, Self::FallenLeaves];

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// Colours a look adds to the tree's own. The app mixes each from its palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hue {
    /// Young leaves.
    Fresh,
    Needles,
    Blossom,
    BlossomLight,
    Gold,
    Orange,
    Rust,
    /// Foliage under frost.
    Frost,
    Snow,
    PaleBark,
    BarkMark,
    Sand,
    Stone,
    StoneDark,
    Water,
    WaterDeep,
    Tray,
    Tuft,
    Flower,
    Cap,
}

impl Hue {
    pub const ALL: [Self; 20] = [
        Self::Fresh,
        Self::Needles,
        Self::Blossom,
        Self::BlossomLight,
        Self::Gold,
        Self::Orange,
        Self::Rust,
        Self::Frost,
        Self::Snow,
        Self::PaleBark,
        Self::BarkMark,
        Self::Sand,
        Self::Stone,
        Self::StoneDark,
        Self::Water,
        Self::WaterDeep,
        Self::Tray,
        Self::Tuft,
        Self::Flower,
        Self::Cap,
    ];

    /// Grows in the crown, where it must not be taken for a tool call.
    pub fn is_foliage(self) -> bool {
        matches!(
            self,
            Self::Fresh
                | Self::Needles
                | Self::Blossom
                | Self::BlossomLight
                | Self::Gold
                | Self::Orange
                | Self::Rust
                | Self::Frost
                | Self::Snow
        )
    }
}

/// Everything about the tree that is taste. The default is the plain summer banyan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub species: Species,
    pub season: Season,
    pub ground: Ground,
    /// Share of the foliage that is there, from [`Look::DENSITY`].
    pub density: f32,
    /// Size of the crown next to the usual one, from [`Look::CROWN`].
    pub crown: f32,
    /// Thickness of the wood next to the usual one, from [`Look::TRUNK`].
    pub trunk: f32,
    /// Set with [`Look::with`], read with [`Look::has`].
    pub details: u8,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            species: Species::Banyan,
            season: Season::Summer,
            ground: Ground::Grass,
            density: 1.0,
            crown: 1.0,
            trunk: 1.0,
            details: 0,
        }
    }
}

impl Look {
    pub const DENSITY: (f32, f32) = (0.25, 1.0);
    pub const CROWN: (f32, f32) = (0.75, 1.25);
    pub const TRUNK: (f32, f32) = (0.6, 1.8);

    /// With every number inside its range, whatever it was made from.
    pub fn checked(self) -> Self {
        let within =
            |value: f32, (least, most): (f32, f32)| if value.is_finite() { value.clamp(least, most) } else { 1.0 };
        Self {
            density: within(self.density, Self::DENSITY),
            crown: within(self.crown, Self::CROWN),
            trunk: within(self.trunk, Self::TRUNK),
            ..self
        }
    }

    pub fn with(mut self, detail: Detail) -> Self {
        self.details |= detail.bit();
        self
    }

    pub fn has(&self, detail: Detail) -> bool {
        self.details & detail.bit() != 0
    }

    /// Share of the foliage that is left once the season took its part.
    pub(super) fn leafy(&self) -> f32 {
        if self.season == Season::Winter && !self.species.evergreen() { self.density * 0.5 } else { self.density }
    }

    /// The foliage colour of one cube. `patch` is shared by cubes near each other, `grain` is its own; both 0 to 1.
    pub(super) fn leaf(&self, patch: f32, grain: f32) -> Option<Hue> {
        let blossom = |share: f32| match () {
            () if patch * 0.7 + grain * 0.3 >= share => None,
            () if grain < 0.35 => Some(Hue::BlossomLight),
            () => Some(Hue::Blossom),
        };
        match (self.species, self.season) {
            (Species::Pine, Season::Winter) if grain < 0.25 => Some(Hue::Frost),
            (Species::Pine, Season::Spring) if grain < 0.2 => Some(Hue::Fresh),
            (Species::Pine | Species::Palm, Season::Autumn) if grain < 0.08 => Some(Hue::Gold),
            (Species::Pine, _) => Some(Hue::Needles),
            (Species::Palm, Season::Spring) if grain < 0.3 => Some(Hue::Fresh),
            (Species::Palm, _) => None,
            (Species::Cherry, Season::Spring) => blossom(0.94).or(Some(Hue::Fresh)),
            (Species::Bonsai, Season::Spring) => blossom(0.45).or(Some(Hue::Fresh)),
            (Species::Willow | Species::Birch | Species::Acacia, Season::Spring) => Some(Hue::Fresh),
            (_, Season::Spring) => blossom(0.3).or(Some(Hue::Fresh)),
            (_, Season::Summer) => None,
            (Species::Birch | Species::Willow | Species::Acacia, Season::Autumn) => match patch {
                patch if patch < 0.7 => Some(Hue::Gold),
                patch if patch < 0.85 => Some(Hue::Orange),
                _ => None,
            },
            (_, Season::Autumn) => match patch * 0.8 + grain * 0.2 {
                share if share < 0.28 => Some(Hue::Gold),
                share if share < 0.62 => Some(Hue::Orange),
                _ => Some(Hue::Rust),
            },
            (_, Season::Winter) => Some(Hue::Frost),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seasons_follow_the_months_in_both_halves_of_the_world() {
        let year = |southern| (1..=12).map(|month| Season::of_month(month, southern)).collect::<Vec<_>>();
        use Season::{Autumn, Spring, Summer, Winter};
        let north = [
            Winter, Winter, Spring, Spring, Spring, Summer, Summer, Summer, Autumn, Autumn, Autumn, Winter,
        ];
        assert_eq!(year(false), north);
        let turned: Vec<_> = north[6..].iter().chain(&north[..6]).copied().collect();
        assert_eq!(year(true), turned);
    }

    #[test]
    fn numbers_out_of_range_or_missing_are_brought_back() {
        let look = Look { density: f32::NAN, crown: 90.0, trunk: -3.0, ..Look::default() }.checked();
        assert_eq!((look.density, look.crown, look.trunk), (1.0, Look::CROWN.1, Look::TRUNK.0));
        assert_eq!(Look::default().checked(), Look::default());
    }

    #[test]
    fn details_are_kept_apart() {
        for detail in Detail::ALL {
            let look = Look::default().with(detail);
            assert!(Detail::ALL.iter().all(|other| look.has(*other) == (*other == detail)));
        }
    }
}
