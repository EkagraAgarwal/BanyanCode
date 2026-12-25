**See your teammates' work.** When several coding agents work in one git repository on this machine (BanyanCode sessions, or Claude Code, Codex and Cursor through `banyancode mcp serve`), they now share a board: who is active, on which branch, which files each is editing, and short notes. Editing a file another live agent is editing still goes through, with a short warning. For teams on separate laptops, `banyancode team` lists teammates' recently pushed branches and marks files you change too; agents get the same warning when they edit such a file. The AGENTS view lists both. BanyanCode fetches the remote quietly in the background at most every 5 minutes while a session works; turn this off with `"banyancode_team": false`.

**Notifications.** The terminal shows a desktop notification when a task finishes, fails, is stopped, or waits for a permission or an answer, if the window is not focused or the task took 30 seconds or more. Turn it off with `"attention": {"notifications": false}` in the TUI config.

**Errors after each edit.** After the agent edits a file, it now sees type and syntax errors in that file by default, using language servers already installed on your machine or in the project. Nothing is downloaded unless you set `banyancode_lsp: true`; `banyancode_lsp: false` or `/lsp off` turns the check off. The result also names up to four tests that cover the edited file, read from the code index.

**Steadier agents.**
- When a model ends a step with no answer and no action, BanyanCode asks it to continue, at most twice, then shows a clear error instead of stopping silently.
- When a model repeats the exact same tool call three times with the same result, the result carries a note telling it to try something else.
- Long tool output keeps both its start and its end, so the model sees the first error and the final summary.
- Two new tools for coding agents: `debug` runs a Node, Bun or Python command and reports variables at chosen lines; `look` screenshots a project page or URL in an installed Chromium-family browser and reports layout problems.

**`banyancode run`.**
- Ends with one line of this run's tokens, cache hits and spend, subagents included.
- `--max-cost <dollars>` stops a run once its spend reaches the cap.
- Shows model retries instead of looking stuck.

**TUI.**
- The home screen shows how to get started on a first run, also at 80 columns.
- `/help` lists the keys a new user needs, including both view keys (next `ctrl+]`, previous `ctrl+\`), and scrolls on short screens.
- `ctrl+x h` searches earlier prompts.
- Picking a model no longer opens a surprise variant list.
- Untitled sessions read "New session" everywhere.
- The sidebar shows spend and cache hit share; costs under one cent are no longer shown as $0.00.
- The CONFIG screen lists every main agent under its own name and saves choices to the right agent.

**Clearer warnings and fixes.**
- A configured model that is not available is named, with the model used instead and the closest match.
- Config settings that are ignored, including unknown keys in a model's price settings, are reported. Telemetry opt-outs are honoured.
- An unknown command-line flag shows a short error instead of the whole help page.
- The update check only offers newer versions.
- After an upgrade, commands such as `run` no longer use an outdated background service.
- `banyancode tools` lists the tools the agent really has.
- `banyancode mcp serve --max-tasks unlimited` works.

**MCP:** `banyan_board`, `banyan_claim`, `banyan_release` and `banyan_team` let other agents use the shared board, claim and release files, and see teammate branches.

**Known limits:**
- No real model has been seen using the board or the teammate warnings yet.
- Whether the repeated-call note, the covering-tests line and the default error check after edits make real models do better is not measured.
- Teammate branches: only pushed commits are seen, shallow or single-branch clones see none, and your own other branches show as a teammate's. Board notes and file claims stay on one machine.
- Notifications need a terminal that supports them (for example iTerm2, WezTerm, ghostty, foot, Windows Terminal, Apple Terminal); VS Code, GNOME terminals and plain xterm get none. Inside tmux they need `allow-passthrough on` and `focus-events on`.
- The error check after edits was tested with TypeScript only.
- `--max-cost` can overshoot by a step, because a step's cost is known only when it ends.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
