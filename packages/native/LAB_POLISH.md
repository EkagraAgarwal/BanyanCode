# Look and feel: what exists and where it is

Work stopped at 19:13 UTC on 28 December 2026 when the usage limit hit. Based on native-desktop at 5fcc0b8.

Every feature has a switch, off by default, under Settings, Tree and motion, Optional polish. The first commit, 9e5ea85, adds that list. Every other commit needs it.

No feature was tested together with another area. The finished branches both change shell.rs and polish/mod.rs, so expect small conflicts when you combine them.

Pictures and the extra patch are in the project folder banyancode-lab/polish, not in this repository.

## Finished

### Branch claude/native-lab-polish (this one)

| Commit | What it does | Switch |
| --- | --- | --- |
| 2d06987 | Fix: a finished agent with one tool call says "1 step". | none |
| c9b9df1 | Costs under a cent, percents and exact figures on hover in the title bar. | numbers-plain |
| 48d2dda | Long names end at a word, paths keep the file name, and the full text shows on hover. | numbers-names |
| 7dca021 | Cost and context keep their place while the numbers change. | numbers-steady |
| 85cb95f | Ages in the session list move on by themselves. | numbers-clock |

Compiled and run in the demo. The saved test builds were run again after the limit: 29 of 29 client unit tests and 47 of 49 app tests pass. That app build is from just before a small rewrite in clock.rs, which compiled but was not tested again. Scene tests were not run on this branch.
The two app failures are hex_round_trips_and_rejects_junk and only_sides_that_face_the_camera_are_drawn, in files these commits do not touch.
The full lint and format run for the last commit is not on record.

numbers-in-other-views.patch in the project folder uses the same formatting in the chat, review and map views. It compiled. It was being checked in screenshots when the limit hit. It changes files that the PC agents hold.

### Branch claude/native-lab-polish-notices

| Commit | What it does | Switch |
| --- | --- | --- |
| 3d94790 | Fix: a session that failed to load can be loaded again without reconnecting. | none |
| 20937b7 | Notices sit in the corner of the stage, repeats are counted, errors stay until closed. | quiet-notices |

54 of 56 app tests pass, with the same two failures. All 67 client and scene tests pass, and one is ignored. Looked at in the demo.

## Half done, most promising first

Each is on its own branch, claude/native-lab-polish-wip-AREA.

| Branch ending | Ideas and switches | State | Left to do |
| --- | --- | --- | --- |
| notices | undo-settings: Undo after hiding a panel, changing colours or deleting a scheme | Built and seen in the demo. | Run its tests, then commit. A list of earlier notices was only planned. |
| screens | service-page, loading-shapes, offline-strip, empty-grove, load-again | Written and built at 19:12. No picture on record. | Check each screen with a slow and a broken server, run tests, split into commits. |
| motion | motion-panels, motion-stage, motion-dots, motion-notes | Built. Panels, tabs and the connection bar were caught mid-movement in pictures. | Run tests, prove that an idle app draws nothing, split into four commits. |
| icons | tab-icons: 26 block icons for tabs, tools and states | Drawings done and 6 icon tests passed. | Build the app with them and look at the tabs. Title bar and tree icons were only planned. |
| states | busy-line, keyboard-focus, clear-buttons, steady-connection | Written, never compiled. | Compile, test contrast in every scheme, look, commit. |
| density | Roomy density, density-bars, type-scale, and two fixes | Written, never compiled. | Compile, test, look, split into five commits. |
| panels | panel-edges: drag and remember the session list, chat and time bar | Written. The last build was cut off. | Compile, test, look. Folding panels in narrow windows was started and not saved in the branch. |

The two fixes in density: one unknown value in the settings file resets every setting today, and agent name tags on the tree should overflow at large text sizes. Both come from reading the code and were not reproduced.

## Only planned

- A list of earlier notices in the title bar.
- Voxel icons in the title bar and on the tree tags.
- The side list folding away in narrow windows, a readable chat width in very wide ones, thinner scrollbars, and a remembered window position.
- Pixel alignment of bars, tabs and dots.

## Proposed changes in files the PC agents hold

From reading only, not tried. Line numbers are from 5fcc0b8 and approximate.

- views/settings.rs 780: `.tab_index(0)` becomes `.tab_index(0).focus_visible(|card| card.border_color(p.text))`, so a scheme card shows keyboard focus.
- views/chat/parts.rs 530: `.focus_visible(|row| row.bg(p.lifted))` becomes `.border_1().border_color(gpui_kit::transparent_black()).focus_visible(|row| row.bg(p.lifted).border_color(p.lime))`.
- views/chat/parts.rs 533: `.text_size(px(12.5))` becomes `.text_size(cx.theme().mono_font_size)`, so chat code follows the code text size.
- views/map/mod.rs 767: add `.hover(|row| row.bg(p.lifted))` to the search results.
- views/review/checks.rs 155: add `.tab_index(0).focus_visible(|text| text.text_color(p.lime))` to the check result.
- views/review/checks.rs 205: `.font_family("Consolas")` becomes `.font_family(cx.theme().mono_font_family.clone())`.
- views/chat/mod.rs 275: `.pb(px(10.))` becomes `.pb(px(Settings::get(cx).density.row(10.)))`.
- views/palette.rs 434 and 453, together: `.h(px(32.))` becomes `.h(px(Settings::get(cx).density.row(32.)))`.
- views/review/files.rs 116, 128 and 142, together: `px(ROW)` becomes `px(Settings::get(cx).density.row(ROW).max((f32::from(cx.theme().font_size) * 1.42).ceil()))`.
