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
const DEFAULT_BATCH = 8
const DEFAULT_TRIGGER_CHARS = 60_000
/** Local models prefill slowly and their window fills with fewer steps. */
const LEAN_KEEP = 4
const LEAN_TRIGGER_CHARS = 12_000
/** A short result costs less to keep than the stub that would replace it. */
const MIN_RESULT_CHARS = 1_000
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
  readonly batch: number
  readonly triggerChars: number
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
    batch: Math.max(1, configured?.batch ?? DEFAULT_BATCH),
    triggerChars: Math.max(0, configured?.trigger_chars ?? (lean ? LEAN_TRIGGER_CHARS : DEFAULT_TRIGGER_CHARS)),
    exclude: new Set(configured?.exclude ?? DEFAULT_EXCLUDE),
  }
}

/**
 * Replaces stale tool results in the request draft and returns how many were
 * cleared. Exported so the policy is testable without a plugin host.
 *
 * Number the tool results in order and clear `1..K`, where
 *
 *   K = floor((total - keep) / batch) * batch   once the request holds more
 *   than `triggerChars` tool-result characters, otherwise 0.
 *
 * Both inputs to K only grow inside one stored transcript: `total` because the
 * session appends results, and the trigger because it counts the characters of
 * the request as received — this hook never sees its own earlier clearing, so
 * the trigger cannot fall back once it fires. K therefore never shrinks: a
 * cleared result stays cleared and is replaced by identical bytes on every
 * later step, and the boundary moves once per `batch` new results instead of on
 * every step, which is what keeps the provider's cached prefix intact.
 *
 * A manual compaction rewrites the transcript, so the count restarts against
 * the new history. That history has no cache entry yet, so nothing is lost.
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

  const totalChars = results.reduce((sum, entry) => sum + resultChars(entry.value), 0)
  if (totalChars <= settings.triggerChars) return 0

  const count = Math.floor(Math.max(0, results.length - settings.keep) / settings.batch) * settings.batch
  const replaced = new Map<number, Map<number, ToolResultPart>>()
  let cleared = 0
  for (const entry of results.slice(0, count)) {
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
    return part.result.value.reduce((sum, item) => sum + (item.type === "text" ? item.text.length : item.uri.length), 0)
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
