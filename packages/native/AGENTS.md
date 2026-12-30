# BanyanCode native desktop (`packages/native`)

A Rust desktop client for the BanyanCode background service. GPUI 0.3 draws everything on the GPU; there is no web view.

## Layout

| Crate | Holds | Must not contain |
| --- | --- | --- |
| `crates/client` | wire types, the live `Store`, HTTP, events, PTY, demo script | any UI or GPUI type |
| `crates/scene` | pure geometry and animation: the banyan tree, graph layout, timeline, camera | I/O, GPUI types, clocks (time is a parameter) |
| `crates/app` | GPUI views, theme, settings, input | blocking calls on the UI thread, wire decoding |

The server stays the source of truth. The app never edits session data itself: it calls the API and waits for the event.

## Rules

- Rust 2024, toolchain pinned in `rust-toolchain.toml`. Build output goes to `CARGO_TARGET_DIR` when set.
- Only depend on crates already in the crate's `Cargo.toml`. Ask before adding one.
- Never block or do heavy work in `render`. Compute on `cx.background_executor()`, cache the result, repaint with `cx.notify()`.
- An idle app draws no frames. Request an animation frame only while something visibly moves.
- Flat colour only: no gradients, no glows, no drop shadows. Depth comes from borders, a lighter or darker flat tone, and movement.
- Take every colour from `theme::Palette` by role. No literal colours in views.
- Every effect (3D, voxel style, falling leaves, motion) reads its switch in `settings::Effects` and has a still version. "Reduce motion" turns all motion off.
- Lists that can grow are virtualized.
- Every clickable thing has a stable `id`, a hover state and, when it is an icon, a tooltip. Keyboard users can reach it.
- Copy: short plain sentences, sentence case, no exclamation marks, no em dashes.
- No `unwrap` or `expect` on data from the server, disk or user. Show failures in the UI in words the user can act on.
- Comments say why, never what. No banner comments. Prefer early returns over `else`.
- Tests cover logic (reducers, layout, parsing) with real implementations, not mocks.

## Commands (run in `packages/native`)

```sh
cargo check -p banyan-app
cargo test -p banyan-client -p banyan-scene
cargo clippy --workspace -- -D warnings
cargo run -p banyan-app -- --demo       # scripted session: no server, no model
cargo run -p banyan-app -- --demo=huge  # small, large or huge: 5,000 made-up sessions, 64 agents, 100,000 files
```

## Speed

The scene and client timing examples take a budgets file. Limits live in `budgets/scene.json` and `budgets/client.json`, in microseconds per bench.

```sh
cargo run --release --locked -p banyan-scene --example timings -- --budget budgets/scene.json
cargo run --release --locked -p banyan-client --example timings -- --budget budgets/client.json
```

Each run prints one budget line per bench: its median, its limit, and the share of the limit used. The run exits with code 1 if a median is over its limit. It also exits with code 1 if a budgeted bench did not run, so a renamed bench cannot pass silently. CI runs both commands in the Windows job after the tests.

A limit is the plan target when there is one and it is at least 4 times the measured median. Otherwise the limit is 4 times the measured median, rounded up to a clean number. Medians are measured in release mode, best of three runs, with nothing else heavy running. Limits are never tighter than 4 times the median because CI machines are slower and noisy.

Change a limit when the plan target changes, or when a bench is renamed or replaced. Rename the bench in the budgets file in the same change. Raise a limit only after a budgeted run fails and the slower number is confirmed as the new best of three on a quiet machine. Do not raise a limit to hide a regression.

## Working on a view

- `AppState` (`state.rs`) is the only shared state. Read it with `state.read(cx)`, change it through its methods, subscribe to `Signal` and ignore what you do not show.
- `state.call(...)` runs an API request and tells the user when it fails. The answer to an action arrives as an event, so do not patch the store.
- Draw the moment `state.moment()`: when `state.playhead` is set, the user looks at the past, and nothing newer than it may show.
- `Palette::of(cx)` gives colours; `Palette::sheer(color, cx)` is for large surfaces, so the window backdrop can show through. Text, inputs and menus stay solid.
- Components come from `gpui_kit::component` (`button`, `input`, `menu`, `select`, `text::TextView`, `resizable`, `dialog` and so on). Their source is in the cargo registry (`gpui-component-1.2.0`, `gpui-base-1.2.0`, `gpui-0.3.0`): read it before guessing a signature. Dialogs, sheets and notifications are drawn by the window root.
- `use gpui_kit::prelude::*;` brings in the traits.

## Seeing it

Build with `--features driver`, then drive the real window over stdin. It needs no focus and does not take the mouse:

```sh
export GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE=1440x900 BANYANCODE_DESKTOP_SETTINGS=<a scratch file>
printf 'wait 1500\nclick label:Agents\nscreenshot D:/some/where.png\nquit\n' | <target dir>/debug/banyancode-desktop --demo
```

Commands: `find`, `click label:X | id:X | role:X`, `move`, `drag`, `scroll`, `key ctrl-k`, `type text`, `wait <ms>`, `screenshot <path>`, `resize`, `appearance light|dark`, `quit`. Look at the picture before saying a view is done, in light and dark, at 1440x900 and 900x600.
