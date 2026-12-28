# Cloud handoff

Fixes to `native-desktop` at `5fcc0b8cc5`, made and tested on Linux. Nothing here was merged, and no pull request was opened.

First push, 20:25 UTC: three commits, all tests pass. A second push to this same branch follows within the hour. It adds about 80 smaller tested fixes from the review and the full list, so fetch again before you merge.

- `147d7e118` `.gitattributes`: Rust files keep LF on Windows. Without it the Windows check stops at the format step.
- `156a18c8e` client store rules follow the server, the code map draws solid blocks (`scene/src/camera.rs` `depth()` had the wrong sign), new files are no longer matched to a file of the same name. If `views/map` was already changed to make up for the wrong sign, take that change out.
- `aa411b9ce` `state.rs`, `views/sessions.rs`: failed loads can be retried, a new folder loads its own agents, models and questions, reconnect refreshes stale chats.

The `claude/native-lab-*` branches are optional features, off by default and mostly unfinished. They are the user's to choose.
