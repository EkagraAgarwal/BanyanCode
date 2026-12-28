# Making the app your own: what is here

Finished work is on `claude/native-lab-custom`. Half-done work is on `claude/native-lab-custom-wip-<area>`.
Everything sits on `claude/native-lab-fixes` (aa411b9), which sits on 5fcc0b8cc5.
Every feature is off until switched on in Settings, Make it yours.

The usage limit stopped all agents at about 19:14 UTC on Dec 28, so the half-done list is long.

## Finished

All of these need the first commit, which adds the settings page and the `own` module. They were each built on it alone, then put together here.

| Feature | Commit | What it does | Missing |
| --- | --- | --- | --- |
| Settings page for optional features | 3fb1333 | The switch list, `settings.extras`, and slots for overlays, footers and palette commands. | |
| Shortcuts | 2aa28b9 | Change any shortcut, record two-step ones, see clashes in words, start from another editor's keys, import and export. | Not tried on Windows or a Mac. |
| Colour studio | f137852 | Make a scheme beside a live picture of the app, see it as a colour-blind person would, check and fix contrast, import and export as text. | |
| Scheme gallery | d4dde08, then d8adc57 | 24 original schemes with filters and a try-before-you-keep view. Tests check the contrast and colour-blind claims. | One clippy note, an over-long type at `gallery.rs:40`. |
| Split view | c85ef2f | Two stages side by side or stacked. Starts from the buttons beside the tabs. | Hooks into `shell.rs`. |
| Status bar | 7150630 | A bottom bar with items you choose and arrange. | |
| Damaged settings file (a fix, always on) | 09454b4 | One bad value no longer resets every setting. Keeps a `.bak` copy and writes the file in one step. | Changes `settings.rs`. |

Picking commits in another order gives a small conflict in the list of `mod` lines in `own/mod.rs`. Keep both sides.

## Half done, most promising first

| Idea | Branch ends in | State when it stopped | Left |
| --- | --- | --- | --- |
| Tree look: 9 species, 4 seasons, ground, leaf density | `tree` | Built and shown in the app, tests pass. The agent was looking at species pictures. | Check speed against the plain tree, final look, light mode, commit split. |
| Layouts: saved arrangements on alt-1 to alt-9 | `layout` | Built, tests pass. The agent was checking pictures. | Light mode pictures, own commit. |
| Settings search | `prefs` | Built, tests pass, pictures taken. | Own commit. |
| Settings history: undo and redo | `prefs` | Built, tests pass, pictures taken. | Own commit. |
| Profiles | `prefs` | Built, tests pass, pictures taken. One clippy note in `profiles.rs:149`. | Own commit. |
| Settings per project | `prefs` | Built, tests pass. The agent was checking that leaving a project puts things back. | Finish that check, own commit. |
| Whole looks: 10 complete looks, surprise me, share as a file | `looks` | Built, tried in the app, tests pass. | Dark picture, own commit. |
| Editor themes: from VS Code, iTerm2, Windows Terminal, Alacritty, Ghostty, Kitty, base16 | `schemes` | Built, tests pass. The agent was checking pictures. | Try real theme files, light mode, own commit. |
| Schemes by time of day | `studio` | Built, tests pass. The agent was checking pictures. | Final look, own commit. |
| Shortcut hints while ctrl is held | `keys` | Built, tests pass. The agent was checking pictures. | Final look, own commit. |
| Layout rules: when this happens, do that | `layout` | Built, tests pass. | Not seen working in the app yet. |
| Names and colours for agents and projects | `looks` | Written, tests pass. One clippy note in `people.rs:248`. | Not seen in the app yet. |
| Macros | `looks` | Written, tests pass. | Not seen in the app yet. |
| Top bar chooser | `bars` | Pictures taken from an earlier build. Does not compile now: a borrow error in `shell.rs:344`. | Fix that error, retest. |

## Only planned

- Focus mode that hides everything but the work.
- A presentation mode with bigger text and hidden costs.
- Shortcut coach, a quiet reminder after repeated clicks.
- Saving the tree as a vector picture.
- Exporting a scheme to other editors.

## Checks

- Tests for app, client and scene on the finished branch together: 196 passed, none failed.
- Tests on each half-done branch: tree 141, studio 153, schemes 145, keys, layout, prefs and looks also all passed. `bars` does not compile.
- Clippy with `-D warnings` stops on six errors that were already in the base. The only new ones are named above.
- Formatting was applied to the finished branch. Some half-done branches still need `cargo fmt`.
- Pictures came from the demo on Linux only. Nothing here was run on Windows or against a live service.
- Each finished feature was not rebuilt alone after the commits were put together.

Pictures are in the project's shared files, under `banyancode-lab/custom/pictures`.
