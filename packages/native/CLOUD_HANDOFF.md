# Cloud handoff

106 fixes to `native-desktop` at `5fcc0b8cc5`, made and tested on Linux. Nothing was merged, no pull request was opened, and nothing was published or tagged.

**Main branch to bring in: `claude/native-desktop-cloud-fixes`.** `claude/native-lab-fixes` holds only its first three commits, so you don't need it.

## Test results on this branch

- `cargo test --locked --workspace`: 201 passed, 0 failed, 1 ignored. The base had 2 of 110 failing.
- `cargo clippy --locked --workspace --all-targets -- -D warnings`: no findings. One cargo warning stays: `alacritty_terminal` is unused until the terminal view exists.
- `cargo fmt --all -- --check`: clean. `bun script/banyancode/patch-ledger.ts`: ok.
- Rust 1.100.1 was used here. The pinned 1.101.0 may add lints.
- The combined build was opened in demo mode and looked at (code map, review). With a stand-in server, a failed first message and a failed later message each came back once.

## Not checked

- Windows and macOS. Only Linux was run, so the Windows build and its font, file and process code are untested.
- A real BanyanCode server. Live behaviour was driven against small stand-in servers written from the TypeScript source.
- Real ssh, `gh`, notifications, input method composition, dropping and pasting files.
- The fixes were each tested alone. Together they were only covered by the test suite and the short run above.

## Bring it in

1. Merge this branch before your agents' new view work, or right after it. Expect conflicts in `app/src/state.rs`, `shell.rs`, `views/chat/*`, `views/map/*`, `views/review/*`, `views/sessions.rs`, `views/settings.rs` and `specs/banyancode/v2-patches.md`.
2. `scene/src/camera.rs` `depth()` had the wrong sign, which drew the code map's blocks inside out. If your side already changed the sort or `near` in `views/map` to make up for it, take that change out.
3. Undo and commit in the review desk could lose work before (`d51243efc`, `cc69d9e4c`, `9865a4317`, `9f9ea1a25`, `e64af4728`). Keep these if you have to choose.
4. A failed send is given back by `views/chat/composer.rs`, which goes by the notice texts "Could not send the message", "Could not run the command" and "Could not start a session". Change both together.

## Known problems, not fixed

Before a dev build:

- `client/src/discovery.rs` reads only `service.json`. A dev CLI registers in `service-dev.json`, so the app never finds it. `BANYANCODE_SERVER_URL` and `BANYANCODE_SERVER_PASSWORD` get around it.
- A question from an MCP server is never shown, so the agent waits for good. A tested patch exists but no longer applies cleanly, see below.

Before a stable release:

- `views/fleet.rs`, `terminal.rs` and `timeline.rs` are placeholders on this branch, though the README describes them as working.
- The app version is always 0.1.0, the exe is unsigned, and a crash leaves no log.

Others:

- `packages/core/src/plugin/vcs/git.ts`: with `core.autocrlf=true` a one-line edit shows as the whole file changed. `color.ui=always` hides every diff. `textconv` output can reach an undo.
- Attached files and "Queue for after" are dropped when the message is a slash command. A tested patch exists.
- `state.rs` never loads the inbox, so messages queued before a session was opened don't show above the input.
- Model and agent menus stay old when a key or an agent file is added elsewhere.
- Only the current folder's waiting questions are read, so a session waiting in another folder has no "Needs you" until it is opened.
- A review hook that never ends can't be cancelled.
- In the test driver, `appearance dark` leaves half the window light. The base does the same, and the setting in the app was not affected in the reviewers' runs.

## Half-done work

`claude/native-lab-fixes-wip` is this branch plus three unfinished commits (agent names covering each other on the grove, a test for the tree's roots, opening the chat when text is put into it) and two patches in `packages/native/wip/`:

- `chat-mcp-forms.patch`: shows MCP questions and fields that depend on another. Apply by hand, `client/src/store.rs` conflicts.
- `chat-command-files.patch`: sends files and the queue choice with a slash command. `state.rs` conflicts.

Both were tested on the chat reviewer's branch, not on this one. The unfinished commits were not built together.

## Fixes

### Packaging and checks

- `147d7e118` keep LF line endings on Windows checkouts: `.gitattributes`
- `daa86eba9` the patch ledger check no longer blocks the pull request: `specs/banyancode/v2-patches.md`
- `d11da929f` release builds use exactly the crate versions in Cargo.lock: `.github/workflows/banyancode-native.yml`, `script/package.ts`
- `5223d83bd` the packaged Windows app starts without the Visual C++ runtime: `script/package.ts`
- `9f4a949e0` the download carries the licenses of the crates inside it: `README.md`, `script/package.ts`
- `fa3a35b98` the readme in the download says what really starts the app: `script/package.ts`
- `6ff71c5c6` a failed or cancelled check no longer spoils the build cache for good: `.github/workflows/banyancode-native.yml`, `.github/workflows/banyancode-publish.yml`

### Code map and tree

- `156a18c8e` match the server's session rules, draw the code map back to front: `app/src/theme.rs`, `client/src/model.rs`, `client/src/store.rs`, `scene/src/camera.rs` and more
- `66b7193b7` let panels over the code map and grove take their own clicks: `app/src/views/grove.rs`, `app/src/views/map/mod.rs`
- `18eda8f81` pick the file that shows under the pointer on the code map: `app/src/views/map/city.rs`, `app/src/views/map/mod.rs`
- `425c2b8e0` match agents' file paths to the code map's own files: `app/src/views/map/mod.rs`, `app/src/views/map/paths.rs`
- `c8e15f488` load the code map again when the folder or its graph changes: `app/src/views/map/mod.rs`, `app/src/views/map/paths.rs`
- `e7eece964` stop marking failed edits and lights that never go out: `app/src/views/map/mod.rs`
- `030d836f7` lay out the code map in seconds when one folder is far larger than the rest: `scene/src/graph.rs`
- `5231a2fa6` draw the code map's folder plates back to front: `app/src/views/map/mod.rs`
- `7e865eccb` keep blocks and names on the code map from being cut off: `app/src/views/map/mod.rs`
- `9aa3ec16d` keep the code map's file hint and keys in step with the view: `app/src/views/map/mod.rs`
- `84b62734d` turn the tree and the map home the short way: `app/src/paint.rs`, `app/src/views/grove.rs`, `app/src/views/map/mod.rs`
- `fe0094c42` keep the limbs of a session's 71st and later subagents on the tree: `scene/src/tree/shape.rs`
- `312448c9b` stop agent names on the tree from covering each other: `scene/src/tree/marks.rs`
- `cf3def09d` draw nearer neighbour trees over farther ones: `scene/src/tree/marks.rs`
- `7879f8e32` stop the code map from jerking at the end of a flight: `scene/src/anim.rs`
- `2cb190ed0` draw a timeline mark that sits at the very end: `scene/src/timeline.rs`
- `ec76c9105` rebuild the tree's cubes only when its shape changes: `scene/src/tree/shape.rs`, `scene/src/tree/voxel.rs`
- `aa3e64491` keep the tree smooth when many agents make calls: `scene/src/tree/voxel.rs`
- `e505a84d0` fit the code map and its agent names to the view: `app/src/views/map/mod.rs`
- `fe9c9caf8` say "Done, 1 step" on the grove's cards: `app/src/views/grove.rs`

### Window, sessions, settings

- `aa411b9ce` reload sessions, folders and subagents that were missed: `app/src/state.rs`, `app/src/views/sessions.rs`
- `b65164a9b` keep settings when one is unreadable or two windows save: `app/src/settings.rs`, `app/src/shell.rs`
- `692770996` keep shortcuts working after hiding the panel in use: `app/src/shell.rs`
- `bd8ed6be2` remember the chat width: `app/src/shell.rs`
- `a8eeb9af5` make red buttons and the ready state readable: `app/src/shell.rs`, `app/src/theme.rs`
- `468cc6f1b` do not announce questions that were already waiting: `app/src/alerts.rs`, `app/src/shell.rs`, `app/src/state.rs`
- `eb1348029` let a click move the cursor while renaming a session: `app/src/views/sessions.rs`
- `bbb352dfe` keep ages and days in the session list current: `app/src/views/sessions.rs`
- `e7348d659` do not mark a session unread that finished in view: `app/src/views/sessions.rs`
- `e447c7363` list only the chosen session under recent: `app/src/views/palette.rs`
- `85a5ea168` treat a folder argument with a slash at the end as the same folder: `app/src/main.rs`
- `5e26d740a` reconnect to a service that restarted elsewhere: `app/src/state.rs`
- `2725b6021` list every session, and none that are gone: `app/src/state.rs`
- `9aa21614a` show subagents of subagents in older sessions: `app/src/state.rs`
- `cc6a24a3d` keep messages that arrive while a session loads: `app/src/state.rs`
- `6538d77a3` start one session and keep the text when sending fails: `app/src/state.rs`, `app/src/views/palette.rs`, `app/src/views/sessions.rs`, `app/src/views/settings.rs`
- `5724e9979` show whole section names and hints in settings: `app/src/views/settings.rs`
- `be28545f3` show every tab and the whole chat in a small window: `app/src/main.rs`, `app/src/shell.rs`
- `855d28cb4` keep Enter and arrows in the session list from acting twice: `app/src/views/sessions.rs`
- `f787b08ca` give session rows room for larger text: `app/src/views/sessions.rs`
- `d7044f91b` ask again before deleting another colour scheme: `app/src/views/settings.rs`
- `038a4e0bf` draw dialogs and notices without a drop shadow: `app/src/shell.rs`, `app/src/views/palette.rs`, `app/src/views/sessions.rs`, `app/src/views/settings.rs`
- `9ded270d2` reach the stage tabs with the Tab key: `app/src/shell.rs`
- `240f07556` save a colour scheme when Enter is pressed in its name: `app/src/views/settings.rs`
- `45bd138d4` keep the command palette open when nothing matches: `app/src/views/palette.rs`
- `36c62860b` shortcuts work from the start when the chat is hidden: `app/src/shell.rs`
- `19ceeb2e8` bring a failed message back once: `app/src/state.rs`, `app/src/views/sessions.rs`

### Chat

- `5511e0aae` keep removed comment lines in a diff: `app/src/views/chat/parts.rs`, `app/src/views/chat/transcript.rs`
- `ffd86b3ee` name folders and patched files in tool lines: `app/src/views/chat/transcript.rs`, `app/src/words.rs`
- `d94026fb5` show failures and running steps at the moment looked at: `app/src/views/chat/transcript.rs`
- `15afbce68` ask for older messages once when loading them fails: `app/src/views/chat/mod.rs`, `app/src/views/chat/parts.rs`
- `298c4b740` keep the text after a picked command: `app/src/views/chat/composer.rs`
- `af8859446` keep unsent text with its session and after a failed send: `app/src/views/chat/composer.rs`
- `532263880` let a question with a link be answered: `app/src/views/chat/asks.rs`
- `3724109ce` keep a double click from approving the next request: `app/src/views/chat/asks.rs`
- `6f28b69a1` offer Always allow only when the server can remember it: `app/src/views/chat/asks.rs`
- `75f90d675` show your own message as you wrote it: `app/src/views/chat/parts.rs`
- `0a78443e4` declare localtime_r once the same way: `app/src/views/chat/parts.rs`
- `8eca2d0c0` say that a subagent stopped or failed, not that it never started: `app/src/views/chat/parts.rs`, `app/src/views/chat/transcript.rs`
- `5218d7805` leave out the totals of a turn that is only partly loaded: `app/src/views/chat/mod.rs`, `app/src/views/chat/transcript.rs`
- `636d2d64c` keep Stop and Send in view in a narrow chat: `app/src/views/chat/composer.rs`
- `f885095f8` attach files from network and WSL folders: `app/src/views/chat/composer.rs`
- `8cd7ad801` start one session when Enter is pressed again while it starts: `app/src/views/chat/composer.rs`

### Server connection and session data

- `a041d00ef` keep typing in the terminal while a resize is slow: `client/src/pty.rs`
- `d2ccec63d` show the code map once its build has finished: `client/src/api.rs`
- `5d9c1087e` say when a named server refuses the password: `client/src/api.rs`, `client/src/discovery.rs`
- `e9546d08f` connect to a service that listens on every address: `client/src/api.rs`
- `ba6dbab86` show why a worktree could not be made or removed: `client/src/api.rs`
- `68811fbd0` stop waiting for a terminal that never connects: `client/src/pty.rs`
- `3af25c934` do not lose a request sent as an idle connection closes: `client/src/api.rs`
- `eff7fa8a5` keep what an agent writes while its session is loading: `client/src/store.rs`
- `4dceb9e05` keep new questions, names and run states when an older list arrives: `client/src/store.rs`
- `0321ba223` show a message that was queued before the app connected: `client/src/store.rs`
- `4ffe8e350` drop queued messages and older pages when going back is final: `client/src/model.rs`, `client/src/store.rs`
- `11c1b91fc` stop showing a delivered message as queued after a reconnect: `client/src/store.rs`
- `bf50de18a` take a permission question back when its agent is stopped: `client/src/store.rs`
- `b3478d5f5` stop showing a retry on a step that was already replaced: `client/src/store.rs`
- `22f9ae78b` do not add a shell row when a command from an older page ends: `client/src/store.rs`
- `4d930465e` keep a stopped tool failed when its result comes late: `client/src/store.rs`
- `d93fbe044` remember how the last run ended while a new one works: `client/src/store.rs`
- `13405f0a9` move a working session to the top as the server does: `client/src/store.rs`
- `bde0cd044` name a fork made elsewhere at once: `client/src/store.rs`
- `542ce3d9c` list a new or renamed project at once: `client/src/store.rs`
- `5c4322676` show sessions and steps that hold a value from a newer server: `client/src/model.rs`
- `cdc84ee9f` make the demo follow the order of a real run: `client/src/demo.rs`

### Review desk

- `ee91dfba5` say what really went wrong when git cannot run: `app/src/views/review/git.rs`
- `d51243efc` a refused commit no longer changes what was staged: `app/src/views/review/git.rs`
- `cc69d9e4c` undoing a deleted script or link brings back the same kind of file: `app/src/views/review/git.rs`, `app/src/views/review/patch.rs`
- `9865a4317` undo refuses what it cannot bring back intact: `app/src/views/review/git.rs`, `app/src/views/review/mod.rs`
- `9f9ea1a25` undo keeps the line endings of the file: `app/src/views/review/git.rs`
- `e64af4728` undo takes out the piece that was pressed, not one that looks the same: `app/src/views/review/git.rs`, `app/src/views/review/mod.rs`, `app/src/views/review/patch.rs`
- `3c3a5b20f` an undone piece stays with its session when you switch away: `app/src/views/review/mod.rs`
- `0b113fb67` comments stay when they could not be sent: `app/src/views/review/mod.rs`
- `fdd99987f` say why a changed file shows no lines: `app/src/views/review/mod.rs`, `app/src/views/review/patch.rs`
- `ee77d9fa7` undo works in files whose names hold tabs, line breaks or backslashes: `app/src/views/review/git.rs`, `app/src/views/review/patch.rs`
- `e8364aa1d` a failed check opens the file it names: `app/src/views/review/checks.rs`, `app/src/views/review/words.rs`
- `fd3b328f1` name the review source for what it shows, the last turn: `app/src/views/review/mod.rs`
- `3f2325bb7` pushing over ssh fails with words instead of waiting for a password: `app/src/views/review/git.rs`
- `070ec4947` draw the commit and pull request dialogs without a drop shadow: `app/src/views/review/ship.rs`

## Optional features

These branches are extras for the user to choose from. Most are unfinished, they were not tested together or with this branch, and the limit cut them off. Merge none of them without the user's pick. State as of 20:29 UTC, from their commits and notes, not checked here.

| Branch | Finished | Half done, on the `-wip` branches |
| --- | --- | --- |
| `claude/native-lab-insight` | A stage with lenses: trace a changed line to its request, claims against the log, dead ends, decisions, agents over time, compare two sessions, story, while you were away, spend, context x-ray, search all sessions, churning files. `LAB_INSIGHT.md` | none |
| `claude/native-lab-find` | Jump keys, search everything, links to a place, pick up where you left off, find in view. `LAB_FIND.md` | Bookmarks, go to anything, back and forward, saved searches |
| `claude/native-lab-fast`, `-fast-look` | Speed and robustness of client and scene, readable colours, status shapes, interface zoom. `LAB_FAST.md`. Fixes some of the same bugs as this branch in `store.rs`, so expect conflicts and keep one version of each. | `-fast-app-wip`, `-fast-keys-wip`: event bursts, frame panel, keyboard and screen reader use |
| `claude/native-lab-polish`, `-polish-notices` | Clear numbers, long names, steady title bar, live ages, quiet notices. `LAB_POLISH.md` | Seven `-polish-wip-*` branches: density, icons, motion, notices, panels, screens, states |
| `claude/native-lab-start` | Demo picker base and a picture script. `LAB_START.md` | First-run guide, practice session, help, tour, guide. The app doesn't compile there |
| `claude/native-lab-custom` | Only the base | Eight `-custom-wip-*` branches: bars, keys, layout, looks, prefs, schemes, studio, tree. Status bar, shortcut editor, split view, scheme gallery and colour studio are the furthest |
| `claude/native-lab-prompt` | Prompt desk with a draft per session | Brief builder, library, playbooks, history, queue and about 15 more |
| `claude/native-lab-steer` | Busy demo and the base | Inbox, radar, pulse, claims, board, playbooks, tripwires and more |
| `claude/native-lab-code` | Only the base of a Reading tab | none on GitHub |
| `claude/native-lab-visual` | Not on GitHub | Not on GitHub |
