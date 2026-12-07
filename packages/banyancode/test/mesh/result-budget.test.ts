import { describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import { applyResultBudget, RESULT_BUDGET_CHARS, resultKey } from "../../src/mesh/result-budget.js"
import type { SessionPort } from "../../src/mesh/session-port.js"
import { makeSharedMemoryTool } from "../../src/mesh/shared-memory.js"
import { emptyTokens, type MeshSessionSnapshot } from "../../src/mesh/types.js"

/**
 * R1 return budget: an over-budget child answer is condensed to the budget and
 * parked in shared memory under `subagent:<childSessionID>:result`, where the
 * lead reads it with `shared_memory(op="read", key=...)`. The truncation is
 * applied to the text the parent receives, so the parent's context never sees
 * the full 40 KB.
 */

const snapshot = (sessionID: string, parentID?: string): MeshSessionSnapshot => ({
  sessionID,
  ...(parentID === undefined ? {} : { parentID }),
  agent: "coder",
  cost: 0,
  tokens: emptyTokens(),
  createdAt: 1_000,
  updatedAt: 2_000,
})

const sessionPort = (fixtures: ReadonlyArray<MeshSessionSnapshot>): SessionPort => {
  const byID = new Map(fixtures.map((item) => [item.sessionID, item]))
  return {
    list: () => Effect.succeed([...byID.values()]),
    get: (sessionID) => Effect.succeed(byID.get(sessionID)),
    create: (input) => Effect.succeed({ id: `${input.parentID ?? "root"}-${input.agent}` }),
    prompt: () => Effect.void,
    wait: () => Effect.void,
    synthetic: () => Effect.void,
    interrupt: () => Effect.succeed(true),
    context: () => Effect.succeed([]),
  }
}

/** The plugin KV store, with the subset `applyResultBudget` and `shared_memory` use. */
const memory = () => {
  const kv = new Map<string, unknown>()
  const storage = {
    get: (key: string) => Effect.sync(() => kv.get(key) as never),
    set: (key: string, value: unknown) =>
      Effect.sync(() => {
        kv.set(key, value)
      }),
    remove: (key: string) =>
      Effect.sync(() => {
        kv.delete(key)
      }),
    scan: (options: { prefix: string; limit?: number }) =>
      Effect.sync(() => ({
        entries: [...kv.entries()]
          .filter(([key]) => key.startsWith(options.prefix))
          .slice(0, options.limit ?? 1000)
          .map(([key, value]) => ({ key, value: value as never })),
      })),
  }
  return { kv, storage }
}

const ctxFor = (storage: ReturnType<typeof memory>["storage"]) =>
  ({ permission: { assert: () => Effect.void }, storage }) as unknown as Context

const toolContext = (sessionID: string) =>
  ({ sessionID, agent: "orchestrator", messageID: "msg_1", id: "call_1", progress: () => Effect.void }) as never

/** Core renders a child's answer inside this wrapper (`session/subagent-completion.ts`). */
const rendered = (text: string) => `<subagent sessionID="child" state="completed">\n${text}\n</subagent>`

const answer = "abcdefghij".repeat(4_000)

describe("subagent return budget", () => {
  test("a 40 KB child answer reaches the parent within the budget and names the key", async () => {
    const { kv, storage } = memory()
    const sessions = sessionPort([snapshot("lead"), snapshot("child", "lead")])
    const original = rendered(answer)

    const result = await Effect.runPromise(
      applyResultBudget({
        storage,
        projectID: "proj",
        sessions,
        childSessionID: "child",
        result: {
          content: original,
          output: { sessionID: "child", status: "completed", output: answer },
        },
      }),
    )

    expect(typeof result.content).toBe("string")
    const content = result.content as string
    expect(content.length).toBeLessThanOrEqual(RESULT_BUDGET_CHARS)
    expect(content).toContain(`subagent:child:result`)
    expect(content).toContain("truncated")
    expect(content.startsWith("<subagent")).toBe(true)
    expect(original.length).toBeGreaterThan(40_000)
    expect(kv.size).toBe(1)
  })

  test("the full answer is readable through shared_memory from the lead", async () => {
    const { storage } = memory()
    const sessions = sessionPort([snapshot("lead"), snapshot("mid", "lead"), snapshot("child", "mid")])
    const original = rendered(answer)

    const budgeted = await Effect.runPromise(
      applyResultBudget({
        storage,
        projectID: "proj",
        sessions,
        childSessionID: "child",
        result: {
          content: original,
          output: { sessionID: "child", status: "completed", output: answer },
        },
      }),
    )
    expect((budgeted.content as string).length).toBeLessThanOrEqual(RESULT_BUDGET_CHARS)

    // The note lands on the root session, which is the namespace the lead reads.
    const tool = makeSharedMemoryTool({ ctx: ctxFor(storage), sessions, projectID: "proj" })
    const read = (await Effect.runPromise(
      tool.execute({ op: "read", key: resultKey("child") } as never, toolContext("lead")),
    )) as { output: { ok: boolean; entries: ReadonlyArray<{ value?: unknown }> } }

    expect(read.output.ok).toBe(true)
    expect(read.output.entries).toHaveLength(1)
    expect(read.output.entries[0]?.value).toBe(original)
  })

  test("a short answer is unchanged", async () => {
    const { kv, storage } = memory()
    const sessions = sessionPort([snapshot("lead"), snapshot("child", "lead")])
    const result = {
      content: `<subagent sessionID="child" state="completed">\nbrief report at src/mesh/index.ts:1\n</subagent>`,
      output: { sessionID: "child", status: "completed", output: "brief report" },
    }

    const budgeted = await Effect.runPromise(
      applyResultBudget({ storage, projectID: "proj", sessions, childSessionID: "child", result }),
    )

    expect(budgeted).toBe(result)
    expect(kv.size).toBe(0)
  })

  test("a structured (JSON-schema) result is unchanged even when the text is long", async () => {
    const { kv, storage } = memory()
    const sessions = sessionPort([snapshot("lead"), snapshot("child", "lead")])
    const result = {
      content: rendered(answer),
      output: { sessionID: "child", status: "completed", output: answer, structured: { verdict: "pass" } },
    }

    const budgeted = await Effect.runPromise(
      applyResultBudget({ storage, projectID: "proj", sessions, childSessionID: "child", result }),
    )

    expect(budgeted).toBe(result)
    expect(kv.size).toBe(0)
  })

  test("a storage failure falls back to the original content", async () => {
    const { storage } = memory()
    const sessions = sessionPort([snapshot("lead"), snapshot("child", "lead")])
    const result = {
      content: rendered(answer),
      output: { sessionID: "child", status: "completed", output: answer },
    }
    const failing = {
      ...storage,
      set: () => Effect.die(new Error("storage offline")),
    }

    const budgeted = await Effect.runPromise(
      applyResultBudget({ storage: failing, projectID: "proj", sessions, childSessionID: "child", result }),
    )

    expect(budgeted).toBe(result)
    expect(budgeted.content).toBe(result.content)
  })
})
