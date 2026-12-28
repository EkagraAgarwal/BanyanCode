# Lab: understanding sessions

Branch `claude/native-lab-insight`, on top of `native-desktop` at 5fcc0b8cc5. Twelve finished lenses on one new Insight stage. All are off by default. Turn them on in Settings, Behaviour, "Insight lenses". Then open the Insight tab (ctrl-6).

Nothing here ran against a live service or on Windows. Everything was seen in `--demo` on Linux. Pictures are in `lab/insight/<id>-dark.png` and `-light.png`.

## Taking them

Take the three host commits first: f3d3173, fa781fa, 98811e4. fa781fa also clears clippy lints in state, palette, sessions, settings, chat/parts, the client model and the scene camera. If it conflicts with newer work, keep the newer side there.

Then take any lens. `.gitattributes` marks both `insight/mod.rs` files `merge=union`. If you skip a lens, git can still mix up the `LENSES` list in `crates/app/src/views/insight/mod.rs`. Fix it by hand: one `mod` line and one `Lens { .. }` entry per lens. The same holds for the `pub mod` lines in `crates/client/src/insight/mod.rs`.

Some lenses need another one: `waste` needs `receipts`, `decisions` needs `why`, `catchup` needs `story`, `hotspots` needs `search`. `context` needs `ledger` (it uses its chart code).

## Tests run on the tip of this branch

- `cargo test -p banyan-client -p banyan-scene`: 229 passed, 0 failed, 1 ignored.
- `cargo test -p banyan-app`: 45 passed, 2 failed (see Known problems).
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check`: clean.
- The lens commits were put in one line after their agents tested them on separate branches. Only the tip was built and tested again, not each commit alone, and the app was not looked at again after that.

## Finished, most promising first

| Lens (id) | Commit | What it does | Estimated or missing |
| --- | --- | --- | --- |
| Said and did (`receipts`) | 9f9a6b9 | Holds each claim an agent makes against the log: backed, out of date, contradicted or no evidence. Lists parts of your request that left no trace. "Write a follow-up" fills the chat input and does not send. | English wording rules, tuned to miss rather than invent. Loose ends are guesses. |
| Why this line (`why`) | 022e2a6 | From a changed line back to the edit, the agent's thinking, the lead's brief and your request, with older versions. | Only lines seen in diffs. Changes by shell or by hand are not on record. Renames are not followed. |
| While you were away (`catchup`) | d3929b9 | What finished, failed or waits for you in all sessions, with a digest to copy. | The "Last look" state is tested but not seen on screen: the demo has no `time.viewed`. |
| Critical path (`gantt`) | b89f374 | Agents over time, the chain that set the finish, and what could have started together. | "Could have started together" is a guess from file names. Writing includes waiting for the model. |
| Story (`story`) | bb6a9e6 | The session in chapters, saved as one HTML file with secrets masked. | The saved page was read and parsed, not seen in a browser. Masking cannot catch every secret. |
| Search everything (`search`) | 6fcfe5d | Prompts, answers, thinking, commands and diffs in all sessions, with filters. | Broad queries took 60 to 126 ms in a debug build on 200 sessions, over the 50 ms goal. Only the start and end of outputs over 64 KB are searched, and the UI does not say so. |
| Money (`ledger`) | 770cd1f | Cost by agent, model and use, burn rate, and when a budget runs out. | Cost by use is an estimate from text length. Its agent hit the usage limit after committing, so it left no report of its own. |
| Side by side (`versus`) | 0c2ca10 | Two sessions compared, the point where they went different ways, and both diffs of a file. | 40 newest sessions, 1,500 steps and 2,000 diff lines a side. |
| Decisions (`decisions`) | 9a4eaad | What agents chose, turned down and assumed, copied as a decision record. | English wording rules. Can miss some. |
| Lost time (`waste`) | ce3305e | Repeated runs, rewritten edits, unused work, and a line for AGENTS.md for each. | Cost is split evenly over a step. Quiet stretches have no known cause. |
| Context X-ray (`context`) | 898b336 | What fills an agent's context window at each step, and what is carried for nothing. | Sizes are estimates. Same note as Money: no report from its agent. |
| Hot files (`hotspots`) | 6d67779 | Files that keep changing, change together, or do not last. | Two of its states never show in the demo, only in tests. |

## Half done

Nothing. There is no -wip branch.

## Only planned

- A lens for handoffs: what the lead told each agent against what came back. Not started.
- Archive loading, "Load all" and paging against a live service. Written, not tried.

## Known problems

- `kit::go_to` may open a subagent as if it were a lead when its session was never opened. `search` and `hotspots` use their own `jump`, which avoids it. The other lenses that read many sessions need checking.
- While looking back, `gantt`, `why`, `decisions`, `story` and `receipts` keep later items visible (faded, or as titles) after you follow one of their links. AGENTS.md says nothing newer than the playhead may show. Without this the item you clicked would vanish.
- `ToolKind::of` files `banyan_test`, `banyan_typecheck`, `banyan_lint` and `banyan_compile` under Other. The lenses work around it, the rest of the app does not.
- Two app tests fail: `theme::tests::hex_round_trips_and_rejects_junk` (it accepts "+12345") and `views::map::city::tests::only_sides_that_face_the_camera_are_drawn`. The insight work does not change either file.
- The local time offset is copied in several places. One public version in `words.rs` would do.
- The remote branch `lab/insight` is an empty push test, the same as `native-desktop` at 5fcc0b8cc5. It can be deleted.

