//! Measures every pair of colours the app really draws, for every built-in scheme in both modes.
//! Targets are WCAG 2.2: 1.4.3 for text, 1.4.11 for icons, borders of inputs and focus rings.

use std::collections::BTreeSet;

use gpui_kit::Hsla;
use gpui_kit::component::highlighter::HighlightTheme;

use crate::paint::mix;
use crate::theme::{Palette, SCHEMES, contrast};

pub const TEXT: f32 = 4.5;
pub const SHAPE: f32 = 3.0;

pub struct Pair {
    pub name: String,
    pub ratio: f32,
    pub target: f32,
}

impl Pair {
    pub fn fails(&self) -> bool {
        self.ratio < self.target
    }
}

/// Colours with a letter on them: tool names, counts, states and links. All are also used for dots and icons.
const TONES: [&str; 10] = ["leaf", "lime", "moss", "sky", "sky_light", "violet", "amber", "coral", "bark", "accent"];

/// The syntax styles of the code blocks and the review desk.
const SYNTAX: [&str; 22] = [
    "attribute",
    "boolean",
    "comment",
    "comment.doc",
    "constant",
    "constructor",
    "embedded",
    "function",
    "keyword",
    "link_text",
    "link_uri",
    "number",
    "string",
    "string.escape",
    "string.regex",
    "string.special",
    "tag",
    "text.literal",
    "text.code.span",
    "title",
    "type",
    "property",
];

/// Every pair, worked out the way the views and the kit put them together. Syntax colours count once, on
/// the background that suits them least.
/// `selection` is how much of the active colour a selection holds.
pub fn pairs(p: &Palette, selection: f32, syntax: &HighlightTheme) -> Vec<Pair> {
    let mut all = Vec::new();
    let role = |name: &str| p.get(name).unwrap_or_default();
    let mut pair = |fore: &str, back: &str, a: Hsla, b: Hsla, target: f32| {
        all.push(Pair { name: format!("{fore} on {back}"), ratio: contrast(a, b), target });
    };
    let surfaces = ["bg", "raised", "lifted"];
    // The kit tints changed lines and changed words with the colour of the change.
    let line = |tone: Hsla| mix(p.bg, tone, 0.12);
    let word = |tone: Hsla| mix(line(tone), tone, 0.3);
    let changes = [
        ("a new line", line(p.leaf)),
        ("a gone line", line(p.coral)),
        ("a new word", word(p.leaf)),
        ("a gone word", word(p.coral)),
    ];
    for surface in surfaces {
        let back = role(surface);
        for text in ["text", "muted", "faint"] {
            pair(text, surface, role(text), back, TEXT);
        }
        for tone in TONES {
            pair(tone, surface, role(tone), back, TEXT);
        }
        pair("input border", surface, p.line_strong, back, SHAPE);
        pair("focus ring", surface, p.lime, back, SHAPE);
        pair("text", &format!("selected {surface}"), p.text, mix(back, p.lime, selection), TEXT);
        pair("button text", &format!("main button on {surface}"), p.bg, p.accent, TEXT);
        pair("button text", &format!("hovered main button on {surface}"), p.bg, mix(back, p.accent, 0.88), TEXT);
        pair("button text", &format!("pressed main button on {surface}"), p.bg, mix(back, p.accent, 0.78), TEXT);
    }
    pair("text", "hovered button", p.text, p.line, TEXT);
    for (name, back) in [("added", p.added), ("removed", p.removed)] {
        pair("text", name, p.text, back, TEXT);
    }
    for (name, back) in changes {
        pair("text", name, p.text, back, TEXT);
    }
    for (name, back) in &changes[..2] {
        pair("line number", name, p.faint, *back, TEXT);
    }
    // Names on the code map stand on plates tinted by folder.
    for hue in ["leaf", "sky", "violet", "amber", "bark", "moss", "accent", "coral"] {
        let folder = mix(role(hue), p.line_strong, 0.62);
        pair("folder name", &format!("near {hue} plate"), p.muted, mix(p.bg, folder, 0.16), TEXT);
        pair("folder name", &format!("far {hue} plate"), p.muted, mix(p.bg, folder, 0.5), TEXT);
    }
    for name in SYNTAX {
        let Some(color) = syntax.style(name).and_then(|style| style.color) else { continue };
        let places = surfaces.map(|surface| (surface, role(surface))).into_iter().chain(changes);
        let worst = places.min_by(|a, b| contrast(color, a.1).total_cmp(&contrast(color, b.1)));
        let Some((place, back)) = worst else { continue };
        pair(&format!("code {name}"), place, color, back, TEXT);
    }
    all
}

pub fn kit_syntax(dark: bool) -> std::sync::Arc<HighlightTheme> {
    if dark { HighlightTheme::default_dark() } else { HighlightTheme::default_light() }
}

fn failures() -> BTreeSet<String> {
    let mut failing = BTreeSet::new();
    for scheme in SCHEMES {
        for dark in [true, false] {
            let mode = if dark { "dark" } else { "light" };
            for pair in pairs(&scheme.palette(dark), 0.3, &kit_syntax(dark)) {
                if pair.fails() {
                    failing.insert(format!("{} {mode}: {}", scheme.id, pair.name));
                }
            }
        }
    }
    failing
}

/// Today's failures, one per line. Take a line out when it is fixed. Never add one.
const KNOWN: &str = include_str!("contrast_known.txt");

#[test]
fn no_new_pair_is_hard_to_read() {
    let known: BTreeSet<String> = KNOWN.lines().map(str::to_owned).collect();
    let failing = failures();
    let new: Vec<_> = failing.difference(&known).collect();
    assert!(new.is_empty(), "too little contrast: {new:#?}");
    let fixed: Vec<_> = known.difference(&failing).collect();
    assert!(fixed.is_empty(), "these pass now, so take them out of contrast_known.txt: {fixed:#?}");
}

#[test]
#[ignore = "prints the whole table: cargo test -p banyan-app contrast::table -- --ignored --nocapture"]
fn table() {
    for scheme in SCHEMES {
        for dark in [true, false] {
            let mode = if dark { "dark" } else { "light" };
            for pair in pairs(&scheme.palette(dark), 0.3, &kit_syntax(dark)) {
                let verdict = if pair.fails() { "FAIL" } else { "ok" };
                println!("{}|{mode}|{}|{:.2}|{}|{verdict}", scheme.id, pair.name, pair.ratio, pair.target);
            }
        }
    }
}

#[test]
#[ignore = "prints the lines for contrast_known.txt"]
fn list_failures() {
    failures().iter().for_each(|line| println!("KNOWN {line}"));
}
