# Harness review, December 2026

What current Anthropic and OpenAI guidance says, what BanyanCode does today, and what changed as a result.
"Before" numbers were measured on 26.12.4 with real sessions from the project databases.

## Guidance used

- Anthropic, *Unhobbling agent harnesses* (https://claude.dev/blog/unhobbling-agent-harnesses): verification rituals, per-step reviewers, mandatory delegation and MUST/IMPORTANT boosters add cost without better results on current Claude models. Keep hard limits as backstops and check once at the end. Measured on Claude, not on DeepSeek or Muse.
- Anthropic, *Rethinking Claude Code best practices* (https://claude.dev/blog/rethinking-claude-code-best-practices): rules files hold only what the code cannot show; hard rules belong in permissions, hooks and CI; explain why.
- Anthropic, *Prompt caching is everything* (https://claude.com/blog/lessons-from-building-claude-code-prompt-caching-is-everything): static content first, stable tool order, updates as messages, never change tools or model mid-session, watch the hit rate.
- Anthropic, context editing (https://platform.claude.com/docs/en/build-with-claude/context-editing): clearing breaks the cached prefix, so `clear_at_least` should make each break worth it. Default trigger is 100k tokens.
- OpenAI, prompt caching (https://developers.openai.com/api/docs/guides/prompt-caching.md): the whole rendered prefix must match; tool, effort and format changes break it.
- Claude Code MCP docs (https://code.claude.com/docs/en/mcp): server instructions and tool descriptions are cut at 4,096 characters, results warn at 10k tokens and cap at 25k.

## Before

### Tool-result clearing causes most of the cache loss

Clearing events account for 71% of the uncached tokens on DeepSeek V4.1 Flash (24.45M of 34.33M over 834 events). Replay of 421 sessions (13,563 steps) at DeepSeek prices:

| policy (keep/batch/trigger chars) | cost | uncached tokens | mean context | clearing events | re-reads after clearing |
| --- | --- | --- | --- | --- | --- |
| off | $9.51 | n/a | 126K | 0 | 0 |
| 8/8/60K (26.12.4 default) | $8.29 | 45.0M | 41K | 1,737 | 433 |
| 8/48/200K | $7.31 | 33.3M | 59K | 165 | 89 |
| size gated: trigger 300K, clear at least 150K | $7.44 | 33.7M | 61K | 161 | 131 |
| size gated: trigger 240K, clear at least 120K (chosen) | $7.50 | 35.1M | 57K | 243 | 166 |

### Codegraph

- 1,946 of 1,946 indexed files were fresh, yet the status said "stale, 9 days old, consider rebuilding". Staleness was the age of the last full build and ignored the watcher's incremental updates. It also turned off grep/glob routing.
- File-level callers of uniquely named exported functions, counting `calls`, `references` and `tested_by` edges: recall 0.662 (source files 0.699, test files 0.603).
- Causes, all in `rebuildDerivedGraph` rather than the Rust extractor: calls outside any extracted symbol have no owner (module level, `test(...)` callbacks), workspace-package imports (`@opencode/core/x`) are never resolved, and barrel re-exports are not followed.
- In 475 sessions the coder made 7 direct `repo` calls against 5,948 reads. Inside Code Mode `repo` was used 139 times.

### Prompts

Estimated tokens for the first request: coder 13.2K system plus 3.6K tools, build 16.7K, reviewer 15.0K, researcher 15.0K, explore 10.3K, scout 10.0K. The same rules appear two or three times, and explore/scout are told to use tools they do not have.

### MCP server

`banyan_task_list` returned every task ever run (about 40 KB). Cost showed as 0 after a restart. Code tools returned hashes and raw code. Nothing told the lead how to choose a model or write a task packet.

### Defects found on the way

- Finished MCP tasks could have their worktree removed with uncommitted edits still in it.
- In a linked worktree, `glob`, `grep` and `read` were answered from the main checkout's index, so a worker received paths into the user's own tree.
- Verification results were cached for an hour without looking at the source, so a check after an edit could repeat the old pass.

## After

Changes: one short, role-specific prompt per agent; clearing gated on how much it frees; short task receipts over MCP with the report, diff and transcript on request; `banyan_models` and rejection of unknown models; module-level, workspace-package and barrel call edges; upstream fixes (see `../v2-patches.md`); and fixes for the three defects above.

### Prompt size, estimated tokens for the first request

| agent | before | after |
| --- | --- | --- |
| coder | 16,867 | 13,406 |
| build | 16,741 | 14,541 |
| orchestrator | 18,457 | 14,523 |
| explore | 10,295 | 7,485 |
| scout | 9,972 | 7,154 |
| reviewer | 14,983 | 8,098 |
| researcher | 14,995 | 12,328 |

### Codegraph callers

| | before | after |
| --- | --- | --- |
| recall, all | 0.662 | 0.906 |
| recall, source files | 0.699 | 0.870 |
| recall, test files | 0.603 | 0.964 |
| precision | 0.951 | 0.941 |
| functions with no caller found | 63 of 352 | 16 of 358 |

### Side by side, 26.12.4 against this branch

Ten fixture tasks, three runs each, run at the same time. Both versions passed all of their runs (120 of 120).

| | median steps | fresh input tokens | cache reads | median seconds |
| --- | --- | --- | --- | --- |
| DeepSeek V4.1 Flash, coder | 6 to 5 | 551,712 to 348,796 (-37%) | 3,053,679 to 1,474,202 | 34 to 32 |
| Muse Ember 1.1, build | 9 to 7 | 666,773 to 292,075 (-56%) | 6,010,092 to 2,833,816 | 36 to 32 |

These tasks are small and use one agent. They do not exercise orchestration, worktrees or clearing, and every run passed on both sides, so they show lower cost at equal results, not better results. The clearing numbers come from replaying old sessions, not from new ones. The side-by-side ran before the worktree and verification fixes.

### MCP results

A live run (DeepSeek worker in a new worktree) returned a 629-character result and checkups of about 400 to 600 characters. Every path the worker saw was in its worktree and the main checkout was unchanged.

### Known limits

- Tasks in a linked worktree get no search routing: `glob` and `grep` run the real tools there, and the code tools describe the main checkout, with a note saying so. A graph per worktree would lift this.
- `bun run check` fails on a Windows checkout with `core.symlinks=false`, because `packages/app/src/custom-elements.d.ts` is a git symlink and becomes a one-line text file. The same happens on `main`.
