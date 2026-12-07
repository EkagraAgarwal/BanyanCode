# Local workers: cloud orchestrator, local-model subagents

Goal: let a cloud model orchestrate while slow local models (llama.cpp on CPU) do small, well-specified pieces of
work as subagents. Every prompt token a local worker reads is expensive, so the worker gets a thin system prompt,
a few short tools and a brief that the orchestrator has already packed with the right code, using the codegraph.

This fits BanyanCode's "tools over tokens" identity: the cloud orchestrator does the graph work (find, outline,
impact, excerpt) and the worker reads only what it needs.

Status (2026-12-07): Phase 0.1, 0.3 and 0.5, and Phase 2.1-2.7 and 2.9, are implemented on `plan/local-workers`.
All of it is plugin-only, so there are no ledger rows. Tests pass: banyancode 559, banyancode-mcp 173, scripts 53.

Not done yet:
- Phase 0.2 (llama-server behavior checks).
- Phase 1 config on the VPS and a live run against Qwen4.
- 2.8 (warm-up).
- Phase 3 (core patches).
- Phase 4 (evaluation).

### A/B eval: 26.12.1 vs 26.12.2-dev.95d8b6a (2026-12-07)

Setup:
- `script/banyancode/eval/run.ts` on the VPS;
- `build` agent, `opencode-go/hy4-flash`;
- 9 tasks on the TypeScript fixtures, 3 repeats per arm.

| Arm | Pass | Steps median (mean) | Fresh input median (mean) | Output mean |
| --- | ---: | ---: | ---: | ---: |
| 26.12.1 (before the harness-research changes) | 26/27 | 8 (8.3) | 27.5K (29.4K) | 1.5K |
| 26.12.2-dev.95d8b6a (after) | 24/27 | 8 (9.0) | 25.6K (27.5K) | 1.5K |

Reading the result:
- Overall it is neutral to slightly cheaper (about 6% less fresh input) on small cloud-model tasks.
- Two of the dev arm's failures were the old "expected tool" rule, which is now advisory.
- One was real: an edit to a protected test. Guard's default protection catches this when guard is on.
- The eval does not exercise the main targets: local workers, the slimmed explore/scout, and cache stability across steps.

An earlier single-repeat run on Windows suggested a regression. With 3 repeats that turned out to be noise. Use at least 3 repeats.

### Live results (2026-12-07)

Setup: VPS, dev build `26.12.0-dev.dc476be`, Qwen4 lossy mix, and a small Python fixture with a cart module and a
unittest file.

| Measurement | Tokens |
| --- | ---: |
| `worker-local` fixed prompt (budget harness, Qwen4 tokenizer) | 1,624 |
| `explore` fixed prompt | 10,256 |
| `build` fixed prompt | 12,179 |

The worker figure includes 354 tokens of global AGENTS.md and about 260 tokens of tools that leaked through. The leak
is fixed in 42547f10fc.

| Run | First prompt read | Whole task | Result |
| --- | --- | --- | --- |
| Stock `build` on Qwen4 | 12,806 tokens, 649 s | 12-16 min | correct |
| `worker-local` with a hand-written packet (cold cache) | 2,256 tokens, 125 s | 184 s | correct one-line fix, tests pass |
| Cloud `build` (DeepSeek V4.1 Flash) calling `delegate_local` | worker's first request 389 tokens (prefix reused) | 885 s | both edits correct; orchestrator reviewed the diff |

Follow-ups from the delegated run:
- **The re-read near the end.** One 3,956-token re-read (270 s) happened late in the run. Most likely the
  structured-result step changes the tool list, which invalidates the cached prefix. Keep the worker's tool list
  identical on every step.
- **Generation dominates.** The worker spent most of its time writing (about 2,800 tokens at 7.6 tok/s). Ask for
  shorter results, or lower thinking effort for the worker.

## Test bed and numbers

- **Model:** Qwen4-35B-A3B on a 4-core ARM VPS (4× Neoverse-N1, 24 GB). Served by llama-server on `127.0.0.1:8093`,
  systemd unit `qwen4`, `-np 1`, 128K context, q4_0 KV, `--ctx-checkpoints 16`. Provider `qwen4-local` in
  `~/.config/banyancode/banyancode.json`.
- **Speed:** prompt reading 17–25 tok/s, writing 7–8.5 tok/s.
- **First real run** (bug fix in `calc.py`, `build` agent):
  - The first request was 12,806 tokens and took 649 s to read.
  - The next three turns added 13–77 tokens each and took 1–5 s to read, because the slot cache held the
    conversation.
  - Total about 12 min, and the task succeeded.

### What the prompt is made of today

Measured on the installed 26.11.4 by recording the real requests and counting with the Qwen4 tokenizer
(`/tokenize`). File:line citations below are for `origin/main` (26.12.0).

| Piece | `build` | `explore` |
| --- | ---: | ---: |
| Skills list (`<available_skills>`) | 2,834 | none (denied) |
| Code Mode catalog + intro | 2,618 | none (`execute` denied) |
| Repo-intel policy (`codegraph/system-policy.ts`, pushed to every agent) | 1,232 | 1,232 |
| Orchestration block (`agents/orchestration.ts`, pushed to every agent) | 1,560 | 1,560 |
| Global AGENTS.md (the user's own) | 354 | 354 |
| Harness, identity, env, worktree hint | about 430 | about 250 |
| Agent's own prompt | small | 479 (it repeats the search protocol) |
| **System prompt total** | **8,920** | **3,672** |
| Tool definitions | 3,375 (13 tools) | 7,297 (24 tools) |
| **Fixed cost before the task** | **about 12.3K** | **about 11.0K** |

Findings:
- **Denying tools can grow the prompt.** A `deny *` agent (explore, scout) turns Code Mode off, so every allowed
  BanyanCode tool becomes an inline definition. Explore drops the skills and catalog (about 5.4K) but gains about
  3.9K of inline tool schemas: mesh, verify and status tools a read-only scout never uses.
- **The two BanyanCode hooks cost about 2.8K on every agent.** They have no agent check:
  `orchestration.ts:122-131` and `codegraph/index.ts:343-365`. Children get them too.
- **Prefix order puts the volatile parts first.** The instruction baseline goes in early: date, cwd, skills, Code Mode
  catalog, AGENTS.md. The static BanyanCode blocks come last (`core/session/context.ts:152-163`). So any change to the
  baseline also invalidates the static text after it.
- **Title calls are a root-session cost only.** They cost 549 tokens (about 30 s) per root session, but they never
  run for subagent children (`core/session/runner/llm.ts:201-203`).

### Target

| Stage | Fixed tokens | Cold first response | Notes |
| --- | ---: | ---: | --- |
| Stock `coder` on Qwen4 | about 12.5K | about 10.5 min | today |
| Phase 1 (config only) | about 4.5K | about 4 min | the hooks, env block and AGENTS.md stay |
| Phase 2 (plugin) | ≤ 1.5K + brief | about 2–2.5 min | lean profile, slim tools |
| Phase 2 + prefix reuse | brief only | about 1 min | Phase 0.1 passed: even the stock prefix is reused |

A worker brief should be ≤ 1,500 tokens, and its answer ≤ 300 tokens (about 40 s of writing).

## Design

```
cloud orchestrator (build/orchestrator agent, or Claude Code over the banyancode MCP)
  ├─ graph work: code_find, repo outline/explain/impact, change_check, repo excerpt (new)
  ├─ decides: is this a small, mechanical, checkable piece? → local worker, else cloud coder
  ├─ builds a work packet: goal, exact paths + line ranges + excerpts, the check command, result schema
  └─ subagent(agent="worker-local", prompt=packet, max_steps≈12, result=schema)
         │   queued per local provider (1 slot)
         ▼
local worker (Qwen4 on llama.cpp)
  thin system prompt (≤ 300 tokens), 4 tools: read (ranged), edit, shell, code_find
  no skills, no Code Mode, no mesh, no subagent, no AGENTS.md, no orchestration/policy blocks
  returns {status, files_changed, summary, check_tail}
```

Rules for what goes to a worker:
- **Good fits:** a known edit at known lines, renames inside one file, adding a test next to an existing one, small
  config edits, running a check and summarizing it, and reading one function to answer a narrow question.
- **Bad fits:** open-ended searching, multi-file refactors, anything needing more than about 150 lines of output.
  Writing at 8 tok/s makes long output slow.
- **The orchestrator owns correctness.** It checks the worker's diff, for example with `banyan_verify` or a review.

Every change falls into one of three groups:
- **Config:** no code.
- **Plugin:** `packages/banyancode*`. It needs no ledger row.
- **Core patch:** an upstream-owned path. It needs a `hook` row in `specs/banyancode/v2-patches.md`.

Prefer plugin changes. Core patches come last and only where measurement shows they are needed.

## Phase 0: verify before building (no product code)

0.1 **Prefix reuse across sessions.**
- **Question:** llama.cpp restores recurrent-state models only from checkpoints. Does a second session with the same
  agent, directory and day, but a different task, reuse the cached system prompt and tools?
- **Method:** two back-to-back `explore` root runs with the title agent disabled. Read `prompt eval … tokens` for the
  second run.
- **Result (2026-12-06): it passes.** Setup: two root `explore` runs, back to back, title agent disabled,
  different tasks.

  | Run | Prompt read | Time | Whole run |
  | --- | --- | --- | --- |
  | 1 (cold) | 11,967 tokens | 665 s | 16 min |
  | 2 | 22 tokens | 5 s | 85 s |

  llama-server restored the shared system-plus-tools prefix from its prompt cache (`--cache-ram`, default 8 GiB host
  memory, plus `--ctx-checkpoints 16`). Small follow-up chunks still cost 5-15 s each, because of per-request
  overhead on this CPU.
- **Consequences:**
  - A byte-stable worker prefix is worth more than a tiny one. Every worker task after the first pays only for its
    brief.
  - 2.8 (warm-up) drops in priority. It only helps after the cache is evicted, or after a server restart.
  - 3.2 (stable-first ordering) rises in priority. The date in the env block changes daily and breaks the cached
    prefix.
  - Keep one prefix per worker agent. Watch `--cache-ram` against the VPS's RAM headroom.

0.2 **llama-server behavior:**
- Does it send response headers before prefill ends? `headerTimeout` defaults to 300 s, which is about 6K tokens.
- Does it support named `tool_choice`, which the structured `result` step needs (`core/session/subagent-result.ts`)?
- Does it accept `max_completion_tokens`, or does the model need `compatibility.maxTokensField: "max_tokens"`?

0.3 **`repo` text shows file UUIDs instead of paths.** This is from code reading only.
- `intel/format.ts:15` prints `fileID:start-end`, and the ids come from `randomUUID()` in
  `codegraph/codegraph-indexer.ts:1022`.
- Confirm with one `repo op=explain` call. If confirmed, fix it in 2.4.

0.4 **Hook order.** Confirm that a user or plugin `context` hook runs after `BanyanPlugin`'s hooks.
- The order is core, then `BanyanPlugin`, then config (`core/plugin/internal.ts:278-281`).
- 2.1 and 2.2 depend on seeing the final `system[]` and `tools{}`.

0.5 **Budget harness.** Turn the recorder I used into `script/banyancode/prompt-budget.ts`.
- It starts a dummy OpenAI-compatible endpoint, runs one agent turn and records the request.
- It reports characters and tokens per system section and per tool. It counts tokens through any `/tokenize`
  endpoint, or uses chars/4 offline.
- It feeds the budget test in 2.2 and the evaluation in Phase 4.

## Phase 1: config-only worker (hours)

In the global `banyancode.json`:

- `agents.worker-local`:
  - `mode: "subagent"`, `model: "qwen4-local/qwen4-35b-a3b"`, `steps: 12`.
  - Its own short `system`.
  - `permissions`: `deny *`, then allow `read`, `edit`, `shell` and `grep`.
- Do not allow `execute`, `skill`, `subagent` or any mesh or verify tool. Allowing them brings their schemas inline.
- Leave the worker out of yolo's bypass. `bc/yolo/yolo.ts:19,33-40` overrides denies at execution time for agents
  outside its read-only set. Either keep yolo off for workers or add `worker-local` to the set.
- Qwen4 thinks at high effort by default. Add a variant body such as `chat_template_kwargs: {reasoning_effort: "low"}`
  and measure success and latency against the default. The model card warns that low effort can cause retries in
  agent work.
- `compaction`: set `limit.context` (already 131072) and a `compaction.buffer` that fits a 128K window.
- For local root sessions only: `agents.title.disabled: true`, or point `agents.title.model` at a cloud small model.
- In the orchestrator's AGENTS.md: delegation rules and the packet format.

**Expected floor:** about 4.5K tokens (worker system plus 2.8K of hooks, about 0.6K of env and AGENTS.md, about 1K
for 4 tools).

**Acceptance:** the budget harness shows the floor, and 3 sample packets finish.

## Phase 2: plugin work in `packages/banyancode`

2.1 **Lean agent profile.**
- Add `agent.<id>.profile: "lean"` to `bc/config/schema.ts` and apply it in `bc/agents/apply.ts`.
- When the active agent is lean, the orchestration hook and the codegraph policy hook push a single ≤ 150-token
  worker policy instead of their blocks (`agents/orchestration.ts:123`, `codegraph/index.ts:344`). That policy says
  to use the given excerpts, use ranged reads, make no searches unless told, and return the result schema.
- Ship `worker-local` as a built-in agent spec in `bc/agents/definitions.ts`, with the model left to config.

2.2 **Tool slimming for lean agents.**
- In the plugin's `context` hook, replace the descriptions of read, edit, shell, grep and code_find with one-line
  versions, and drop optional schema fields the worker doesn't need. The precedent is `core/plugin/optimize.ts`,
  which mutates `event.tools` by model.
- Names and required fields stay identical, so tool execution is unchanged.
- Add a test: the lean worker's system plus tools stay under 1,500 tokens (chars/4) on a fixture project.

2.3 **Graph-packed briefs: a new `repo op=excerpt`** in `intel/tools.ts:123`, `intel/service.ts` and `intel/rpc.ts`.
- **Input:** `targets[]` (symbols or `path:start-end`), plus `budget_tokens`.
- **Output:** for each target, `path:start-end`, the source from the graph's stored `code` (≤ 4000 chars per node,
  no disk read when fresh) and caller signatures, trimmed to budget.
- **MCP:** add it to the `banyan_repo` ops (`banyancode-mcp/src/tools-code.ts:41-51`), so Claude Code as
  orchestrator can pack briefs too.
- This is the one new intel feature the mode needs. `repo op=slice` today is `explain` under another name and returns
  no source.

2.4 **Make `repo` text actionable.** If 0.3 confirms it, print paths instead of file UUIDs in `intel/format.ts`,
reusing the path map that `code-find.ts:377-381` already uses.

2.5 **A `delegate_local` tool for the orchestrator** (plugin tool, cloud agents only).
- **Input:** `goal`, `targets[]`, `check` (a command), `result` (schema, with a default).
- **Steps:**
  1. Builds the packet with `repo op=excerpt` within the brief budget.
  2. Spawns `worker-local` through the existing subagent path with `max_steps` and `result`.
  3. Returns the structured result plus the worker's diff stat.
- First check whether a plugin tool can start a subagent through the same API as `core/tool/plugin/subagent.ts`,
  for example through mesh. If not, ship 2.5 as orchestrator guidance plus 2.3, and leave the tool for later.

2.6 **Local slot scheduler.**
- Add per-provider concurrency in `bc/mesh/limits.ts`: `banyancode_local_providers: { "qwen4-local": { slots: 1 } }`.
- Children on a full provider wait in a queue instead of being rejected or run in parallel, and `banyan_checkup`
  shows them as `queued`.
- Without this, the default of 5 concurrent children would fight over one llama slot and evict each other's cache.

2.7 **Gateway rules for lean workers** (`bc/gateway/routing.ts`, `gateway.ts`).
- Clamp ranged reads to about 200 lines.
- Drop the identical-repeat escape hatch (`gateway.ts:246`). A weak model that repeats a read after getting the
  outline should not get the whole file.
- Use a lower `banyancode_read_outline_lines` for lean agents.

2.8 **Prefix warm-up.** Build it only if 0.1 shows that a checkpoint at the prefix end gets reused.
- When `worker-local` is configured and its server is idle, send one request with the worker's exact system and tools
  and `max_tokens: 1`. That leaves a checkpoint at the prefix boundary.
- Reuse the `warming` plugin pattern (`core/plugin/warming.ts`), which already skips while a request is in flight.

2.9 **MCP defaults for local tasks.**
- `banyan_task_start` with `agent: "worker-local"` uses `max_steps` and `timeout_s` instead of the $5 budget. That
  budget means nothing for a free model.
- `timeout_s` defaults to an estimate: (packet tokens ÷ 20) + (steps × 60) s.
- Add `qwen4-local` to `banyancode_mcp_server.allowed_models`.

**Acceptance:**
- Lean fixed cost ≤ 1.5K tokens.
- Packet-to-first-token ≤ 2.5 min cold.
- 2.3 and 2.6 are covered by tests in `packages/banyancode/test`.

## Phase 3: core patches (ledger rows, only if Phase 2 numbers need them)

3.1 **Per-agent instruction sources.** Add `instructions: { agents_md, skills, mcp, env }` to the agent schema
(`schema/agent.ts`) and honor it in `core/session/context.ts:152-163`. Today AGENTS.md is process-wide
(`core/instruction-discovery.ts:98-99`), and the env block is unconditional.

3.2 **Stable-first ordering.** Mark the date and env entries `volatility: "dynamic"`. The seam exists but nothing uses
it (`core/session/model-request.ts:127-142`). That keeps the static prefix byte-stable across days and directories.

3.3 **No reasoning replay for lean agents.** Skip replaying earlier `reasoning_content` on assistant messages
(`ai/protocols/openai-chat.ts:540-570`). It adds prefill every turn and can change earlier bytes.

3.4 **A `context` field on the subagent tool, done last.**
- Add a typed packet that goes beside `prompt` (`core/tool/plugin/subagent.ts:33-57`).
- Only do this if 2.5 shows that packing the packet into prompt text is not enough.

## Phase 4: evaluation

- **Fixture:** a small repo with 12 mechanical tasks: off-by-one, rename in a file, add a test case, fix an import,
  change a config key, explain a function, and so on. Each task has a check command.
- **Runs:**
  - Stock `coder` on Qwen4.
  - Phase 1 worker.
  - Phase 2 worker, with and without warm-up.
  - A cloud coder as the reference.
- **Metrics:**
  - Time to first token.
  - Total wall time.
  - Tokens read and written.
  - Pass rate.
  - Cloud tokens saved versus cloud-only.
  - Orchestrator review effort (number of re-delegations).
- **Ship bar:** the lean worker passes at least 80% of tasks the cloud coder passes, and the median task finishes in
  ≤ 5 min.

## Risks

- **Quality at low effort.** Qwen4 may lose tool discipline at low reasoning effort. Phase 1 measures it before
  Phase 2 relies on it.
- **Structured results.** They depend on llama-server honoring named `tool_choice` (0.2). The fallback is a strict
  text format that the orchestrator parses.
- **RAM.** Qwen4 uses about 21 GB of the VPS's 24 GB. Other heavy work on the VPS (builds, test suites) slows both.
  Keep `banyan_verify` heavy runs serialized (the existing RAM-budget rule).
- **Doc drift.** README and ARCHITECTURE describe v1, including the memory engine and old tool names. Fix them
  separately; they are not the reference for this work.

## Execution

- Coder agents implement, one phase step per task, with disjoint files.
- The lead reviews the diffs and commits.
- Nothing is pushed.
- Test on the VPS with a local build: install it, then run the postinstall step from the VPS notes.
- Record every core-path change in `v2-patches.md` in the same commit.
