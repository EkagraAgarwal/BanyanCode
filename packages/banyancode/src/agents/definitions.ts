import type { Agent } from "@opencode/schema/agent"
import type { Permission } from "@opencode/schema/permission"
import { DEFAULT_MAX_SUBAGENTS, MAX_SUBAGENTS_LIMIT } from "../config/index.js"
import type { AgentProfile } from "./lean.js"
import PROMPT_CODER from "./prompt/coder.txt"
import PROMPT_EXPLORE from "./prompt/explore.txt"
import PROMPT_ORCHESTRATOR from "./prompt/orchestrator.txt"
import PROMPT_RESEARCHER from "./prompt/researcher.txt"
import PROMPT_REVIEWER from "./prompt/reviewer.txt"
import PROMPT_SCOUT from "./prompt/scout.txt"
import PROMPT_VERIFIER from "./prompt/verifier.txt"

/**
 * BanyanCode agent definitions, ported from v1
 * (`packages/opencode/src/agent/agent.ts`).
 *
 * v1 permission strings are translated to v2 rules (`{ action, resource,
 * effect }`, last match wins — `Permission.evaluate` uses `findLast`). The
 * "agents with `*: deny` need explicit allow rows AFTER the deny" lesson is
 * encoded here by emitting the deny first and every allow after it.
 *
 * Tool renames v1 → v2 used throughout:
 *   bash → shell, task → subagent, apply_patch → patch (shares the `edit`
 *   action), list → glob, websearch_free → websearch (provider-based; the
 *   DuckDuckGo provider is registered by `src/websearch`).
 *
 * BanyanCode's own tools are matched by the `banyan_*` wildcard so tools added
 * by the codegraph/intel/verify/mesh workstreams are usable without another
 * agent release. v1 tool names are kept as well: those workstreams may port
 * them under their historical ids.
 */

export type AgentMode = "primary" | "subagent" | "all"

export interface AgentSpec {
  readonly id: string
  readonly description: string
  readonly mode: AgentMode
  readonly hidden?: boolean
  readonly system?: string
  readonly steps?: number
  readonly result?: Agent.ResultSchema
  readonly color?: string
  /** Prompt/tool profile; "lean" is rendered by `agents/lean.ts`. */
  readonly profile?: AgentProfile
  readonly permissions: Permission.Ruleset
}

const allow = (action: string, resource = "*"): Permission.Rule => ({ action, resource, effect: "allow" })
const deny = (action: string, resource = "*"): Permission.Rule => ({ action, resource, effect: "deny" })
const ask = (action: string, resource = "*"): Permission.Rule => ({ action, resource, effect: "ask" })

/**
 * v2 asks before reading `.env` files. BanyanCode keeps that stricter default
 * (v1 allowed them) and re-appends these rows after any broad `read` allow so
 * the ask survives last-match resolution.
 */
const ENV_READ_POLICY: Permission.Ruleset = [
  ask("read", "*.env"),
  ask("read", "*.env.*"),
  allow("read", "*.env.example"),
]

/**
 * BanyanCode tool actions. `banyan_*` is the wildcard over the plugin's tool
 * namespace; the rest are the v1 ids the ported workstreams may keep.
 */
const BANYAN_TOOLS: readonly string[] = [
  "banyan_*",
  "code_find",
  "repo",
  "change_check",
  "safe_rename",
  "codegraph",
  "banyan_typecheck",
  "banyan_test",
  "banyan_lint",
  "banyan_compile",
  "banyan_tool_search",
  "debug",
  "system_status",
  "systeminfo",
  // Starts a headless browser on the page an agent built (`src/look`).
  "look",
  // Presence, claims and notes shared with other agents in this repo (`src/board`).
  "board",
]

/** One plan and one to-do list per session (`src/plan`). Only the session that owns them may write. */
const PLAN_TOOLS: readonly string[] = ["plan_write", "plan_edit", "plan_read", "todowrite"]

/** Mesh tools (workstream 3f). Allowed explicitly so a `*: deny` base does not lock them out. */
const MESH_TOOLS: readonly string[] = ["mesh_status", "mesh_control", "mesh_subscribe", "subagent_message", "shared_memory"]

/**
 * Tool definitions a read-only recon agent needs. Their `*: deny` base keeps
 * Code Mode off, so every allowed tool is sent inline — keep this list small.
 */
const RECON_TOOLS: readonly string[] = ["read", "grep", "glob", "code_find", "repo", "codegraph"]

/** BanyanCode tools that write files, run project commands or a browser, or steer other agents. A read-only agent gets none. */
const ACTING_TOOLS: readonly string[] = [
  "safe_rename",
  "banyan_typecheck",
  "banyan_test",
  "banyan_lint",
  "banyan_compile",
  "debug",
  "look",
  "mesh_status",
  "mesh_control",
  "mesh_subscribe",
  "subagent_message",
]

const allows = (actions: readonly string[]): Permission.Rule[] => actions.map((action) => allow(action))

const denies = (actions: readonly string[]): Permission.Rule[] => actions.map((action) => deny(action))

const readOnly = (actions: readonly string[], extra: readonly Permission.Rule[] = []): Permission.Ruleset => [
  deny("*"),
  ...allows(actions),
  ...extra,
  ...ENV_READ_POLICY,
]

const render = (template: string, vars: Readonly<Record<string, string>>) =>
  template.replace(/\{\{(\w+)\}\}/g, (_match, key: string) => vars[key] ?? `{{${key}}}`)

export const DEFAULT_MAX_SUBAGENTS_CAP = DEFAULT_MAX_SUBAGENTS
export const MAX_SUBAGENTS_CAP = MAX_SUBAGENTS_LIMIT

/** Clamp `banyancode_max_subagents` the same way `summarize` does. */
export const clampSubagents = (value: number | undefined): number => {
  const raw = Number.isFinite(value) ? Math.trunc(value as number) : DEFAULT_MAX_SUBAGENTS_CAP
  return Math.min(MAX_SUBAGENTS_CAP, Math.max(1, raw))
}

const PROMPT_WORKER_LOCAL = [
  "You are a lean worker for slow local models. Act only on the packet in your prompt: its paths, line ranges and excerpts are the whole task.",
  "",
  "- Prefer the excerpts you were given over reading anything.",
  "- Read with offset and limit ranges, never a whole file.",
  "- Do not search unless the packet says to.",
  "- Make the smallest edit that meets the goal.",
  "- Run the packet's check command if it names one.",
  "",
  "Finish with a short result: status, files changed, a one-paragraph summary, and the last lines of the check output.",
].join("\n")

/**
 * Slow-local-model worker (Phase 2.1). No model: the config or the caller
 * picks one. `deny("*")` first, then the five allows: v2 resolves permissions
 * with `findLast`, so the allows win and no other tool schema goes inline.
 */
const WORKER_LOCAL: AgentSpec = {
  id: "worker-local",
  description:
    "Lean worker for slow local models: does one small, fully specified edit or check from a packet of exact paths, line ranges and excerpts.",
  mode: "subagent",
  system: PROMPT_WORKER_LOCAL,
  steps: 12,
  profile: "lean",
  permissions: [deny("*"), allow("read"), allow("edit"), allow("shell"), allow("grep"), allow("code_find")],
}

/** Built-in profile per agent. `agent.<id>.profile` in config wins over this. */
export const builtinProfiles: ReadonlyMap<string, AgentProfile> = new Map(
  [WORKER_LOCAL].flatMap((spec) => (spec.profile === undefined ? [] : [[spec.id, spec.profile] as const])),
)

/**
 * The BanyanCode agent set. Existing v2 agents (`build`, `plan`, `explore`,
 * `compaction`, `title`, `summary`) are updated in place; the rest are created
 * from `Agent.Info.default`.
 */
export const definitions = (maxSubagents: number): readonly AgentSpec[] => {
  const vars = { maxSubagents: String(maxSubagents) }
  return [
    {
      id: "build",
      description: "The default agent. Executes tools based on configured permissions.",
      mode: "primary",
      // v1 parity: no custom prompt; the provider prompt applies.
      permissions: [
        allow("question"),
        // v1 `goal` tool (v2 default permissions would otherwise ask).
        allow("goal"),
        deny("subagent"),
        allow("subagent", "explore"),
        allow("subagent", "scout"),
        allow("subagent", "coder"),
        allow("subagent", "researcher"),
        allow("subagent", "worker-local"),
        // Phase 2.5: pack excerpts and hand small edits to the local worker.
        allow("delegate_local"),
        ...allows(PLAN_TOOLS),
        ...allows(BANYAN_TOOLS),
        ...allows(MESH_TOOLS),
      ],
    },
    {
      id: "plan",
      description: "Read-only agent for exploring the codebase and planning work before implementation.",
      mode: "primary",
      permissions: [
        allow("question"),
        deny("subagent"),
        allow("subagent", "scout"),
        allow("subagent", "explore"),
        allow("subagent", "researcher"),
        // Core's plan transform runs first and denies `edit`; these allows land
        // after it, so plan files stay writable (v1 allowed both project dirs).
        allow("edit", ".banyancode/plans/*"),
        allow("edit", ".opencode/plans/*"),
        ...allows(["plan_write", "plan_edit", "plan_read"]),
        deny("todowrite"),
        // Plan is read-only, so it gets the graph readers but not the tools that
        // write files or run project scripts. A shell command can write anything.
        ...allows(["code_find", "repo", "change_check", "banyan_tool_search", "system_status", "systeminfo"]),
        deny("safe_rename"),
        // Runs project code.
        deny("debug"),
        // `look` runs page scripts, which can call a local dev server.
        deny("look"),
        // Delegation spawns an editing worker, which would bypass plan's read-only rule.
        deny("delegate_local"),
        { action: "codegraph", resource: "*", effect: "ask" },
        { action: "shell", resource: "*", effect: "ask" },
      ],
    },
    {
      id: "explore",
      description:
        'Fast agent specialized for exploring codebases. Use this when you need to quickly find files by patterns (eg. "src/components/**/*.tsx"), search code for keywords (eg. "API endpoints"), or answer questions about the codebase (eg. "how do API endpoints work?"). When calling this agent, specify the desired thoroughness level: "quick" for basic searches, "medium" for moderate exploration, or "very thorough" for comprehensive analysis across multiple locations and naming conventions.',
      mode: "subagent",
      system: render(PROMPT_EXPLORE, vars),
      steps: 30,
      // Web fetch is the only extra tool: recon reads local files and the graph.
      permissions: readOnly([...RECON_TOOLS, "webfetch", "external_directory"]),
    },
    {
      id: "coder",
      description:
        "Implements one well-specified change from start to finish: edits code, runs the project's checks, and reports what changed. Give it the goal, the files, the constraints and the check command.",
      mode: "subagent",
      system: PROMPT_CODER,
      permissions: [
        // Subagents cannot nest by default, so a coder that is itself a child would only get a depth error.
        deny("subagent"),
        deny("delegate_local"),
        allow("question"),
        allow("todowrite"),
        allow("plan_read"),
        ...denies(["plan_write", "plan_edit"]),
        ...allows(BANYAN_TOOLS),
        // Results and follow-ups travel through the `subagent` tool; notes are the only mesh tool a worker needs.
        ...denies(["mesh_status", "mesh_control", "mesh_subscribe", "subagent_message"]),
        allow("shared_memory"),
      ],
    },
    WORKER_LOCAL,
    {
      id: "scout",
      description: "Fastest, cheapest lookup: one narrow question about the codebase, answered in a few steps. Read-only.",
      mode: "subagent",
      system: render(PROMPT_SCOUT, vars),
      steps: 8,
      permissions: readOnly([...RECON_TOOLS, "external_directory"], [deny("todowrite"), deny("subagent"), deny("edit")]),
    },
    {
      id: "reviewer",
      description:
        "Reviews code changes with a clean context. Read-only — does not edit, write, or execute. Returns pass / fail / blocked with reasoning.",
      mode: "subagent",
      system: PROMPT_REVIEWER,
      // Structured results are opt-in (agent.reviewer.result): forcing a structured_output step on every
      // review would fail models or flows that never call it. Mesh review accepts both shapes.
      steps: 40,
      permissions: readOnly([...RECON_TOOLS, "change_check", "webfetch"]),
    },
    {
      id: "verifier",
      description:
        "Guard verifier. Independently checks a submitted change in a clean checkout: runs tests and targeted probes, times performance claims, and returns per-claim verdicts as JSON. Does not edit tracked files.",
      mode: "subagent",
      // Runs unattended in its own Session, so everything it needs is allowed explicitly and nothing falls back to ask.
      system: PROMPT_VERIFIER,
      steps: 80,
      permissions: [
        deny("*"),
        ...allows(["read", "grep", "glob", "shell", "webfetch", ...BANYAN_TOOLS]),
        allow("edit", ".guard/**"),
        deny("guard_claims"),
        ...ENV_READ_POLICY,
      ],
    },
    {
      id: "researcher",
      description:
        "Answers questions from the web and external documentation, with sources. Read-only. Not for questions about this codebase.",
      mode: "subagent",
      system: render(PROMPT_RESEARCHER, vars),
      permissions: [
        deny("edit"),
        deny("shell"),
        deny("subagent"),
        deny("delegate_local"),
        ...denies(ACTING_TOOLS),
        ...denies(PLAN_TOOLS),
        ...allows(["read", "grep", "glob", "webfetch", "websearch", "code_find", "repo", "shared_memory"]),
        ...ENV_READ_POLICY,
      ],
    },
    {
      id: "orchestrator",
      description:
        "Decomposes complex tasks, fans out to parallel subagents, coordinates via shared memory and peer messages.",
      mode: "primary",
      system: render(PROMPT_ORCHESTRATOR, vars),
      permissions: [
        deny("subagent"),
        allow("subagent", "researcher"),
        allow("subagent", "coder"),
        allow("subagent", "explore"),
        allow("subagent", "scout"),
        allow("subagent", "reviewer"),
        allow("subagent", "worker-local"),
        allow("delegate_local"),
        ...allows(PLAN_TOOLS),
        allow("question"),
        allow("goal"),
        ...allows(BANYAN_TOOLS),
        ...allows(MESH_TOOLS),
      ],
    },
    {
      id: "compaction",
      description: "Compacts the conversation into an anchored summary.",
      mode: "primary",
      hidden: true,
      permissions: [deny("*"), allow("codegraph_staleness"), allow("mesh_status")],
    },
    {
      id: "title",
      description: "Names conversations.",
      mode: "primary",
      hidden: true,
      permissions: [deny("*"), allow("codegraph_staleness"), allow("mesh_status")],
    },
    {
      id: "summary",
      description: "Summarizes what was done in a conversation.",
      mode: "primary",
      hidden: true,
      permissions: [deny("*"), allow("codegraph_staleness"), allow("mesh_status")],
    },
  ]
}
