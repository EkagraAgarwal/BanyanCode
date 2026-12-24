import { describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import { orchestrationText, register } from "../../src/agents/orchestration.js"
import type { Loaded } from "../../src/config/index.js"

const loaded = (values: Record<string, unknown>): Loaded =>
  ({
    config: values,
    sources: [],
    unknownKeys: [],
    notices: [],
    errors: [],
  }) as unknown as Loaded

type HookEvent = { agent: string; system: Record<string, unknown>[]; tools: Record<string, unknown> }

const harness = (config: Record<string, unknown>) => {
  let hook: ((event: HookEvent) => Effect.Effect<void>) | undefined
  const ctx = {
    session: {
      hook: (_name: string, callback: (event: HookEvent) => Effect.Effect<void>) =>
        Effect.sync(() => {
          hook = callback
          return { dispose: Effect.void }
        }),
    },
  } as unknown as Context
  return {
    ctx,
    run: async (
      system: Record<string, unknown>[] = [],
      event: Omit<HookEvent, "system"> = { agent: "build", tools: { subagent: {} } },
    ) => {
      await Effect.runPromise(Effect.scoped(register(ctx, { config: { get: () => Effect.succeed(loaded(config)) } })))
      await Effect.runPromise(hook!({ ...event, system }))
      return system
    },
  }
}

describe("delegation guidance", () => {
  test("names current tools only and stays short", () => {
    const text = orchestrationText(7)
    expect(text).toContain("Up to 7 can run at once")
    expect(text).toContain("`background: true`")
    expect(text).toContain("does not see this conversation")
    for (const gone of ["memory_store", "memory_recall", "`bash`", "mesh_subscribe", "Effect.sleep"])
      expect(text).not.toContain(gone)
    // Every request of a lead session carries this block.
    expect(text.length).toBeLessThanOrEqual(2_200)
    expect(text).not.toMatch(/\b(MUST|ALWAYS|NEVER)\b/)
  })

  test("goes to agents that can delegate, capped by banyancode_max_subagents", async () => {
    const result = await harness({ banyancode_max_subagents: 4 }).run([{ type: "text", text: "agent prompt" }])
    expect(result).toHaveLength(2)
    expect(result[1]!.text).toContain("Up to 4 can run at once")
    expect(result[1]!.metadata).toEqual({ banyancode: { source: "orchestration" } })
    // No manual cache hint: it would spend the auto policy's tail breakpoint.
    expect(result[1]!.cache).toBeUndefined()
  })

  test("skips agents without the subagent tool and the orchestrator's own prompt", async () => {
    expect(await harness({}).run([], { agent: "explore", tools: { read: {} } })).toEqual([])
    expect(await harness({}).run([], { agent: "orchestrator", tools: { subagent: {} } })).toEqual([])
  })

  test("clamps the subagent cap and ignores the stable-prefix key here", async () => {
    const [part] = await harness({
      banyancode_prompt_cache_stable_prefix: false,
      banyancode_max_subagents: 99,
    }).run()
    expect(part!.cache).toBeUndefined()
    expect(part!.text).toContain("Up to 20 can run at once")
  })
})
