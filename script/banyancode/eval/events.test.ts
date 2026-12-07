import { describe, expect, test } from "bun:test"
import { join } from "node:path"
import { parseEventStream } from "./events"

const recorded = await Bun.file(join(import.meta.dir, "testdata", "recorded-stream.jsonl")).text()

describe("parseEventStream", () => {
  test("reads tools, steps, tokens and the final answer from a recorded stream", () => {
    const parsed = parseEventStream(recorded)
    expect(parsed.events).toBe(9)
    expect(parsed.steps).toBe(2)
    expect(parsed.toolsUsed).toEqual(["read", "edit", "shell"])
    expect(parsed.tools).toEqual([
      { name: "read", status: "completed" },
      { name: "edit", status: "completed" },
      { name: "shell", status: "error" },
    ])
    expect(parsed.tokens).toEqual({
      input: 2100,
      output: 130,
      reasoning: 20,
      cacheRead: 1400,
      cacheWrite: 100,
      total: 3750,
    })
    expect(parsed.answer).toContain("summarize")
    expect(parsed.answer).toContain("report.ts")
    expect(parsed.errors).toEqual([])
  })

  test("ignores non-JSON lines, malformed JSON and unknown event types", () => {
    const parsed = parseEventStream(
      [
        "not json",
        "{broken",
        JSON.stringify({ type: "unknown", part: { text: "ignored" } }),
        JSON.stringify({ type: "text", part: { text: "hello" } }),
        "",
      ].join("\r\n"),
    )
    expect(parsed.events).toBe(2)
    expect(parsed.answer).toBe("hello")
    expect(parsed.tools).toEqual([])
    expect(parsed.steps).toBe(0)
  })

  test("records nested Code Mode tool calls", () => {
    const parsed = parseEventStream(
      JSON.stringify({
        type: "tool_use",
        part: {
          tool: "execute",
          state: {
            status: "completed",
            metadata: { metadata: { toolCalls: [{ tool: "repo", status: "completed" }, { tool: "read" }] } },
          },
        },
      }),
    )
    expect(parsed.toolsUsed).toEqual(["execute", "repo", "read"])
    expect(parsed.tools).toEqual([
      { name: "execute", status: "completed" },
      { name: "repo", status: "completed" },
      { name: "read", status: "unknown" },
    ])
  })

  test("collects error events", () => {
    const parsed = parseEventStream(
      JSON.stringify({ type: "error", error: { message: "provider failed", type: "api" } }),
    )
    expect(parsed.errors).toEqual(["provider failed"])
  })

  test("returns zeroes for an empty stream", () => {
    const parsed = parseEventStream("")
    expect(parsed).toMatchObject({
      events: 0,
      steps: 0,
      tools: [],
      toolsUsed: [],
      answer: "",
      errors: [],
    })
    expect(parsed.tokens.total).toBe(0)
  })
})
