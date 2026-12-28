# BanyanCode Native

BanyanCode Native is a desktop app for the BanyanCode background service.
It draws its own window with GPUI. It has no web view.

The server stays the source of truth.
The app calls the API and waits for the event that answers it.
It never edits session data itself.

New here? Read [the guide](docs/guide.md).

## What it shows

- **Grove:** the open session as a voxel tree. The lead agent is the trunk and every subagent is a limb.
- **Code map:** every file as a block on the plate of its folder. A block grows with the number of files that use it. It lights up as agents read and edit, and "What can break" marks everything that depends on a change.
- **Agents:** every agent of the session, with stop and steer. A race gives one task to several models, each in its own worktree, and merges the one you pick.
- **Review:** the changes piece by piece, with keep, undo and comments, checks, commit, push and pull request.
- **Terminal:** shells in the project folder.
- **Time bar:** drag it to look at any earlier moment. Files on disk only change when you restore one.

Colour schemes, single colours, fonts, corner radius, window blur and translucency, motion and the 3D camera are all in the settings.

## Run

Run the built binary. It talks to the BanyanCode service on this machine.
Pass a project directory to open it there.

```sh
banyancode-desktop ./my-project
```

Use `--demo` to run a scripted session. The demo needs no server and no model.

```sh
banyancode-desktop --demo
```

## Build

Rust is pinned in `rust-toolchain.toml`.
Run the commands in this directory.

```sh
cargo build -p banyan-app
cargo test -p banyan-client -p banyan-scene
cargo clippy --workspace -- -D warnings
cargo run -p banyan-app -- --demo
```

Release builds write the binary to `CARGO_TARGET_DIR` when set.
On Windows, `crates/app/build.rs` embeds the icon and the version info
in the exe when a resource compiler is present.
Without one, the build still works and warns.

## Package

The package script builds a release binary and packs it for download.

```sh
bun script/package.ts
```

It writes a zip on Windows and macOS and a tarball on Linux.
Each archive holds the binary, the license and a short readme.
A `.sha256` file sits next to the archive.

Use `--target` for a Rust triple, and `--skip-build` to pack a binary
that is already built.

## Pictures

`bun script/pictures.ts` takes the pictures in `docs/pictures` from the running demo, dark and light. `--check` says which views no longer look like them.

## Layout

- `crates/client`: the API, the event stream and the store that folds events into sessions. No UI.
- `crates/scene`: geometry for the tree, the code map and the time bar. No UI either, so it can be tested alone.
- `crates/app`: the window. Each view in `src/views` reads `AppState` and redraws only when something it shows changed.

`crates/client/examples/live.rs` checks the client against a real service on a test port:
start one with `banyancode serve --port 29977`, set `BANYANCODE_SERVER_URL` and run
`cargo run -p banyan-client --example live`.
