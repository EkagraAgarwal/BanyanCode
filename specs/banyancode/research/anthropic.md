# Anthropic guidance on agent harnesses, applied to BanyanCode

Target file: `specs/banyancode/research/anthropic.md`. Scope: Anthropic engineering posts, Claude platform docs (tool use, caching, context editing, thinking, Agent SDK), and the SWE-bench / long-running-harness write-ups. Evidence labels: **official** (documented guidance), **measured** (a number Anthropic reports), **opinion** (author judgement, no measurement).

## 1. Key practices

1. **Curate context to the smallest high-signal set, not the largest.** Anthropic frames context as a finite attention budget subject to "context rot"; the goal is "the smallest possible set of high-signal tokens". Tools should return token-efficient information and discourage broad searches. *official* — https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents

2. **When you must shed context, clear old tool results before summarizing.** Claude Code's compaction keeps "architectural decisions, unresolved bugs, and implementation details" plus "the five most recently accessed files", and Anthropic calls tool-result clearing "one of the safest lightest touch forms of compaction". The platform API exposes `clear_tool_uses_20250919` with `trigger`, `keep`, `clear_at_least` and `exclude_tools`, and warns that clearing invalidates the cached prefix, so you should clear enough at once to be worth it. *official* — https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents , https://platform.claude.com/docs/en/build-with-claude/context-editing

3. **Subagents are context compressors, and their value is the condensation ratio.** Each subagent explores in its own window and returns "a condensed, distilled summary… often 1,000-2,000 tokens". The Agent SDK states plainly that "intermediate tool calls and results stay inside the subagent; only its final message returns to the parent", and that a non-fork subagent receives only the Agent tool's prompt string plus project CLAUDE.md. Anthropic also recommends having subagents write artifacts to a filesystem and pass back "lightweight references" to avoid the "game of telephone". *measured* (multi-agent beat single-agent Opus 4 by 90.2% on an internal research eval; multi-agent uses ~15x chat tokens; token usage alone explained 80% of BrowseComp variance) — https://www.anthropic.com/engineering/multi-agent-research-system , https://platform.claude.com/docs/en/agent-sdk/subagents

4. **Tool descriptions are the highest-leverage text you control, and they are measurable.** "Provide extremely detailed descriptions… This is by far the most important factor in tool performance", aiming for "at least 3-4 sentences", covering when to use and when not to. `input_examples` add ~100-200 tokens per example for format-sensitive inputs. *measured*: input examples moved complex-parameter accuracy 72%→90%; Sonnet 3.5 reached SOTA on SWE-bench Verified after "precise refinements to tool descriptions". Anthropic also reports spending more time on tools than on the prompt for its SWE-bench agent, and fixing relative-path errors by requiring absolute paths ("poka-yoke"). — https://platform.claude.com/docs/en/agents-and-tools/tool-use/implement-tool-use , https://www.anthropic.com/engineering/building-effective-agents , https://www.anthropic.com/engineering/writing-tools-for-agents

5. **Consolidate tools and namespace them.** Fewer capability-level tools ("schedule_event" rather than list_users + list_events + create_event) beat thin API wrappers; prefixing by service (`github_list_prs`) "can help agents select the right tools"; the choice between prefix and suffix naming has "non-trivial effects" that vary by model, so measure it. *measured*: with tool search, Opus 4 went 49%→74% and Opus 4.5 79.5%→88.1% on MCP evals while tool definitions fell from up to 134K tokens to ~8.7K. — https://www.anthropic.com/engineering/writing-tools-for-agents , https://www.anthropic.com/engineering/advanced-tool-use

6. **Cap tool output, and make the cap teach.** Anthropic recommends pagination, range selection, filtering and truncation with sensible defaults; Claude Code caps tool responses at 25,000 tokens by default. Truncated responses should "steer agents with helpful instructions", and error responses should be actionable rather than opaque codes. *official* — https://www.anthropic.com/engineering/writing-tools-for-agents

7. **Order the prompt for cache hits and keep volatile bytes out of the cached prefix.** Caching covers `tools` → `system` → `messages` in that order, with at most 4 breakpoints and a 20-block lookback; a change at one level invalidates that level and everything after it, and changing tool definitions invalidates the entire cache. Put the breakpoint "on the last block that stays identical across requests", never on the timestamped block. Thinking configuration (`budget_tokens`, mode, effort) is rendered into the prompt and invalidates message blocks when changed. *official* — https://platform.claude.com/docs/en/build-with-claude/prompt-caching , https://platform.claude.com/docs/en/build-with-claude/extended-thinking

8. **Guidance is advisory; only the harness is deterministic.** Claude Code separates non-deterministic instructions (prompt, CLAUDE.md, skills) from deterministic ones (hooks, deny rules, managed settings), and says "if something has to happen every time, make it a hook, a deny rule, or a managed setting". A `Stop` hook that exits 2 blocks the turn until the check passes (the harness overrides after eight consecutive blocks). *official* — https://code.claude.com/docs/en/best-practices (formerly anthropic.com/engineering/claude-code-best-practices)

9. **Give the agent a check, and let something other than the author judge the work.** "Give Claude something it can run that comes back pass or fail"; `/code-review` runs "in a fresh subagent that never saw your conversation… It isn't swayed by the reasoning that produced the code". The harness post is blunt that "when asked to evaluate work they've produced, agents tend to respond by confidently praising the work", and that a standalone evaluator must be tuned to be skeptical. *measured* (n=1 case study): solo run 20 min/$9 produced a broken app; planner+generator+evaluator harness 6 h/$200 produced a working one. — https://code.claude.com/docs/en/best-practices , https://www.anthropic.com/engineering/harness-design-long-running-apps

10. **Design against test tampering before it happens.** The SWE-bench scaffold's prompt states the tests are already handled — "you DON'T have to modify the testing logic or any of the tests in any way" — and asks for "minimal changes to non-tests files". The long-running harness keeps a JSON feature list where agents may only flip `passes`, with the instruction "It is unacceptable to remove or edit tests because this could lead to missing or buggy functionality"; JSON was chosen because models overwrite Markdown more readily. With hidden tests, "the model… often 'thinks' that it has succeeded when the task actually is a failure". Evals guidance: "Make your graders resistant to bypasses or hacks." *official* — https://www.anthropic.com/engineering/swe-bench-sonnet , https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents , https://www.anthropic.com/engineering/demystifying-evals-for-ai-agents

11. **Grade outcomes, not paths, and read transcripts.** Start with 20-50 tasks drawn from real failures; prefer `pass@1` for coding and `pass^k` where consistency matters; "agents regularly find valid approaches that eval designers didn't anticipate", so avoid grading exact tool sequences; and "we do not take eval scores at face value until someone digs into the details… and reads some transcripts". *official* — https://www.anthropic.com/engineering/demystifying-evals-for-ai-agents

12. **For long horizons, hand off artifacts, not conversation.** Initializer writes `init.sh`, a progress file, a feature list and an initial commit; each session starts with `pwd`, progress file, feature list, `git log`; and "context resets" (fresh window + structured handoff) address both coherence loss and "context anxiety", where compaction alone is not enough. *official/opinion* — https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents , https://www.anthropic.com/engineering/harness-design-long-running-apps

13. **Load capability on demand: skills and code mode.** Skills expose ~100 tokens of metadata, under 5k of body when triggered, and files/scripts only when read; scripts run without their code entering context. Presenting tools as code cut a workflow from 150,000 to 2,000 tokens (98.7%), and programmatic tool calling cut average usage 43,588→27,297 (37%) by keeping intermediate results out of context. *measured* — https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview , https://www.anthropic.com/engineering/code-execution-with-mcp , https://www.anthropic.com/engineering/advanced-tool-use

## 2. BanyanCode gap analysis

| # | Practice | Status | Evidence in repo |
|---|---|---|---|
| 1 | Smallest high-signal context | partial | Compaction is real and tuned: `packages/core/src/session/compaction.ts:45` (reserve floor), `:63`, background summaries `:154`, summary prompt that forbids mentioning compaction `:206`. But the BanyanCode blocks are pushed unconditionally on every request (`packages/banyancode/src/agents/orchestration.ts:142`, `src/codegraph/system-policy.ts:262`), and only the lean profile is size-aware (`src/agents/lean.ts:14-26`). |
| 2 | Clear old tool results before compaction | missing | `packages/core/src/tool-output.ts:13-14` caps at 2,000 lines / 50 KiB and spills to a file (`:118`), but nothing replaces stale result bodies; compaction is the only reduction. |
| 3 | Condense subagent output | partial | Handoff content is specified (`src/agents/prompt/orchestrator.txt:73`) and the researcher is told to send a summary (`researcher.txt:11`), but no return-size budget exists anywhere; `delegate_local` truncates only its own summary field (`src/agents/delegate-local.ts:128-129,335`). |
| 4 | Detailed, measurable tool descriptions | partial | The verifier tools are better than the Anthropic bar: "Use when / Examples / Returns / Avoid when / After this" (`src/verify/tools.ts:52-67`). Lean deliberately drops to one line for a 20 tok/s model (`src/agents/lean.ts:29-35`) — defensible. Mesh descriptions are v1 copies with no returns/avoid section (`src/mesh/tools.ts:11-15`), and no test enforces a contract. |
| 5 | Consolidate and namespace | partial | `banyan_test|typecheck|lint|compile` are consistent (`src/verify/tools.ts:24-27`), but graph tools are bare (`code_find`, `repo`, `change_check`, `safe_rename`) and mesh tools are bare (`subagent`, `mesh_control`, `shared_memory`). No A/B measurement of a prefix scheme. |
| 6 | Cap and teach on truncation | done | 2,000 lines / 50 KiB plus an `outputPath` pointer (`packages/core/src/tool-output.ts:13-14,118`); verifier output clamped at 64 KiB default (`src/verify/tools.ts:29-39`); `repo op=excerpt` truncates by whole lines with an explicit marker (`src/intel/excerpt.ts:100,125-135`). |
| 7 | Cache-ordered prompt | done, unusually strong | `packages/ai/src/cache-policy.ts:17-21` (tools + system + conversation tail), `:24` 4-breakpoint cap, `:112` first/last system part; volatile system parts are moved behind stable ones (`packages/core/test/session-model-request-hooks.test.ts:252-281`); graph readouts are kept out of system by default (`src/codegraph/system-policy.ts:260-268`); date/env are re-rendered as instruction updates rather than rewriting the prompt (`packages/core/src/instructions/builtins.ts:24-53`). |
| 8 | Deterministic enforcement | partial | Guard freezes the tree and verifies in a worktree (`src/guard/run.ts:48-70`), but `guard.protected` has no default (`src/config/schema.ts:57`), so a stock install protects nothing. |
| 9 | Independent verification | partial/done | The goal loop is reviewer-gated (`orchestrator.txt:89-114`), guard verifies in its own session (`src/guard/index.ts:36-41`), and verifier tools exist. Outside `/goal` and guard, nothing forces a check before an idle turn. |
| 10 | Anti-test-tampering | partial, ahead of most harnesses | `tamperedProtected` ignores added files and `restoreProtected` restores modified protected files before checks run (`src/guard/git.ts:97-107`, `run.ts:59,66`) — but only for configured globs, and `coder.txt` carries no "do not edit tests" rule. |
| 11 | Evals | missing | `packages/banyancode/native/bench` holds `graph-fingerprint.ts`, `indexer-profile.ts`, `parity-real.ts` — performance fixtures, not agent-behaviour evals with transcripts. |
| 12 | Long-horizon handoff | partial | `plan.md` with mechanical exit criteria (`orchestrator.txt:96-103`) and mesh plans/shared memory exist; there is no context-reset/handoff artifact path, only compaction. |
| 13 | Progressive disclosure | done | Core `skill` tool plus `.opencode/skills`; metadata is loaded, bodies on demand. |
| 14 | Code mode | partial | `read`/`grep`/`glob` are direct-only (`codemode:false`, `test/gateway/integration.test.ts:571-575`), so the graph rewrite in `src/gateway/routing.ts:11` can never fire inside a Code Mode program; `repo`/`code_find` are reachable but unbatchable, and neither is in `TOOL_SEARCH_EAGER_NAMES` (`src/cache/policy.ts:78-96`). |

## 3. Top recommendations (impact / effort)

**R1. Give every subagent a return budget, and enforce it in the plumbing.** (highest impact per unit effort)
- Change: add a `## Return budget` section to each `agents/prompt/*.txt` — at most 150 words or 1,500 characters, no raw tool output, artifacts to a `shared_memory` key or file path. Enforce in the subagent result path: truncate the child's final text at 2,000 characters and append `… (truncated; full report at shared_memory:<key>)`.
- Files: `packages/banyancode/src/agents/prompt/*.txt`, `src/mesh/service.ts` (or `src/mesh/review.ts:lastAssistantText`), `src/agents/delegate-local.ts:335`.
- Plugin-only. Acceptance: a new `test/mesh/result-budget.test.ts` feeds a 40 KB child answer and asserts the parent sees ≤2,000 chars plus a marker naming the memory key.

**R2. Protect tests by default and fail closed in guard.**
- Change: default `guard.protected` to `["**/*.test.*","**/*.spec.*","**/__tests__/**","**/test/**"]`; add `protected_tampered` to the report and make it a failing verdict even when checks pass; record the restored paths in the report body.
- Files: `src/config/schema.ts:57`, `src/guard/git.ts:97`, `src/guard/run.ts:59`, `src/guard/report.ts`.
- Plugin-only. Acceptance: a guard fixture where only a test file is edited yields `fail` with `protected_tampered` naming the path, and the check suite still reports its own result.

**R3. Cache hygiene: eager graph tools and one volatility convention.**
- Change: add `repo`, `code_find`, `change_check`, `subagent` to `TOOL_SEARCH_EAGER_NAMES` so the graph entry point is never deferred; replace the inert `{ banyancode: { stable: true } }` marker (`src/agents/lean.ts:98`) with the convention core already reads (`system: { volatility: "dynamic" }`) or drop it; add a test that no system part contains a clock value.
- Files: `src/cache/policy.ts:78-96`, `src/agents/lean.ts:93-102`.
- Plugin-only. Acceptance: assembling the same session twice with a changed date and a changed graph readout produces byte-identical system prefixes.

**R4. A tool-description contract test.**
- Change: walk every registered BanyanCode tool and require a `Use when`/`Avoid when` pair (or ≥3 sentences), a `description` on every input property, and a `Returns` clause; allowlist the five lean one-liners.
- Files: new `packages/banyancode/test/tools/descriptions.test.ts`; fixes in `src/mesh/tools.ts`, `src/codegraph/tools/*.ts`.
- Plugin-only. Acceptance: deleting one parameter description fails the test with the tool name and property.

**R5. Clear stale tool results before compaction.**
- Change: a `session.model.request` hook that, past `banyancode_tool_result_clear.trigger` (default 60% of the window), replaces the oldest tool-result bodies beyond `keep` (default 8) with `<tool result cleared; re-read with read offset=… or repo op=excerpt>`, honouring an `exclude` list. Reuse the token counting already in compaction.
- Files: new `src/context/clear.ts`, `src/config/schema.ts`, hook registration in `src/integration`.
- Plugin-only (core exposes the request hook). Acceptance: a 40-turn fixture loses ≥30% of input tokens while the last 8 results survive verbatim, and the placeholder names a re-read strategy.

**R6. Make the graph reachable and batchable from Code Mode.**
- Change: expose `repo.queryMany(targets[])` and `code_find.many` so one program resolves N symbols per round trip, and add one line to the gateway's execute guidance: "filter in code; return ≤1 KB". Keep `read`/`grep`/`glob` direct-only.
- Files: `src/gateway/routing.ts`, `src/codegraph/tools/*`, Code Mode prompt text.
- Plugin-only. Acceptance: an integration test where one `execute` program resolves 5 symbols returns <1 KB and issues one tool call.

**R7. A 20-task agent eval with transcripts (the missing feedback loop).**
- Change: `packages/banyancode/eval/` with 20 recorded scenarios (graph lookup, delegation handoff, guard verdict, lean packet) scoring outcome plus tool choice; write transcripts to a gitignored directory; run nightly.
- Files: new eval runner and fixtures, package scripts.
- Plugin-only. Acceptance: `bun run eval:banyancode` prints `pass@1` and per-task tool-choice mismatches; degrading `repo`'s description measurably lowers the score.

Ranking rationale: R1/R2/R3 are small diffs that change every session; R4 and R5 change cost per turn; R6 unlocks the Code Mode path; R7 is the only recommendation that makes the others falsifiable, so it should land early even though it is the largest item.

## 4. Sources

- Building effective agents — https://www.anthropic.com/engineering/building-effective-agents
- Effective context engineering for AI agents — https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents
- Writing effective tools for agents — https://www.anthropic.com/engineering/writing-tools-for-agents
- How we built our multi-agent research system — https://www.anthropic.com/engineering/multi-agent-research-system
- Effective harnesses for long-running agents — https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents
- Harness design for long-running application development — https://www.anthropic.com/engineering/harness-design-long-running-apps
- Demystifying evals for AI agents — https://www.anthropic.com/engineering/demystifying-evals-for-ai-agents
- Raising the bar on SWE-bench Verified with Claude 3.5 Sonnet — https://www.anthropic.com/engineering/swe-bench-sonnet
- Code execution with MCP — https://www.anthropic.com/engineering/code-execution-with-mcp
- Introducing advanced tool use on the Claude Developer Platform — https://www.anthropic.com/engineering/advanced-tool-use
- Claude Code best practices — https://code.claude.com/docs/en/best-practices
- Define tools (tool use best practices) — https://platform.claude.com/docs/en/agents-and-tools/tool-use/implement-tool-use
- Prompt caching — https://platform.claude.com/docs/en/build-with-claude/prompt-caching
- Context editing — https://platform.claude.com/docs/en/build-with-claude/context-editing
- Extended thinking — https://platform.claude.com/docs/en/build-with-claude/extended-thinking
- Agent SDK overview — https://platform.claude.com/docs/en/agent-sdk/overview
- Subagents in the SDK — https://platform.claude.com/docs/en/agent-sdk/subagents
- Agent Skills overview — https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview
- Trustworthy agents in practice — https://www.anthropic.com/research/trustworthy-agents
- Sabotage evaluations for frontier models — https://www.anthropic.com/research/sabotage-evaluations

Note on disagreement: Anthropic's own Claude Code guidance now argues that "running out of context is rarely the problem anymore" with 1M-token windows, while its context-engineering post still treats compaction and clearing as essential. BanyanCode targets agents that sit near both regimes, so the recommendation above keeps clearing ahead of compaction but does not lower the compaction trigger. The harness post also notes that harness components go stale as models improve ("every component in a harness encodes an assumption about what the model can't do on its own"), which argues for R7 over adding more scaffolding.
