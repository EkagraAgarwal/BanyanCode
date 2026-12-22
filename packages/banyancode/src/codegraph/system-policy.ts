import type { SessionContext } from "@opencode/plugin/effect/session"
import { Effect } from "effect"
import { profileOf } from "../agents/apply.js"
import { applyLeanContext } from "../agents/lean.js"
import type { Loaded } from "../config/index.js"
import type { ReadinessResult } from "./codegraph-readiness.js"

/**
 * Codegraph system-prompt policy: when the graph is the better tool, when it is
 * not, and what it cannot see. Tool descriptions and schemas are already in the
 * request, so they are not repeated here.
 *
 * `renderPolicy` renders the policy plus the live graph readout as one block.
 * `policySystemParts` omits that readout when
 * `banyancode_prompt_cache_stable_prefix` is enabled.
 */
export const POLICY_TEXT = [
  "## Code graph",
  "",
  "This workspace has an index of definitions, callers, tests and routes that is updated as files change. One call can answer a structural question that would otherwise take several searches and reads:",
  "",
  "- which files deal with something, when you do not know its name: `code_find intent=search` with a plain description, instead of a grep of guessed words",
  "- what relates to a topic: `repo op=query`",
  "- how a symbol fits in: `repo op=explain`; call chain: `repo op=trace`; its tests: `repo op=tests`",
  "- who uses it: `code_find intent=callers`",
  "- what a change to something shared would affect: `change_check op=preflight`",
  "- the shape of a large file: `repo op=outline`; exact source of named symbols: `repo op=excerpt`",
  "",
  "For exact text, strings and config keys use `grep`; for file names use `glob`; when you know the file, `read` it. Pick whichever answers the question directly.",
  "",
  "The graph sees static imports and calls. Dynamic lookups, string keys and framework wiring can be missing, so an empty result does not prove that nothing uses a symbol. Before you delete or change one, `grep` its name as well.",
  "",
  "`read`, `grep` and `glob` may answer from the graph: an outline for a whole-file read of a large file, definitions and usages for an identifier search. Repeat the identical call to get the raw text.",
].join("\n")

export type GraphState = { readonly state: "ready" | "building" | "missing"; readonly symbols?: number }

/** One "Graph state:" line so the model can tell ready from absent. */
export const graphLineFor = (graph: GraphState): string => {
  if (graph.state === "ready") {
    const symbols = graph.symbols === undefined ? "N/A" : graph.symbols.toLocaleString()
    return `Graph state: ready (${symbols} symbols) — use code_find/repo now.`
  }
  if (graph.state === "building") {
    return "Graph state: building in background — first graph call will wait for the build."
  }
  return "Graph state: missing — the first graph call will build it."
}

export interface PolicyInput {
  readonly graph?: GraphState
}

/** The block split at its volatility boundary. */
export interface PolicyParts {
  /** Static policy: identical bytes on every turn. */
  readonly stable: string
  /** Live graph readout, which flips as the graph builds. */
  readonly dynamic?: string
}

export const renderPolicyParts = (input?: PolicyInput): PolicyParts =>
  input?.graph === undefined ? { stable: POLICY_TEXT } : { stable: POLICY_TEXT, dynamic: graphLineFor(input.graph) }

/** The whole block: policy plus graph line. */
export const renderPolicy = (input?: PolicyInput): string => {
  const parts = renderPolicyParts(input)
  return parts.dynamic === undefined ? parts.stable : `${parts.stable}\n\n${parts.dynamic}`
}

export interface PolicySystemPart {
  readonly type: "text"
  readonly text: string
  readonly metadata?: Record<string, unknown>
}

/**
 * `banyancode_prompt_cache_stable_prefix` (default true):
 * keep live graph state out of system instructions. Even a trailing system
 * part precedes the conversation, so changing it invalidates cached history.
 * Live state remains available through the codegraph tool. With the setting
 * off the block keeps the legacy live readout.
 */
export const policySystemParts = (
  input: PolicyInput & { readonly stablePrefix: boolean },
): ReadonlyArray<PolicySystemPart> => {
  const parts = renderPolicyParts(input)
  if (!input.stablePrefix || parts.dynamic === undefined)
    return [{ type: "text", text: parts.dynamic === undefined ? parts.stable : `${parts.stable}\n\n${parts.dynamic}` }]
  return [
    {
      type: "text",
      text: `${parts.stable}\n\nA graph call waits for a background build if one is running. \`codegraph op=status\` shows its live state.`,
      metadata: { banyancode: { source: "codegraph" } },
    },
  ]
}

export interface PolicyDeps {
  readonly readiness: { readonly status: () => Effect.Effect<ReadinessResult> }
  readonly config: { readonly get: () => Effect.Effect<Loaded> }
}

/**
 * The `context` hook body. Exported so the lean/default split is testable
 * without a storage-backed readiness service.
 *
 * Lean agents get the shared worker policy once (the orchestration hook calls
 * the same helper) and slimmed tools. Every other agent gets the policy with the
 * stable-prefix split.
 */
export const appendPolicy = (event: SessionContext, deps: PolicyDeps): Effect.Effect<void> =>
  Effect.gen(function* () {
    const loaded = yield* deps.config.get()
    if (profileOf(loaded.config, event.agent) === "lean") {
      applyLeanContext(event)
      return
    }
    const ready = yield* deps.readiness.status()
    const graph =
      ready.reason === "ready" || ready.reason === "stale"
        ? ({ state: "ready", ...(ready.totalFiles !== undefined ? { symbols: ready.totalFiles } : {}) } as const)
        : ready.reason === "building"
          ? ({ state: "building" } as const)
          : ({ state: "missing" } as const)
    // Stable-prefix mode leaves live graph readouts in tools, so rebuilds
    // cannot invalidate the conversation's cached system prefix.
    event.system.push(
      ...policySystemParts({
        graph,
        stablePrefix: loaded.config.banyancode_prompt_cache_stable_prefix ?? true,
      }),
    )
  }).pipe(Effect.catchCause(() => Effect.void))
