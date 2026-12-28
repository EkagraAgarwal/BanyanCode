//! Holds `docs/shortcuts.md` to the shortcuts the app really has.

use crate::views::palette::ACTIONS;

const PAGE: &str = include_str!("../../../../../docs/shortcuts.md");
const SHELL: &str = include_str!("../../shell.rs");

/// The table row that starts with this label.
fn row(label: &str) -> Option<&'static str> {
    PAGE.lines().find(|line| line.trim_start_matches('|').split('|').next().is_some_and(|cell| cell.trim() == label))
}

/// The keys shell.rs binds to an action, as `Ctrl+Shift+P`.
fn bound(action: &str) -> Vec<String> {
    SHELL
        .lines()
        .filter_map(|line| line.trim().strip_prefix("KeyBinding::new(main_key!(\"")?.split_once("\"), "))
        .filter(|(_, rest)| rest.split(',').next() == Some(action))
        .map(|(keys, _)| {
            let named = keys.split('-').map(|key| match key {
                "shift" => "Shift".to_owned(),
                key => key.to_uppercase(),
            });
            std::iter::once("Ctrl".to_owned()).chain(named).collect::<Vec<_>>().join("+")
        })
        .collect()
}

#[test]
fn the_page_lists_every_action_with_its_keys() {
    let mut checked = 0;
    for entry in ACTIONS {
        let row = row(entry.label).unwrap_or_else(|| panic!("docs/shortcuts.md does not list \"{}\"", entry.label));
        let action = (entry.action)();
        let name = action.name().rsplit("::").next().unwrap_or_default();
        for keys in bound(name) {
            assert!(row.contains(&format!("`{keys}`")), "docs/shortcuts.md should say {keys} for \"{}\"", entry.label);
            checked += 1;
        }
    }
    assert!(checked >= ACTIONS.len(), "only {checked} key bindings were found in shell.rs");
}
