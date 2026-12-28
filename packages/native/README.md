# BanyanCode Native

BanyanCode Native is a desktop app for the BanyanCode background service.
It draws its own window with GPUI. It has no web view.

The server stays the source of truth.
The app calls the API and waits for the event that answers it.
It never edits session data itself.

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
