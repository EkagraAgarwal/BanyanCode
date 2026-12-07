# Research and open-source harnesses for coding agents

Scope: published measurements and documented harness technique, mapped to BanyanCode. Sources were read directly (abstracts, engineering posts, papers). Where a number is a single-benchmark result, it is labelled as such.

## 1. Key practices

1. **The interface, not the model, is a first-class design surface.** SWE-agent's ACI paper finds that a shell-only agent solves 11.0% of SWE-bench Lite and the same model behind a purpose-built interface solves 18.0% (+10.7pp absolute), with no weight changes. The paper states four principles: simple actions, compact actions that consolidate multi-step operations, concise but informative feedback, and guardrails that stop error cascades. Evidence: measured ablation, n=300 (SWE-bench Lite), GPT-4 Turbo. https://arxiv.org/html/2405.15793v3

2. **Consolidated tools beat granular ones.** Same paper: summarized search 18.0% vs iterative one-result-at-a-time search 12.0% vs no search at all 15.7%. Iterative search is *worse than having no search* because agents exhaustively page through every hit. Editing: dedicated edit action 18.0% vs 15.0% without linting vs 10.3% with no edit tool. Evidence: measured.

3. **Edit-time lint guardrails pay for themselves.** Adding a linter to the edit action moved 15.0% to 18.0%; the paper attributes 23.4% of unresolved runs to cascading failed edits, and a failed edit drops the chance of eventual success from 90.5% to 57.2%. Evidence: measured.

4. **Observation budget is a design parameter; both extremes lose.** A 100-line file-viewer window scores 18.0%, 30 lines 14.3%, the full file 12.7%. Keeping the last five observations (collapsed to one line each) scores 18.0% vs 15.0% for full history. Evidence: measured. https://arxiv.org/html/2405.15793v3

5. **Fewer tools, bigger tools.** mini-swe-agent is a ~100-line agent class with a single bash tool and scores >74% on SWE-bench Verified (project README). Anthropic: "More tools don't always lead to better outcomes"; recommend consolidating chained operations into one tool (schedule_event instead of list_users + list_events + create_event). Evidence: README claim (vendor-authored), guidance (official). https://github.com/SWE-agent/mini-swe-agent ; https://www.anthropic.com/engineering/writing-tools-for-agents

6. **Tool-count cost is measurable and now measured.** Anthropic reports 58 MCP tools costing ~55K tokens before a conversation starts, and 134K tokens in the worst internal case. With deferred loading ("Tool Search Tool") consumption fell 85% and MCP-eval accuracy rose from 49% to 74% (Opus 4) and 79.5% to 88.1% (Opus 4.5). They recommend the feature above ~10K tokens of definitions or 10+ tools. Evidence: measured internal eval + official guidance. https://www.anthropic.com/engineering/advanced-tool-use

7. **Code as action ("Code Mode") cuts tokens and improves accuracy.** Presenting tools as a code API rather than direct calls reduced a workflow from 150,000 to 2,000 tokens (98.7%). Programmatic tool calling cut average usage 43,588 to 27,297 tokens (37%), with accuracy 25.6% to 28.5% and GIA 46.5% to 51.2%. Cloudflare published the original "Code Mode" framing. Evidence: vendor-measured, two independent vendors. https://www.anthropic.com/engineering/code-execution-with-mcp

8. **Structured repository context helps, but is not a substitute for search.** Aider ships a tree-sitter repo map ranked so the most-referenced identifiers fit a budget (default 1k tokens). Cursor measured semantic retrieval against grep-only: +12.5% answer accuracy (6.5–23.5% by model), +0.3% code retention overall but +2.6% on repos with 1,000+ files, and 2.2% fewer dissatisfied follow-ups; Cursor states the *combination* of grep and semantic search is best. Evidence: measured, offline bench + online A/B. https://aider.chat/2023/10/22/repomap.html ; https://cursor.com/blog/semsearch

9. **Graph-guided localization has independent support.** LocAgent parses repos into heterogeneous graphs and reports 92.7% file-level localization at ~86% lower cost, +12% Pass@10 issue resolution. RepoGraph, plugged into four methods across two families, "substantially boosts" all of them (ICLR 2025). Evidence: measured, academic. https://arxiv.org/abs/2503.09089 ; https://arxiv.org/abs/2410.14684

10. **But scaffolding complexity is not automatically good.** Agentless, a fixed localize → repair → validate pipeline with no agent loop, reached 32.00% on SWE-bench Lite at $0.70 per instance, beating every open-source agent at the time. The lesson for BanyanCode is not "drop tools" but "every added layer owes a measured win". Evidence: measured (2024 snapshot). https://arxiv.org/abs/2407.01489

11. **Long context degrades before the advertised limit.** Chroma tested 18 models and found performance falls as input grows even on trivial tasks; on LongMemEval, focused ~300-token prompts beat ~113k-token full prompts across every model family. RULER: only half of 17 long-context models hold up at 32K. NoLiMa: 11 of 13 models fall below 50% of their short-context baseline at 32K. Lost-in-the-middle: accuracy peaks when the evidence is first or last. Evidence: measured, four independent groups. https://research.trychroma.com/context-rot ; https://arxiv.org/abs/2404.06654 ; https://arxiv.org/abs/2502.05167 ; https://arxiv.org/abs/2307.03172

12. **Masking old observations beats summarizing them.** JetBrains compared observation masking with LLM summarization in SWE-agent on SWE-bench Verified across five model configurations: masking "halves cost relative to the raw agent while matching, and sometimes slightly exceeding" summarization solve rate; a hybrid wins a further 7%/11%. This is a direct challenge to compaction-by-summary as the only context strategy. Evidence: measured, peer-reviewed workshop (DL4C @ NeurIPS 2025). https://arxiv.org/abs/2508.21433

13. **Verification must be a runnable check, not a claim.** Claude Code's guidance: give the agent something that returns pass/fail, then let it loop; a Stop hook that exits 2 blocks the turn until typecheck passes; a fresh-subagent review sees the diff without the reasoning that produced it. Anthropic also warns reviewers "asked to find problems will always find something". Evidence: official guidance, no published effect size. https://www.anthropic.com/engineering/claude-code-best-practices

14. **Multi-agent pays for breadth, not for coding depth.** Anthropic's research system beat single-agent Opus 4 by 90.2% on an internal research eval, but used ~15x the tokens of chat (~4x for a single agent), and token usage alone explained 80% of BrowseComp variance. The same post says most coding tasks have "fewer truly parallelizable tasks than research". MAST catalogues 14 failure modes across 1,600+ traces in 7 frameworks, with a whole category being task verification. Evidence: measured, vendor + academic. https://www.anthropic.com/engineering/multi-agent-research-system ; https://arxiv.org/abs/2503.13657

15. **Small/local models want constrained, narrow jobs.** NVIDIA's position paper argues SLMs suit "a small number of specialized tasks repetitively" and that heterogeneous systems (large orchestrator, small workers) are the natural choice. For llama.cpp, GBNF and json_schema constrain decoding, but note the documented caveat: the schema "is not injected into the prompt. The model has no visibility into the schema", so the expected shape must still be described in text. Evidence: position paper (argument, not measurement) + tool documentation. https://arxiv.org/abs/2506.02153 ; https://github.com/ggml-org/llama.cpp/blob/master/grammars/README.md

16. **Architect/editor split is a cheap, measured win.** Aider's two-model mode (reasoning model plans, second model emits edits) lifted o1-preview 79.7% → 85.0%, o1-mini 61.1% → 71.4%, gpt-4o 71.4% → 75.2% on its code-editing benchmark. Evidence: measured, single benchmark. https://aider.chat/2024/09/26/architect.html

Where sources disagree: Anthropic's current Claude Code page says the context window "is rarely the problem anymore" (1M-token models, auto-compaction), while the context-rot literature and the masking paper show measurable degradation well below the limit. Treat the former as a claim about frontier models with compaction, the latter as a claim about attention. Both can hold; BanyanCode serves small local models where the second dominates.

## 2. BanyanCode gap analysis

Verdicts on the four questions first.

- **Graph tools vs repo map.** BanyanCode has no PageRank-ranked map; it has a persistent graph plus `repo op=outline/explain/impact` and a gateway that rewrites `read` on a >400-line code file into an outline (`packages/banyancode/src/gateway/routing.ts:13,164-185`). That is closer to LocAgent/Cursor-style structured retrieval than to Aider's map, and both of those have positive measurements. **Verdict: directionally supported, unproven for BanyanCode** — Phase 4 evaluation is still open (`specs/banyancode/local-workers-plan.md:18`).
- **Code Mode vs direct tools.** Supported by two independent vendors with large effects (98.7% token cut; 37% cut with accuracy gains). BanyanCode implements it with catalog diffing so the catalog can update mid-session (`packages/core/src/codemode/instructions.ts:32-60`). **Verdict: keep, and extend to agents that currently opt out** (see gap 3).
- **Lean local-worker profile.** Matches the SLM literature's prescription (narrow task, few tools, structured answer). BanyanCode's own measurement: worker-local fixed prompt 1,624 tokens vs explore 10,256 and build 12,179 (`specs/banyancode/local-workers-plan.md:27-29`). No external harness publishes an equivalent, so this is the strongest original contribution in the tree — but it is also unvalidated beyond two runs.
- **Default tool count.** 24 tools / ~7.3K schema tokens for `explore` (`local-workers-plan.md:74`) is above every published threshold: Anthropic flags 10+ tools or >10K definition tokens as the point where deferred loading pays (`advanced-tool-use`). **Verdict: too many.**

Practice-by-practice:

1. **Consolidated actions — partial.** Tool surface is already coarse (`code_find`, `repo`, `change_check`, `safe_rename`; `packages/banyancode/src/agents/definitions.ts:68-85`), and the gateway consolidates read+outline. Missing: nothing consolidates *search-then-read*; agents still chain `code_find` → `repo` → `read`.
2. **Observation budget — partial.** Ranged reads and `next` continuation exist (`packages/core/src/tool/plugin/read.ts:222-223`) and truncation messages steer to narrower queries (`grep.ts:55-58`). Shell output is capped with a file pointer (`shell.ts:40-41`). Missing: no *per-step* observation budget — see 4.
3. **Tool count — missing for explore, done for lean.** `explore` gets 24 inline schemas because `deny("*")` disables Code Mode (`definitions.ts:201-203`; diagnosis at `local-workers-plan.md:78-80`). `worker-local` does it right (`lean.ts:75-87` deletes every tool outside a five-entry allowlist and strips optional properties).
4. **Observation masking — missing.** Context is only managed at a threshold by summarization (`packages/core/src/session/compaction.ts:127-136`), with transcript degradation levels used *inside* the summary request (`:141-151`), not on the live trajectory. No equivalent of SWE-agent's last-five collapse or JetBrains' masking.
5. **Edit-time guardrail — missing.** Editing is permissioned and later verified (`docs/guard.md`), but the edit result carries no diagnostics; `verify/` and `lsp/` exist as separate tools, so an agent must choose to check.
6. **Verification-first — done, but off.** Guard mode freezes the candidate, restores protected paths, runs mandatory checks in a clean worktree, and binds per-claim verdicts to a revision (`packages/banyancode/docs/guard.md:1-55`). This is stronger than anything published; the gap is that it is `enabled: false` by default (`:93`) and has no enforced "evidence required" gate outside guard.
7. **Architect/editor split — partial.** `delegate_local` is architect→worker with a structured result (`agents/delegate-local.ts:58-68,110-119`), but only for mechanical edits; there is no cheap second model for *formatting* a large model's intent.
8. **Multi-agent cost control — partial.** Mesh tools and per-provider slots exist; `mesh_status` reports agents, not tokens. The orchestration block is 1,560 tokens on *every* agent including children (`local-workers-plan.md:69,81-82`), which is the opposite of Anthropic's "subagents for isolation, not for better answers".
9. **Small-model support — done, one gap.** Lean policy, five tools, packet-based delegation (`lean.ts:14-26`; `delegate-local.ts:40-41`). Gap: the worker's structured answer is requested by prompt + a schema in the request, not constrained at decode time, and llama.cpp does not show the schema to the model (`grammars/README.md`). Randomly malformed JSON is therefore still possible on a 7 tok/s model.
10. **Structured retrieval — done.** `repo op=excerpt` (`packages/banyancode/src/intel/service.ts:804`) is the packer that makes 1.5K-token briefs possible.

## 3. Top recommendations

Ranked by impact ÷ effort.

**1. Add step-boundary observation masking (core patch).**
Change: before each `llm.stream` call, replace tool outputs older than the last N (start N=5) with a one-line stub carrying the tool name, path and byte count, keeping user and assistant text intact; keep full outputs recoverable from storage and expose a `read`-like path to them. Files: `packages/core/src/session/runner/llm.ts`, `runner/to-llm-message.ts`, `session/compaction.ts` (share the level logic). Acceptance: replay a recorded 40-step session with masking on; prompt tokens drop ≥40% and the fixture suite still passes, with no step losing its final answer.

**2. Constrain the local worker's answer at decode time (plugin-only).**
Change: for `worker-local`, send `response_format: json_schema` (llama-server) with `delegate-local.ts`'s `RESULT_SCHEMA`, *and* keep the shape in the prompt text because llama.cpp does not inject it. Files: `packages/banyancode/src/agents/delegate-local.ts`, local provider config. Acceptance: 20 consecutive worker runs parse without a repair retry and the packet stays ≤1,500 tokens.

**3. Cut `explore` from 24 tools to ≤8 (plugin-only).**
Change: give `explore` a read-only profile that keeps Code Mode (or an explicit 6–8 tool list: `code_find`, `repo`, `read`, `grep`, `glob`, `webfetch`, `system_status`) and drops mesh/verify tools it never uses. Files: `definitions.ts:195-204`, `lean.ts` (generalize `slimTools` to a named profile). Acceptance: measured fixed cost for `explore` ≤6,000 tokens (from ~11.0K), with a 10-task explore fixture answered equally well.

**4. Return diagnostics from `edit` (plugin-only, small core hook if needed).**
Change: after a successful edit, run the project's formatter/linter on the touched file (`banyan_lint` already wraps it) and append the first 5 diagnostics, or "no diagnostics", to the tool result. Files: `packages/banyancode/src/verify/` (reuse), `packages/core/src/tool/plugin/edit` path or a `tool.execute.after` hook. Acceptance: an edit that introduces a type error shows the error in its own result, and a 20-run regression shows fewer edit-retry loops than baseline.

**5. Make verification the default for unattended runs (plugin, config).**
Change: turn `guard.enabled` on for the `orchestrator`/`build` profiles when a run is non-interactive, and reject a final answer whose `check_tail` is empty unless the packet named no check. Files: `packages/banyancode/src/guard/`, `agents/delegate-local.ts`, `docs/guard.md`. Acceptance: a fixture with a deliberately failing check returns `returned` and the coder's next turn sees the reason; a passing fixture returns `accepted` with the report path.

**6. Publish the graph-vs-grep ablation (plugin + one eval script).**
Change: run Phase 4 as specified — same model, gateway on/off, ≥30 tasks, report resolve rate, tokens and tool calls; include a "Code Mode on/off" arm. Files: `specs/banyancode/local-workers-plan.md` Phase 4, `script/banyancode/`. Acceptance: a committed table with per-arm resolve rate and median tokens, and one sentence stating whether the gateway is net-positive.

**7. Put a token price on delegation (plugin-only).**
Change: have `mesh_status` and the orchestration prompt report tokens spent per subagent, and have the orchestrator refuse a spawn when the task has no independently checkable slice. Files: `packages/banyancode/src/mesh/`, `agents/orchestration.ts`. Acceptance: a run that previously spawned 5 agents for a one-file fix spawns ≤2, and the prompt's cost block shrinks below 1,000 tokens.

## 4. Sources

- https://arxiv.org/abs/2405.15793 (SWE-agent, ACI ablation table)
- https://arxiv.org/html/2405.15793v3
- https://github.com/SWE-agent/mini-swe-agent
- https://www.anthropic.com/engineering/writing-tools-for-agents
- https://www.anthropic.com/engineering/advanced-tool-use
- https://www.anthropic.com/engineering/code-execution-with-mcp
- https://www.anthropic.com/engineering/multi-agent-research-system
- https://www.anthropic.com/engineering/claude-code-best-practices
- https://aider.chat/2023/10/22/repomap.html
- https://aider.chat/2024/09/26/architect.html
- https://cursor.com/blog/semsearch
- https://arxiv.org/abs/2503.09089 (LocAgent)
- https://arxiv.org/abs/2410.14684 (RepoGraph)
- https://arxiv.org/abs/2407.01489 (Agentless)
- https://arxiv.org/abs/2407.16741 (OpenHands)
- https://research.trychroma.com/context-rot
- https://arxiv.org/abs/2508.21433 (observation masking)
- https://arxiv.org/abs/2503.13657 (MAST)
- https://arxiv.org/abs/2506.02153 (SLM position)
- https://arxiv.org/abs/2404.06654 (RULER)
- https://arxiv.org/abs/2502.05167 (NoLiMa)
- https://arxiv.org/abs/2307.03172 (Lost in the middle)
- https://github.com/ggml-org/llama.cpp/blob/master/grammars/README.md (GBNF)
