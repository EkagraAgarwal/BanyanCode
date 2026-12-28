//! The scheme being made, its history, and the checks that say whether it can be read.

use std::collections::BTreeMap;

use crate::own::studio::colour::{self, Hex, Vision};
use crate::settings::CustomScheme;
use crate::theme::{self, Palette, ROLES};

/// The ten colours everything else is mixed from: file key, label, palette role and what it does.
pub const SEEDS: [(&str, &str, &str, &str); 10] = [
    ("window", "Window", "bg", "The background. Panels and lines are mixed from it."),
    ("text", "Text", "text", "Words. Secondary text and hints are paler versions."),
    ("main_action", "Main action", "accent", "The one button that matters most."),
    ("edits", "Edits", "leaf", "Edits, success, added lines and leaves."),
    ("active", "Active now", "lime", "Working agents, selection and focus."),
    ("reading", "Reading", "sky", "Files read, searches and links."),
    ("web", "Web", "violet", "Pages fetched from the web."),
    ("attention", "Needs you", "amber", "Questions and warnings."),
    ("error", "Errors", "coral", "Failures and removed lines."),
    ("wood", "Wood", "wood", "The tree's trunk, and commands."),
];

const WOOD: usize = 9;

/// Which of the ten a palette role is, when it is one of them. The wood is always mixed.
pub fn seed_of(role: &str) -> Option<usize> {
    SEEDS[..WOOD].iter().position(|seed| seed.2 == role)
}

pub fn label(role: &str) -> &'static str {
    ROLES.iter().find(|(key, _)| *key == role).map_or("Colour", |(_, label)| label)
}

/// The palette's own name for a role, so it can be kept.
pub fn known(role: &str) -> Option<&'static str> {
    ROLES.iter().map(|(key, _)| *key).find(|key| *key == role)
}

/// The seed a mixed role mostly comes from, and how to say so.
pub fn origin(role: &str) -> (usize, &'static str) {
    match role {
        "raised" | "lifted" | "line" | "line_strong" => (0, "Mixed from Window with a little Text."),
        "muted" | "faint" => (1, "Mixed from Text with a little Window."),
        "moss" | "foliage" | "grass" => (3, "Mixed from Edits and Window."),
        "added" => (3, "Mixed from Window with a little Edits."),
        "removed" => (8, "Mixed from Window with a little Errors."),
        "sky_light" => (5, "Mixed from Reading and Text."),
        "bark" | "wood" | "soil" => (WOOD, "Mixed from Wood."),
        _ => (seed_of(role).unwrap_or(0), ""),
    }
}

/// One mode: ten colours, and the mixed ones the user wants to be something else.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub dark: bool,
    pub seeds: [Hex; 10],
    pub own: BTreeMap<&'static str, Hex>,
}

impl Side {
    pub fn new(seeds: [Hex; 10], dark: bool) -> Self {
        Self { dark, seeds, own: BTreeMap::new() }
    }

    pub fn from_palette(palette: &Palette) -> Self {
        // In light mode commands are darker than the wood, so the seed is read from the wood itself.
        let wood = if palette.dark { palette.bark } else { palette.wood };
        let mut seeds = SEEDS.map(|seed| palette.get(seed.2).map_or(0, colour::hex));
        seeds[WOOD] = colour::hex(wood);
        let mut side = Self::new(seeds, palette.dark);
        let mixed = side.palette();
        for (role, _) in ROLES {
            let (Some(is), Some(would)) = (palette.get(role), mixed.get(role)) else { continue };
            if colour::hex(is) != colour::hex(would) {
                side.own.insert(role, colour::hex(is));
            }
        }
        side
    }

    pub fn palette(&self) -> Palette {
        let mut palette = Palette::from_seeds(self.seeds, self.dark);
        for (role, hex) in &self.own {
            palette.set(role, colour::hsla(*hex));
        }
        palette
    }

    pub fn get(&self, role: &str) -> Hex {
        self.palette().get(role).map_or(0, colour::hex)
    }

    pub fn set(&mut self, role: &'static str, hex: Hex) {
        match seed_of(role) {
            Some(seed) => self.seeds[seed] = hex,
            None => {
                self.own.insert(role, hex);
            }
        }
    }

    pub fn fill(&mut self) {
        self.seeds = colour::fill(self.seeds[0], self.seeds[2]);
        self.own.clear();
        self.fix_all();
    }

    pub fn counterpart(&self) -> Self {
        let (window, action) = colour::counterpart(self.seeds[0], self.seeds[2]);
        let mut other = Self::new([window; 10], !self.dark);
        other.seeds[2] = action;
        other.fill();
        other
    }

    /// Every place where one colour has to be seen on another.
    pub fn report(&self) -> Vec<Check> {
        let palette = self.palette();
        let hex = |role: &str| palette.get(role).map_or(0, colour::hex);
        let check = |front, back, goal| Check { front, back, goal, ratio: colour::ratio(hex(front), hex(back)) };
        let mut checks = Vec::new();
        for front in ["text", "muted", "faint"] {
            checks.extend(["bg", "raised", "lifted"].map(|back| check(front, back, TEXT)));
        }
        checks.push(check("bg", "accent", TEXT));
        checks.extend(["added", "removed"].map(|back| check("text", back, TEXT)));
        for front in ["lime", "moss", "leaf", "sky", "amber", "coral"] {
            checks.extend(
                [("bg", TEXT), ("raised", TEXT), ("lifted", MARK)].map(|(back, goal)| check(front, back, goal)),
            );
        }
        for front in ["sky_light", "violet", "bark"] {
            checks.extend(["bg", "raised", "lifted"].map(|back| check(front, back, MARK)));
        }
        checks.push(check("accent", "bg", MARK));
        checks.push(check("leaf", "added", MARK));
        checks.push(check("coral", "removed", MARK));
        checks
    }

    /// Repairs one failure by changing the lightness of one colour. False when no lightness is enough.
    pub fn fix(&mut self, check: &Check) -> bool {
        let lighter = colour::is_dark(self.seeds[0]);
        let (front, back) = (self.get(check.front), self.get(check.back));
        // The words stay as they are and what they sit on moves, where that costs less.
        let (moved, color, against, lighter) = match (check.front, check.back) {
            ("bg", accent) => ("accent", self.get(accent), front, lighter),
            ("text", "added") => ("added", back, front, !lighter),
            ("text", "removed") => ("removed", back, front, !lighter),
            (front_role, _) => (front_role, front, back, lighter),
        };
        let Some(color) = colour::nudge(color, against, check.goal, lighter) else { return false };
        let Some(moved) = known(moved) else { return false };
        self.set(moved, color);
        true
    }

    /// Repairs what can be repaired and says how many failures are left.
    pub fn fix_all(&mut self) -> usize {
        // One repair can move a surface that is mixed from the same colour, so look again.
        for _ in 0..12 {
            let failing: Vec<_> = self.report().into_iter().filter(|check| !check.passes()).collect();
            if failing.is_empty() {
                return 0;
            }
            let before = self.clone();
            for check in failing {
                let now = Check { ratio: colour::ratio(self.get(check.front), self.get(check.back)), ..check };
                if !now.passes() {
                    self.fix(&now);
                }
            }
            if *self == before {
                break;
            }
        }
        self.report().iter().filter(|check| !check.passes()).count()
    }

    /// Pairs whose difference carries meaning but nearly disappears for this way of seeing.
    pub fn lookalikes(&self, vision: Vision) -> Vec<(&'static str, &'static str)> {
        let pairs = [("leaf", "coral"), ("leaf", "amber"), ("amber", "coral"), ("lime", "amber"), ("lime", "leaf")];
        let seen = |role| vision.see(self.get(role));
        pairs.into_iter().filter(|(a, b)| colour::difference(seen(a), seen(b)) < 0.06).collect()
    }
}

/// WCAG AA: 4.5 for words, 3 for marks and icons.
pub const TEXT: f32 = 4.5;
pub const MARK: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Check {
    pub front: &'static str,
    pub back: &'static str,
    pub goal: f32,
    pub ratio: f32,
}

impl Check {
    pub fn passes(&self) -> bool {
        self.ratio >= self.goal
    }

    pub fn name(&self) -> String {
        if self.back == "accent" {
            return "Main button label".to_owned();
        }
        let back = match self.back {
            "bg" => "window",
            "raised" => "panels",
            "lifted" => "selected rows",
            "added" => "added lines",
            _ => "removed lines",
        };
        format!("{} on {back}", label(self.front))
    }
}

/// Both modes of the scheme being made.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub dark: Side,
    pub light: Side,
}

impl Draft {
    pub fn side(&self, dark: bool) -> &Side {
        if dark { &self.dark } else { &self.light }
    }

    pub fn side_mut(&mut self, dark: bool) -> &mut Side {
        if dark { &mut self.dark } else { &mut self.light }
    }

    pub fn from_palettes(dark: &Palette, light: &Palette) -> Self {
        Self { dark: Side::from_palette(dark), light: Side::from_palette(light) }
    }

    /// A readable scheme that follows from the seed.
    pub fn shuffled(seed: u64) -> Self {
        let (window, action) = colour::Dice(seed).pair();
        let mut dark = Side::new([window; 10], true);
        dark.seeds[2] = action;
        dark.fill();
        let light = dark.counterpart();
        Self { dark, light }
    }

    pub fn scheme(&self, name: &str) -> CustomScheme {
        let colors = |side: &Side| {
            let palette = side.palette();
            ROLES.iter().filter_map(|(role, _)| Some(((*role).to_owned(), theme::to_hex(palette.get(role)?)))).collect()
        };
        CustomScheme { name: name.to_owned(), dark: colors(&self.dark), light: colors(&self.light) }
    }
}

/// Undo and redo. Changes that belong together, like one drag on a slider, count as one step.
pub struct History<T> {
    past: Vec<T>,
    future: Vec<T>,
    last: Option<(String, f64)>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { past: Vec::new(), future: Vec::new(), last: None }
    }
}

const STEPS: usize = 200;
const TOGETHER_MS: f64 = 800.0;

impl<T: Clone + PartialEq> History<T> {
    /// Call before a change. `what` names the thing that changes, `now` is in milliseconds.
    pub fn keep(&mut self, before: &T, what: &str, now: f64) {
        let same = self.last.as_ref().is_some_and(|(last, at)| last == what && now - at < TOGETHER_MS);
        self.last = Some((what.to_owned(), now));
        self.future.clear();
        if same && !self.past.is_empty() {
            return;
        }
        self.past.push(before.clone());
        if self.past.len() > STEPS {
            self.past.remove(0);
        }
    }

    pub fn undo(&mut self, now: &T) -> Option<T> {
        self.last = None;
        let back = self.past.pop()?;
        self.future.push(now.clone());
        Some(back)
    }

    pub fn redo(&mut self, now: &T) -> Option<T> {
        self.last = None;
        let next = self.future.pop()?;
        self.past.push(now.clone());
        Some(next)
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::theme::SCHEMES;

    #[test]
    fn every_built_in_scheme_is_read_back_exactly_with_nothing_set_apart() {
        for scheme in SCHEMES {
            for dark in [true, false] {
                let palette = scheme.palette(dark);
                let side = Side::from_palette(&palette);
                assert!(side.own.is_empty(), "{} {dark}: {:?}", scheme.id, side.own);
                assert_eq!(side.palette(), palette);
            }
        }
    }

    #[test]
    fn a_saved_scheme_opens_as_the_same_draft() {
        let mut draft = Draft::shuffled(3);
        draft.dark.set("raised", 0x202428);
        let mut settings = Settings::default();
        settings.custom_schemes.push(draft.scheme("Mine"));
        let open = |dark| theme::scheme_palette(&settings, "own:Mine", dark);
        assert_eq!(Draft::from_palettes(&open(true), &open(false)), draft);
    }

    #[test]
    fn fixing_all_leaves_nothing_unreadable_in_any_scheme_or_proposal() {
        let mut sides: Vec<Side> = SCHEMES
            .iter()
            .flat_map(|scheme| [true, false].map(|dark| Side::from_palette(&scheme.palette(dark))))
            .collect();
        for seed in 0..60 {
            let draft = Draft::shuffled(seed);
            sides.extend([draft.dark, draft.light]);
        }
        for side in &mut sides {
            assert_eq!(side.fix_all(), 0, "{side:?}");
        }
    }

    #[test]
    fn a_fix_repairs_its_own_failure_and_keeps_the_window() {
        let mut side = Side::from_palette(&SCHEMES[0].palette(true));
        side.set("coral", 0x5a2020);
        let failing: Vec<_> =
            side.report().into_iter().filter(|check| check.front == "coral" && !check.passes()).collect();
        assert_eq!(failing.len(), 4);
        assert!(side.fix(&failing[0]));
        let after = side.report().into_iter().find(|check| (check.front, check.back) == ("coral", "bg")).unwrap();
        assert!(after.passes() && after.ratio < 4.7, "{after:?}");
        assert_eq!(side.seeds[0], 0x181818);
    }

    #[test]
    fn a_window_no_text_can_be_read_on_is_reported_and_never_loops() {
        for window in [0x6f6f6f, 0x757575, 0x808080] {
            let mut side = Side::from_palette(&SCHEMES[0].palette(true));
            side.seeds[0] = window;
            let left = side.fix_all();
            assert_eq!(left, side.report().iter().filter(|check| !check.passes()).count());
        }
    }

    #[test]
    fn red_and_green_that_look_alike_are_named() {
        let mut side = Side::from_palette(&SCHEMES[0].palette(true));
        side.set("leaf", 0x8f8f40);
        side.set("coral", 0xb08040);
        assert!(side.lookalikes(Vision::Deuteranopia).contains(&("leaf", "coral")));
        assert!(!side.lookalikes(Vision::Normal).contains(&("leaf", "coral")));
    }

    #[test]
    fn history_joins_a_drag_and_forgets_the_future_after_a_change() {
        let mut history = History::default();
        history.keep(&1, "window", 0.0);
        history.keep(&2, "window", 100.0);
        history.keep(&3, "text", 200.0);
        assert_eq!(history.undo(&4), Some(3));
        assert_eq!(history.undo(&3), Some(1));
        assert_eq!(history.undo(&1), None);
        assert_eq!(history.redo(&1), Some(3));
        assert!(history.can_redo());
        history.keep(&3, "text", 300.0);
        assert!(!history.can_redo() && history.can_undo());
    }
}
