# BanyanCode Native

BanyanCode Native is a desktop app for the BanyanCode background service.
It draws its own window with GPUI. It has no web view.

The server stays the source of truth.
The app calls the API and waits for the event that answers it.
It never edits session data itself.

## What it shows

- **Grove:** the open session as a voxel tree. The lead agent is the trunk and every subagent is a limb.
- **Code map:** every file as a block on the plate of its folder. A block grows with the number of files that use it. It lights up as agents read and edit, and "What can break" marks everything that depends on a change.
- **Agents:** every agent of the session, with stop and steer. A race gives one task to several models, each in its own worktree, and merges the one you pick.
- **Review:** the changes piece by piece, with keep, undo and comments, checks, commit, push and pull request.
- **Terminal:** shells in the project folder. In demo mode it is a scripted terminal, not a real shell.
- **Time bar:** drag it to look at any earlier moment. Files on disk only change when you restore one.
- **Chat:** messages with attached files, slash commands and questions from the agent. A form field that depends on an earlier answer is asked only when that answer calls for it, and a question from an MCP server shows in its folder's chat. Text that did not arrive goes back in the box, in the session it was written for.

Colour schemes, single colours, fonts, corner radius, window blur and translucency, motion and the 3D camera are all in the settings.

## Install

Windows x64 is supported today.

With the setup program:

Download `banyancode-setup-windows-x64.exe` from the BanyanCode GitHub release.
Run it. It installs for your user only and does not ask for admin rights.
It installs the desktop app and the `banyancode` command in `%LOCALAPPDATA%\Programs\BanyanCode`, and adds a Start menu entry. A desktop shortcut is optional and off by default.
The setup program is unsigned.
Windows may show a SmartScreen prompt.
Only continue if you downloaded the file from the BanyanCode GitHub release.
Choose More info, then Run anyway.

With npm:

```sh
npm install -g banyancode
banyancode desktop
```

Pass a folder to open that folder.
The first run downloads the desktop app build for the same BanyanCode version.
The download is checked against its checksum file before anything runs.
Later runs use the cached copy.
Use `banyancode desktop --path` to print where the desktop app is.

Updates:

With the setup program, download the new setup program and run it over the old one.
If the app is running, setup asks you to close it first.
`banyancode upgrade` will tell you to get the new setup program.
It will not use npm for a setup install.

With npm, update the npm package as before.
The next `banyancode desktop` run downloads the desktop app for the new version.

Uninstall:

With the setup program, open Windows Settings, go to Apps, and remove BanyanCode.
That removes the program files, the shortcuts and the PATH entry this setup program added.
It keeps your sessions, settings, logins and service data.

With npm, remove the package with `npm uninstall -g banyancode`.
The cached desktop app copies stay in the BanyanCode cache folder until you delete them.

## Run

Run the built binary. It talks to the BanyanCode service on this machine.
It finds the stable service first, and a dev build's service when the stable one does not answer.
Pass a project directory to open it there.
Set `BANYANCODE_SERVER_URL` (and `BANYANCODE_SERVER_PASSWORD` when the service has one) to talk to a specific service instead of discovering one.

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
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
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
Each archive holds the binary, the license, the licenses of the bundled crates and a short readme.
A `.sha256` file sits next to the archive.

Use `--target` for a Rust triple, and `--skip-build` to pack a binary
that is already built. The script builds with `-j 4` by default; pass
`--jobs=<n>` to change that.

The packaged binary is built without the screenshot driver. The driver
(`--features driver` for debug builds, `driver-in-release` for release
builds) is a development extra that reads commands on stdin; it is never
in a packaged build.

## Known gaps

- A kept or undone piece in Review is remembered for the life of the app
  window only. After a restart the piece shows as undoable again, although
  the files on disk already match the decision.
- The Grove moves the camera, growth and session changes at display rate,
  and the quiet sway, slow rotation and falling leaves at 30 frames a second
  while agents work in a visible window. It stops entirely when nobody
  works, the window is inactive, or motion is off in settings, and starts
  again by itself when the window comes back. Repainting the tree at that
  rate still costs a large share of one core while agents work, because
  every frame paints about 6,000 facets; an idle session draws nothing.

## Layout

- `crates/client`: the API, the event stream and the store that folds events into sessions. No UI.
- `crates/scene`: geometry for the tree, the code map and the time bar. No UI either, so it can be tested alone.
- `crates/app`: the window. Each view in `src/views` reads `AppState` and redraws only when something it shows changed.

`crates/client/examples/live.rs` checks the client against a real service on a test port:
start one with `banyancode serve --port 29977`, set `BANYANCODE_SERVER_URL` and run
`cargo run -p banyan-client --example live`.
