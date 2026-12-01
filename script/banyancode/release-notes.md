**Guard mode (experimental).** Turn on `guard.enabled` and, when a top-level session goes idle with changes, a separate verifier checks the exact candidate in a clean worktree before the work counts as accepted. It runs your mandatory checks, restores any protected test or benchmark file the agent changed, judges each claim the agent made with its own evidence, and returns the work for correction when a requirement fails. Reports are saved per run and available through `guard_report`. See `packages/banyancode/docs/guard.md`.

**Which model actually answered.** Sessions now record the model that served each step, Anthropic fallbacks and refusal categories, including on the Claude subscription path. The message footer shows "served by …" when a fallback or a different model answered.

**Subagents.** Agents take a step cap (`steps`, and `max_steps` per call); a capped subagent reports a partial result instead of running on. Subagents can return a validated JSON result, and the reviewer now returns a structured verdict.

**Tools and caching.** Tool schemas that fit OpenAI's strict mode are sent with `strict: true`. Connecting or dropping an MCP server no longer invalidates the cached tool definitions.

**ChatGPT model availability.** GPT-6.2 Astra and Sol, including their fast variants, are available through ChatGPT sign-in when present in the model catalog.

**Known limits:** Guard mode is off by default and experimental; shell writes to protected paths are caught at verification, not blocked. Model access depends on your provider account and plan. Windows release binaries may be unsigned. Close BanyanCode before upgrading so an older background service does not keep serving requests.
