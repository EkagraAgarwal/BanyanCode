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

### Codegraph

- 1,946 of 1,946 indexed files were fresh, yet the status said "stale, 9 days old, consider rebuilding". Staleness was the age of the last full build and ignored the watcher's incremental updates. It also turned off grep/glob routing.
- File-level callers of exported functions: recall 0.492, precision 0.944; 97 of 349 symbols with callers showed none.
- Where the 398 missing file-to-symbol callers were lost: 306 are calls outside any extracted symbol (mostly `test(...)` callbacks) imported by relative path, 44 come through workspace-package imports (`@opencode/core/x`), 43 through relative imports whose call is inside a known symbol (mostly barrel re-exports). All three are in `rebuildDerivedGraph`, not in the Rust extractor.
- In 475 sessions the coder made 7 direct `repo` calls against 5,948 reads. Inside Code Mode `repo` was used 139 times.

### Prompts

Estimated tokens for the first request: coder 13.2K system plus 3.6K tools, build 16.7K, reviewer 15.0K, researcher 15.0K, explore 10.3K, scout 10.0K. The same rules appear two or three times, and explore/scout are told to use tools they do not have.

### MCP server

`banyan_task_list` returned every task ever run (about 40 KB). Cost showed as 0 after a restart. Code tools returned hashes and raw code. Nothing told the lead how to choose a model or write a task packet.
