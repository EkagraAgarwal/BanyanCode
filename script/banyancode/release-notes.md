**Local workers for slow local models.** A cloud orchestrator can now hand small, well-defined edits to a local model (for example llama.cpp on a CPU) without the local model reading BanyanCode's full prompt.
- **`worker-local`:** a lean built-in subagent with a short worker policy and five trimmed tools. Its fixed prompt is about 1.6K tokens, against about 12K for `build`.
- **`delegate_local`:** packs exact code excerpts, a check command and a result schema into a brief, runs `worker-local`, and returns a structured result for the orchestrator to verify.
- **Setup:** point the worker at your local model with `agent.worker-local.model`. Mark one-slot local servers in `banyancode_local_providers`, so subagent calls to them wait in a queue instead of evicting each other's prompt cache.
- **Measured:** on a 4-core ARM server running Qwen4-35B-A3B, a one-line fix took 3 minutes instead of 12–16.
- **Lean read limits:** reads are capped at 200 lines, code files over 80 lines come back as an outline, and repeating a read no longer returns the whole file.

**Exact code excerpts.** `repo op=excerpt` returns the exact source of symbols or `path:start-end` ranges, plus the code that calls them, trimmed to a token budget. It is also a `banyan_repo` operation over MCP. `repo` text output now shows file paths instead of internal file IDs.

**MCP tasks on local models.** List providers in `banyancode_mcp_server.local_providers`. Their tasks then:
- have no dollar cap unless you set one;
- get a timeout estimated from the prompt size;
- run one at a time per server slot, showing as `queued` instead of stuck.

`banyan_task_start` with a folder path now runs in that folder's project even when the MCP server was started somewhere else.

**Installing on Linux and macOS.** `npm i -g banyancode` now works when install scripts are blocked: npm 11 blocks them unless allow-listed, and Bun and pnpm skip them by default. The installed command finds and runs the right platform binary itself. Windows still needs install scripts enabled.

**Building BanyanCode.** Source builds find cargo in `~/.cargo/bin` even when it is not on `PATH`, so Linux builds over ssh keep the native indexer. `script/banyancode/dev-build.ts --target <os-arch>` builds other platforms, for example the Linux arm64 binary from Windows.

**Prompt budget.** `bun script/banyancode/prompt-budget.ts --agent <name>` reports how many tokens each part of an agent's prompt costs.

**Known limits:**
- Local workers suit small, fully specified edits. They are not meant for searching or multi-file refactors.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
