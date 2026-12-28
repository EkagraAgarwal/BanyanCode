**Delegated scouts and reviewers work again.** When another agent (Claude Code, Codex, Cursor) delegated a read-only task through `banyancode mcp serve`, the task stopped at its first file search to ask for permission, and under the default policy even an approval was refused. The read-only code tools (`repo`, `code_find`, `codegraph`, `change_check`) are now allowed in every built-in autonomy profile.

**One killed command no longer ends every session (Windows).** Agent tools stop a command by killing its process tree, and the background service could be part of that tree. It now starts outside it. A service on a busy computer also gets about sixteen seconds to answer instead of six before it is replaced, and delegated tasks survive a service restart.

**Continue on another model when one runs out.** List models in `banyancode_fallback_models`, best first. When the current model reaches a usage limit, runs out of balance or keeps failing, the session switches to the first available one and repeats the failed step. Subagents and delegated tasks are covered. It is off until you list models, because another model can cost money and is sent your code.

**Messages to your phone.** Set `banyancode_notify` to an ntfy topic, a Telegram, Discord or Slack webhook, or any address that accepts a JSON POST. You hear about runs of two minutes or more that end, and about questions that have waited 30 seconds. `banyancode notify` sends a test message.

**Merge conflicts before you merge.** `banyancode team`, the `banyan_team` tool and the agent board now name the files that would conflict if a teammate's branch were merged into your work, uncommitted changes included. Your checkout is not touched.

**`read` opens PDF, Word, PowerPoint and Excel files** as text, with page, slide and sheet markers.

**Fixes.**
- `grep` and `glob` return what they found when they reach the time limit, and no longer fail on text that is not UTF-8.
- The Claude Agent model list is checked once a day, so models from a Claude Code update appear without reconnecting.

**Known limits:**
- After switching to a fallback model, a session stays on it until you change it with `/models`.
- Conflict prediction needs Git 2.38 or newer and sees only pushed commits. Board notes and file claims stay on one machine.
- Delegated tasks with `worktree: "new"` work only from the first clone of a repository on a machine, because clones share one project.
- `banyancode run` reads piped input before it starts. In a script, close it with `< /dev/null`.
- Documents: no text recognition for scans, no `.doc`, `.xls` or `.ppt`, and no text from charts or SmartArt.
- `--max-cost` can overshoot by a step, because a step's cost is known only when it ends.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
