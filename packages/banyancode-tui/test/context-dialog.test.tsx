/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import type { ModelInfo, SessionMessageAssistant, SessionMessageInfo } from "@opencode/client"
import { ContextDialog } from "../src/components/dialogs/context"
import { largestToolResults } from "../src/data/tokens"
import { context, mount, session } from "./harness"

function assistant(
  id: string,
  input: number,
  tools: ReadonlyArray<{ readonly name: string; readonly input: Record<string, string>; readonly text: string }>,
): SessionMessageAssistant {
  return {
    id,
    type: "assistant",
    agent: "build",
    model: { providerID: "provider", id: "model" },
    time: { created: 1_000, completed: 2_000 },
    tokens: { input, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    content: tools.map((tool, index) => ({
      type: "tool" as const,
      id: `tool_${id}_${index}`,
      name: tool.name,
      state: { status: "completed" as const, input: tool.input, content: [{ type: "text" as const, text: tool.text }] },
      time: { created: 1_000 },
    })),
  }
}

const model = {
  id: "model",
  modelID: "model",
  providerID: "provider",
  name: "Tiny Model",
  limit: { context: 10_000, output: 1_000 },
} as unknown as ModelInfo

const history: SessionMessageInfo[] = [
  { id: "msg_user", type: "user", time: { created: 1_000 }, text: "look around" },
  assistant("msg_a1", 1_000, [{ name: "read", input: { filePath: "src/old.ts" }, text: "o".repeat(40_000) }]),
  {
    id: "msg_compact",
    type: "compaction",
    time: { created: 1_500 },
    status: "completed",
    reason: "manual",
    summary: "earlier work",
  },
  assistant("msg_a2", 1_000, [
    { name: "read", input: { filePath: "/work/app/src/big.ts" }, text: "b".repeat(8_000) },
    { name: "bash", input: { command: "bun test\n  --watch" }, text: "t".repeat(400) },
    { name: "grep", input: { pattern: "TODO", path: "/work/app" }, text: "g".repeat(2_000) },
  ]),
]

test("largest tool results skip compacted calls, order by size and name their target", () => {
  expect(largestToolResults(history, 2)).toEqual([
    { id: "tool_msg_a2_0", name: "read", target: "/work/app/src/big.ts", tokens: 2_000 + 9 },
    { id: "tool_msg_a2_2", name: "grep", target: "TODO", tokens: 500 + 10 },
  ])
  expect(largestToolResults(history, 5).map((item) => item.target)).toEqual([
    "/work/app/src/big.ts",
    "TODO",
    "bun test --watch",
  ])
  expect(largestToolResults([], 5)).toEqual([])
})

async function frame(messages: SessionMessageInfo[], input: number) {
  const last = messages.at(-1)
  const tuned =
    last?.type === "assistant" ? [...messages.slice(0, -1), { ...last, tokens: { ...last.tokens!, input } }] : messages
  const app = await mount(
    () => (
      <ContextDialog
        context={context({
          sessions: [session({ id: "ses_ctx", location: { directory: "/work/app" } })],
          messages: { ses_ctx: tuned },
          models: [model],
        })}
        sessionID="ses_ctx"
      />
    ),
    { width: 80, height: 24 },
  )
  try {
    return app.captureCharFrame()
  } finally {
    app.renderer.destroy()
  }
}

test("context dialog shows the window, counts only uncompacted results, lists the largest and suggests /compact when nearly full", async () => {
  const full = await frame(history, 8_000)
  expect(full).toContain("Tiny Model · 8k / 10k tokens (80%)")
  expect(full).toContain("Largest tool results")
  expect(full).toMatch(/read\s+src\/big\.ts\s+≈2k/)
  expect(full).not.toContain("src/old.ts")
  // The 10k-token read before the compaction is gone from the prompt, so it is not counted as Files.
  expect(full).toMatch(/Files\s+2\.5k/)
  expect(full).toContain("Run /compact")

  const light = await frame(history, 1_000)
  expect(light).toContain("(10%)")
  expect(light).not.toContain("/compact")
})

test("context dialog explains an empty session instead of showing zeros", async () => {
  const empty = await frame([], 0)
  expect(empty).toContain("Nothing in context yet")
  expect(empty).not.toContain("Largest tool results")

  // From the home screen there is no session at all.
  const app = await mount(() => <ContextDialog context={context({ models: [model] })} sessionID={undefined} />, {
    width: 80,
    height: 24,
  })
  try {
    expect(app.captureCharFrame()).toContain("Nothing in context yet")
  } finally {
    app.renderer.destroy()
  }
})
