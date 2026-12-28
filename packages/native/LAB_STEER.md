# Lab: steering many agents

The usage limit stopped all fourteen feature agents at about 19:12 UTC on Dec 28, before any of them was done.
No feature is finished. Only `pulse` (stuck agents) was opened in the window, in dark mode. Only the shared base is done.

- `claude/native-lab-steer` (starts at 5fcc0b8): the finished base, 19f55e3 and 9ebbb8e.
- `claude/native-lab-steer-wip`: the base plus one commit per feature. The branch does not build as a whole yet, because eight views and the playbooks engine have compile errors. Cherry-pick one feature commit onto the base to work on it alone.

## Base (finished)

- A Lab page in the settings with a switch per feature, all off by default (`lab` and `lab_options` in the settings file).
- A strip of buttons beside the stage, one panel per feature, a shortcut each, and one line above the stage with a suggested message to send, edit or dismiss.
- `banyancode-desktop --busy`: a demo with 3 projects, 7 sessions in trouble or waiting and 7 finished ones.
- Checked: 9 busy demo tests, 3 demo tests and the lab test pass. The settings page and the busy demo were opened on Linux. The base has no features of its own to show yet.
- Known before this work, on Linux: 2 app tests fail (`hex_round_trips_and_rejects_junk`, `only_sides_that_face_the_camera_are_drawn`), and clippy with `-D warnings` trips on older code.

## Features, most promising first

Each was checked alone on the base: `cargo test -p banyan-client lab::<id>` and `cargo check -p banyan-app`.
Every one still needs a look in the window in light and dark at both sizes, clippy and a picture. `pulse` has dark pictures already (pulse-dark.png, pulse-nudge-dark.png in the shared folder).

| Id, key | What it does | Commit | Logic tests | App builds | What is left |
| --- | --- | --- | --- | --- | --- |
| pulse, alt-s | Finds agents that loop, repeat one error or go silent, with a trace and a suggested message | 664a0ea | 16 pass | yes, works in the demo | Light mode, the small window, clippy |
| claims, alt-c | Holds "all tests pass" against what the tools really show, and finds skipped tests and silenced checks | cb7d508 | 33 pass, 4 fail | yes | The 4 tests: file claims, a Rust run as proof of a build, blaming honest agents |
| radar, alt-r | Warns when an agent edits from a copy another agent has changed since | a166220 | 12 pass | 2 errors | `Palette::of_focus` and `Links::merge` do not exist |
| fuel, alt-f | Forecasts whether usage runs out before the reset, budgets per session, prompts parked until the reset | 09e1255 | 13 pass | yes | Only the look and polish |
| board, alt-b | Every running session by whose move it is, with a time forecast from past sessions | 861b517 | 12 pass | yes | Only the look and polish |
| inbox, alt-i | Every permission, question and failure in one queue, with a plain reading of risky commands | 52e07e1 | 30 pass | no view yet | The whole view. Only the logic exists |
| lessons, alt-l | Tells an agent when another one already solved the same error | 315aa3e | 15 pass, 5 fail | 1 error | Generic errors still match when they should not. `focus_handle` on an input |
| away, alt-w | What happened while you were away, and an unattended mode that holds risky asks | 79a8c96 | 15 pass, 1 fail | 4 errors | The ribbon test, 4 type errors. Review the allow rules by hand before anyone uses unattended mode |
| tripwires, alt-t | Lines agents must not cross, tried against past sessions as you write them | fc28754 | 20 pass, 1 fail | 1 error | Fires wrongly on history or twice in one test. `disabled` needs the `Disableable` import |
| wires, alt-e | "When this agent finishes, tell that one", drawn as a patch bay | ccfef30 | do not compile | 2 errors | Tests clone `Beat`, `disabled` import, view errors |
| rollcall, alt-g | One message or question to many agents, answers side by side, standing decisions | 41d84f3 | 16 pass, 2 fail | 2 errors | The answer parser, one borrow error, `disabled` import |
| scores, alt-m | Which model does best at which kind of task, from your own sessions | 9d78c17 | 22 pass, 2 fail | 1 error | The uncertainty band tests, `focus_handle` on an input |
| drift, alt-d | How far each agent has strayed from what was asked | c8d84a8 | 19 pass, 1 fail | 2 errors | One scoring test, a moved value, the `Session` import path |
| playbooks, alt-p | Saved multi-step runs with checks, retries and stop conditions | ded2291 | do not compile | not reached | One borrow error in `run.rs:591`, then the first real test run |

## Why this order

- `pulse`, `claims` and `radar` catch trouble the other views cannot show. `pulse` already does so in the busy demo.
- `fuel` answers the usage limit question directly.
- `board` and `fuel` are nearest to done, together with `pulse`.
- `playbooks` and `wires` are large and have not had one passing test run.

## Not started

Every stretch goal: reserving a file (radar), the pull request receipt (claims), presentation mode (board), recording a playbook, and a model's form over time (scores).
