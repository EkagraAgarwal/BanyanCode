import type { Tool } from "@opencode/schema/tool"
import { Effect } from "effect"
import type { SessionPort } from "./session-port.js"

/**
 * Subagent return budget (research R1).
 *
 * Anthropic's multi-agent guidance treats a subagent as a context compressor:
 * its exploration stays in the child window and only a condensed answer comes
 * back. BanyanCode has no such seam — the child's whole final text lands in the
 * parent's context — so the parent's result path applies the cap here and parks
 * the full text in shared memory, where the lead can read it on demand with
 * `shared_memory(op="read", key=...)`.
 *
 * Guidance in the prompts asks for a short answer; this module is the part that
 * holds even when the child ignores it.
 */

/** A result longer than this is stored and truncated. */
export const RESULT_BUDGET_CHARS = 2_000

/** Kept prefix, leaving room for the marker inside `RESULT_BUDGET_CHARS`. */
export const RESULT_KEEP_CHARS = 1_800

/** Shared-memory key the full child text is stored under. */
export const resultKey = (childSessionID: string) => `subagent:${childSessionID}:result`

/** Same key format as `mesh/shared-memory.ts`, so `shared_memory(op="read")` finds the note. */
const noteKey = (projectID: string, owner: string, id: string) =>
  `banyancode:shared-memory:${projectID}:session:${owner}:${id}`

export const truncationMarker = (key: string) => `… (truncated; full result in shared_memory key ${key})`

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)

export interface ResultBudgetDeps {
  /** The plugin KV store the `shared_memory` tool reads and writes. */
  readonly storage: {
    readonly get: (key: string) => Effect.Effect<unknown>
    readonly set: (key: string, value: never) => Effect.Effect<void>
  }
  readonly projectID: string
  /** Used to land the note on the root (lead) session, where the lead reads it. */
  readonly sessions: Pick<SessionPort, "get">
}

/**
 * Returns the result the parent sees. Over-budget text is written to shared
 * memory under `resultKey(childSessionID)` and replaced with its first
 * `RESULT_KEEP_CHARS` characters plus a marker naming the key. Short answers,
 * schema-bounded structured results, non-text content and any storage failure
 * pass through unchanged.
 */
export const applyResultBudget = (
  input: {
    readonly childSessionID: string
    readonly result: Tool.Result
  } & ResultBudgetDeps,
): Effect.Effect<Tool.Result> =>
  Effect.gen(function* () {
    const content = input.result.content
    if (typeof content !== "string" || content.length <= RESULT_BUDGET_CHARS) return input.result
    // A JSON-schema result is already bounded by its schema.
    if (isRecord(input.result.output) && input.result.output.structured !== undefined) return input.result
    const key = resultKey(input.childSessionID)
    const owner = yield* rootOf(input.sessions, input.childSessionID)
    const stored = noteKey(input.projectID, owner, key)
    const current = yield* input.storage.get(stored)
    const version = isRecord(current) && typeof current.version === "number" ? current.version + 1 : 1
    yield* input.storage.set(stored, {
      id: key,
      key,
      value: content,
      tags: ["subagent-result"],
      version,
      updatedAt: Date.now(),
    } as never)
    return { ...input.result, content: `${content.slice(0, RESULT_KEEP_CHARS)}${truncationMarker(key)}` }
  }).pipe(Effect.catchCause(() => Effect.succeed(input.result)))

/** Walks to the session whose shared-memory namespace the lead reads. */
const rootOf = (sessions: Pick<SessionPort, "get">, sessionID: string) =>
  Effect.gen(function* () {
    let current = sessionID
    const seen = new Set<string>()
    while (!seen.has(current)) {
      seen.add(current)
      const session = yield* sessions.get(current)
      if (session?.parentID === undefined) return current
      current = session.parentID
    }
    return current
  })
