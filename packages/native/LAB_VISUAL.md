# Visual lab: where it stopped

Written on December 28, 2026, after the usage limit stopped the work at about 19:15 UTC.
None of the 13 views is finished. No view was reviewed after it was written, only looked at in pictures.

- `claude/native-lab-visual`: the lab page and one fix to the existing code map. No views, so the page is an empty shelf.
- `claude/native-lab-visual-wip`: the same plus all 13 half-done views. Ten are listed and build together.
- Pictures and sample SVG files: `banyancode-lab/visual/` in the chat's shared files.

Switch a view on: press ctrl-6 or pick "Go to the lab" in the command palette, then flip its switch. All are off at first.

## Take this first

`fix(native): look at the code map from above` changes two signs in `crates/scene/src/camera.rs`.
On `native-desktop` the camera tilts the wrong way, so the code map shows the blocks from below.
Checked in pictures before and after. The existing scene tests pass with it.
Anything on `native-desktop` that was tuned to the wrong tilt needs a look.

## Views, most promising first

| View | State | What it does | What is left |
| --- | --- | --- | --- |
| Tunnels (`tunnels`) | Half done, runs | Finds files that keep changing in the same commit although neither uses the other. Warns when this session changed one and left the other alone. | Several names overlap. Test on a real repository. Check small windows and reduced motion. |
| Side by side (`twins`) | Half done, runs | Two sessions as two trees on one scale and one clock, with a mirrored comparison and a sentence of plain facts. | Test loading real sessions. The demo pair is made up for the demo. |
| Bonsai window (`pip`) | Half done, runs | A small window with the tree and what needs you, with buttons to allow or reject. | Only the page was looked at in this last pass. Try the window on Windows, where it matters most. |
| Flipbook (`flipbook`) | Half done, runs | Saves the session as one animated SVG that grows the tree, for a README or a pull request. | Play the file in a browser and on GitHub. Try saving on Windows. |
| Metro map (`metro`) | Half done, runs | Files as stations, real chains of use as lines, agents as trains. | It took more than 3 seconds to lay out in a debug build here. Remove the unused field. |
| City through time (`timelapse`) | Half done, runs | The code city growing through the git history, with a time bar. | Test with thousands of real commits. |
| Poster (`poster`) | Half done, runs | The tree and its real numbers as an SVG, for print or as a link card. | Text in the lower half is small in the preview. Try saving on Windows. |
| Growth rings (`rings`) | Half done, runs | The trunk cut open: one ring per turn, coloured by kind of work, failures in red. | Dense at first sight. The demo has one real turn, so the inner rings are samples and say so. Remove an unused import. |
| Forest (`forest`) | Half done, runs, one test fails | Every session of the project as a small tree, in rows by month. | It was tuned to the wrong camera tilt. After the fix it needs its tilt flipped, and `the_newest_row_is_in_front_and_time_runs_to_the_right` fails until then. |
| Guided tour (`tour`) | Written, does not compile | A tour of an unfamiliar codebase: entry points, layers, cycles, unused files, riskiest file. | Borrow errors at `app/src/lab/tour.rs` lines 396 to 443. Never seen running. Its data tests pass. |
| City layers (`layers`) | Written, does not compile | The city with a choice of what height and colour show, such as churn, age and missing tests. | Borrow errors at `app/src/lab/layers.rs` lines 492 to 497. Never seen running. Its data tests pass. |
| Cutaway (`cutaway`) | Written, does not compile, one test fails | One file as an open building, a floor per symbol, with who uses each floor. | Missing import for `disabled` in `app/src/lab/cutaway.rs`. `floors_fill_the_space_by_their_lines` fails. Never seen running. |
| Street walk (`walk`) | Half done, runs, looks poor | A walk through the city behind one agent. | The camera ends up jammed between walls. Needs wider streets and a higher view. |
| Time threads | Only planned | Agents as threads climbing through time over the city, with a warning when one edits a file another read earlier. | Not started. |

To bring back the three that do not compile, add their `pub mod` line and their line in `views!` in `crates/app/src/lab/mod.rs`.

## Data

- The service has no call for git history. Tunnels, City through time and City layers run `git log` in the project folder on this machine, so they do not work with a service on another computer.
- The demo has a made-up history of about 18 months.
- Every picture shows the demo. Nothing was tried against a real service.

## Checks that ran

- `cargo test -p banyan-client -p banyan-scene`: all pass on `claude/native-lab-visual`.
- On the wip branch 131 of the 133 lab tests pass. The two that fail are named above.
- The app builds on both branches on Linux. The views were looked at in dark and light at 1440x900.
- `cargo clippy -- -D warnings` fails with Rust 1.101 on code that was there before: `client/src/model.rs:227` and `scene/src/camera.rs:105`. Clippy was not run on the views.
- Not run: anything on Windows.
