**Short results over MCP.** When Claude or another agent delegates a task to BanyanCode, `banyan_task_result` now returns a short receipt: status, a summary of what changed, the files, and the worktree. The full report, the diff and the transcript are available with `detail`. `banyan_checkup` and `banyan_task_list` are shorter too, and the new `banyan_models` finds a model by name. A mistyped model is rejected with suggestions instead of failing later.

**Smaller prompts.** Each agent has one shorter prompt for its own role. The first request is 13 to 46% smaller. In a side-by-side of ten small tasks, uncached input fell 37% with DeepSeek V4.1 Flash and 56% with Muse Ember 1.1, and every run still passed.

**Fewer cache breaks.** Old tool results are cleared only when that frees enough context to be worth losing the prompt cache.

**A more complete code graph.** The graph now follows calls made outside functions, imports between workspace packages, and re-exports. In our test it found 91% of a function's callers, up from 66%.

**Fixed:**
- A finished MCP task could delete its worktree while it still held uncommitted changes.
- Agents in a git worktree could be given file paths from the main checkout.
- Typecheck, test and lint results were reused for an hour even after an edit, so a check could repeat an old pass.
- `banyancode codegraph build` failed when a build was already running. It now follows that build.
- Eleven fixes from OpenCode, mostly for prompt caching, compaction, DeepSeek and Muse.

**Known limits:**
- The code graph is rebuilt once after upgrading.
- In a git worktree, searches use plain `glob` and `grep`, and the code tools describe the main checkout.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
