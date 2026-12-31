//! Colours by role, and how they map onto the component kit's theme.

use std::collections::BTreeMap;
use std::sync::Arc;

use banyan_client::{RunState, ToolKind};
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry, ThemeTokens};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Div, ElementId, Global, Hsla, Pixels, Rgba, Role, SharedString, Stateful, StyleRefinement, TestSupportExt,
    Window, WindowBackgroundAppearance, div, px, rgb,
};

use banyan_scene::tree::Role as SceneRole;

use crate::settings::{Appearance, CustomScheme, Settings, TreeSeason};

/// Declares the palette once, so settings can list and edit every role by name.
macro_rules! palette {
    ($($(#[$doc:meta])* $role:ident: $label:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            pub dark: bool,
            /// Corner sizes from the radius setting. Not a colour role.
            pub corners: Corners,
            $($(#[$doc])* pub $role: Hsla,)*
        }

        /// Every role a user can recolour: its key in the settings file and its label.
        pub const ROLES: &[(&str, &str)] = &[$((stringify!($role), $label)),*];

        impl Palette {
            pub fn get(&self, role: &str) -> Option<Hsla> {
                match role {
                    $(stringify!($role) => Some(self.$role),)*
                    _ => None,
                }
            }

            pub fn set(&mut self, role: &str, color: Hsla) {
                match role {
                    $(stringify!($role) => self.$role = color,)*
                    _ => {}
                }
            }
        }
    };
}

palette! {
    /// The window itself. Always solid: mix and fade towards this one.
    bg: "Window",
    /// Bars, cards and menus.
    raised: "Panels",
    /// Hovered or selected rows, inputs and chips.
    lifted: "Selected rows",
    line: "Thin lines",
    line_strong: "Borders",
    text: "Text",
    muted: "Secondary text",
    faint: "Hints",
    /// The main button.
    accent: "Main action",
    /// Edits and success.
    leaf: "Edits",
    /// What is happening now: selection, playhead, working agents.
    lime: "Active now",
    moss: "Finished",
    sky: "Reading",
    sky_light: "Searching",
    violet: "Web",
    amber: "Needs you",
    coral: "Errors",
    bark: "Commands",
    wood: "Wood",
    foliage: "Leaves",
    grass: "Grass",
    soil: "Soil",
    added: "Added lines",
    removed: "Removed lines",
}

/// Corner sizes, all from the one radius setting. At 0 every size is square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners {
    pub small: Pixels,
    pub normal: Pixels,
    pub large: Pixels,
}

impl Corners {
    pub fn from_setting(radius: f32) -> Self {
        let base = radius.clamp(0.0, 16.0);
        Self { small: px(base * 0.5), normal: px(base), large: px(base * 1.5) }
    }
}

impl Default for Corners {
    fn default() -> Self {
        Self::from_setting(4.0)
    }
}

type ToggleClick = Arc<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// A square-cornered switch. The kit switch turns into a pill at radius 4 and up, so our own
/// track takes its corners from the setting too. The callback gets the next checked value.
pub fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    p: Palette,
    on_click: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_click: ToggleClick = Arc::new(on_click);
    let thumb =
        div().size(px(14.)).rounded(p.corners.small).flex_none().bg(p.bg).when(checked, |thumb| thumb.ml_auto());
    div()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(checked)
        .tab_index(0)
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded(p.corners.normal)
        .border_1()
        .border_color(p.line_strong)
        .bg(if checked { p.accent } else { p.line_strong })
        .when(disabled, |toggle| toggle.opacity(0.45).cursor_not_allowed())
        .when(!disabled, |toggle| toggle.cursor_pointer().focus_visible(|toggle| toggle.border_color(p.lime)))
        .child(thumb)
        // Enter and Space reach on_click through the keyboard click GPUI sends a focused element.
        .when(!disabled, |toggle| toggle.on_click(move |_, window, cx| on_click(!checked, window, cx)))
}

/// A built-in colour scheme: ten colours each for dark and light, the rest derived.
/// Order: window, text, main action, edits, active, reading, web, attention, error, wood.
pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    dark: [u32; 10],
    light: [u32; 10],
}

pub const SCHEMES: &[Scheme] = &[
    Scheme {
        id: "neutral",
        name: "Neutral",
        dark: [0x181818, 0xececec, 0xececec, 0x7cc38a, 0x7ab0ff, 0x8fb8cc, 0xb3a0e0, 0xe0b15c, 0xec8075, 0xb5a08a],
        light: [0xffffff, 0x1a1a1a, 0x1a1a1a, 0x2c7a45, 0x1f66d0, 0x2f6b85, 0x6a4bb5, 0x8a5b10, 0xb03a30, 0x9a8469],
    },
    Scheme {
        id: "banyan",
        name: "Banyan",
        dark: [0x0a0e0b, 0xdce5d8, 0x7fd68a, 0x7fd68a, 0xc8f27c, 0x8cc4e8, 0xb9a2e8, 0xe8b15a, 0xee8478, 0xc4a078],
        light: [0xf7f6f0, 0x1e2a22, 0x2f7a44, 0x2f7a44, 0x4f7a1c, 0x24618c, 0x6b4bb8, 0x8a5a12, 0xa83f35, 0xa98257],
    },
    Scheme {
        id: "tide",
        name: "Tide",
        dark: [0x0a1016, 0xdbe6ee, 0x5fc7c0, 0x5fc7c0, 0x8be9fd, 0x7fb4f5, 0xb8a4f0, 0xf0b866, 0xf08a86, 0xa99a86],
        light: [0xf3f7f9, 0x17242d, 0x0f6f76, 0x0f6f76, 0x0b6a94, 0x2a5db0, 0x6a4fb5, 0x87590f, 0xa93c3c, 0x8f7d68],
    },
    Scheme {
        id: "blossom",
        name: "Blossom",
        dark: [0x140e13, 0xf0e2ea, 0xf29bbd, 0xf29bbd, 0xffc2d6, 0x9cc0f0, 0xc9a6f2, 0xf2bd6d, 0xff8f80, 0xb98d7f],
        light: [0xfcf5f7, 0x2e1c26, 0xa8396b, 0xa8396b, 0xb03a62, 0x2f5f9e, 0x7a48b0, 0x8a5a10, 0xb03a2c, 0x9c7468],
    },
    Scheme {
        id: "autumn",
        name: "Autumn",
        dark: [0x13100c, 0xece2d4, 0xe59a55, 0xe59a55, 0xffcf6b, 0x8db9cf, 0xc3a0d8, 0xf0c04f, 0xe9776a, 0xb58a63],
        light: [0xf9f5ee, 0x2b2118, 0x9a4f12, 0x9a4f12, 0x8a5b00, 0x2c627c, 0x74479a, 0x855c00, 0xa53a2e, 0x96704d],
    },
    Scheme {
        id: "dusk",
        name: "Dusk",
        dark: [0x100f18, 0xe3e1f0, 0x9d95f5, 0x9d95f5, 0xcfc6ff, 0x86b8f2, 0xd69bea, 0xeab566, 0xf08793, 0x9c8fa8],
        light: [0xf6f5fb, 0x211f33, 0x5046b8, 0x5046b8, 0x5a3fc0, 0x2b5fa6, 0x8a3fa6, 0x855a12, 0xa93a4c, 0x7f7290],
    },
    Scheme {
        id: "contrast",
        name: "High contrast",
        dark: [0x000000, 0xffffff, 0xffffff, 0x6dff8b, 0xe6ff3d, 0x7cc8ff, 0xd3b2ff, 0xffc64a, 0xff8a7a, 0xe0b27c],
        light: [0xffffff, 0x000000, 0x000000, 0x006622, 0x3c5c00, 0x00427a, 0x4b1f99, 0x6b4200, 0x8f1409, 0x6e4a22],
    },
];

fn mix(from: Hsla, to: Hsla, share: f32) -> Hsla {
    let (a, b) = (from.to_rgb(), to.to_rgb());
    let blend = |a: f32, b: f32| a + (b - a) * share;
    Rgba { r: blend(a.r, b.r), g: blend(a.g, b.g), b: blend(a.b, b.b), a: 1.0 }.into()
}

impl Scheme {
    pub fn find(id: &str) -> &'static Scheme {
        SCHEMES.iter().find(|scheme| scheme.id == id).unwrap_or(&SCHEMES[0])
    }

    pub fn palette(&self, dark: bool) -> Palette {
        Palette::from_seeds(if dark { self.dark } else { self.light }, dark)
    }
}

impl Palette {
    /// Mixes every other colour from the ten of a [`Scheme`], in the same order.
    pub fn from_seeds(seeds: [u32; 10], dark: bool) -> Self {
        let [bg, text, accent, leaf, lime, sky, violet, amber, coral, bark] = seeds.map(|hex| Hsla::from(rgb(hex)));
        Self {
            dark,
            corners: Corners::default(),
            bg,
            raised: mix(bg, text, 0.035),
            lifted: mix(bg, text, 0.075),
            line: mix(bg, text, 0.11),
            line_strong: mix(bg, text, 0.19),
            text,
            muted: mix(text, bg, 0.2),
            faint: mix(text, bg, if dark { 0.38 } else { 0.32 }),
            accent,
            leaf,
            lime,
            moss: mix(leaf, bg, if dark { 0.42 } else { 0.12 }),
            sky,
            sky_light: mix(sky, text, 0.3),
            violet,
            amber,
            coral,
            bark: if dark { bark } else { mix(bark, text, 0.35) },
            wood: mix(bark, bg, if dark { 0.3 } else { 0.0 }),
            foliage: mix(leaf, bg, if dark { 0.42 } else { 0.25 }),
            grass: mix(leaf, bg, 0.52),
            soil: mix(bark, bg, if dark { 0.55 } else { 0.2 }),
            added: mix(bg, leaf, 0.16),
            removed: mix(bg, coral, 0.18),
        }
    }

    pub fn of(cx: &App) -> Self {
        cx.try_global::<Active>().map_or_else(|| SCHEMES[0].palette(true), |active| active.0)
    }

    /// A surface colour that lets the window backdrop through when the user wants that.
    pub fn sheer(color: Hsla, cx: &App) -> Hsla {
        color.opacity(Settings::get(cx).window.surface_opacity())
    }

    pub fn tool(&self, kind: ToolKind) -> Hsla {
        match kind {
            ToolKind::Read => self.sky,
            ToolKind::Search => self.sky_light,
            ToolKind::Edit => self.leaf,
            ToolKind::Shell => self.bark,
            ToolKind::Verify => self.lime,
            ToolKind::Web => self.violet,
            ToolKind::Agent => self.moss,
            ToolKind::Other => self.muted,
        }
    }

    pub fn run(&self, run: RunState) -> Hsla {
        match run {
            RunState::Thinking | RunState::Writing | RunState::Working => self.lime,
            RunState::Retrying => self.amber,
            RunState::Failed => self.coral,
            RunState::Interrupted => self.faint,
            RunState::Idle => self.moss,
        }
    }
}

/// One row per scene colour role, including the animals.
pub const SCENE_ROLES: usize = 22;

/// Where a role and flower pick sit in the scene colour table.
pub fn scene_row(role: SceneRole, pick: u8) -> usize {
    match role {
        SceneRole::Grass => 0,
        SceneRole::Soil => 1,
        SceneRole::Stone => 2,
        SceneRole::Sand => 3,
        SceneRole::Wood | SceneRole::Shell => 4,
        SceneRole::Foliage | SceneRole::Edit => 5,
        SceneRole::Water => 6,
        SceneRole::Flower => 7 + (pick.min(2) as usize),
        SceneRole::Dry => 10,
        SceneRole::Signal | SceneRole::Read => 11,
        SceneRole::Attention => 12,
        SceneRole::Sap | SceneRole::Verify => 13,
        SceneRole::Error => 14,
        SceneRole::Worker | SceneRole::Agent => 15,
        SceneRole::Search => 16,
        SceneRole::Web => 9,
        SceneRole::Bird => 17,
        SceneRole::Fox => 18,
        SceneRole::Turtle => 19,
        SceneRole::Fish => 20,
        SceneRole::Rabbit => 21,
    }
}

/// Colours for the tree and its islands: every role in three tones (`pick`),
/// each tone shaded for the top, 0.8 side and 0.62 side faces.
/// Separate from the interface palette so the tree keeps its own look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneColours {
    pub tones: [[[Hsla; 3]; 3]; SCENE_ROLES],
}

const FACE_LIGHT: [f32; 3] = [1.0, 0.8, 0.62];

fn scene_tones(bases: [[u32; 3]; 17]) -> [[[Hsla; 3]; 3]; 17] {
    let mut tones = [[[Hsla::default(); 3]; 3]; 17];
    for (ix, base) in bases.iter().enumerate() {
        for (pick, hex) in base.iter().enumerate() {
            let c = rgb(*hex);
            for (face, light) in FACE_LIGHT.iter().enumerate() {
                tones[ix][pick][face] = Rgba { r: c.r * light, g: c.g * light, b: c.b * light, a: c.a }.into();
            }
        }
    }
    tones
}

const ANIMAL_BASES: [[u32; 3]; 5] = [
    [0x4f9fe8, 0xf2c94c, 0x2e5f9e],
    [0xe08a3c, 0xf2e2c4, 0x5a3a28],
    [0xc08f45, 0x94652f, 0xa8d860],
    [0xf08a34, 0xf6c45c, 0xc75a28],
    [0xc9b9a6, 0xe3d8ca, 0xb39c86],
];

fn pad_animals(base: [[[Hsla; 3]; 3]; 17]) -> [[[Hsla; 3]; 3]; SCENE_ROLES] {
    let mut tones = [[[Hsla::default(); 3]; 3]; SCENE_ROLES];
    for (ix, row) in base.iter().enumerate() {
        tones[ix] = *row;
    }
    for (animal, bases) in ANIMAL_BASES.iter().enumerate() {
        for (pick, hex) in bases.iter().enumerate() {
            let c = rgb(*hex);
            for (face, light) in FACE_LIGHT.iter().enumerate() {
                tones[17 + animal][pick][face] = Rgba { r: c.r * light, g: c.g * light, b: c.b * light, a: c.a }.into();
            }
        }
    }
    tones
}

/// Three tones around a middle colour, for the simpler colour choices.
fn mid_tones(mids: [u32; 17]) -> [[[Hsla; 3]; 3]; 17] {
    let mut tones = [[[Hsla::default(); 3]; 3]; 17];
    for (ix, mid) in mids.iter().enumerate() {
        let c = rgb(*mid);
        for (pick, f) in [1.3f32, 1.0, 0.75].iter().enumerate() {
            for (face, light) in FACE_LIGHT.iter().enumerate() {
                let k = (f * light).min(1.6);
                tones[ix][pick][face] =
                    Rgba { r: (c.r * k).min(1.0), g: (c.g * k).min(1.0), b: (c.b * k).min(1.0), a: c.a }.into();
            }
        }
    }
    tones
}

fn tone3(base: Hsla) -> [[Hsla; 3]; 3] {
    let c = base.to_rgb();
    [1.3f32, 1.0, 0.75].map(|f| {
        FACE_LIGHT.map(|light| {
            let k = (f * light).min(1.6);
            Rgba { r: (c.r * k).min(1.0), g: (c.g * k).min(1.0), b: (c.b * k).min(1.0), a: c.a }.into()
        })
    })
}

impl SceneColours {
    /// Deep forest: the default tree colours, dark readable on white or black.
    pub fn deep_forest() -> Self {
        Self {
            tones: pad_animals(scene_tones([
                [0x247d66, 0x1c6858, 0x155a4e],
                [0x6d4733, 0x55382a, 0x412a21],
                [0x6a7684, 0x525e6c, 0x3f4a57],
                [0xd8c79a, 0xbfae82, 0xa08f68],
                [0xa56c40, 0x7e5131, 0x5b3a25],
                [0x7fdc74, 0x46bb6c, 0x2a965e],
                [0x4a9ade, 0x3a80c6, 0x2c68a8],
                [0xff6f7d, 0xe8566b, 0xcc4259],
                [0x6faaff, 0x4f8ceb, 0x3a70cf],
                [0xc28fff, 0xa56ff0, 0x8956d6],
                [0x8d7d42, 0x75673a, 0x5f5333],
                [0x7fd4ff, 0x46adf0, 0x2b8ad4],
                [0xffd24d, 0xf6ab2c, 0xd98a1f],
                [0x7ee26b, 0x4cc65c, 0x33a84d],
                [0xff7268, 0xee504a, 0xcf3a39],
                [0xeeeade, 0xd6d1c1, 0xb8b19f],
                [0xc4e8fa, 0x9dd3ef, 0x7bb9dc],
            ])),
        }
    }

    pub fn for_choice(choice: crate::settings::TreeColours, palette: &Palette) -> Self {
        use crate::settings::TreeColours;
        match choice {
            TreeColours::DeepForest => Self::deep_forest(),
            TreeColours::DarkGrass => Self {
                tones: pad_animals(mid_tones([
                    0x356b43, 0x6b4a2f, 0x7a8288, 0xd8c79a, 0x8a5a33, 0x6fbb47, 0x3a80c6, 0xe8566b, 0x4f8ceb, 0xa56ff0,
                    0x75673a, 0x46adf0, 0xf6ab2c, 0x4cc65c, 0xee504a, 0xd6d1c1, 0x9dd3ef,
                ])),
            },
            TreeColours::LightGrass => Self {
                tones: pad_animals(mid_tones([
                    0xcfe08f, 0x8a6f4d, 0x9aa0a3, 0xe6d7ae, 0x9c7748, 0x3d6630, 0x4a90c2, 0xe8566b, 0x4f8ceb, 0xa56ff0,
                    0xa08c4f, 0x46adf0, 0xf6ab2c, 0x4cc65c, 0xee504a, 0xe8e2d4, 0x9dd3ef,
                ])),
            },
            TreeColours::Golden => Self {
                tones: pad_animals(mid_tones([
                    0x356b43, 0x6b4a2f, 0x7a8288, 0xd8c79a, 0x8a5a33, 0xd9a03c, 0x3a80c6, 0xe8566b, 0x4f8ceb, 0xa56ff0,
                    0x75673a, 0x46adf0, 0xf6ab2c, 0x4cc65c, 0xee504a, 0xd6d1c1, 0x9dd3ef,
                ])),
            },
            TreeColours::Moss => Self {
                tones: pad_animals(mid_tones([
                    0x556b2f, 0x5d4630, 0x7a8288, 0xd8c79a, 0x6e4f30, 0x265638, 0x3a80c6, 0xe8566b, 0x4f8ceb, 0xa56ff0,
                    0x75673a, 0x46adf0, 0xf6ab2c, 0x4cc65c, 0xee504a, 0xd6d1c1, 0x9dd3ef,
                ])),
            },
            TreeColours::Scheme => Self {
                tones: pad_animals([
                    tone3(palette.grass),
                    tone3(palette.soil),
                    tone3(palette.muted),
                    tone3(mix(palette.bg, palette.text, 0.4)),
                    tone3(palette.wood),
                    tone3(mix(palette.leaf, palette.bg, 0.1)),
                    tone3(palette.sky),
                    tone3(palette.coral),
                    tone3(palette.sky),
                    tone3(palette.violet),
                    tone3(mix(palette.amber, palette.bg, 0.3)),
                    tone3(palette.sky_light),
                    tone3(palette.amber),
                    tone3(palette.lime),
                    tone3(palette.coral),
                    tone3(mix(palette.text, palette.bg, 0.15)),
                    tone3(palette.sky_light),
                ]),
            },
        }
    }

    /// Applies a season over whatever tree colours are chosen. Off is untouched.
    pub fn in_season(mut self, season: TreeSeason, month: u32) -> Self {
        let season = match season {
            TreeSeason::Off => return self,
            TreeSeason::Date => season_for_month(month),
            other => other,
        };
        let row = |old: &[[Hsla; 3]; 3], bases: [u32; 3], snow_top: bool| season_row(old, bases, snow_top);
        match season {
            TreeSeason::Spring => {
                self.tones[0] = row(&self.tones[0], [0x9be586, 0x7dd472, 0x63c05c], false);
                self.tones[5] = row(&self.tones[5], [0xa8e896, 0x7ddb7f, 0xf2a9c9], false);
                self.tones[7] = row(&self.tones[7], [0xffc0d8; 3], false);
                self.tones[8] = row(&self.tones[8], [0xffe59a; 3], false);
                self.tones[9] = row(&self.tones[9], [0xd9c4ff; 3], false);
                self.tones[10] = row(&self.tones[10], [0xb6d68a, 0x9cc67a, 0x83b06c], false);
            }
            TreeSeason::Summer => {
                self.tones[0] = row(&self.tones[0], [0x4bb86a, 0x3aa25c, 0x2d8950], false);
                self.tones[5] = row(&self.tones[5], [0x3fbf6c, 0x2da05b, 0x22884d], false);
                self.tones[7] = row(&self.tones[7], [0xff6f7d; 3], false);
                self.tones[8] = row(&self.tones[8], [0xffd24d; 3], false);
                self.tones[9] = row(&self.tones[9], [0xc28fff; 3], false);
                self.tones[10] = row(&self.tones[10], [0x9aa25e, 0x848c4e, 0x6f7641], false);
            }
            TreeSeason::Autumn => {
                self.tones[0] = row(&self.tones[0], [0xb9a65f, 0x9f8d50, 0x827341], false);
                self.tones[5] = row(&self.tones[5], [0xe3a53a, 0xd9772f, 0xa94f2c], false);
                self.tones[7] = row(&self.tones[7], [0xd98a4a; 3], false);
                self.tones[8] = row(&self.tones[8], [0xe6b54a; 3], false);
                self.tones[9] = row(&self.tones[9], [0xb36a3e; 3], false);
                self.tones[10] = row(&self.tones[10], [0xa68a4c, 0x8d7440, 0x736035], false);
            }
            TreeSeason::Winter => {
                self.tones[0] = row(&self.tones[0], [0x869c8f, 0x738b80, 0x617a72], true);
                self.tones[5] = row(&self.tones[5], [0x7fa394, 0x6d8f85, 0x5e7e77], true);
                self.tones[7] = row(&self.tones[7], [0xdce8f2; 3], false);
                self.tones[8] = row(&self.tones[8], [0xbdd9ec; 3], false);
                self.tones[9] = row(&self.tones[9], [0xe9f0f5; 3], false);
                self.tones[10] = row(&self.tones[10], [0x8b9188, 0x787f78, 0x666e69], true);
                self.tones[6] = row(&self.tones[6], [0xa9d6ea, 0x8ec4de, 0x74b1d0], false);
            }
            TreeSeason::Off | TreeSeason::Date => {}
        }
        self
    }

    /// Applies the flat time of day. Midday is untouched; night stays readable on both backgrounds.
    pub fn at_hour(self, hour: u32) -> Self {
        let phase = TimeOfDay::at(hour);
        if phase == TimeOfDay::Day {
            return self;
        }
        let mut out = self;
        for (ix, row) in out.tones.iter_mut().enumerate() {
            let lamp = matches!(ix, 7..=9 | 11..=14);
            for tone in row.iter_mut().flatten() {
                *tone = match phase {
                    TimeOfDay::Day => *tone,
                    TimeOfDay::Morning => morning(*tone),
                    TimeOfDay::Evening => evening(*tone),
                    TimeOfDay::Night if lamp => clamp_luma(tone.to_rgb(), 0.44, 0.56),
                    TimeOfDay::Night => night(cool(tone.to_rgb())),
                };
            }
        }
        out
    }
}

/// Northern meteorological seasons by month.
pub fn season_for_month(month: u32) -> TreeSeason {
    match month {
        3..=5 => TreeSeason::Spring,
        6..=8 => TreeSeason::Summer,
        9..=11 => TreeSeason::Autumn,
        _ => TreeSeason::Winter,
    }
}

/// Blue enough to stand out from a white window.
const SNOW: [u32; 3] = [0xdfe9f2, 0xcfdde9, 0xbfd0df];

fn season_row(old: &[[Hsla; 3]; 3], bases: [u32; 3], snow_top: bool) -> [[Hsla; 3]; 3] {
    let mut out = [[Hsla::default(); 3]; 3];
    for pick in 0..3 {
        let target: Hsla = rgb(bases[pick]).into();
        // A little of the chosen tree colour keeps each colour choice recognisable.
        let mixed = mix(target, old[pick][0], 0.12).to_rgb();
        for face in 0..3 {
            out[pick][face] = if snow_top && face == 0 {
                rgb(SNOW[pick]).into()
            } else {
                let light = FACE_LIGHT[face];
                Rgba {
                    r: (mixed.r * light).min(1.0),
                    g: (mixed.g * light).min(1.0),
                    b: (mixed.b * light).min(1.0),
                    a: 1.0,
                }
                .into()
            };
        }
    }
    out
}

/// Four flat steps of the computer's local clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeOfDay {
    Morning,
    Day,
    Evening,
    Night,
}

impl TimeOfDay {
    pub fn at(hour: u32) -> Self {
        match hour % 24 {
            6..=11 => Self::Morning,
            12..=17 => Self::Day,
            18..=20 => Self::Evening,
            _ => Self::Night,
        }
    }
}

fn morning(color: Hsla) -> Hsla {
    let c = color.to_rgb();
    Rgba { r: (c.r * 1.04 + 0.01).min(1.0), g: c.g, b: c.b * 0.95, a: c.a }.into()
}

fn evening(color: Hsla) -> Hsla {
    let c = color.to_rgb();
    Rgba { r: (c.r * 0.99).min(1.0), g: c.g * 0.84, b: c.b * 0.68, a: c.a }.into()
}

fn cool(color: Rgba) -> Rgba {
    Rgba { r: color.r * 0.66, g: color.g * 0.78, b: (color.b * 0.95).min(1.0), a: color.a }
}

fn to_linear(part: f32) -> f32 {
    if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    if part <= 0.0031308 { part * 12.92 } else { 1.055 * part.powf(1.0 / 2.4) - 0.055 }
}

fn luma(lin: [f32; 3]) -> f32 {
    0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
}

fn with_luma(color: Rgba, target: f32) -> Hsla {
    let lin = [to_linear(color.r), to_linear(color.g), to_linear(color.b)];
    let y = luma(lin).max(1e-6);
    let k = target / y;
    Rgba { r: from_linear(lin[0] * k), g: from_linear(lin[1] * k), b: from_linear(lin[2] * k), a: color.a }.into()
}

/// Darkens without ever reaching the window's own black, and keeps lighter tones lighter.
fn night(color: Rgba) -> Hsla {
    let y = luma([to_linear(color.r), to_linear(color.g), to_linear(color.b)]);
    with_luma(color, 0.04 + 0.2 * y / (y + 0.25))
}

fn clamp_luma(color: Rgba, lo: f32, hi: f32) -> Hsla {
    let lin = [to_linear(color.r), to_linear(color.g), to_linear(color.b)];
    let y = luma(lin);
    if y >= lo && y <= hi { color.into() } else { with_luma(color, y.clamp(lo, hi)) }
}

/// The palette in use, worked out once per change instead of on every paint.
struct Active(Palette);

impl Global for Active {}

/// `#rrggbb` as typed by a user, or nothing when it is not a colour.
pub fn parse_hex(text: &str) -> Option<Hsla> {
    let digits = text.trim().trim_start_matches('#');
    // `from_str_radix` would also take a leading plus.
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
        .map(|hex| rgb(hex).into())
}

pub fn to_hex(color: Hsla) -> String {
    let color = color.to_rgb();
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(color.r), byte(color.g), byte(color.b))
}

/// A scheme's colours for one mode, without the user's per-role edits. Unknown ids give the default.
pub fn scheme_palette(settings: &Settings, id: &str, dark: bool) -> Palette {
    let Some(own) = settings.custom_schemes.iter().find(|own| own.id() == id) else {
        return Scheme::find(id).palette(dark);
    };
    painted(SCHEMES[0].palette(dark), if dark { &own.dark } else { &own.light })
}

/// What the app shows: the scheme with the user's edits for this mode on top.
pub fn effective(settings: &Settings, id: &str, dark: bool) -> Palette {
    painted(scheme_palette(settings, id, dark), settings.overrides(dark))
}

fn painted(mut palette: Palette, colors: &BTreeMap<String, String>) -> Palette {
    for (role, hex) in colors {
        if let Some(color) = parse_hex(hex) {
            palette.set(role, color);
        }
    }
    palette
}

/// The current colours of both modes under a new name.
pub fn snapshot(settings: &Settings, name: &str) -> CustomScheme {
    let colors = |dark: bool| {
        let palette = effective(settings, &settings.scheme, dark);
        ROLES.iter().filter_map(|(role, _)| Some(((*role).to_owned(), to_hex(palette.get(role)?)))).collect()
    };
    CustomScheme { name: name.to_owned(), dark: colors(true), light: colors(false) }
}

/// WCAG contrast between two solid colours, from 1 to 21.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let luminance = |color: Hsla| {
        let color = color.to_rgb();
        let linear = |part: f32| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// How much red a red button takes on under the mouse, with its red label still readable.
const DANGER_HOVER: f32 = 0.14;

/// A scheme being tried out. It is shown but never saved.
#[derive(Default)]
struct Preview(Option<String>);

impl Global for Preview {}

pub fn preview(scheme: Option<String>, window: &mut Window, cx: &mut App) {
    if cx.default_global::<Preview>().0 == scheme {
        return;
    }
    cx.set_global(Preview(scheme));
    install(window, cx);
}

/// The kit's own fonts, so "System font" can be chosen again after another one.
#[derive(Clone)]
struct KitFonts(SharedString, SharedString);

impl Global for KitFonts {}

/// Keeps the window root clear so the backdrop shows through, without clearing the kit's
/// background token, which dialogs also paint as their surface. Registered after the kit's
/// own root plugin, so this refinement wins over the background it paints on the root.
struct ClearRoot;

impl Render for ClearRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_0()
    }
}

impl gpui_kit::base::RootPlugin for ClearRoot {
    fn style(&self, surface: &mut Stateful<Div>, _: &mut Window, _: &mut App) {
        surface.style().refine(&StyleRefinement::default().bg(Hsla::transparent_black()));
    }
}

/// Applies the user's colours and window effect to the window and every kit component.
/// The kit's `init`, without its slowest part. For its default code font it also looks up a font that cannot exist,
/// and Windows answers that by going through every installed font again: a third of a second before the window opens.
/// It leaves any other name alone, and Windows does not mind how a name is written.
pub fn init(cx: &mut App) {
    const CODE: &str = "consolas";
    let fonts = cx.text_system();
    let known = cfg!(target_os = "windows")
        && fonts.get_font_for_id(fonts.resolve_font(&gpui_kit::font(CODE))).is_some_and(|font| font.family == CODE);
    if known {
        let mut theme = Theme::default();
        theme.mono_font_family = CODE.into();
        cx.set_global(theme);
    }
    gpui_kit::init(cx);
    gpui_kit::base::Root::register_plugin::<ClearRoot>(cx, |_, _| ClearRoot);
    if known {
        let kit = ThemeRegistry::global(cx);
        let (light, dark) = (kit.default_light_theme().clone(), kit.default_dark_theme().clone());
        let theme = Theme::global_mut(cx);
        (theme.light_theme, theme.dark_theme) = (light, dark);
    }
}

pub fn install(window: &mut Window, cx: &mut App) {
    let settings = crate::own::trial::over(cx);
    let backdrop: WindowBackgroundAppearance = settings.window.backdrop.into();
    if matches!(backdrop, WindowBackgroundAppearance::MicaBackdrop | WindowBackgroundAppearance::MicaAltBackdrop) {
        // GPUI leaves an earlier accent policy (Clear or Blur) active when switching to a DWM backdrop,
        // and the accent hides the Mica material. Clearing it first lets the system backdrop show.
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
    }
    window.set_background_appearance(backdrop);
    let mode = match settings.appearance {
        Appearance::System => ThemeMode::from(window.appearance()),
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    let scheme = cx.try_global::<Preview>().and_then(|preview| preview.0.clone()).unwrap_or(settings.scheme.clone());
    let mut p = effective(&settings, &scheme, mode.is_dark());
    p.corners = Corners::from_setting(settings.radius);
    if !cx.has_global::<KitFonts>() {
        let theme = Theme::global(cx);
        cx.set_global(KitFonts(theme.font_family.clone(), theme.mono_font_family.clone()));
    }
    let fonts = cx.global::<KitFonts>().clone();
    let family = |chosen: &str, kit: SharedString| if chosen.is_empty() { kit } else { chosen.to_owned().into() };
    cx.set_global(Active(p));
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.font_size = px(settings.font_size.clamp(11.0, 20.0));
        theme.mono_font_size = px(settings.code_font_size.clamp(10.0, 20.0));
        theme.font_family = family(&settings.font, fonts.0.clone());
        theme.mono_font_family = family(&settings.code_font, fonts.1.clone());
        theme.radius = px(settings.radius.clamp(0.0, 16.0));
        theme.radius_lg = px(settings.radius.clamp(0.0, 16.0) * 1.5);
        theme.shadow = false;
        let c = &mut theme.colors;
        c.background = p.bg;
        c.foreground = p.text;
        c.border = p.line_strong;
        c.input = p.line_strong;
        c.ring = p.lime;
        c.caret = p.text;
        c.selection = p.lime.opacity(0.3);
        c.muted = p.lifted;
        c.muted_foreground = p.faint;
        c.accent = p.lifted;
        c.accent_foreground = p.text;
        c.popover = p.raised;
        c.popover_foreground = p.text;
        c.primary = p.accent;
        c.primary_hover = p.accent.opacity(0.88);
        c.primary_active = p.accent.opacity(0.78);
        c.primary_foreground = p.bg;
        c.button_primary = p.accent;
        c.button_primary_hover = p.accent.opacity(0.88);
        c.button_primary_active = p.accent.opacity(0.78);
        c.button_primary_foreground = p.bg;
        c.secondary = p.lifted;
        c.secondary_hover = p.line;
        c.secondary_active = p.line_strong;
        c.secondary_foreground = p.text;
        c.button = p.lifted;
        c.button_hover = p.line;
        c.button_active = p.line_strong;
        c.button_foreground = p.text;
        c.button_secondary = p.lifted;
        c.button_secondary_hover = p.line;
        c.button_secondary_active = p.line_strong;
        c.button_secondary_foreground = p.text;
        c.danger = p.coral;
        c.danger_foreground = p.bg;
        c.button_danger = p.coral.opacity(0.1);
        c.button_danger_hover = p.coral.opacity(DANGER_HOVER);
        c.button_danger_active = p.coral.opacity(0.2);
        c.button_danger_foreground = p.coral;
        c.success = p.leaf;
        c.warning = p.amber;
        c.info = p.sky;
        c.link = p.sky;
        c.link_hover = p.sky_light;
        c.list = p.bg;
        c.list_hover = p.raised;
        c.list_active = p.lifted;
        c.list_active_border = p.line_strong;
        c.title_bar = p.raised;
        c.title_bar_border = p.line;
        c.status_bar = p.raised;
        c.status_bar_border = p.line;
        c.sidebar = p.raised;
        c.sidebar_border = p.line;
        c.sidebar_foreground = p.text;
        c.tab_bar = p.raised;
        c.tab = p.raised;
        c.tab_active = p.bg;
        c.tab_foreground = p.muted;
        c.tab_active_foreground = p.text;
        c.switch = p.line_strong;
        c.progress_bar = p.accent;
        c.skeleton = p.lifted;
        c.scrollbar_thumb = p.line_strong;
        c.scrollbar_thumb_hover = p.faint;
        c.window_border = p.line;
        c.drag_border = p.lime;
        // Dialogs and a few other parts read this second copy.
        theme.tokens = ThemeTokens::from(&theme.colors);
    });
    crate::views::code::install(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene_choices() -> Vec<SceneColours> {
        use crate::settings::TreeColours;
        let palette = SCHEMES[0].palette(true);
        [
            TreeColours::DeepForest,
            TreeColours::DarkGrass,
            TreeColours::LightGrass,
            TreeColours::Golden,
            TreeColours::Moss,
            TreeColours::Scheme,
        ]
        .into_iter()
        .map(|choice| SceneColours::for_choice(choice, &palette))
        .collect()
    }

    #[test]
    fn seasons_are_off_by_default_and_winter_snows_the_tops() {
        for base in scene_choices() {
            assert_eq!(base.in_season(TreeSeason::Off, 10), base);
            for season in [TreeSeason::Spring, TreeSeason::Summer, TreeSeason::Autumn, TreeSeason::Winter] {
                assert_ne!(base.in_season(season, 1), base, "{season:?}");
            }
            let winter = base.in_season(TreeSeason::Winter, 1);
            for role in [SceneRole::Foliage, SceneRole::Grass] {
                let row = scene_row(role, 0);
                for (pick, faces) in winter.tones[row].iter().enumerate() {
                    assert_eq!(faces[0], rgb(SNOW[pick]).into(), "{role:?} pick {pick} top is snow");
                    for side in faces.iter().skip(1) {
                        assert_ne!(*side, faces[0], "{role:?} side is not snow");
                    }
                }
            }
            let spring = base.in_season(TreeSeason::Spring, 4);
            let row = scene_row(SceneRole::Foliage, 0);
            let pink = (0..3).any(|pick| {
                let color = spring.tones[row][pick][0].to_rgb();
                color.r > color.g * 1.1 && color.b > color.g * 1.02
            });
            assert!(pink, "spring has pink blossom cubes among the leaves");
        }
    }

    #[test]
    fn dates_follow_the_northern_calendar_by_month() {
        let base = SceneColours::deep_forest();
        for (month, season) in [
            (1, TreeSeason::Winter),
            (2, TreeSeason::Winter),
            (3, TreeSeason::Spring),
            (4, TreeSeason::Spring),
            (5, TreeSeason::Spring),
            (6, TreeSeason::Summer),
            (7, TreeSeason::Summer),
            (8, TreeSeason::Summer),
            (9, TreeSeason::Autumn),
            (10, TreeSeason::Autumn),
            (11, TreeSeason::Autumn),
            (12, TreeSeason::Winter),
        ] {
            assert_eq!(season_for_month(month), season, "month {month}");
            assert_eq!(base.in_season(TreeSeason::Date, month), base.in_season(season, month), "month {month}");
        }
    }

    #[test]
    fn hours_step_in_flat_bands_with_a_readable_night() {
        let base = SceneColours::deep_forest();
        for (hour, step) in [
            (0, TimeOfDay::Night),
            (5, TimeOfDay::Night),
            (6, TimeOfDay::Morning),
            (11, TimeOfDay::Morning),
            (12, TimeOfDay::Day),
            (17, TimeOfDay::Day),
            (18, TimeOfDay::Evening),
            (20, TimeOfDay::Evening),
            (21, TimeOfDay::Night),
            (23, TimeOfDay::Night),
        ] {
            assert_eq!(TimeOfDay::at(hour), step, "hour {hour}");
        }
        assert_eq!(base.at_hour(12), base);
        assert_eq!(base.at_hour(16), base);
        assert_ne!(base.at_hour(8), base);
        assert_ne!(base.at_hour(19), base);
        assert_ne!(base.at_hour(23), base);
        let dark_bg = parse_hex("#181818").unwrap();
        let light_bg = parse_hex("#ffffff").unwrap();
        for season in [TreeSeason::Off, TreeSeason::Spring, TreeSeason::Summer, TreeSeason::Autumn, TreeSeason::Winter]
        {
            for base in scene_choices() {
                let night = base.in_season(season, 1).at_hour(23);
                for (row, picks) in night.tones.iter().enumerate() {
                    for (pick, faces) in picks.iter().enumerate() {
                        for (face, tone) in faces.iter().enumerate() {
                            assert!(
                                contrast(*tone, dark_bg) >= 1.5,
                                "{season:?} row {row} pick {pick} face {face} {} vanishes on dark",
                                to_hex(*tone)
                            );
                            assert!(
                                contrast(*tone, light_bg) >= 1.5,
                                "{season:?} row {row} pick {pick} face {face} {} vanishes on white",
                                to_hex(*tone)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        assert_eq!(parse_hex(" #1A2b3c ").map(to_hex).as_deref(), Some("#1a2b3c"));
        assert_eq!(parse_hex("ffffff").map(to_hex).as_deref(), Some("#ffffff"));
        for junk in ["", "#fff", "#gggggg", "+12345", "#1234567", "rgb(0,0,0)"] {
            assert!(parse_hex(junk).is_none(), "{junk}");
        }
    }

    #[test]
    fn contrast_matches_the_standard() {
        let (black, white) = (parse_hex("#000000").unwrap(), parse_hex("#ffffff").unwrap());
        assert!((contrast(black, white) - 21.0).abs() < 0.01);
        assert!((contrast(white, white) - 1.0).abs() < 0.01);
        for scheme in SCHEMES {
            for dark in [true, false] {
                let palette = scheme.palette(dark);
                assert!(contrast(palette.text, palette.bg) >= 4.5, "{}", scheme.id);
                let button = mix(palette.bg, palette.coral, DANGER_HOVER);
                assert!(contrast(palette.coral, button) >= 4.5, "{}", scheme.id);
                assert!(contrast(palette.leaf, palette.raised) >= 4.5, "{}", scheme.id);
            }
        }
    }

    #[test]
    fn edits_sit_on_top_of_saved_and_built_in_schemes() {
        let mut settings = Settings::default();
        settings.dark_colors.insert("accent".into(), "#112233".into());
        settings.dark_colors.insert("no_such_role".into(), "#112233".into());
        let edited = effective(&settings, "neutral", true);
        assert_eq!(to_hex(edited.accent), "#112233");
        assert_eq!(effective(&settings, "neutral", false), SCHEMES[0].palette(false));

        settings.custom_schemes.push(snapshot(&settings, "Mine"));
        settings.dark_colors.clear();
        assert_eq!(to_hex(effective(&settings, "own:Mine", true).accent), "#112233");
        assert_eq!(effective(&settings, "own:Gone", true), SCHEMES[0].palette(true));
    }

    #[test]
    fn corners_follow_the_setting_and_zero_is_square() {
        let square = Corners::from_setting(0.0);
        assert_eq!((square.small, square.normal, square.large), (px(0.0), px(0.0), px(0.0)));
        let default = Corners::from_setting(4.0);
        assert_eq!((default.small, default.normal, default.large), (px(2.0), px(4.0), px(6.0)));
        for radius in [1.0, 4.0, 8.0, 16.0, 40.0] {
            let corners = Corners::from_setting(radius);
            let base = radius.min(16.0);
            assert!(corners.large <= px(base * 1.5), "{radius}");
            assert!(corners.small <= corners.normal && corners.normal <= corners.large, "{radius}");
        }
        assert_eq!(Corners::from_setting(-3.0), square);
        assert_eq!(Corners::default(), default);
    }
}
