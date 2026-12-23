import type { Context } from "@opencode/plugin/effect/plugin"
import type { SessionContext } from "@opencode/plugin/effect/session"
import { Effect, type Scope } from "effect"
import { profileOf } from "../agents/apply.js"
import type { Loaded } from "../config/index.js"

/**
 * Observation masking: clear stale tool results before the model request.
 *
 * Research: SWE-agent keeps the last five observations collapsed to one line
 * (18.0 vs 15.0 on SWE-bench Lite), JetBrains matched summarization with
 * masking at about half the cost, and Anthropic's context editing clears old
 * tool results past a trigger. BanyanCode otherwise only summarizes at a
 * threshold (`core/session/compaction.ts`), which is far more expensive and
 * loses detail this keeps recoverable by re-running the tool.
 *
 * This runs on the `context` hook, which hands the plugin the request draft for
 * one model call. Stored history is never touched, so a cleared result is still
 * in the transcript and re-running the tool (or a ranged read) restores it.
 */

type SessionMessage = SessionContext["messages"][number]
type ContentPart = SessionMessage["content"][number]
type ToolCallPart = Extract<ContentPart, { type: "tool-call" }>
type ToolResultPart = Extract<ContentPart, { type: "tool-result" }>

const DEFAULT_KEEP = 8
const DEFAULT_KEEP_CHARS = 60_000
const DEFAULT_TRIGGER_CHARS = 240_000
const DEFAULT_CLEAR_AT_LEAST_CHARS = 120_000
/** Local models prefill slowly and their window fills with fewer steps. */
const LEAN_KEEP = 4
const LEAN_KEEP_CHARS = 0
const LEAN_TRIGGER_CHARS = 12_000
const LEAN_CLEAR_AT_LEAST_CHARS = 6_000
/** A short result costs less to keep than the stub that would replace it. */
const MIN_RESULT_CHARS = 1_000
/** Approximate stub length used when sizing a cleared result in the fold. */
const STUB_CHARS = 200
/**
 * A model pays for an image by its pixels (about 1,500 tokens), not by the
 * length of its base64, which would count one screenshot as a full window.
 */
const IMAGE_CHARS = 6_000
/** Tools whose results are already short, already parsed, or must stay intact. */
const DEFAULT_EXCLUDE = ["subagent", "delegate_local", "shared_memory", "question"] as const
/** Input keys that name the thing a tool looked at, in priority order. */
const SUMMARY_KEYS = [
  "path",
  "filePath",
  "file",
  "file_path",
  "pattern",
  "query",
  "target",
  "symbol",
  "command",
  "url",
  "name",
] as const
const SUMMARY_LIMIT = 80

export interface Settings {
  readonly enabled: boolean
  readonly keep: number
  readonly keepChars: number
  readonly triggerChars: number
  readonly clearAtLeastChars: number
  readonly exclude: ReadonlySet<string>
}

/**
 * `banyancode_tool_result_clear` merged over the profile defaults. Read from
 * the loaded config on every request, like the other BanyanCode `context`
 * hooks, so a config change needs no agent reload.
 */
export const settingsOf = (config: Loaded["config"], agentID: string): Settings => {
  const configured = config.banyancode_tool_result_clear
  const lean = profileOf(config, agentID) === "lean"
  const hasTrigger = configured?.trigger_chars !== undefined
  const triggerChars = Math.max(0, configured?.trigger_chars ?? (lean ? LEAN_TRIGGER_CHARS : DEFAULT_TRIGGER_CHARS))
  const keepChars = Math.max(
    0,
    configured?.keep_chars ??
      (hasTrigger
        ? Math.min(Math.floor(triggerChars / 4), DEFAULT_KEEP_CHARS)
        : lean
          ? LEAN_KEEP_CHARS
          : DEFAULT_KEEP_CHARS),
  )
  const clearAtLeastChars = Math.max(
    0,
    configured?.clear_at_least_chars ??
      (hasTrigger
        ? Math.min(Math.floor(triggerChars / 2), DEFAULT_CLEAR_AT_LEAST_CHARS)
        : lean
          ? LEAN_CLEAR_AT_LEAST_CHARS
          : DEFAULT_CLEAR_AT_LEAST_CHARS),
  )
  return {
    // Off by default for lean agents. They run on local llama.cpp servers, and
    // for hybrid (recurrent) models the server can only resume from the end of
    // the previous prompt or a checkpoint (default spacing 8,192 tokens), so
    // rewriting an earlier tool result forces a full re-read of a short worker
    // session. Measured live: one clearing step re-read 3,813 tokens (188 s)
    // to save a few hundred. Cloud providers keep partial-prefix caching, so
    // the default stays on for everyone else. Explicit config still wins.
    enabled: configured?.enabled ?? !lean,
    keep: Math.max(0, configured?.keep ?? (lean ? LEAN_KEEP : DEFAULT_KEEP)),
    keepChars,
    triggerChars,
    clearAtLeastChars,
    exclude: new Set(configured?.exclude ?? DEFAULT_EXCLUDE),
  }
}

/**
 * Replaces stale tool results in the request draft and returns how many were
 * cleared. Exported so the policy is testable without a plugin host.
 *
 * The boundary K is a pure fold over the ordered tool results: clear `0..K`.
 * Start with K = 0 and walk the results in order. After adding each result,
 * count `live` characters (a clearable result before K counts as a 200-char
 * stub, everything else at full size). Once `live` exceeds `triggerChars`, take
 * the largest candidate boundary k whose tail keeps at least `keep` results
 * and `keepChars` characters. Advance K to k only when clearing the clearable
 * results between the old K and k frees at least `clearAtLeastChars`; otherwise
 * leave K unchanged.
 *
 * Clearing earlier results rewrites the request prefix, so the provider loses
 * its cached prefix from that point. Gating the boundary on freed bytes makes
 * boundary moves rare and large instead of frequent and small, which cuts the
 * number of cache breaks on real sessions.
 *
 * Each prefix of the transcript yields the same K, so K never shrinks as the
 * session grows: a cleared result stays cleared with identical bytes on every
 * later step. A manual compaction rewrites the transcript, so K restarts
 * against the new history. That history has no cache entry yet, so nothing is
 * lost.
 */
export const clearToolResults = (messages: Array<SessionMessage>, settings: Settings): number => {
  if (!settings.enabled) return 0

  // Tool calls precede their results in message order, so one pass over the
  // calls is enough to name the argument a cleared result belonged to.
  const calls = new Map<string, ToolCallPart>()
  for (const message of messages) {
    for (const part of message.content) {
      if (part.type === "tool-call") calls.set(part.id, part)
    }
  }

  const results: Array<{ message: number; part: number; value: ToolResultPart }> = []
  for (const [index, message] of messages.entries()) {
    for (const [part, content] of message.content.entries()) {
      if (content.type === "tool-result") results.push({ message: index, part, value: content })
    }
  }

  // Prefix sums keep the fold linear: `rawPrefix[i + 1]` is the full size of
  // results 0..i and `freedPrefix[i + 1]` is what clearing the clearable ones
  // among them would save.
  const rawPrefix = new Array<number>(results.length + 1).fill(0)
  const freedPrefix = new Array<number>(results.length + 1).fill(0)
  for (const [index, entry] of results.entries()) {
    const size = resultChars(entry.value)
    const freed = clearable(entry.value, settings) ? Math.max(0, size - STUB_CHARS) : 0
    rawPrefix[index + 1] = rawPrefix[index]! + size
    freedPrefix[index + 1] = freedPrefix[index]! + freed
  }

  let boundary = 0
  // Largest k seen so far with `rawPrefix[end] - rawPrefix[k] >= keepChars`, or
  // -1 when even k = 0 falls short. The target only grows, so this pointer only
  // moves forward and the whole fold stays linear.
  let charBoundary = -1
  for (let index = 0; index < results.length; index++) {
    const end = index + 1
    const live = rawPrefix[end]! - freedPrefix[boundary]!
    if (live <= settings.triggerChars) continue

    const countBoundary = end - settings.keep
    if (countBoundary < 0) continue
    const target = rawPrefix[end]! - settings.keepChars
    while (charBoundary + 1 <= end && rawPrefix[charBoundary + 1]! <= target) charBoundary += 1
    if (charBoundary < 0) continue

    const candidate = Math.min(countBoundary, charBoundary)
    const released = freedPrefix[candidate]! - freedPrefix[boundary]!
    if (released >= settings.clearAtLeastChars) boundary = candidate
  }

  const replaced = new Map<number, Map<number, ToolResultPart>>()
  let cleared = 0
  for (const entry of results.slice(0, boundary)) {
    if (!clearable(entry.value, settings)) continue
    const stub: ToolResultPart = {
      ...entry.value,
      result: { type: "text", value: placeholder(entry.value, calls.get(entry.value.id)?.input) },
      providerMetadata: undefined,
    }
    const parts = replaced.get(entry.message) ?? new Map<number, ToolResultPart>()
    parts.set(entry.part, stub)
    replaced.set(entry.message, parts)
    cleared += 1
  }

  for (const [index, parts] of replaced) {
    const message = messages[index]!
    messages[index] = { ...message, content: message.content.map((part, at) => parts.get(at) ?? part) }
  }
  return cleared
}

/**
 * The `context` hook body. Errors are contained here rather than failing a
 * model request, matching the other BanyanCode `context` hooks.
 */
export const register = (
  ctx: Context,
  deps: { readonly config: { readonly get: () => Effect.Effect<Loaded> } },
): Effect.Effect<void, never, Scope.Scope> =>
  ctx.session
    .hook("context", (event) =>
      Effect.gen(function* () {
        const loaded = yield* deps.config.get()
        clearToolResults(event.messages, settingsOf(loaded.config, event.agent))
      }).pipe(
        Effect.asVoid,
        Effect.catchCause(() => Effect.void),
      ),
    )
    .pipe(Effect.orDie)

/**
 * Never cleared: the last `keep` results (outside `1..K` by construction),
 * excluded tools, errors, results too short to be worth the stub, and
 * provider-executed results, whose replay the provider itself owns.
 */
const clearable = (part: ToolResultPart, settings: Settings): boolean =>
  part.providerExecuted !== true &&
  part.result.type !== "error" &&
  !settings.exclude.has(part.name) &&
  resultChars(part) >= MIN_RESULT_CHARS

const resultChars = (part: ToolResultPart): number => {
  if (part.result.type === "error") return 0
  if (part.result.type === "content") {
    return part.result.value.reduce((sum, item) => {
      if (item.type === "text") return sum + item.text.length
      return sum + (item.mime.startsWith("image/") ? IMAGE_CHARS : item.uri.length)
    }, 0)
  }
  return textChars(part.result.value)
}

const textChars = (value: unknown): number => {
  if (typeof value === "string") return value.length
  return JSON.stringify(value)?.length ?? 0
}

const placeholder = (part: ToolResultPart, input: unknown): string => {
  const summary = summarizeInput(input)
  return `[tool result cleared: ${part.name}${summary === "" ? "" : ` ${summary}`} — ${formatChars(resultChars(part))} chars. Re-run it, or use read offset/limit or repo op=excerpt, if you need it again.]`
}

const summarizeInput = (input: unknown): string => {
  if (typeof input === "string") return summarizeText(input)
  if (input === null || typeof input !== "object") return ""
  const record = input as Record<string, unknown>
  for (const key of SUMMARY_KEYS) {
    const value = record[key]
    if (typeof value === "string" && value.length > 0) return summarizeText(value)
  }
  const first = Object.values(record).find((value): value is string => typeof value === "string" && value.length > 0)
  return first === undefined ? "" : summarizeText(first)
}

const summarizeText = (value: string): string => value.replace(/\s+/g, " ").trim().slice(0, SUMMARY_LIMIT)

/** Deterministic thousands separators: `toLocaleString` varies by ICU build. */
const formatChars = (value: number): string => String(value).replace(/\B(?=(\d{3})+(?!\d))/g, ",")
