# LAB_FAST: speed, robustness and accessibility

Stopped by the usage limit at about 19:13 UTC on 28 December 2026, in the first of two planned rounds. Nothing was built or tested after that.

| Branch | State | Holds |
| --- | --- | --- |
| `claude/native-lab-fast` | finished | client speed, client robustness, scene speed (36 commits and one join on aa411b9) |
| `claude/native-lab-fast-look` | finished, needs switches in the settings view | motion, contrast, text size, shapes, zoom (6 commits on aa411b9) |
| `claude/native-lab-fast-keys-wip` | half done | keyboard use and screen reader names (1 commit on aa411b9) |
| `claude/native-lab-fast-app-wip` | half done, last build failed | burst handling, tree redraws, hidden performance panel, `--stress` (8 commits on aa411b9) |

All start from aa411b9 (the review thread's three fixes on 5fcc0b8cc5), so they need that branch first.

## Most promising first

1. **Keep what happens while a session loads** (32837bd). Events that arrived while a transcript was loading were lost, so a tool could look "running" until the next reload. Also bb8ffe1, f3ef08b, 9da1abe, 19b3b67, 60422de and 1d8ac08: the app now says why it cannot connect, shows nothing twice, and keeps messages it does not fully understand.
2. **Large sessions**: one new tool call on a 40 agent tree 7.1 to 1.1 ms on the UI thread (c7e8c09), listing 64 agents among 5000 sessions 169 to 6.6 us and called for every streamed piece of text (bf30618), code map of 30000 files laid out in 387 instead of 737 ms (ad86296), a file that is not on the map found out in 1 instead of 82 us (70cb49f).
3. **Motion really off, and readable colours** (branch look): dialogs and menus kept sliding with motion off; now a working demo asks for no frames. 340 of 1456 measured colour pairs miss the WCAG targets today; `access.readable_colors` makes all pass.
4. **Keyboard and screen reader** (branch keys-wip): stage tabs with arrow keys, F6 between panels, the grove usable without a mouse, names for the window's parts.
5. **Burst handling and the performance panel** (branch app-wip): likely the largest gain in the real window, because today every streamed word rebuilds the whole tree, but not measured and not confirmed to build.

## What was really tested

Helpers ran these; no check was repeated after the limit.

- Client: fmt, clippy with warnings denied and all client tests on each commit, and all 74 on the join e2978d0.
- Scene: fmt, clippy and all scene tests on each of the 14 commits, then once more on each. On this branch they are cherry-picked onto e2978d0. The scene folder is identical to the tested one, but the two together, and the app on top of them, were not built. Run `cargo test --locked --workspace` before taking the branch.
- Look: 57 app tests passed on the whole set. Alone, 8c9134c (49), 7fdd86f (55) and 72e4c27 (56) passed; b7bae47, 6db9124 and 7e1dd39 were not run alone. Screenshots in dark and light were looked at by the helper.
- Keys: 55 app tests passed, among them six that press keys in a headless demo window. No screenshots of the focus ring.
- App: the last test build failed with missing imports (`stress`, `MAX_LEAVES`) that are present in the branch, so perhaps a stale build, perhaps not. Treat every commit there as unbuilt. No before and after numbers were saved.
- Clippy with `-D warnings` fails for the app on Linux already at aa411b9 (seven old warnings: `localtime_r` declared twice, `steer` unused, and others in views).
- Nothing was run on Windows or macOS.

## Half done: what is left

**keys-wip** (c35ba95). Was being split into five commits when it stopped: label clicks in the grove picking the wrong agent, focus kept when its panel is hidden, tabs and landmarks, grove keys, and the test. Left: the split, screenshots of the focus ring in both modes, the audit of the other views and the exact changes for them (not written down).

**app-wip**. Was rebuilding its commits one by one. Left: a clean build and tests, before and after numbers from `cargo test --locked -p banyan-app --features driver bench -- --ignored --nocapture`, screenshots of the panel, and the panel's text on Windows and macOS. Panel: `"show_performance": true` or ctrl/cmd-shift-f12, off by default. Large session: `--stress`. When taken with claude/native-lab-fast, drop f2d4ad1 (bf30618 does the same) and f832dbe (same as 21dac3f). It also conflicts with look in main.rs, settings.rs and shell.rs.

**look**. Left: rows in the settings view for the three switches, status marks and text sizes in the views others edit. The exact code is below. Turn on in the settings file with `"access": {"readable_colors": true, "shapes": true, "zoom": 125.0}`. Zoom clips in some views above about 140 percent.

## Only planned

- A second round on the app window itself: frame time on the huge session, chat and map with thousands of messages.
- Following the service to a new port or password without a restart (sketch below, not built).
- Dropping transcripts of sessions not opened for a while, to hold less memory over a day.
- Following a system wish for more contrast. GPUI 0.3 offers nothing for it.
- Memory of a long session was measured, but nothing was kept twice, so nothing changed.

## Commit numbers on claude/native-lab-fast

The scene notes below use the hashes of the tested branch. On this branch they are:

- 4de46ad is 5093218: test(native): time the hot scene functions with one program
- 24b7632 is e241534: fix(native): move a limb's cubes when its parent becomes known
- 1729c33 is 0e5cd71: perf(native): build the cube grid of a tree a quarter faster
- 0db0d4a is c7e8c09: perf(native): add one cube for a new tool call instead of rebuilding the grid
- aecc9cf is ad86296: perf(native): lay the code map out in about half the time
- a2fb8dd is dec8313: perf(native): choose what the code map shows without reading every edge
- c88303f is 70cb49f: perf(native): find out that a file is not on the code map without reading every path
- ea78dfb is 663e589: fix(native): find a file whose known path starts with a dot
- 94f1efd is 793caff: fix(native): hit no file with a pointer that is nowhere
- 3886eae is 37efa14: perf(native): list the bars of a long session four times faster
- 41cb6e0 is 0d6b19a: fix(native): keep a running mark running at the end of time
- e86b821 is a37d9b0: perf(native): measure the tree once per change, not once per frame
- 56d0d9a is 81d0396: perf(native): search the code map faster on every key press
- 10b39dd is 99e9f80: fix(native): give no name label to a limb without a birth time

Details as the helpers wrote them follow. Paths under /home/claude no longer exist.

## robust: crates/client robustness (branch wip/robust, on aa411b9)

No switches: all of it is fixes, tests and one speedup. Nothing visible changes except the wording of some connection messages. No screenshots taken.
All commits come after 156a18c and aa411b9 and build on them; aa411b9 touched the same reload code in state.rs and store.rs as 32837bd.
Every commit passed fmt, clippy and all tests of banyan-client when it was made. Apply in this order.

Stream group (each needs 1d8ac08):
1. 1d8ac08 fix: say why the event stream cannot be read, and bound its memory
   A login page, an unreadable first event, or keepalives without any event left the app connecting for ever without a word. Each now ends with a reason in the status area. An event above 64 MB or a line without end drops the connection. A refused password is named. Adds the fake TCP server (src/fake_server.rs, test builds only) and 9 stream tests; timings are a private `Limits` struct, defaults unchanged (45 s, 250 ms, 5 s).
   Risk: an answer without `text/event-stream` is refused. The server always sends it (server/src/handlers/event.ts). A proxy that changes the type would now be refused.
2. 33310bf test: requests to a service that hangs, cuts off or is someone else
   Finding: api.rs already had time limits (60 s; commands, shell, revert and worktrees 10 min; checks 11 min). A server that accepts and never answers gives "The BanyanCode service took too long to answer." No change needed.
3. 0d7ba1b fix: wait longer when the event stream keeps dropping
   A service that accepts and closes at once was asked every 250 ms for ever, with a full refetch each time. The pause now grows to 5 s until a connection holds for 5 s.
4. 65c3ada perf: read large server events four times as fast
   Release, best of 40, 16 KB chunks, mostly ASCII tool output: 1.1 KB events 370-440 -> 1870 MB/s, 1 MB event 2.8 -> 0.54 ms, 5 MB event 15.1 -> 3.3 ms. Text full of accents gains less: about 1.55 times.
   Those numbers come from the same parser code and loop built alone with rustc -O (old and new alternated). The committed way: cargo test --release --locked -p banyan-client --lib -- --ignored --nocapture parser_speed
   Also compares the parser with a simple reference on 4000 random streams and splits.
5. b04c72f fix: give up on a terminal that never connects
   The terminal's WebSocket had no time limit. Now 30 s and "The terminal took too long to connect."
6. 6046f67 fix: do not take another program for the service
   A stale registration plus another program answering JSON on that port made the app connect to it instead of starting the service. The answer must now name a version or a process id.

Store fixes (store.rs, helper `store` edits the same file; diffs are small). Each can be picked alone:
7. 9da1abe fix: list a waiting prompt only once
8. 19b3b67 fix: a late tool result does not make a finished run look busy
   Risk: after a run ended, only `session.step.started` or `session.execution.started` makes it live again.
9. f3ef08b fix: show each text, thought and tool call once
10. 60422de fix: a shell command already listed is not marked as ended by its start
11. bb8ffe1 fix: keep messages and sessions with values this app does not know
   Unknown tool state: only that tool reads as unknown. Unknown outcome: the session stays in the list.
12. 31d09e0 test: random, repeated, reordered and broken events against the store (needs 7 to 10)
   tests/fuzz.rs, 1 to 2 s in debug. FUZZ_SEED=n replays one seed.
13. 32837bd fix: keep what happened while a session was loading (needs 7 to 10 and 12; touches app/src/state.rs, 10 lines in load_page)
   The most useful fix here. Opening a running session, or reconnecting, replaced the transcript with a copy the server read a moment earlier. Events in between were lost, so a tool could stay "running" until the next reload. The store now holds a session's events while its copy is on the way and applies them again. Checked with 300 random interleavings against a store that saw everything.
   Limit: `session.compaction.failed` applied again can add a second "failed" entry, because the event has nothing to tell it apart.

### How the commits fit together
- Picked alone onto aa411b9 without a conflict: 1d8ac08, 9da1abe, 19b3b67, f3ef08b, 60422de, bb8ffe1. The text of 33310bf, b04c72f, 6046f67 also applies, but they need 1d8ac08 to compile. 0d7ba1b and 65c3ada need 1d8ac08; 65c3ada also needs 0d7ba1b.
- The store group (7 to 13) was picked onto aa411b9 without the stream group and passes there (fmt, clippy, all 50 tests).
- With helper `store` (wip/store at a8b132b): four conflicts in store.rs. Branch wip/robust-store (e2978d0) is wip/robust and wip/store joined, all 74 client tests green. Take its crates/client/src/store.rs and tests/folded.rs as the end state.
- wip/store's `damaged_and_rare_events_fold_to_the_recorded_state` pins the old behaviour for repeated events, so its number has to change from 6_729_494_354_178_168_169 to 15_056_454_639_350_461_676. My fixes give that same number with and without the speedups, so the join changes nothing else.

### Answers to the questions
- Doubled deltas: the server never resends. `EventFeed` gives each connection a new empty queue and the stream has no replay or Last-Event-ID (server/src/event-feed.ts, handlers/event.ts). So a memory of recent event ids would never match anything and was not added. The real duplicate risk is a fetched copy racing with events, fixed by 7, 9, 10 and 13. Events do carry an id, and stored kinds a sequence number, but text deltas are sent once and never stored.
- `coalesce` / `Arc::make_mut`: no clone. Events were just decoded, so each Arc has one owner and is changed in place.
- A failed first connection says so, once, and the pause between tries backs off and resets (tested).
- A slow reader blocks the task at 4096 items; the server then drops the connection by itself and the app reconnects. When the reader goes away the task ends and hangs up (tested).

### Proposed changes for files others are editing
None in the views. For a second round, in app/src/state.rs `connect()`: the stream retries the first address and password for ever. If the service comes back on another port or with a new password (service.json rewritten), the app stays on "Lost" until it is restarted. Proposal, not built or tested:
```rust
StreamItem::Disconnected { reason } => {
    state.connection = Connection::Lost(reason.into());
    cx.emit(Signal::Connection);
    cx.notify();
}
```
after this arm, outside `this.update`, on every Disconnected:
```rust
if let Ok(Some(found)) = discovery::discover().await
    && (found.url != endpoint.url || found.password != endpoint.password)
{
    this.update(cx, |state, cx| state.connect(cx)).ok();
    return;
}
```
with `let endpoint = api.endpoint().clone();` before `subscribe`. Catch: Disconnected is sent once per outage, so it has to look again on a timer while Lost (for example every 5 s).
Also: `ensure` with BANYANCODE_SERVER_URL says "No BanyanCode server answered" when the server answered 401. It should name the password.

### Tried and dropped
- Decoding every transcript part leniently in model.rs (one bad part never hides its message): 1170 -> 1660 us for 50 messages via Value, 1550 us via an untagged enum. Too slow; bb8ffe1 checks only the tool state instead, which costs nothing measurable.
- Block search alone without skipping the lossy conversion: 1.35 times on accented text; both together are in 65c3ada.

## store: client speed and memory

Branch wip/store, on aa411b9. Apply in this order. None needs a settings switch: nothing looks or behaves differently.
No commit touches the code that 156a18c or aa411b9 changed in a way that conflicts (all are based on aa411b9).
Each "alone" commit was cherry-picked onto aa411b9 by itself, then fmt, clippy -D warnings and the client tests were run (see "Checked").

Print numbers: `cargo run --release --locked -p banyan-client --example timings --features serde_json/preserve_order -- large` (or small, huge; huge needs about 1.1 GB).
The feature flag matters: the app builds serde_json with preserve_order, the client crate alone does not.
Numbers below are the fastest of 45 runs (3 programs of 15, before and after alternating) on this shared machine.

1. 21dac3f test(native): make up sessions of any size. ALONE.
   `banyan_client::stress::{Size, seed, events, store, play, session_id, path}`. `Size::SMALL`, `LARGE` (24 agents, 5016 messages, 1000 other sessions, 20000 files, 51000 live events), `HUGE` (64 agents, 19200 messages, 5000 sessions, 100000 files), `Size::named("large")`. Pass the same `now` to `seed` and `events`. Also makes some helpers in demo.rs pub(crate).
   For the user: nothing by itself; it is the test data for the rest.
2. 8fcd4eb test(native): pin what the event stream folds to. Needs 1.
   Records a digest of every change and the final store for the whole stream, and for the same stream with fields dropped, reshaped, sent twice or skipped plus every rare event kind. Both numbers were recorded with the store of aa411b9 and still hold at the tip, with and without preserve_order. Record again when stress.rs or a wire type changes on purpose.
3. cab6425 test(native): time the store on a very large session. Needs 1. The timing program, allocation counts, bytes held, digest.
4. 8c8093a perf(native): join an older page without indexing the transcript again. ALONE.
   Scrolling up in a very long chat adds the older page faster. Page of 100 in front of 4916 messages: 738 us -> 361 us.
5. 1c6abc2 perf(native): share known ids while text streams in. ALONE.
   Less work for each piece of streamed text. 10000 text deltas 2726 -> 1984 us; in a message of 400 parts 6137 -> 4705 us; tool input deltas 2509 -> 1938 us; allocations 30015 -> 10015. Whole stream of 51000 events 33.9 -> 30.9 ms.
6. 19901ef perf(native): decode event payloads in place. ALONE.
   Tool results, permissions, forms and token counts are read without copying the raw JSON first. 9472 events that are not deltas: 13.0 -> 11.4 ms, allocations 66276 -> 37851. No gain for one 2 MB result (318 us both): its texts have to be copied out of the shared event once.
7. 145baa9 perf(native): find running sessions with a set after a reconnect. ALONE.
   set_active on and off: 1000 sessions 52.4 -> 6.0 us; 5000 sessions with 64 running 749.9 -> 51.9 us. Only runs on (re)connect.
8. bf30618 perf(native): list an agent tree in one pass. ALONE. Touches app/src/state.rs (AppState::family, 9 lines become 1).
   This one matters most in the app: the chat calls family() for every streamed delta of a session it does not show, and the tree, map, shell and asks call it too. 24 agents, 1000 sessions: 13.4 -> 1.9 us. 64 agents, 5000 sessions: 168.6 -> 6.6 us. New public `Store::family(&Id) -> Vec<Id>`; a test compares it with the old walk, cycles included.
9. a8b132b test(native): time the one-pass agent tree. Needs 3 and 8. One line in the timing program.

Risk: 5 and 6 rewrite the hot paths of store.rs; commit 2 is the proof that they fold to the same state.
No screenshots: nothing visible changed.

### Honest view of the sizes
The store was already fast: 0.6 us per event before, 0.57 us now. No user will feel 5, 6 or 7. 8 and 4 are the ones that grow with the session and are worth having first.

### Memory (large)
Store before the stream 51.3 MB, after it 9.3 MB more, of which plain text 2.7 MB, tool output 23.0 MB, tool input and metadata 14.7 MB. About 20 MB is overhead of raw JSON objects (tool input and metadata stay `Value`), 480 bytes per message and 320 per part.
Nothing large is kept twice by the store itself, so I changed nothing:
- `text.ended` and `tool.input.ended` already replace the grown string with one of exact size.
- A tool's streamed input text is dropped when the parsed input arrives.
- stress.rs puts the shell output into `metadata.output` as well as `content`. The real server does not (core/src/tool/plugin/shell.ts), so real sessions hold less than the figure above.
- What does grow over a day: transcripts of every session opened stay in the store until the next reconnect (`keep_transcripts` runs only in `AppState::refresh`). Dropping them when another session opens would free them but makes going back reload from the server, which is a visible change, so I left it. If wanted: in `AppState::open`, keep the last few roots and call `store.keep_transcripts(&families)`.

### Proposed changes for files others are editing
None needed. Optional, small gain (about 1 us per visible row with 1000 sessions): `views/sessions.rs` `working()` and `needs_you()` scan all sessions for every visible row; count per root once in `rebuild` if that file is open anyway.

### Tried and dropped
- `reserve_exact` + `splice(0..0, page)` in prepend_messages: 506 us against 367 us for the version kept.
- `content.shrink_to_fit()` when a step ends: 9.30 -> 9.06 MB after the stream (2.6 %), too little.
- Remembering the part being written so deltas skip the scan: only shows in messages with hundreds of parts, not worth the extra state.
- `(*event.data).clone()` for session.created and inbox.enqueued stays: rare, and keys have to be added first.
- Decoding events from text (1.1 us and 16 allocations each) is in events.rs, not my file. It runs off the UI thread.

## scene: speed and safety of crates/scene

Branch wip/scene, worktree /home/claude/wt/scene, 14 commits on aa411b9. Only crates/scene changed. No public name or signature changed, no setting needed, no visible change apart from the small fixes.

Numbers: `cargo run --release --locked -p banyan-scene --example timings [filter]`, fastest of 3 alternating before and after runs, release build, busy machine. The digest that the program prints was the same before and after for every speedup, so the pictures are the same bit for bit. Every speedup also has a test against a plain version (no recorded digests in tests: sin and cos differ between systems).

### Commits, in the order to apply

Best taken as a whole. None touches a file of 156a18c or aa411b9 in a way that needs them, but the branch was only built on top of both.

1. 4de46ad test(native): time the hot scene functions with one program. Example `timings`: graph 2k/30k files, timeline 1k/50k marks, tree 6/40 limbs with 200/8000 calls. Runs about 10 s.
2. 24b7632 fix(native): move a limb's cubes when its parent becomes known. A subagent whose parent is found later is now drawn on that parent; before, the old shape stayed until something else changed.
3. 1729c33 perf(native): build the cube grid of a tree a quarter faster. 40 limbs 9130 -> 7067 us, 6 limbs 1041 -> 959 us (`tree 40 limbs voxels build`). Runs on the UI thread after a change. Needs 2.
4. 0db0d4a perf(native): add one cube for a new tool call instead of rebuilding the grid. 40 limbs 7088 -> 1111 us, 6 limbs 974 -> 202 us (`tree 40 limbs voxels one new call`). A call that ends, or an agent that only changes state, now costs no rebuild. The riskiest commit: it keeps an undo step per call. Its test follows 200 random changes and compares every face with a fresh grid. Needs 2 and 3.
5. aecc9cf perf(native): lay the code map out in about half the time. 30k files 737 -> 387 ms, 2k 73 -> 43 ms (`graph 30k layout`). Runs in the background, so the map shows up sooner.
6. a2fb8dd perf(native): choose what the code map shows without reading every edge. Per frame while the camera moves. 30k: half view 1178 -> 317 us, all files 1802 -> 559 us, close 496 -> 106 us, whole map 374 -> 300 us. 2k half view 173 -> 98 us. Needs 5.
7. c88303f perf(native): find out that a file is not on the code map without reading every path. 200 lookups of unknown files: 30k 16487 -> 195 us, 2k 1024 -> 196 us (`graph 30k index_of x200 missing`). The map does one lookup per read or edit on the UI thread. Needs 6.
8. ea78dfb fix(native): find a file whose known path starts with a dot. "./src/a.rs" could be mistaken for x/src/a.rs. Needs 7.
9. 94f1efd fix(native): hit no file with a pointer that is nowhere. Plus the property test over odd repositories. Needs 6 and 8.
10. 3886eae perf(native): list the bars of a long session four times faster. 50k marks: visible 4975 -> 1222 us, density 3148 -> 1042 us. The app does not use scene::timeline today (views/timeline.rs does its own), so users notice nothing yet.
11. 41cb6e0 fix(native): keep a running mark running at the end of time. Plus the property test over 400 odd sessions. Also not used by the app yet. Needs 10 for its place in the test file.
12. e86b821 perf(native): measure the tree once per change, not once per frame. extent: 37 -> 0 us per frame. Needs 4.
13. 56d0d9a perf(native): search the code map faster on every key press. 30k: "f" 2624 -> 811 us, "file12" 2187 -> 1543 us, no match 1845 -> 1179 us. Needs 5 (test module) and 9 (test file place).
14. 10b39dd fix(native): give no name label to a limb without a birth time. Plus the property test over odd trees. Needs 4 for its place in the test file.

Checks: fmt, clippy with warnings denied and all scene tests were green on every commit when it was made. A second pass that checked out each of the 14 commits in turn and ran all three again was green too.

### Per frame at the large size, now

tree facets 0.34 ms, tags 0.002 ms, saplings for 8 neighbours 0.04 ms, extent 0, map detail 0.01 to 0.56 ms, timeline visible 1.2 ms, density 1.0 ms, ticks 0.002 ms. All below 2 ms.

### Missing or risky

- Past 1400 calls (the most a tree shows) every new call drops the oldest one, which moves all places. The wood and foliage are reused, but all 1400 calls are placed again: a few ms per change. Not measured on its own.
- Not faster: Timeline::build, extend, finish, tick (3 to 6 ms at 50k marks), hit and snap (about 0.1 ms each at 50k), Voxels::facets, Tree::sync (75 us), dependents, path_between (1.2 ms at 30k).
- The app crate was not built with these changes and no screenshots were taken. Nothing public changed and the digests are equal.
- The old test facets_and_sync_stay_within_budget compares with wall time and could fail on a very busy machine. It did not here.

### Proposed changes for files others are editing

None are needed. One idea, not tried: views/map/mod.rs `collect` calls graph.index_of for every past tool call on every sync; with commit 7 this is about 1 us a call.

### Tried and dropped

- Skipping cells by a bound on their score in the last-resort search for a call's place: 7070 us against 7067 us without it. Dropped.

## look: contrast, text size, motion, shapes

Branch `wip/look`, six commits on aa411b9. HEAD: 57 tests pass with `--features driver`, fmt clean. Clippy: every commit was checked with `--all-targets`. It reports only the seven warnings that aa411b9 already has (`localtime_r` declared twice, `steer` unused, two in palette.rs, one in settings.rs view, one in parts.rs, unused `alacritty_terminal`), so `-D warnings` fails on the base too. Those sit in files I may not touch, except `steer`.

None needs 156a18c or aa411b9; they touch other lines. Line overlaps to expect with other helpers: `Shell::render`, `Shell::title_bar`, the tag block in `grove.rs`, `bind_keys`.

At 14 px with no switch on, HEAD and aa411b9 draw the same picture pixel for pixel (1440x900, dark, demo with motion off).

### Commits, in order

#### 1. 8c9134c fix(native): stop the kit's own animations when motion is off
With "Motion" off, dialogs, menus, sheets and notes no longer slide and the text caret stops blinking. Before, only the tree, the map and the spinner stood still.
Two more bugs in the same place: "motion follows the system until you choose" stopped being true after the first saved setting of any kind, because the save wrote the current value as a choice. And on Linux the system answers after the settings are read, so it was never followed. Now a change of the system setting is followed while the app runs: at once on Linux, when the window comes to the front on Windows and macOS.
Test `still.rs`: opens the real shell with the demo and a note, plays 16 seconds of it with motion off and counts asked frames after three settling frames per step. 0 for the tree and 0 for the code map, more than 0 with motion on.
Risk: files saved by earlier versions hold a motion value, which counts as a choice. The live system change was tested with the flag only, not with a real desktop portal, Windows or macOS.

#### 2. b7bae47 test(native): measure the contrast of every pair the app draws
1456 pairs (104 for each of 7 schemes in 2 modes), 340 below target: 230 are syntax colours (worst case, on changed words in the review desk), 42 are input borders (1.26 to 1.72 where 3 is asked, in every scheme), the rest are `moss`, hints and line numbers on tinted lines in light schemes, and the hovered or pressed main button in light schemes. List in `contrast_known.txt`. A new failure fails the test, and so does an entry that passes now.
Table: `cargo test --locked -p banyan-app contrast::table -- --ignored --nocapture`, saved as `/home/claude/notes/look-contrast-table.txt`.
Not measured: translucent window backdrops, names over buildings on the code map, fading tree labels, disabled controls (WCAG exempts them), syntax colours under a selection.

#### 3. 6db9124 fix(native): let the title bar, tabs and tree labels grow with the text
Title bar, tabs, session list width, timeline height and tree labels follow "Interface size". Tree labels no longer cover each other on one side with large text. The session list stays narrow in a small window so the chat is not pushed out. `theme::scaled` is the helper.

#### 4. 7fdd86f feat(native): add a switch for readable colours
Switch: `"access": {"readable_colors": true}`. Moves the lightness of failing colours just far enough. Hue and saturation stay. All 1456 pairs pass, and so do 60 random custom schemes in both modes (300 in a quick run outside the app). Built-in backgrounds and main text never move. Worked out once per install, about 0.18 ms in an optimised build. Saved and exported schemes keep the user's own colours. It also gives dangerous buttons and table heads scheme colours (the kit's own grey for table heads in dark is 2.3 to 1).
Needs commit 2 for its tests. Backgrounds move only when a custom scheme leaves no room for readable text.
More contrast asked for by the system: GPUI 0.3 and the kit expose nothing for it, so it is not followed.

#### 5. 72e4c27 feat(native): add a switch for status marks that differ in shape
Switch: `"access": {"shapes": true}`. Triangle waits, square failed, bar was stopped, ring is finished, full dot works. In the title bar, connection strip and tree labels. One function, `mark::mark(state, size, colour, cx)`, for the other views. Needs commit 4 (settings struct).
The triangle for waiting was never seen in a picture: the demo has no waiting state at rest.

#### 6. 7e1dd39 feat(native): zoom the whole interface with ctrl plus, minus and 0
`"access": {"zoom": 100.0}` to 200, steps 110, 125, 140, 160, 180. cmd on a Mac. The three shortcuts were free in the app and the kit. Needs commits 3 and 4. Multiplies both font sizes, so views with fixed heights (list below) clip above about 140 percent until they use `scaled`.

### Screenshots (/home/claude/shots)
`look-dark-default`, `look-dark-access`, `look-light-default`, `look-light-access` (Banyan light), `look-shapes-light`, `look-shapes-failed` (square), `look-shapes-stopped` (bar), `look-shapes-waiting` (working and finished labels, no waiting state in the demo), `look-font20` (1440x900), `look-font20-small` (900x600, light), `look-zoom-keys` (140 percent by shortcut). `look-base-still` and `look-still` are the equal pair.
The driver's `screenshot` command does not work on Linux ("render_to_image not implemented for this platform"). `/tmp/look/shot.sh name json size "commands\n" seconds` reads the Xvfb framebuffer instead.

EACH_NOTE


### Proposed changes for files others are editing

All need commit "fix(native): let the title bar, tabs and tree labels grow with the text" (`theme::scaled`) or "feat(native): add a switch for status marks that differ in shape" (`mark::mark`). `scaled(x, cx)` returns exactly `px(x)` at the default 14 px text, so nothing changes there. `mark(...)` draws today's round dot unless `access.shapes` is on.

#### Status marks (one line each, `use crate::mark::{Cue, mark};`)

`views/sessions.rs`, in `row`. The dot is the only sign of "failed" and "stopped by you" in the list.
```rust
// old
.child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
// new
.child(mark(if needs_you { Cue::Waiting } else { session.run.into() }, 7., if needs_you { p.amber } else { dot }, cx))
```
Without the colour change when it waits, use `mark(session.run, 7., dot, cx)`. The first form recolours the dot of a waiting session, so it is a visible change for everybody.

`views/chat/mod.rs`, header of a subagent.
```rust
// old
.child(div().size(px(8.)).flex_none().rounded_full().bg(p.run(session.run)))
// new
.child(mark(session.run, 8., p.run(session.run), cx))
```

`views/chat/parts.rs`, `marker`: a finished call and a failed call are the same small square in another colour. The reason under a failed call is text, so only the closed group row is colour alone. If wanted, give `marker` a `Cue` and replace its last branch by `mark(cue, 7., color, cx)` with `Cue::Failed` when `call.failed.is_some()`, else `Cue::Quiet`. Without the switch this makes the square a round dot, so keep the square: `if Settings::get(cx).access.shapes { mark(..) } else { <today's div> }`.

`views/fleet`, `views/timeline`: use `mark(run, size, p.run(run), cx)` for every session or lane dot from the start.

#### What only colour tells today

| Place | Told by colour alone | Second cue |
| --- | --- | --- |
| Title bar dot | working, retrying, failed, stopped, finished | `access.shapes` (done) |
| Connection strip dot | starting, lost, failed | text beside it, plus `access.shapes` (done) |
| Tree labels | working, waiting, failed, done | status text beside it, plus `access.shapes` (done) |
| Tree leaves | kind of tool, failed | the hover text names the tool, but not that it failed. Not solved |
| Session list dot | failed, stopped | proposal above. "Needs you" and "n working" are text |
| Session list unread dot | none, it is a second dot and a heavier title | fine |
| Chat call marker | failed against done | reason text below it, "Failed" in the group label is worth a check |
| Chat diff lines | none, `+` and `-` stay in the text | fine |
| Review files | none, letters A, M, D and `+` `−` signs | fine |
| Review checks | passed or failed colours a note that is text | fine when the note says which, check `Run::Done.note` |
| Code map: which agent, reads against edits, steps from a change | all by colour | agents have a named label. Steps 1, 2, 3 differ by colour only. Proposal: write the step number on the file label while "what breaks" is on |
| Diff in the review desk | the kit draws `+` and `-` in the gutter | fine |

#### Text scaling

Fixed heights around text that grows with "Interface size" (11 to 20). At 20 px a small line is 17.5 px text with a 26 px line, a tiny line 15 px with 22 px.

`views/sessions.rs`: two lines (26 + 22 = 48) in a 50 px row, minus borders, or 42 px when compact, clip. `HEADER` 28 is fine.
```rust
// old, in rebuild
let (by_project, height) = (settings.group_by_project, settings.density.row(ROW));
// new
let (by_project, height) = (settings.group_by_project, f32::from(scaled(settings.density.row(ROW), cx)));
```
and the same for `HEADER`. `rebuild` must also run when the font size changes (it reads Settings, so its settings observer has to compare `font_size` and `access.zoom` too).

`views/review/files.rs`: `const ROW: f32 = 26.0` holds one 26 px line at 20 px and clips above it (zoom). Replace the three `.h(px(ROW))` by `.h(scaled(ROW, cx))`, and `.w(px(12.))` of the letter by `.w(scaled(12., cx))`.

`views/palette.rs`: both `.h(px(32.))` by `.h(scaled(32., cx))`, `.max_w(px(380.))` by `.max_w(scaled(380., cx))`.

`views/chat/composer.rs`: `.h(px(ROW))` by `.h(scaled(ROW, cx))` and `.h(px(ROW * count.clamp(1, 9) as f32))` by `.h(scaled(ROW, cx) * count.clamp(1, 9) as f32)`. `scaled` rounds, so both sides agree.

`views/chat/mod.rs`: `.h(px(44.))` by `.h(scaled(44., cx))`.

`views/chat/parts.rs`: `mono` has a fixed 12.5 px, so "Code size" in the settings does nothing for tool rows, tool output and patches in the chat.
```rust
// old
element.font_family(cx.theme().mono_font_family.clone()).text_size(px(12.5))
// new: 12.5 is also the default code size, so the default look stays
element.font_family(cx.theme().mono_font_family.clone()).text_size(cx.theme().mono_font_size)
```
`.min_h(px(24.))` is a minimum and grows by itself.

`views/settings.rs`: `.w(px(100.))` (colour field), `.w(px(150.))` (section list), `.w(px(90.))` (labels), `.h(px(34.))` and `.h(px(32.))` rows: wrap in `scaled`. The label column cuts long labels first.

`views/map/mod.rs`: `fn width(text)` assumes 6.6 px a letter, right for 14 px text only. Names overlap and are cut from about 16 px. Multiply by `f32::from(cx.theme().font_size) / 14.0` and do the same for the 9 px offset in `names`.

`views/review/mod.rs`: `.w(px(230.))` and `.h(px(108.))` for the file list: `scaled`.

#### Motion

| Animation | Where | Stops with motion off |
| --- | --- | --- |
| Tree growth, wind, slow turn, camera | `views/grove.rs` `step` | yes |
| Code map camera and lights | `views/map/mod.rs` | yes, and it also stops while the window is in the back |
| Spinner of a running call | `views/chat/parts.rs` `working` | yes, a still ring |
| Dialogs, sheets, menus, popovers, notifications, tabs, switches, skeletons, scroll bar fades | component kit | no before "stop the kit's own animations", yes after |
| Text caret blinking | component kit | no before that commit, yes after: the caret stands still. With motion on it blinks for ever, so a window with the message field focused repaints twice a second while idle. `CursorBlink::default().with_idle_timeout(Duration::from_secs(10))` in `theme::install` would end that; it is a visible change, so it is only proposed |
| Check duration once a second | `views/review/checks.rs` | not motion, a clock |
| Tree and map when motion is on and the system asks for less | both | yes while the switch was never touched |

Nothing else asks for frames. New views (fleet, timeline, terminal) should call `with_animation` only, which obeys `cx.reduce_motion()` by itself, or check `Settings::get(cx).effects.motion` before `request_animation_frame`.

#### Settings page

`views/settings.rs`, the switches have no buttons yet, only the JSON file and the zoom shortcuts. Append to `text_page`, after the density hint (needs the three `access` commits):
```rust
.child(heading("Easier to see", p))
.child(toggle(
    "readable-colours",
    "Readable colours",
    "Makes colours that are hard to read lighter or darker, in every scheme.",
    settings.access.readable_colors,
    p,
    |s, on| s.access.readable_colors = on,
))
.child(toggle(
    "shapes",
    "Shapes for status",
    "A triangle waits, a square failed, a bar was stopped, a ring is finished.",
    settings.access.shapes,
    p,
    |s, on| s.access.shapes = on,
))
.child(heading("Zoom", p))
.child(h_flex().gap_1().children([100.0, 125.0, 150.0, 175.0, 200.0].map(|zoom: f32| {
    let label = SharedString::from(format!("{zoom:.0}%"));
    choice(label.clone(), label, settings.access.zoom == zoom)
        .on_click(move |_, _, cx| Settings::change(cx, |s| s.access.zoom = zoom))
})))
```
(`choice` takes the id and label of the density buttons; if it wants `&'static str`, list the labels.)

`views/palette.rs`, `ACTIONS`: entries for `ZoomIn` "Make everything larger", `ZoomOut` "Make everything smaller", `ZoomReset` "Back to normal size", so the shortcuts can be found.


#### Seen in the screenshots, not fixed

- 900x600: the stage tabs are cut off after "Agents" with 20 px text. Give the row in `Shell::stage` `.id("stage-tabs").overflow_x_scroll()`; left alone because `keys` edits it.
- 900x600: names left and right of the tree overlap, also with 14 px text.
- `views/chat/composer.rs`: with 20 px text or zoom the footer (model, effort, agent, "Queue for after") runs out of the box. Add `.flex_wrap()` to that row, or `.min_w_0().truncate()` to the three pickers.
- The chat panel keeps `chat_width` in pixels, so large text gets short lines. The user can drag it.
- Dark table heads in the chat are 2.3 to 1 for everybody who has the switch off. One line for all, a visible change: `c.table_head_foreground = p.faint;` next to `c.muted_foreground` in `theme::install`. The Deny button uses the kit's red instead of the scheme's `coral`, same place.

### Tried and dropped

- Nudging each colour on its own: fails for custom schemes whose backgrounds lie on both sides of the text, or whose border tints the map plates too strongly. The search now also moves backgrounds and borders when nothing else works.
- Listing syntax colours on every background: 702 known failures instead of 340 with no more to learn, so each counts once on its worst background.
- Widening the session list with the text without a limit: pushed the chat out of a 900 px window.
