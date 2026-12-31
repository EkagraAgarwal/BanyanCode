# BanyanCode Native

BanyanCode Native is a desktop app for the BanyanCode background service.
It draws its own window with GPUI. It has no web view.

The server stays the source of truth.
The app calls the API and waits for the event that answers it.
It never edits session data itself.

## What it shows

- **Grove:** the open session as a voxel tree. The lead agent is the trunk and every subagent is a limb. The row under it names the kinds of step with their colours; click one to see only those cubes. Click an agent for its details. Agents from earlier turns leave the tree.
- **Plan:** the plan the agent wrote, with its to-do list beside it. Steps tick off as the work goes on, sections that changed since you approved are marked, and you can comment on one section, ask for changes or approve. The same plan opens as a page in the browser.
- **Code map:** every file as a block on the plate of its folder. A block grows with the number of files that use it, and its windows light up as agents work on it. Pick a file to see what it imports and what imports it. "What can break" marks everything that depends on the changed files and counts the tests that can catch it. "Links" chooses which kinds of links all of this counts: imports, calls, tests, types and other uses. "Views" keeps up to twelve places per project to come back to.
- **Agents:** one row for each agent of the session, grouped by whether it needs you, works, stopped or is done, with stop and steer. Set how many may work at once. A parallel run gives one task to several models, each in its own worktree, and merges the one you pick.
- **Review:** says whether the changes are ready and what is left to settle, then shows them piece by piece under the agent that made them, with keep, undo and comments, checks, commit, push and pull request.
- **Terminal:** shells in the project folder. In demo mode it is a scripted terminal, not a real shell.
- **Insight:** optional lenses that read a session back in different ways. They are off by default. See below.
- **Follow:** what every agent at work has in hand, side by side: the file it reads, the code it types while it types it, the command it runs and what that prints. Click an agent to see only that one, and step through its work with the arrows. It also shows any earlier moment of the time bar.
- **Time bar:** drag it to look at any earlier moment. Files on disk only change when you restore one.
- **Chat:** messages with attached files, slash commands and questions from the agent. "Needs you" collects every question that waits, and focus reading hides the steps. A form field that depends on an earlier answer is asked only when that answer calls for it, and a question from an MCP server shows in its folder's chat. Text that did not arrive goes back in the box, in the session it was written for.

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

## Insight lenses

Insight is an extra stage with lenses that read finished and running sessions back.
All lenses are off by default.
Turn them on in Settings, on the Make it yours page, in the Insight group.
Then open the Insight tab, or press ctrl-6.
Turn every lens off and the tab goes away again.

- **Said and did:** holds each claim an agent makes against the log. It marks claims as backed, out of date, contradicted or without evidence. It also lists parts of your request that left no trace.
- **Why this line:** follows a changed line back to the edit, the thinking behind it, the lead's brief and your request. It shows older versions of the line too.
- **While you were away:** what finished, failed or waits for you in all sessions, with a digest to copy.
- **Critical path:** agents plotted over time, the chain of work that set the finish, and work that could have started together.
- **Story:** the session told in chapters. It can be saved as one HTML file with secrets masked.
- **Money:** cost by agent, model and use, with the burn rate and when a budget runs out.
- **Side by side:** two sessions compared, with the point where they went different ways and both diffs of a file.
- **Decisions:** what agents chose, turned down and assumed. It can be copied as a decision record.
- **Lost time:** repeated runs, rewritten edits and unused work, with a line for AGENTS.md for each kind.
- **Context X-ray:** what fills an agent's context window at each step, and what is carried for nothing.
- **Hot files:** files that keep changing, change together, or do not last.

Most lenses take you to the moment they describe when you open one of their rows.
While you look back in time, nothing newer than that moment shows.
The one item you opened stays marked as the current moment.

## The strip beside the chat

The slim strip at the right of the chat is the whole conversation: a mark for every message and
step, bright for what you wrote, in the colour of the tool for steps, red for what failed. Point
at it to see what a mark is, click or drag to go there, and go to its end to follow new messages
again. In a long chat the marks around the pointer grow. Settings has a switch that brings the
plain scroll bar back.

## Looking inside a file

Hold alt and point at a file in the chat, in Review or on the code map. A panel shows what is
in it, with the lines the agent read or changed marked. Move onto the panel to keep it open
for scrolling and copying. The code map also lights up the file you point at in another view.

## Time-lapse of a file

**Time-lapse** in Review plays how agents wrote the open file, one edit after the other. Lines
glide to their new place, removed ones fade and new ones are written in, with a bar in the
colour of the agent that wrote each line. The panel you get by holding alt has it too, as the
play button. Space plays and pauses, left and right step, Home and End jump.

The edits come from the session and its subagents, and are undone from the file as it is now.
When something else changed the file as well, edits that no longer fit are left out and counted.

## Finding things

Five finding features are off by default. Turn them on in Settings, on the Make it yours
page, in the Finding things group. With a feature off its shortcut does nothing, as before.

- **Search everything** (ctrl-shift-f): one search over sessions, messages, thinking,
  tool calls and files, with filters such as `is:failed`. Sessions that are not loaded
  are read from the server only when you ask to search them too. The read can be stopped.
- **Jump keys** (ctrl-;): a letter appears on every button, row and field. Type the
  letter to press it there, or hold shift for its menu.
- **Pick up where you left off** (alt-n): what finished, failed or waits for you since
  you last looked, counted in the open session.
- **Find in this view** (ctrl-f): find words in the chat of the shown agent, including
  folded output, with f3 for the next match.
- **Links to a place** (ctrl-shift-c): copy a `banyancode://` link to the message, agent
  and view you are at. Opening one takes you back there. Paste one into a chat to suggest
  it to the agent, pass `--open <link>` on the command line, or send it to the running app
  as a URL. A link that cannot be read is refused with a plain message.

## Make it yours

Settings has one Make it yours page with every optional feature. Insight lenses,
finding features and the features below sit there in groups, one line each.
Everything on that page is off by default.

- **Shortcuts:** change any shortcut, including the finding ones. The editor checks
  for clashes and for keys that type instead. Presets are built in. Shortcuts can be
  saved to a file and read back.
- **Colour studio:** make a colour scheme from ten colours. The other colours are
  mixed from them. The studio checks contrast and colour vision. A scheme can be
  saved, exported and imported.
- **Scheme gallery:** 24 more schemes to try in the whole window. A scheme is kept
  only when Use this scheme is pressed.
- **Split view:** two stages at once, side by side or stacked. The divider can be
  dragged. Each side has its own tabs.
- **Status bar:** a thin bar under the window. Pick what it shows. It can stay
  as it is, show less, or grow.

A damaged settings file keeps what can be read. The part that could not be read
stays beside it as a `.bak` file.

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

Timings for the hot paths are in `crates/client/examples/timings.rs` and `crates/scene/examples/timings.rs` (`cargo run --release --example timings -p banyan-client`); the client one prints a digest of the final store, so re-record it only when the store's meaning changes. While a transcript loads, `Store::recent` keeps the events that arrive (90 second window) and `set_messages` replays those at or after the copy's last moment. The tree grid is built incrementally and the code map layout uses a grid; tests in `crates/scene/tests` hold both equal to a fresh build and a plain sweep.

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
