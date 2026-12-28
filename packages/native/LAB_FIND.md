# Lab: finding and reaching things

Optional features, all off until switched on in Settings, Behaviour, "Finding things (try out)".

| Branch | Holds |
| --- | --- |
| `claude/native-lab-find` | the base and five finished features, one commit each |
| `claude/native-lab-find-wip` | the same, plus seven features that were not finished when a usage limit stopped the work at 19:12 UTC on Dec 28 |

Both start from `5fcc0b8cc5` on `native-desktop`. To take a feature, cherry-pick the base first, then the feature.
`crates/client/src/lib.rs` can conflict between features: keep the `pub mod` lines of both sides.

Pictures and patches are not in the repository. They are in the user's Claude project files, `banyancode-lab/find/`.

## Finished

Base: `e111f93`. Shared picker, going to a place (session, agent, message, file, moment) and the switches. It changes nothing by itself.

| # | Feature | Commit | Keys | Settings id |
| --- | --- | --- | --- | --- |
| 1 | **Search everything.** Sessions, messages, thinking, tool calls, output and files in one search, with filters such as `agent:coder`, `tool:shell`, `is:failed`, `after:today`, and a preview. | `fd82252` | ctrl-shift-f | `search` |
| 2 | **Jump keys.** A letter on every control. Type it to click. | `757a5f5` | ctrl-; and ctrl-' for text fields | `jump` |
| 3 | **Pick up where you left off.** "12 new steps since 19:03, 1 failed, 2 need you", with buttons to the first new step and the first problem. | `50dd988` | alt-n | `left-off` |
| 4 | **Find in this view.** Finds in the whole chat, folded output included, with counts and a strip of where the matches are. | `f2ef4f0`, after the small fix `8a6473c` | ctrl-f, F3, shift-F3 | `find` |
| 5 | **Links to a place.** Copies a `banyancode://` link to a message, agent, file or moment, and opens one from the clipboard or `--open <link>`. | `77ffbe8` | ctrl-shift-c, ctrl-shift-l | `links` |

What to know before merging:

- **Search:** the server has no message search, so sessions that are not loaded are only searched after the user presses the button that reads the rest. It changes a few lines in `views/sessions.rs`.
- **Jump keys:** GPUI 0.3 has no public way to list the controls of a release build. `main.rs` therefore imports the toolkit through a thin layer, `marks.rs` (`extern crate self as gpui_kit`). It is unusual, so read it first. It has not been compiled without the `driver` feature: run `cargo check -p banyan-app` before a release. No tags on a dialog's close button, open menus, links inside chat text or blocks on the code map.
- **Links:** nothing registers `banyancode://` with the system, and opening a link from outside starts a second window when the app already runs.
- **Find in this view:** a cleaner version is on the wip branch (`in_view.rs`). The finished commit adds five small clippy warnings (a module named like its parent, and four in its tests), which the wip version was fixing. Search or its tests add at most one more about a complex type.
- **Left off:** adds one line to `views/chat/mod.rs`, as does find.

## Half done (on the wip branch)

The agents were cut off mid-check. What each was doing is read from its last files and pictures.

| # | Feature | Commit | Keys | State when it stopped | Left |
| --- | --- | --- | --- | --- | --- |
| 1 | **Go to anything.** Files, symbols, agents and sessions in one field, with who worked on the file and its diff. | `d87c9a9`, `4d1f9ce` | ctrl-p | Built, last fixes to the ranking and pictures against real files on disk | squash, final look |
| 2 | **Bookmarks.** Messages, files and moments with notes, pins on alt-1 to alt-9, copy as notes. | `fed47a1` | ctrl-d, ctrl-shift-d | Built, last look at the settings page and the switched-off app | final look |
| 3 | **Back and forward, recent places.** | `f1c5e6f` | alt-left, alt-right, ctrl-e | Built, one test fails: `a_visit_names_the_lead_and_the_subagent` | fix the test or the wording, light pictures |
| 4 | **Quick switcher.** Hold ctrl and tap tab to flip through recent sessions. | same commit as 3 | ctrl-tab | Built, logic tested, no picture found | look at it, split into its own commit |
| 5 | **Steps.** Next or previous edit, command, problem or question of yours. | `9646b93` | alt-down, alt-up | Built, small window pictures | split into its own commit |
| 6 | **Outline.** The session as a table of contents. | same commit as 5 | ctrl-shift-o | Built, small window pictures | split into its own commit |
| 7 | **Saved searches.** Named searches that count new matches. Needs search. | `ac8afe2` | ctrl-shift-s | Built, trying rename and remove in the running app | final look |

## Only planned

- **Path bar:** project, session, agent and moment as buttons with their siblings. Nothing written.

## Checked

On Linux, on both branches as they stand, with the `driver` feature:

- `cargo test --workspace`: finished branch 187 pass, 2 fail. Wip branch 257 pass, 3 fail. The same two fail in both and on the untouched base: `hex_round_trips_and_rejects_junk` and `only_sides_that_face_the_camera_are_drawn`. The third is the trail test above.
- Each finished feature was run in the demo and pictured, in dark and light. The five together were compiled and tested, not tried on together.
- Not tried on Windows or macOS, or with a live service.
