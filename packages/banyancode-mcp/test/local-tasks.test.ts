// Local-provider task defaults: no USD cap, an estimated timeout, and a
// per-provider FIFO slot queue. Cloud tasks keep the old behavior.

import { describe, expect, test } from "bun:test"
import path from "node:path"
import { mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { TaskEngine, type TaskRecord } from "../src/engine"
import { resolveConfig, type ResolvedConfig } from "../src/config"
import { createFakePort } from "./fake-port"

const cwd = mkdtempSync(path.join(tmpdir(), "banyancode-mcp-local-"))

const LOCAL_MODEL = "qwen4-local/qwen4-35b-a3b#low"
const LOCAL = "qwen4-local"

const config = (overrides: Partial<ResolvedConfig> = {}): ResolvedConfig => {
  const base = resolveConfig({ cwd, configPath: path.join(cwd, "missing.json"), env: {} })
  return {
    ...base,
    localProviders: { [LOCAL]: { slots: 1, prefillTokS: 20, stepS: 60 } },
    ...overrides,
    autonomy: { ...base.autonomy, ...(overrides.autonomy ?? {}) },
  }
}

const harness = (overrides: Partial<ResolvedConfig> = {}) => {
  let now = 1_000_000
  const port = createFakePort({ projects: [{ id: "prj_1", canonical: cwd }] })
  const engine = new TaskEngine({
    port,
    config: config(overrides),
    root: cwd,
    now: () => now,
    sweepIntervalMs: 60_000,
    needsInputTimeoutMs: 600_000,
  })
  return {
    engine,
    port,
    clock: () => now,
    advance: (ms: number) => {
      now += ms
    },
    close: () => engine.close(),
  }
}

const settle = (h: ReturnType<typeof harness>, record: TaskRecord, outcome: "succeeded" | "failed") => {
  const session = h.port.sessions.get(record.sessionID)!
  session.active = false
  session.outcome = outcome
}

describe("local provider detection", () => {
  test("an explicit provider/model#variant model makes the task local", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "explicit", model: LOCAL_MODEL })
    expect(record.localProvider).toBe(LOCAL)
    h.close()
  })

  test("the configured default model makes the task local", async () => {
    const h = harness({ defaultModel: "qwen4-local/qwen4-35b-a3b" })
    const record = await h.engine.start({ prompt: "default" })
    expect(record.localProvider).toBe(LOCAL)
    h.close()
  })

  test("an unlisted provider and an explicit cloud model stay non-local", async () => {
    const unlisted = harness()
    const other = await unlisted.engine.start({ prompt: "other", model: "openai/gpt-5" })
    expect(other.localProvider).toBeUndefined()
    unlisted.close()

    const explicitCloud = harness({ defaultModel: "qwen4-local/qwen4-35b-a3b" })
    const cloud = await explicitCloud.engine.start({ prompt: "cloud", model: "anthropic/claude" })
    expect(cloud.localProvider).toBeUndefined()
    explicitCloud.close()
  })
})

describe("local task budgets", () => {
  test("no USD cap applies unless the caller sets max_cost", async () => {
    const h = harness({ taskBudgetUsd: 1 })
    const record = await h.engine.start({ prompt: "free", model: LOCAL_MODEL })
    expect(record.costUncapped).toBe(true)
    expect(record.budget.maxCost).toBe(0)
    h.port.sessions.get(record.sessionID)!.cost = 3
    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.status).toBe("running")
    expect(task.budget.max_cost).toBe(0)
    expect(h.port.calls.interrupt).toHaveLength(0)
    h.close()
  })

  test("an explicit max_cost still caps a local task", async () => {
    const h = harness({ taskBudgetUsd: 0 })
    const record = await h.engine.start({ prompt: "capped", model: LOCAL_MODEL, budget: { max_cost: 0.5 } })
    expect(record.costUncapped).toBeUndefined()
    expect(record.budget.maxCost).toBe(0.5)
    h.port.sessions.get(record.sessionID)!.cost = 1
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(record.handle).errorCode).toBe("BUDGET_COST")
    h.close()
  })

  test("timeout_s is estimated from prompt chars, prefill speed and steps", async () => {
    const h = harness()
    const prompt = "x".repeat(4_000)
    const record = await h.engine.start({ prompt, model: LOCAL_MODEL })
    // 4000 chars / 4 = 1000 tokens, at 20 tok/s = 50 s, plus 40 default steps x 60 s.
    expect(record.budget.maxSteps).toBe(40)
    expect(record.budget.timeoutMs).toBe((50 + 40 * 60) * 1_000)
    h.close()

    const stepped = harness()
    const bounded = await stepped.engine.start({ prompt, model: LOCAL_MODEL, budget: { max_steps: 10 } })
    expect(bounded.budget.timeoutMs).toBe((50 + 10 * 60) * 1_000)
    stepped.close()

    const explicit = harness()
    const given = await explicit.engine.start({ prompt, model: LOCAL_MODEL, budget: { timeout_s: 30 } })
    expect(given.budget.timeoutMs).toBe(30_000)
    explicit.close()
  })

  test("a slot wait does not burn the task timeout", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "first", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "second", model: LOCAL_MODEL, budget: { timeout_s: 10 } })
    h.advance(20_000)
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(second.handle).status).toBe("queued")

    settle(h, first, "succeeded")
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(second.handle).status).toBe("running")
    h.advance(11_000)
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(second.handle).errorCode).toBe("BUDGET_TIMEOUT")
    h.close()
  })
})

describe("local slot queue", () => {
  test("one slot runs one task and queues the rest FIFO", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "one", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "two", model: LOCAL_MODEL })
    const third = await h.engine.start({ prompt: "three", model: LOCAL_MODEL })
    expect(first.status).toBe("running")
    expect(second.status).toBe("queued")
    expect(second.queue).toEqual({ provider: LOCAL, position: 1 })
    expect(third.status).toBe("queued")
    expect(third.queue).toEqual({ provider: LOCAL, position: 2 })
    expect(h.port.calls.prompt).toHaveLength(1)

    settle(h, first, "succeeded")
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(first.handle).status).toBe("done")
    expect(h.engine.get(second.handle).status).toBe("running")
    expect(h.engine.get(third.handle).queue).toEqual({ provider: LOCAL, position: 1 })
    expect(h.port.calls.prompt).toHaveLength(2)
    h.close()
  })

  test("spawn children count against the parent's provider slot", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent", model: LOCAL_MODEL })
    const [first, second] = await h.engine.spawn(parent.handle, [
      { prompt: "child one", model: LOCAL_MODEL },
      { prompt: "child two", model: LOCAL_MODEL },
    ])
    expect(first?.status).toBe("queued")
    expect(first?.queue).toEqual({ provider: LOCAL, position: 1 })
    expect(second?.status).toBe("queued")
    expect(second?.queue).toEqual({ provider: LOCAL, position: 2 })
    expect(h.port.calls.prompt).toHaveLength(1)

    await h.engine.cancel(parent.handle)
    expect(h.engine.get(first!.handle).status).toBe("running")
    expect(h.engine.get(second!.handle).queue).toEqual({ provider: LOCAL, position: 1 })
    h.close()
  })

  test("a done task frees its slot", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "first", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "second", model: LOCAL_MODEL })
    settle(h, first, "succeeded")
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(second.handle).status).toBe("running")
    expect(h.port.calls.prompt.map((call) => call.text.split("\n")[0])).toEqual(["first", "second"])
    h.close()
  })

  test("a failed task frees its slot", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "first", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "second", model: LOCAL_MODEL })
    settle(h, first, "failed")
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(first.handle).status).toBe("failed")
    expect(h.engine.get(second.handle).status).toBe("running")
    h.close()
  })

  test("a cancelled task frees its slot", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "first", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "second", model: LOCAL_MODEL })
    await h.engine.cancel(first.handle)
    expect(h.engine.get(second.handle).status).toBe("running")
    h.close()
  })

  test("the kill switch frees the slot for the next task", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "first", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "second", model: LOCAL_MODEL })
    await h.engine.cancelAll()
    expect(h.engine.get(first.handle).status).toBe("cancelled")
    expect(h.engine.get(second.handle).status).toBe("cancelled")
    // Cancelling the running task released the slot: the queued task started
    // before the kill switch reached it.
    expect(h.port.calls.prompt.map((call) => call.text.split("\n")[0])).toEqual(["first", "second"])
    const after = await h.engine.start({ prompt: "after the kill", model: LOCAL_MODEL })
    expect(after.status).toBe("running")
    h.close()
  })

  test("a queued task can be cancelled without ever starting", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "first", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "second", model: LOCAL_MODEL })
    const cancelled = await h.engine.cancel(second.handle)
    expect(cancelled.status).toBe("cancelled")
    expect(h.port.calls.prompt).toHaveLength(1)
    settle(h, first, "succeeded")
    await h.engine.checkup({ cursorState: {} })
    expect(h.port.calls.prompt).toHaveLength(1)
    expect(h.port.calls.prompt[0]?.sessionID).toBe(first.sessionID)
    h.close()
  })
})

describe("local queue visibility", () => {
  test("checkup, status and list show queued with provider and position, not stuck", async () => {
    const h = harness()
    const first = await h.engine.start({ prompt: "running", model: LOCAL_MODEL })
    const second = await h.engine.start({ prompt: "waiting", model: LOCAL_MODEL })
    h.advance(30 * 60_000)

    const status = await h.engine.status(second.handle)
    expect(status.status).toBe("queued")
    expect(status.phase).toBe("queued")
    expect(status.queue).toEqual({ provider: LOCAL, position: 1 })

    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === second.handle)!
    expect(task.status).toBe("queued")
    expect(task.phase).toBe("queued")
    expect(task.queue).toEqual({ provider: LOCAL, position: 1 })
    expect(task.stuck).toBeUndefined()
    expect(task.next_checkup_in_s).toBeGreaterThan(0)

    const node = h.engine.tree().tasks.find((item) => item.task_id === second.handle)!
    expect(node.status).toBe("queued")
    expect(node.queue).toEqual({ provider: LOCAL, position: 1 })
    expect(h.engine.get(first.handle).status).toBe("running")
    h.close()
  })
})

describe("non-local tasks are unchanged", () => {
  test("cloud tasks keep the USD budget, step cap and global queue", async () => {
    const h = harness({ taskBudgetUsd: 2, maxConcurrentTasks: 1 })
    const first = await h.engine.start({ prompt: "cloud", model: "anthropic/claude" })
    expect(first.localProvider).toBeUndefined()
    expect(first.costUncapped).toBeUndefined()
    expect(first.budget).toEqual({ maxSteps: 200, maxCost: 2, timeoutMs: 0 })
    expect(first.queue).toBeUndefined()

    const second = await h.engine.start({ prompt: "cloud two", model: "anthropic/claude" })
    expect(second.status).toBe("queued")
    expect(second.queue).toBeUndefined()
    expect(h.port.calls.prompt).toHaveLength(1)

    await h.engine.cancel(first.handle)
    expect(h.engine.get(second.handle).status).toBe("running")

    h.port.sessions.get(second.sessionID)!.cost = 3
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(second.handle).errorCode).toBe("BUDGET_COST")
    h.close()
  })
})
