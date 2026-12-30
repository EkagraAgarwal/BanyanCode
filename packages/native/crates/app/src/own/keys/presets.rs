//! Shortcuts that feel like another tool. Actions a preset does not name keep their usual keys.

use std::collections::BTreeMap;

use super::stroke::Keys;

pub struct Preset {
    pub name: &'static str,
    /// What it feels like, for the menu.
    pub line: &'static str,
    keys: &'static [(&'static str, &'static [&'static str])],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "VS Code",
        line: "Side bar, panel, source control and terminal where you expect them.",
        keys: &[
            ("OpenPalette", &["main-p", "main-shift-p"]),
            ("ToggleSessions", &["main-b"]),
            ("ToggleChat", &["main-alt-b"]),
            ("ToggleTimeline", &["main-j"]),
            ("ShowGrove", &["main-shift-e"]),
            ("ShowMap", &["main-shift-o"]),
            ("ShowFleet", &["main-shift-d"]),
            ("ShowReview", &["main-shift-g"]),
            ("ShowTerminal", &["main-`"]),
            ("StopAgent", &["shift-f5"]),
            ("GoLive", &["f5"]),
        ],
    },
    Preset {
        name: "JetBrains",
        line: "Numbered tool windows, find action, and stop with F2.",
        keys: &[
            ("OpenPalette", &["main-shift-a"]),
            ("OpenSettings", &["main-alt-s", "main-,"]),
            ("NewSession", &["alt-insert", "main-n"]),
            ("ToggleSessions", &["tool-1"]),
            ("ToggleChat", &["tool-3"]),
            ("ToggleTimeline", &["tool-5"]),
            ("ShowGrove", &["tool-2"]),
            ("ShowPlan", &["tool-4"]),
            ("ShowInsight", &["tool-6"]),
            ("ShowMap", &["tool-7"]),
            ("ShowFleet", &["tool-8"]),
            ("ShowReview", &["tool-9", "main-k"]),
            ("ShowFollow", &["main-shift-8"]),
            ("ShowTerminal", &["alt-f12"]),
            ("StopAgent", &["main-f2"]),
            ("GoLive", &["f9"]),
        ],
    },
    Preset {
        name: "Zed",
        line: "Docks, project panel and git panel on the keys you know.",
        keys: &[
            ("OpenPalette", &["main-p", "main-shift-p"]),
            ("ToggleChat", &["main-alt-b"]),
            ("ToggleTimeline", &["main-j"]),
            ("ShowGrove", &["main-shift-e"]),
            ("ShowMap", &["main-shift-b"]),
            ("ShowFleet", &["main-shift-d"]),
            ("ShowReview", &["main-shift-g"]),
            ("ShowTerminal", &["main-`"]),
        ],
    },
    Preset {
        name: "Sublime Text",
        line: "Goto anything, and K with a second key for the panels.",
        keys: &[
            ("OpenPalette", &["main-p", "main-shift-p"]),
            ("ToggleSessions", &["main-k main-b"]),
            ("ToggleChat", &["main-k main-c"]),
            ("ToggleTimeline", &["main-k main-t"]),
            ("ShowMap", &["main-r", "main-3"]),
            ("ShowTerminal", &["main-`"]),
        ],
    },
    Preset {
        name: "Vim style leader",
        line: "One leader shortcut, then a letter for each action.",
        keys: &[
            ("OpenPalette", &["main-shift-p", "leader space"]),
            ("OpenSettings", &["main-,", "leader ,"]),
            ("NewSession", &["leader n"]),
            ("ToggleSessions", &["leader e"]),
            ("ToggleChat", &["leader c"]),
            ("ToggleTimeline", &["leader l"]),
            ("ShowGrove", &["leader g"]),
            ("ShowPlan", &["leader p"]),
            ("ShowMap", &["leader m"]),
            ("ShowFleet", &["leader a"]),
            ("ShowReview", &["leader r"]),
            ("ShowTerminal", &["leader t"]),
            ("StopAgent", &["leader x"]),
            ("GoLive", &["leader ."]),
        ],
    },
    Preset {
        name: "Emacs",
        line: "Alt X for commands, control X with a second key, control G to stop.",
        keys: &[
            ("OpenPalette", &["alt-x"]),
            ("OpenSettings", &["main-,", "ctrl-x ,"]),
            ("NewSession", &["ctrl-x ctrl-f"]),
            ("ToggleSessions", &["ctrl-x ctrl-b", "ctrl-x b"]),
            ("ToggleChat", &["ctrl-x o"]),
            ("ToggleTimeline", &["ctrl-x t"]),
            ("ShowGrove", &["ctrl-x 1"]),
            ("ShowPlan", &["ctrl-x p"]),
            ("ShowMap", &["ctrl-x 2"]),
            ("ShowFleet", &["ctrl-x 3"]),
            ("ShowReview", &["ctrl-x g"]),
            ("ShowTerminal", &["ctrl-x 5"]),
            ("StopAgent", &["ctrl-g"]),
            ("GoLive", &["ctrl-x l"]),
        ],
    },
    Preset {
        name: "One hand",
        line: "Everything within reach of the left hand.",
        keys: &[
            ("OpenPalette", &["main-e"]),
            ("OpenSettings", &["main-shift-e"]),
            ("NewSession", &["main-t"]),
            ("ToggleSessions", &["main-b"]),
            ("ToggleChat", &["main-g"]),
            ("ToggleTimeline", &["main-shift-g"]),
            ("StopAgent", &["main-shift-x"]),
            ("GoLive", &["alt-l"]),
        ],
    },
];

impl Preset {
    /// The whole table as the settings keep it.
    pub fn changes(&self, mac: bool) -> BTreeMap<String, Vec<Keys>> {
        // A Mac has no main key and space to give: Spotlight takes it.
        let (leader, tool) = if mac { ("alt-space", "main-") } else { ("main-space", "alt-") };
        self.keys
            .iter()
            .map(|(action, texts)| {
                let keys = texts
                    .iter()
                    .filter_map(|text| Keys::parse(&text.replace("leader", leader).replace("tool-", tool), mac));
                ((*action).to_owned(), keys.collect())
            })
            .collect()
    }
}
