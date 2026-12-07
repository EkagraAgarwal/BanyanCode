import { describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { SessionContext } from "@opencode/plugin/effect/session"
import { Effect } from "effect"
import { clearToolResults, register, settingsOf } from "../../src/context/clear.js"
import type { Loaded } from "../../src/config/index.js"

type Messages = SessionContext["messages"]
type MessageInput = Record<string, unknown>

const loaded = (values: Record<string, unknown>): Loaded =>
  ({ config: values, sources: [], unknownKeys: [], errors: [] }) as unknown as Loaded

const settings = (values: Record<string, unknown> = {}, agent = "build") => settingsOf(loaded(values).config, agent)

const STEP_CHARS = 2_000

/** One assistant tool-call message followed by its tool-result message. */
const step = (
  index: number,
  options: { name?: string; chars?: number; input?: unknown; error?: boolean; small?: boolean } = {},
) => {
  const id = `call_${index}`
  const name = options.name ?? "read"
  const chars = options.small === true ? 500 : (options.chars ?? STEP_CHARS)
  const call = {
    role: "assistant",
    content: [{ type: "tool-call", id, name, input: options.input ?? { path: `src/file-${index}.ts` } }],
  }
  const result =
    options.error === true
      ? {
          role: "tool",
          content: [
            { type: "tool-result", id, name, result: { type: "error", value: { message: `failed ${index}` } } },
          ],
        }
      : {
          role: "tool",
          content: [{ type: "tool-result", id, name, result: { type: "text", value: `${index}:`.padEnd(chars, "x") } }],
        }
  return { call, result }
}

/** A stored transcript of `count` steps. Each step is two messages. */
const history = (count: number, options: (index: number) => Parameters<typeof step>[1] = () => ({})): Messages => {
  const messages: MessageInput[] = []
  for (let index = 0; index < count; index++) {
    const { call, result } = step(index, options(index))
    messages.push(call, result)
  }
  return messages as unknown as Messages
}

/** Sum of the tool-result characters a request would carry. */
const resultChars = (messages: Messages): number =>
  messages.reduce(
    (sum, message) =>
      sum +
      message.content.reduce((inner, part) => {
        if (part.type !== "tool-result" || part.result.type === "error") return inner
        if (part.result.type === "content") {
          return (
            inner +
            part.result.value.reduce((n, item) => n + (item.type === "text" ? item.text.length : item.uri.length), 0)
          )
        }
        return (
          inner +
          (typeof part.result.value === "string" ? part.result.value.length : JSON.stringify(part.result.value).length)
        )
      }, 0),
    0,
  )

const clearedStubs = (messages: Messages): string[] =>
  messages.flatMap((message) =>
    message.content.flatMap((part) =>
      part.type === "tool-result" &&
      typeof part.result.value === "string" &&
      part.result.value.startsWith("[tool result cleared:")
        ? [part.result.value]
        : [],
    ),
  )

const resultText = (messages: Messages, index: number): unknown => {
  const message = messages[index * 2 + 1]!
  const part = message.content[0]!
  return part.type === "tool-result" ? part.result.value : undefined
}

describe("tool-result clearing", () => {
  test("a 40-result fixture loses at least 30% of tool-result characters", () => {
    const messages = history(40)
    const before = resultChars(messages)
    const cleared = clearToolResults(messages, settings())
    const after = resultChars(messages)

    // keep 8, batch 8 → floor((40 - 8) / 8) * 8 = 32 results cleared.
    expect(cleared).toBe(32)
    expect((before - after) / before).toBeGreaterThanOrEqual(0.3)
  })

  test("the last keep results survive verbatim", () => {
    const messages = history(40)
    const originals = Array.from({ length: 40 }, (_, index) => resultText(messages, index))
    clearToolResults(messages, settings())

    for (let index = 32; index < 40; index++) expect(resultText(messages, index)).toBe(originals[index])
    for (let index = 0; index < 32; index++) expect(resultText(messages, index)).not.toBe(originals[index])
  })

  test("the stub names the tool, its argument and the re-read path", () => {
    const messages = history(40, (index) => ({ input: { path: `src/file-${index}.ts` } }))
    clearToolResults(messages, settings())

    expect(resultText(messages, 0)).toBe(
      "[tool result cleared: read src/file-0.ts — 2,000 chars. Re-run it, or use read offset/limit or repo op=excerpt, if you need it again.]",
    )
  })

  test("results cleared at step n stay cleared at step n+1 and the cached prefix is byte-identical", () => {
    const before = history(39)
    const after = history(40)
    // Both steps are past the trigger; step 40 is the next batch boundary.
    expect(clearToolResults(before, settings())).toBe(24)
    expect(clearToolResults(after, settings())).toBe(32)

    // 24 results × (call, result) messages precede the newly cleared batch.
    expect(JSON.stringify(after.slice(0, 48))).toBe(JSON.stringify(before.slice(0, 48)))
    // Nothing that was cleared is restored, and its bytes are unchanged.
    const stubs = clearedStubs(after)
    expect(stubs).toHaveLength(32)
    for (const stub of clearedStubs(before)) expect(stubs).toContain(stub)
    // The last keep survive verbatim at both steps.
    for (let index = 32; index < 39; index++) expect(resultText(after, index)).toBe(resultText(before, index))
  })

  test("excluded tools, errors and small results are never cleared", () => {
    const messages = history(40, (index) => {
      if (index === 1) return { name: "subagent" }
      if (index === 2) return { error: true }
      if (index === 3) return { small: true, chars: 500 }
      return {}
    })
    const originals = Array.from({ length: 40 }, (_, index) => resultText(messages, index))
    clearToolResults(messages, settings())

    expect(resultText(messages, 1)).toBe(originals[1])
    expect(resultText(messages, 2)).toBe(originals[2])
    expect(resultText(messages, 3)).toBe(originals[3])
    expect(resultText(messages, 0)).not.toBe(originals[0])
  })

  test("an exclude list from config replaces the default", () => {
    const messages = history(40, (index) => ({ name: index === 0 ? "read" : "grep" }))
    const original = resultText(messages, 0)
    clearToolResults(messages, settings({ banyancode_tool_result_clear: { exclude: ["read"] } }))

    expect(resultText(messages, 0)).toBe(original)
    expect(String(resultText(messages, 1))).toContain("[tool result cleared: grep")
  })

  test("below the trigger nothing changes", () => {
    const messages = history(20)
    const before = JSON.stringify(messages)
    expect(clearToolResults(messages, settings())).toBe(0)
    expect(JSON.stringify(messages)).toBe(before)
  })

  test("disabled means nothing changes", () => {
    const messages = history(40)
    const before = JSON.stringify(messages)
    expect(clearToolResults(messages, settings({ banyancode_tool_result_clear: { enabled: false } }))).toBe(0)
    expect(JSON.stringify(messages)).toBe(before)
  })

  test("measuring 40 steps: 4 boundary moves and a stable prefix each time", () => {
    let moves = 0
    let priorCleared = 0
    let priorPrefix: string[] = []
    for (let total = 1; total <= 40; total++) {
      const messages = history(total, () => ({ chars: 4_000 }))
      const cleared = clearToolResults(messages, settings())
      // Every message before the newly cleared batch keeps its exact bytes.
      const kept = Math.min(cleared, priorCleared) * 2
      expect(messages.slice(0, kept).map((message) => JSON.stringify(message))).toEqual(priorPrefix.slice(0, kept))
      if (cleared !== priorCleared) moves += 1
      priorCleared = cleared
      priorPrefix = messages.slice(0, cleared * 2).map((message) => JSON.stringify(message))
    }
    // Trigger at 16 results, then one move per batch of 8: 16, 24, 32, 40.
    expect(moves).toBe(4)
  })
})

describe("settings", () => {
  test("lean agents keep 4 results and trigger at 12,000 characters", () => {
    expect(settings({}, "worker-local")).toMatchObject({ keep: 4, triggerChars: 12_000, batch: 8 })
    expect(settings({}, "build")).toMatchObject({ keep: 8, triggerChars: 60_000, batch: 8 })
  })

  test("explicit config wins over the profile defaults", () => {
    const values = { banyancode_tool_result_clear: { keep: 2, batch: 3, trigger_chars: 5_000 } }
    expect(settings(values, "worker-local")).toMatchObject({ keep: 2, batch: 3, triggerChars: 5_000 })
  })

  test("clearing is off by default for lean agents and on for everyone else", () => {
    // Rewriting earlier history forces a local hybrid model to re-read the whole
    // prompt, so lean workers keep their history unless config turns it on.
    expect(settings({}, "worker-local").enabled).toBe(false)
    expect(settings({}, "build").enabled).toBe(true)
    expect(settings({ banyancode_tool_result_clear: { enabled: true } }, "worker-local").enabled).toBe(true)
  })
})

describe("context hook registration", () => {
  test("clears event.messages for the request", async () => {
    let hook: ((event: { messages: Messages; agent: string }) => Effect.Effect<void>) | undefined
    const ctx = {
      session: {
        hook: (_name: string, callback: (event: { messages: Messages; agent: string }) => Effect.Effect<void>) =>
          Effect.sync(() => {
            hook = callback
            return { dispose: Effect.void }
          }),
      },
    } as unknown as Context

    const config = { get: () => Effect.succeed(loaded({})) }
    await Effect.runPromise(Effect.scoped(register(ctx, { config })))

    const messages = history(40)
    await Effect.runPromise(hook!({ messages, agent: "build" }))
    expect(clearedStubs(messages)).toHaveLength(32)
  })
})
