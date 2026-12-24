export * as SessionRunnerRepeat from "./repeat.js"

import type { ToolCall } from "@opencode/ai/effect"
import type { SessionError } from "@opencode/schema/session-error"
import type { Tool } from "../../tool.js"
import type { SessionMessage } from "../message.js"

/**
 * The call count at which an unchanged repeat gets a note. The banyancode gateway tells models to
 * repeat a swapped read, grep or glob once for the raw text, so two identical calls are expected;
 * a third identical call with an identical result cannot tell the model anything new.
 */
export const THRESHOLD = 3

// Matches the note `note` appends, so a stored result compares equal to the same result without it.
const NOTE = /\n\n\[Repeated call: [^\n]*\]$/

/** The calls at the end of the history that share one call and one result. */
export interface Streak {
  readonly call: string
  readonly result: string
  readonly count: number
}

/**
 * Derived from the durable history each Step reloads, so it survives restarts. Any message that is
 * not an assistant Step (user input, a synthetic nudge, a compaction summary) ends the streak.
 */
export const streak = (messages: ReadonlyArray<SessionMessage.Info>): Streak | undefined => {
  const tools = messages
    .slice(messages.findLastIndex((message) => message.type !== "assistant") + 1)
    .flatMap((message) =>
      message.type === "assistant"
        ? message.content.filter((item): item is SessionMessage.AssistantTool => item.type === "tool")
        : [],
    )
  const last = tools.at(-1)
  if (last === undefined) return undefined
  const result = storedResult(last)
  if (result === undefined) return undefined
  const call = callKey(last.name, last.state.input)
  // Walks back from the end and stops at the first different call, so only the streak is serialized.
  const breaks = tools.findLastIndex(
    (tool) => callKey(tool.name, tool.state.input) !== call || storedResult(tool) !== result,
  )
  return { call, result, count: tools.length - 1 - breaks }
}

/** Appends the note to a result that repeats the streak often enough. The call itself always runs. */
export const completed = (
  streak: Streak | undefined,
  call: ToolCall,
  result: Tool.NormalizedResult,
): Tool.NormalizedResult => {
  const count = repeats(streak, call, contentKey(result.content))
  const last = result.content.at(-1)
  // A result that ends in a file (a screenshot) has no text to carry the note.
  if (count < THRESHOLD || last?.type !== "text") return result
  return { ...result, content: [...result.content.slice(0, -1), { type: "text", text: last.text + note(count) }] }
}

/** Like `completed`, for a call that failed with the same error each time. */
export const failed = (streak: Streak | undefined, call: ToolCall, error: SessionError.Error): SessionError.Error => {
  const count = repeats(streak, call, errorKey(error))
  if (count < THRESHOLD) return error
  return { ...error, message: error.message + note(count) }
}

const note = (count: number) =>
  `\n\n[Repeated call: you have made this exact call ${count} times in a row and got the same result each time. Repeating it will not tell you anything new. Change the input, use a different tool, or continue with what you already have.]`

const repeats = (streak: Streak | undefined, call: ToolCall, result: string) =>
  streak !== undefined && streak.call === callKey(call.name, call.input) && streak.result === result
    ? streak.count + 1
    : 1

const storedResult = (tool: SessionMessage.AssistantTool) => {
  if (tool.state.status === "completed") return contentKey(tool.state.content)
  if (tool.state.status === "error") return errorKey(tool.state.error)
}

const contentKey = (content: ReadonlyArray<Tool.Content>) =>
  `ok:${JSON.stringify(content.map((item) => (item.type === "text" ? item.text.replace(NOTE, "") : item)))}`

const errorKey = (error: SessionError.Error) => `error:${error.type}:${error.message.replace(NOTE, "")}`

/** Sorted-key JSON, so the same input with its keys in another order is the same call. */
const callKey = (name: string, input: unknown) => `${name}\u0000${stable(input)}`

const stable = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`
  if (typeof value === "object" && value !== null)
    return `{${Object.entries(value)
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([key, item]) => `${JSON.stringify(key)}:${stable(item)}`)
      .join(",")}}`
  return JSON.stringify(value) ?? "null"
}
