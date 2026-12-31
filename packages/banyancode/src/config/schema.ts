import { Schema } from "effect"
import { Agent } from "@opencode/schema/agent"

export const SchemaURL = "https://banyan.dev/schema/banyancode.json"

export const OpenAICompatibleEndpoint = Schema.Struct({
  name: Schema.String,
  base_url: Schema.String,
  api_key: Schema.optional(Schema.String),
  models: Schema.optional(Schema.Array(Schema.String)),
})

export const DEFAULT_MAX_SUBAGENTS = 5
export const MAX_SUBAGENTS_LIMIT = 20
export const DEFAULT_MAX_GOAL_ITERATIONS = 5

export const THINKING_LEVELS = ["off", "low", "medium", "high", "max", "xhigh", "ultra"] as const
export type ThinkingLevel = (typeof THINKING_LEVELS)[number]
export const DEFAULT_THINKING_LEVEL: ThinkingLevel = "medium"
const ThinkingLevelSchema = Schema.Union([Schema.Literals([...THINKING_LEVELS]), Schema.String])

// BanyanCode-owned LSP config. Mirrors v1's ConfigLSPV1.Info: boolean to
// enable/disable the built-ins, or a record of per-server overrides.
export const LSP = Schema.Union([Schema.Boolean, Schema.Record(Schema.String, Schema.Union([
  Schema.Struct({ disabled: Schema.Literal(true) }),
  Schema.Struct({
    command: Schema.optional(Schema.Array(Schema.String)),
    extensions: Schema.optional(Schema.Array(Schema.String)),
    disabled: Schema.optional(Schema.Boolean),
    env: Schema.optional(Schema.Record(Schema.String, Schema.String)),
    initialization: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
    maxMemoryMb: Schema.optional(Schema.Number),
    idleTimeoutMs: Schema.optional(Schema.Number),
  }),
]))])

export const Commands = Schema.Struct({
  typecheck: Schema.optional(Schema.String.check(Schema.isMaxLength(256))),
  test: Schema.optional(Schema.String.check(Schema.isMaxLength(256))),
  lint: Schema.optional(Schema.String.check(Schema.isMaxLength(256))),
  compile: Schema.optional(Schema.String.check(Schema.isMaxLength(256))),
}).annotate({ identifier: "BanyanCommands" })

export type Commands = typeof Commands.Type

export const GuardCheck = Schema.Struct({
  id: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(64)),
  command: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1024)),
  cwd: Schema.optional(Schema.String.check(Schema.isMaxLength(512))),
  timeout_s: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 7200 }))),
})

/**
 * Paths guard trusts without configuration: tests, specs and test directories.
 * A candidate may add new matching files, but modifying or deleting an existing
 * one is tampering and returns the work. `guard.protected: []` protects nothing.
 */
export const DEFAULT_PROTECTED_GLOBS = [
  "**/*.test.*",
  "**/*.spec.*",
  "**/__tests__/**",
  "**/test/**",
  "**/tests/**",
] as const

export const Guard = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean),
  verifier_agent: Schema.optional(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(64))),
  verifier_model: Schema.optional(Schema.String.check(Schema.isMinLength(3), Schema.isMaxLength(256))),
  protected: Schema.optional(Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(512)))).annotate({
    description: `Glob list of trusted test, check and benchmark paths. Existing matching files that the candidate modifies or deletes are restored before the checks run, and the candidate is returned; newly added matching files are allowed. Omit to protect the defaults (${DEFAULT_PROTECTED_GLOBS.join(", ")}); an explicit empty array protects nothing.`,
  }),
  /** Runs once in the fresh verifier worktree before the checks, e.g. `bun install --frozen-lockfile`. */
  setup: Schema.optional(GuardCheck),
  checks: Schema.optional(Schema.Array(GuardCheck)),
  agents: Schema.optional(Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(64)))),
  max_rounds: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 20 }))),
}).annotate({ identifier: "BanyanGuard" })

export type Guard = typeof Guard.Type

// Observation masking: replace stale tool results with a one-line stub before
// each model request. The most recent `keep` results and at least `keep_chars`
// characters always survive. Clearing is size-gated: once live tool-result
// characters exceed `trigger_chars`, the cleared boundary moves only when that
// would free at least `clear_at_least_chars`, which limits cache breaks.
export const ToolResultClear = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean),
  keep: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 1000 }))),
  batch: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 1000 }))).annotate({
    description: "Deprecated and ignored. Accepted so existing configs still parse; the boundary is now size-gated.",
  }),
  trigger_chars: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 10_000_000 }))),
  clear_at_least_chars: Schema.optional(
    Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 10_000_000 })),
  ),
  keep_chars: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 10_000_000 }))),
  exclude: Schema.optional(Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(64)))),
}).annotate({ identifier: "BanyanToolResultClear" })

export type ToolResultClear = typeof ToolResultClear.Type

// Plain-language code search can rank its results with a decision model and add
// matches from an embedding model. Both calls leave the machine, so what each
// one sends is part of the setting's description.
export const SmartSearch = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean),
  decision_model: Schema.optional(Schema.Union([Schema.String, Schema.Literal(false)])),
  embedding_model: Schema.optional(Schema.Union([Schema.String, Schema.Literal(false)])),
  read_sections: Schema.optional(Schema.Boolean),
}).annotate({ identifier: "BanyanSmartSearch" })

export type SmartSearch = typeof SmartSearch.Type

export const McpServerPermission = Schema.Literals(["reject", "edits"])
export type McpServerPermission = typeof McpServerPermission.Type

export const McpServer = Schema.Struct({
  default_agent: Schema.optional(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(64))),
  default_model: Schema.optional(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(256))),
  permission: Schema.optional(McpServerPermission),
  max_concurrent_tasks: Schema.optional(
    Schema.Union([Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)), Schema.Literal("unlimited")]),
  ),
  task_budget_usd: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 1000 }))),
  result_max_tokens: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 100, maximum: 32000 }))),
  needs_input_timeout_seconds: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 60, maximum: 86400 }))),
  output_max_chars: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1000, maximum: 500_000 }))),
  allowed_agents: Schema.optional(
    Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(64))),
  ),
  allowed_models: Schema.optional(
    Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(256))),
  ),
  tools: Schema.optional(
    Schema.Array(Schema.String.check(Schema.isPattern(/^[a-zA-Z0-9._-]+$/), Schema.isMinLength(1), Schema.isMaxLength(64))),
  ),
})

export type McpServer = typeof McpServer.Type

// Per-provider concurrency for providers that serve one request at a time,
// such as a local llama.cpp server (`-np 1`). Subagents targeting a provider
// listed here queue for a slot instead of running in parallel.
export const LocalProvider = Schema.Struct({
  slots: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 8 }))).annotate({
    description: "Requests this provider runs at once. A llama.cpp server with `-np 1` serializes at 1. Defaults to 1.",
  }),
  queue_timeout_s: Schema.optional(
    Schema.Int.check(Schema.isBetween({ minimum: 10, maximum: 86400 })),
  ).annotate({
    description: "Seconds a subagent waits for a free slot before the spawn is denied. Defaults to 3600.",
  }),
}).annotate({ identifier: "BanyanLocalProvider" })

export type LocalProvider = typeof LocalProvider.Type

const AgentName = Schema.String.check(
  Schema.isPattern(/^[a-zA-Z0-9._-]+$/),
  Schema.isMinLength(1),
  Schema.isMaxLength(64),
)

const agentFields = {
  mode: Schema.optional(Schema.Literals(["primary", "subagent"])),
  model: Schema.optional(Schema.String.check(Schema.isMaxLength(256))),
  // Thinking level for this agent (off/low/medium/high/max/xhigh/ultra or an
  // explicit variant id). An explicit `variant` wins over this.
  thinking: Schema.optional(ThinkingLevelSchema),
  // Escape hatch: explicit variant id, wins over `thinking`.
  variant: Schema.optional(Schema.String.check(Schema.isMaxLength(128))),
  permission: Schema.optional(Schema.Record(Schema.String, Schema.String)),
  // Prompt/tool profile. "lean" swaps the plugin's orchestration and
  // repository-intelligence blocks for one short worker policy and trims the
  // read/edit/shell/grep/code_find schemas, for slow local models.
  profile: Schema.optional(Schema.Literals(["default", "lean"])),
  options: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
  prompt: Schema.optional(Schema.String.check(Schema.isMaxLength(50_000))),
  steps: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 500 }))),
  result: Schema.optional(Agent.ResultSchema),
  enabled: Schema.optional(Schema.Boolean),
} satisfies Schema.Struct.Fields

export const AgentConfig = Schema.Struct(agentFields)
export type AgentConfig = typeof AgentConfig.Type
export const AgentKeys: ReadonlySet<string> = new Set(Object.keys(agentFields))

const SubagentDefinition = Schema.Struct({
  name: Schema.String,
  description: Schema.optional(Schema.String),
  model: Schema.optional(
    Schema.Struct({
      providerID: Schema.String,
      modelID: Schema.String,
    }),
  ),
  tools: Schema.optional(Schema.Array(Schema.String)),
  mode: Schema.Literals(["subagent", "primary"]),
  enabled: Schema.optional(Schema.Boolean),
  filePath: Schema.String,
})

const isWebAddress = (value: string) =>
  URL.canParse(value) && ["http:", "https:"].includes(new URL(value).protocol)

const NotifyAddress = Schema.String.check(Schema.makeFilter(isWebAddress))

export const Notify = Schema.Union([
  NotifyAddress,
  Schema.Struct({
    url: NotifyAddress,
    min_seconds: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 86_400 }))),
  }),
])

export type Notify = typeof Notify.Type

const infoFields = {
  $schema: Schema.optional(Schema.String),
  banyancode_openai_compatible_endpoints: Schema.optional(Schema.Array(OpenAICompatibleEndpoint)),
  banyancode_yolo_mode: Schema.optional(Schema.Boolean),
  banyancode_background_subagents: Schema.optional(Schema.Boolean),
  banyancode_disable_websearch: Schema.optional(Schema.Boolean),
  banyancode_board: Schema.optional(Schema.Boolean).annotate({
    description: "Share presence, file claims and notes with other coding agents in this git repo on this machine (default true). Takes effect on restart.",
  }),
  banyancode_team: Schema.optional(Schema.Boolean).annotate({
    description: "Show teammates' recently pushed branches and warn on edits to files they also change; fetches the git remote at most every 5 minutes, without moving your origin/* branches (default true). Takes effect on restart.",
  }),
  banyancode_telemetry: Schema.optional(Schema.Literals(["on", "off"])),
  banyancode_agent_telemetry: Schema.optional(Schema.Literals(["on", "off"])),
  banyancode_agent_telemetry_retention_days: Schema.optional(Schema.Number),
  banyancode_agent_telemetry_max_events: Schema.optional(Schema.Number),
  banyancode_telegram_enabled: Schema.optional(Schema.Boolean),
  banyancode_telegram_bot_token: Schema.optional(Schema.String),
  banyancode_telegram_webhook_secret: Schema.optional(Schema.String),
  banyancode_telegram_default_session: Schema.optional(Schema.String),
  banyancode_fallback_models: Schema.optional(Schema.Array(Schema.String)).annotate({
    description:
      "Models, as provider/model, a session moves to when its own model reaches a usage limit, runs out of balance or keeps failing. The first available one that has not failed recently is used, and the step continues there. Also applies to subagents and delegated tasks. Off by default, because another model changes cost and where your code is sent.",
  }),
  banyancode_max_subagents: Schema.optional(Schema.Number),
  banyancode_spending_limit: Schema.optional(Schema.Number).annotate({
    description:
      "Spending limit in US dollars for a whole session tree (a lead session and all its subagents). When spending reaches the limit, each agent finishes the step it is on and then waits before its next model call until the user raises the limit, removes it for the session, or stops the agents. The total can end a little above the limit, because agents finish the step they are on. Off by default, and 0 or negative also means no limit. A limit set for one session with /spending-limit wins over this value.",
  }),
  banyancode_local_providers: Schema.optional(Schema.Record(Schema.String, LocalProvider)).annotate({
    description:
      "Providers that run a limited number of requests at once, such as a local llama.cpp server. A subagent whose resolved model targets one of these providers waits for a slot instead of being denied, and the spawn is denied only if queue_timeout_s passes first. Other providers are unaffected.",
  }),
  banyancode_router: Schema.optional(Schema.Literals(["off", "rules"])),
  banyancode_route_grep: Schema.optional(Schema.Boolean).annotate({
    description:
      "Answer text searches for a single name from the code graph instead of the files. Off by default, because the graph skips some folders and the answer can miss files.",
  }),
  banyancode_route_read: Schema.optional(Schema.Boolean),
  banyancode_route_glob: Schema.optional(Schema.Boolean).annotate({
    description:
      "Answer code file listings from the code graph instead of the files. Off by default, because the graph skips some folders and the answer can miss files.",
  }),
  banyancode_router_trace: Schema.optional(Schema.Boolean),
  banyancode_augment_read: Schema.optional(Schema.Boolean),
  banyancode_read_outline_lines: Schema.optional(Schema.Number).annotate({
    description:
      "A whole-file read of an indexed code file longer than this many lines returns the file outline instead. Defaults to 800. Repeat the read for the raw text.",
  }),
  banyancode_plans: Schema.optional(Schema.Boolean).annotate({
    description:
      "Let agents write an HTML plan and keep a to-do list, shown beside the chat. On by default; set to false to remove the plan tools and their guidance.",
  }),
  banyancode_goal_evaluator_model: Schema.optional(Schema.String),
  banyancode_max_goal_iterations: Schema.optional(Schema.Number),
  banyancode_goal_max_time_ms: Schema.optional(Schema.Number),
  banyancode_goal_auto_retry_on_block: Schema.optional(Schema.Boolean),
  banyancode_git_author_email: Schema.optional(Schema.String),
  banyancode_codegraph_exclude_patterns: Schema.optional(Schema.Array(Schema.String)),
  banyancode_codegraph_concurrency: Schema.optional(Schema.Number),
  banyancode_codegraph_batch_size: Schema.optional(Schema.Number),
  banyancode_codegraph_watch_enabled: Schema.optional(Schema.Boolean),
  banyancode_codegraph_watch_debounce_ms: Schema.optional(Schema.Number),
  banyancode_trace_max_days: Schema.optional(Schema.Number),
  banyancode_trace_max_events: Schema.optional(Schema.Number),
  banyancode_mesh_default_provider: Schema.optional(Schema.String),
  banyancode_mesh_default_model: Schema.optional(Schema.String),
  banyancode_mesh_subagent_cooldown: Schema.optional(Schema.Number),
  banyancode_thinking_default: Schema.optional(ThinkingLevelSchema),
  banyancode_swarm_mode: Schema.optional(Schema.Boolean),
  banyancode_prompt_cache_key: Schema.optional(
    Schema.Union([Schema.Literal("auto"), Schema.Literal("off"), Schema.NonEmptyString]),
  ),
  banyancode_prompt_cache_mode: Schema.optional(Schema.Literals(["implicit", "explicit", "off"])),
  banyancode_prompt_cache_diagnostics: Schema.optional(Schema.Boolean),
  banyancode_prompt_cache_stable_prefix: Schema.optional(Schema.Boolean),
  banyancode_prompt_cache_prewarm: Schema.optional(Schema.Boolean),
  banyancode_reasoning_configuration_update: Schema.optional(Schema.Boolean),
  banyancode_tool_result_clear: Schema.optional(ToolResultClear).annotate({
    description:
      "Replace stale tool results with a one-line stub before each model request. The most recent `keep` results (default 8) and at least `keep_chars` characters (default 60000) always survive. Once live tool-result characters exceed `trigger_chars` (default 240000), the cleared boundary moves only when that would free at least `clear_at_least_chars` (default 120000), which limits cache breaks. Results of tools named in `exclude` (default subagent, delegate_local, shared_memory, question), errors and results under 1000 characters are never cleared. Lean-profile agents use keep 4, keep_chars 0, trigger_chars 12000 and clear_at_least_chars 6000. If only `trigger_chars` is set, the other two default to half and a quarter of it, capped at the normal defaults. `batch` is accepted but ignored. Set `enabled: false` to turn it off.",
  }),
  banyancode_notify: Schema.optional(Notify).annotate({
    description:
      "Where to send a message when a run of at least `min_seconds` (default 120) ends, or a permission request or question stays unanswered for 30 seconds: an ntfy topic, a Telegram, Discord or Slack webhook, or any URL that accepts a JSON POST. Read only from the global config. Unset by default.",
  }),
  banyancode_smart_search: Schema.optional(SmartSearch).annotate({
    description:
      "Improve plain-language code search with online models. `decision_model` ranks the best matches and is sent the search text, file paths and symbol names. `embedding_model` finds code by meaning and is sent the source of indexed functions, classes and types, up to 1000 characters each (test files are skipped). `read_sections` (off by default) adds the parts of a large file the agent probably needs to its outline; the decision model picks them and is sent the task, the agent's last message and the file's symbol names. Models are written as provider/model; false turns one off. Off unless `enabled` is true, which `read_sections` needs too. With an OpenCode Go plan the models default to opencode-go/gemini-decision-2 and opencode-go/qwen3-embedding-8b. Search falls back to local keyword ranking whenever a model does not answer.",
  }),
  banyancode_tool_search_defer: Schema.optional(Schema.Boolean),
  banyancode_lsp: Schema.optional(LSP).annotate({
    description:
      "Enable or configure BanyanCode's LSP servers, which report errors in edited files. Omit to use only built-in servers already installed (on PATH or in the project), set to false to disable, true to enable built-ins and let them download missing servers, or an object to do that with overrides.",
  }),
  banyancode_lsp_idle_timeout_ms: Schema.optional(Schema.Number).annotate({
    description:
      "Idle timeout in ms after which an unused LSP client is shut down. Restart is transparent on next use. 0 disables idle shutdown.",
  }),
  commands: Schema.optional(Commands).annotate({
    description:
      "Override the shell command each verifier tool runs. Each entry replaces the default (`bunx tsc --noEmit`, `bun test`, `bun run lint`, `bun build`); omit to keep the default.",
  }),
  guard: Schema.optional(Guard).annotate({
    description:
      "Experimental guard mode: when a top-level session goes idle with changes, a separate verifier session checks the exact candidate revision in a clean worktree, runs the mandatory checks, judges each claim, and returns the work for correction when a mandatory criterion fails or when the candidate modified or deleted a protected test. Off unless `enabled` is true.",
  }),
  banyancode_subagents: Schema.optional(Schema.Array(SubagentDefinition)),
  agent: Schema.optional(Schema.Record(AgentName, AgentConfig)),
  banyancode_mcp_server: Schema.optional(McpServer).annotate({
    description:
      "Defaults for `banyancode mcp serve` task delegation (default agent/model, permission policy, concurrency and token caps, tool group allowlist).",
  }),
} satisfies Schema.Struct.Fields

export const Info = Schema.Struct(infoFields).annotate({ identifier: "BanyanConfig" })
export type Info = typeof Info.Type

export const InfoKeys: ReadonlySet<string> = new Set(Object.keys(infoFields))
