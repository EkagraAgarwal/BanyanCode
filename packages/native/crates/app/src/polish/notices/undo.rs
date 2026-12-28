//! Which changes to the settings can be taken back, and how to say so.
//!
//! Only what is easy to change by accident and hard to find again: a hidden panel, a colour scheme,
//! colours, a deleted scheme. A plain switch is its own way back.

use std::collections::BTreeMap;

use crate::settings::{Appearance, CustomScheme, Settings};
use crate::theme::{ROLES, Scheme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Sessions,
    Chat,
    Timeline,
    Scheme,
    Deleted,
    Colors { dark: bool },
    Mode,
}

/// A change that can be taken back, with the settings from before it.
pub struct Undo {
    pub what: What,
    before: Settings,
}

impl Undo {
    /// The change between two states of the settings, when it is one worth a way back.
    pub fn between(before: &Settings, now: &Settings) -> Option<Self> {
        let undo = |what| Some(Self { what, before: before.clone() });
        if before.custom_schemes != now.custom_schemes {
            // Saving, renaming and importing move other settings along, on purpose.
            let added = now.custom_schemes.iter().any(|own| !before.custom_schemes.contains(own));
            return if added { None } else { undo(What::Deleted) };
        }
        let hidden = |before: bool, now: bool| before && !now;
        if before.scheme != now.scheme {
            return undo(What::Scheme);
        }
        if before.dark_colors != now.dark_colors {
            return undo(What::Colors { dark: true });
        }
        if before.light_colors != now.light_colors {
            return undo(What::Colors { dark: false });
        }
        if before.appearance != now.appearance {
            return undo(What::Mode);
        }
        if hidden(before.show_sessions, now.show_sessions) {
            return undo(What::Sessions);
        }
        if hidden(before.show_chat, now.show_chat) {
            return undo(What::Chat);
        }
        if hidden(before.show_timeline, now.show_timeline) {
            return undo(What::Timeline);
        }
        None
    }

    /// Whether the change arrives in many small steps, as when a colour is dragged.
    pub fn in_steps(&self) -> bool {
        matches!(self.what, What::Colors { .. })
    }

    /// Puts back what changed, and leaves alone what the user did since.
    pub fn put_back(&self, now: &mut Settings) {
        let before = &self.before;
        match self.what {
            What::Sessions => now.show_sessions = before.show_sessions,
            What::Chat => now.show_chat = before.show_chat,
            What::Timeline => now.show_timeline = before.show_timeline,
            What::Scheme => now.scheme = before.scheme.clone(),
            What::Colors { dark: true } => now.dark_colors = before.dark_colors.clone(),
            What::Colors { dark: false } => now.light_colors = before.light_colors.clone(),
            What::Mode => now.appearance = before.appearance,
            What::Deleted => {
                for (ix, own) in before.custom_schemes.iter().enumerate() {
                    if !now.custom_schemes.iter().any(|known| known.name == own.name) {
                        now.custom_schemes.insert(ix.min(now.custom_schemes.len()), own.clone());
                    }
                }
                now.scheme = before.scheme.clone();
            }
        }
    }

    /// Whether there is still something to put back.
    pub fn holds(&self, now: &Settings) -> bool {
        let mut back = now.clone();
        self.put_back(&mut back);
        back != *now
    }

    pub fn says(&self, now: &Settings) -> String {
        let before = &self.before;
        match self.what {
            What::Sessions => "The session list is hidden.".into(),
            What::Chat => "The chat is hidden.".into(),
            What::Timeline => "The time machine is hidden.".into(),
            What::Scheme => {
                format!("Colour scheme changed from {} to {}.", scheme_name(&before.scheme), scheme_name(&now.scheme))
            }
            What::Colors { dark } => colors(before.overrides(dark), now.overrides(dark), dark),
            What::Mode => format!("Mode changed from {} to {}.", mode(before.appearance), mode(now.appearance)),
            What::Deleted => {
                let gone = before.custom_schemes.iter().find(|own| !now.custom_schemes.contains(own));
                format!("Deleted the scheme \"{}\".", gone.map(|own| own.name.as_str()).unwrap_or_default())
            }
        }
    }
}

fn colors(before: &BTreeMap<String, String>, now: &BTreeMap<String, String>, dark: bool) -> String {
    let mode = if dark { "dark" } else { "light" };
    if now.is_empty() {
        return format!("Your {mode} colours are back to the scheme.");
    }
    let changed: Vec<&str> =
        ROLES.iter().filter(|(role, _)| before.get(*role) != now.get(*role)).map(|(_, label)| *label).collect();
    match changed[..] {
        [label] => format!("Changed the {mode} colour \"{label}\"."),
        _ => format!("Changed {} {mode} colours.", changed.len()),
    }
}

fn scheme_name(id: &str) -> &str {
    id.strip_prefix(CustomScheme::PREFIX).unwrap_or_else(|| Scheme::find(id).name)
}

fn mode(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::System => "System",
        Appearance::Light => "Light",
        Appearance::Dark => "Dark",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a change, checks what is said, takes it back and answers the settings after that.
    fn round_trip(before: &Settings, edit: impl FnOnce(&mut Settings), said: &str) -> Settings {
        let mut now = before.clone();
        edit(&mut now);
        let undo = Undo::between(before, &now).expect(said);
        assert_eq!(undo.says(&now), said);
        assert!(undo.holds(&now));
        undo.put_back(&mut now);
        assert!(!undo.holds(&now));
        now
    }

    fn own(name: &str) -> CustomScheme {
        CustomScheme { name: name.into(), ..Default::default() }
    }

    #[test]
    fn every_change_goes_back_to_where_it_was() {
        let mut start = Settings::default();
        start.dark_colors.insert("text".into(), "#ffffff".into());
        start.light_colors.insert("coral".into(), "#aa0000".into());
        type Edit = fn(&mut Settings);
        let edits: [(Edit, &str); 9] = [
            (|s| s.show_sessions = false, "The session list is hidden."),
            (|s| s.show_chat = false, "The chat is hidden."),
            (|s| s.show_timeline = false, "The time machine is hidden."),
            (|s| s.scheme = "tide".into(), "Colour scheme changed from Neutral to Tide."),
            (|s| s.scheme = "own:Mine".into(), "Colour scheme changed from Neutral to Mine."),
            (|s| s.dark_colors.clear(), "Your dark colours are back to the scheme."),
            (
                |s| {
                    s.light_colors.insert("text".into(), "#000001".into());
                },
                "Changed the light colour \"Text\".",
            ),
            (
                |s| {
                    s.dark_colors.remove("text");
                    s.dark_colors.insert("bg".into(), "#000001".into());
                },
                "Changed 2 dark colours.",
            ),
            (|s| s.appearance = Appearance::Light, "Mode changed from System to Light."),
        ];
        for (edit, said) in edits {
            assert_eq!(round_trip(&start, edit, said), start, "{said}");
        }
    }

    #[test]
    fn a_deleted_scheme_returns_to_its_place_and_is_used_again() {
        let mut start = Settings { scheme: "own:Two".into(), ..Default::default() };
        start.custom_schemes = vec![own("One"), own("Two"), own("Three")];
        let delete = |s: &mut Settings| {
            s.custom_schemes.retain(|own| own.name != "Two");
            s.scheme = "neutral".into();
        };
        assert_eq!(round_trip(&start, delete, "Deleted the scheme \"Two\"."), start);
    }

    #[test]
    fn undo_leaves_later_changes_alone() {
        let before = Settings::default();
        let mut now = Settings { show_chat: false, ..before.clone() };
        let undo = Undo::between(&before, &now).expect("hidden chat");
        now.recent.push("/work".into());
        now.scheme = "dusk".into();
        undo.put_back(&mut now);
        assert!(now.show_chat);
        assert_eq!((now.recent.len(), now.scheme.as_str()), (1, "dusk"));
    }

    #[test]
    fn small_and_deliberate_changes_stay_quiet() {
        let start = Settings { show_chat: false, ..Default::default() };
        let quiet: [fn(&mut Settings); 8] = [
            |s| s.recent.push("/work".into()),
            |s| s.palette_recent.push("Settings".into()),
            |s| s.chat_width = 500.0,
            |s| s.font_size = 16.0,
            |s| s.effects.three_d = false,
            |s| s.show_chat = true,
            |s| {
                s.polish.insert("one".into());
            },
            // Saving a scheme also picks it and clears the edits it was made of.
            |s| {
                s.custom_schemes.push(own("Mine"));
                s.scheme = "own:Mine".into();
                s.dark_colors.clear();
            },
        ];
        for (ix, edit) in quiet.into_iter().enumerate() {
            let mut now = start.clone();
            edit(&mut now);
            assert!(Undo::between(&start, &now).is_none(), "change {ix}");
        }
    }

    #[test]
    fn a_change_the_user_took_back_has_nothing_left_to_undo() {
        let before = Settings::default();
        let hidden = Settings { show_timeline: false, ..before.clone() };
        let undo = Undo::between(&before, &hidden).expect("hidden time machine");
        assert!(undo.holds(&hidden));
        assert!(!undo.holds(&before));
    }
}
