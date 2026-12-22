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

const STEP_CHARS = 10_000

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

    // Defaults (keep 8, keepChars 60k, trigger 240k, clearAtLeast 120k) clear
    // 17 results before the trigger goes quiet again.
    expect(cleared).toBe(17)
    expect((before - after) / before).toBeGreaterThanOrEqual(0.3)
  })

  test("the last keep results survive verbatim", () => {
    const messages = history(40)
    const originals = Array.from({ length: 40 }, (_, index) => resultText(messages, index))
    clearToolResults(messages, settings())

    for (let index = 32; index < 40; index++) expect(resultText(messages, index)).toBe(originals[index])
    for (let index = 0; index < 17; index++) expect(resultText(messages, index)).not.toBe(originals[index])
    for (let index = 17; index < 40; index++) expect(resultText(messages, index)).toBe(originals[index])
  })

  test("the stub names the tool, its argument and the re-read path", () => {
    const messages = history(40, (index) => ({ input: { path: `src/file-${index}.ts` } }))
    clearToolResults(messages, settings())

    expect(resultText(messages, 0)).toBe(
      "[tool result cleared: read src/file-0.ts — 10,000 chars. Re-run it, or use read offset/limit or repo op=excerpt, if you need it again.]",
    )
  })

  test("results cleared at step n stay cleared at step n+1 and the cached prefix is byte-identical", () => {
    const before = history(40)
    const after = history(41)
    // Size-gated boundary: K stays 17 through step 40, then jumps to 33.
    expect(clearToolResults(before, settings())).toBe(17)
    expect(clearToolResults(after, settings())).toBe(33)

    // 17 results × (call, result) messages precede the newly cleared range.
    expect(JSON.stringify(after.slice(0, 34))).toBe(JSON.stringify(before.slice(0, 34)))
    // Nothing that was cleared is restored, and its bytes are unchanged.
    const stubs = clearedStubs(after)
    expect(stubs).toHaveLength(33)
    for (const stub of clearedStubs(before)) expect(stubs).toContain(stub)
    // Everything still kept at both steps is verbatim.
    for (let index = 33; index < 40; index++) expect(resultText(after, index)).toBe(resultText(before, index))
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

  test("K is monotone and each prefix gives byte-identical stubs with mixed sizes", () => {
    const mixed = (index: number) => ({ chars: 2_000 + ((index * 7_919) % 18_000) })
    let moves = 0
    let priorCleared = 0
    let priorPrefix: string[] = []
    for (let total = 1; total <= 120; total++) {
      const messages = history(total, mixed)
      const cleared = clearToolResults(messages, settings())
      expect(cleared).toBeGreaterThanOrEqual(priorCleared)
      // Everything cleared at an earlier step keeps the exact same bytes.
      expect(messages.slice(0, priorCleared * 2).map((message) => JSON.stringify(message))).toEqual(priorPrefix)
      if (cleared !== priorCleared) moves += 1
      priorCleared = cleared
      priorPrefix = messages.slice(0, cleared * 2).map((message) => JSON.stringify(message))
    }
    expect(moves).toBeGreaterThan(1)
  })

  test("nothing is cleared while less than clearAtLeastChars can be freed", () => {
    const blocked = [13, 14].map((count) => {
      const messages = history(count, () => ({ chars: 20_000 }))
      const before = JSON.stringify(messages)
      expect(clearToolResults(messages, settings())).toBe(0)
      expect(JSON.stringify(messages)).toBe(before)
      return messages
    })
    expect(blocked).toHaveLength(2)
    // 15 results free 7 × 19,800 = 138,600 characters, clearing the gate.
    const enough = history(15, () => ({ chars: 20_000 }))
    expect(clearToolResults(enough, settings())).toBe(7)
  })

  test("the kept tail satisfies both keep results and keepChars characters", () => {
    // First 8 results are 29,100 chars each, so the transcript only crosses the
    // 240,000 trigger on the final result. The last eight hold just 8,000
    // characters, so the 60,000-char tail extends back to 10 results (66,200).
    const messages = history(16, (index) => ({ chars: index < 8 ? 29_100 : 1_000 }))
    const originals = Array.from({ length: 16 }, (_, index) => resultText(messages, index))
    expect(clearToolResults(messages, settings())).toBe(6)

    for (let index = 6; index < 16; index++) expect(resultText(messages, index)).toBe(originals[index])
    expect(resultChars(messages.slice(8 * 2))).toBe(8_000)
    expect(resultChars(messages.slice(6 * 2))).toBe(66_200)
  })

  test("a 5,000-result history finishes quickly", () => {
    const messages = history(5000, () => ({ chars: 2_000 }))
    const originals = Array.from({ length: 8 }, (_, offset) => resultText(messages, 5000 - 8 + offset))
    const cleared = clearToolResults(messages, settings())

    expect(cleared).toBeGreaterThan(0)
    expect(clearedStubs(messages)).toHaveLength(cleared)
    for (let offset = 0; offset < 8; offset++) {
      expect(resultText(messages, 5000 - 8 + offset)).toBe(originals[offset])
    }
  })
})

describe("settings", () => {
  test("lean agents keep 4 results and trigger at 12,000 characters", () => {
    expect(settings({}, "worker-local")).toMatchObject({
      keep: 4,
      keepChars: 0,
      triggerChars: 12_000,
      clearAtLeastChars: 6_000,
    })
    expect(settings({}, "build")).toMatchObject({
      keep: 8,
      keepChars: 60_000,
      triggerChars: 240_000,
      clearAtLeastChars: 120_000,
    })
  })

  test("explicit config wins over the profile defaults", () => {
    const values = { banyancode_tool_result_clear: { keep: 2, batch: 3, trigger_chars: 5_000 } }
    expect(settings(values, "worker-local")).toMatchObject({
      keep: 2,
      triggerChars: 5_000,
      keepChars: 1_250,
      clearAtLeastChars: 2_500,
    })
  })

  test("setting trigger_chars alone derives keep_chars and clear_at_least_chars, capped at normal defaults", () => {
    expect(settings({ banyancode_tool_result_clear: { trigger_chars: 8_000 } }, "build")).toMatchObject({
      triggerChars: 8_000,
      keepChars: 2_000,
      clearAtLeastChars: 4_000,
    })
    expect(settings({ banyancode_tool_result_clear: { trigger_chars: 1_000_000 } }, "build")).toMatchObject({
      triggerChars: 1_000_000,
      keepChars: 60_000,
      clearAtLeastChars: 120_000,
    })
  })

  test("explicit keep_chars and clear_at_least_chars win over derivation", () => {
    const values = {
      banyancode_tool_result_clear: {
        trigger_chars: 100_000,
        keep_chars: 10_000,
        clear_at_least_chars: 70_000,
      },
    }
    expect(settings(values, "build")).toMatchObject({
      triggerChars: 100_000,
      keepChars: 10_000,
      clearAtLeastChars: 70_000,
    })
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
    expect(clearedStubs(messages)).toHaveLength(17)
  })
})

describe("screenshots", () => {
  const screenshot = (messages: Messages, index: number, base64: number) => {
    const part = messages[index * 2 + 1]!.content[0] as { result: unknown }
    part.result = {
      type: "content",
      value: [
        { type: "text", text: "No layout problems measured." },
        { type: "file", uri: `data:image/png;base64,${"A".repeat(base64)}`, mime: "image/png", name: "look.png" },
      ],
    }
    return messages
  }

  test("an image is sized as an image, not as its base64 text", () => {
    const messages = screenshot(history(12), 0, 500_000)
    expect(clearToolResults(messages, settings())).toBe(0)
  })

  test("an old screenshot is cleared with the other old results", () => {
    const messages = screenshot(history(40), 0, 500_000)
    expect(clearToolResults(messages, settings())).toBeGreaterThan(0)
    expect(resultText(messages, 0)).toStartWith("[tool result cleared: read src/file-0.ts")
  })
})
