import { describe, expect, test } from "bun:test"
import { Duration, Effect, Fiber, Schema } from "effect"
import { TestClock } from "effect/testing"
import { Info } from "../../src/config/schema.js"
import { readLimits, readLocalProviders } from "../../src/mesh/limits.js"
import {
  localProviderFor,
  makeLocalSlotScheduler,
  parseModelRef,
  resolveSubagentModel,
  type LocalSlotScheduler,
} from "../../src/mesh/local-slots.js"

const acquire = (
  scheduler: LocalSlotScheduler,
  toolCallID: string,
  overrides: Partial<Parameters<LocalSlotScheduler["acquire"]>[0]> = {},
) =>
  scheduler.acquire({
    toolCallID,
    providerID: "qwen4-local",
    slots: 1,
    timeout: Duration.seconds(60),
    sessionID: "root",
    agent: "worker-local",
    ...overrides,
  })

/** Let the forked fiber run until the scheduler shows the expected state. */
const waitFor = (condition: Effect.Effect<boolean>) =>
  Effect.gen(function* () {
    for (let attempt = 0; attempt < 200; attempt += 1) {
      if (yield* condition) return
      yield* Effect.yieldNow
    }
    return yield* Effect.die("scheduler did not reach the expected state")
  })

const queued = (scheduler: LocalSlotScheduler, toolCallID: string) =>
  scheduler.status().pipe(
    Effect.map((providers) =>
      providers.some((provider) => provider.queue.some((waiter) => waiter.toolCallID === toolCallID)),
    ),
  )

describe("local provider slots", () => {
  test("one slot serializes two children and shows the waiter's position", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      const first = yield* acquire(scheduler, "call-1")
      expect(first).toEqual({ ok: true, queued: false, waitedMs: 0 })

      const second = yield* acquire(scheduler, "call-2").pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(scheduler, "call-2"))

      const waiting = yield* scheduler.status()
      expect(waiting).toHaveLength(1)
      expect(waiting[0]?.active).toBe(1)
      expect(waiting[0]?.queue.map((waiter) => waiter.position)).toEqual([1])
      expect(waiting[0]?.queue[0]).toMatchObject({ agent: "worker-local", providerID: "qwen4-local" })

      yield* scheduler.release("call-1")
      const result = yield* Fiber.join(second)
      expect(result).toMatchObject({ ok: true, queued: true })
      expect(yield* scheduler.held("call-2")).toBe(true)

      yield* scheduler.release("call-2")
      expect(yield* scheduler.status()).toEqual([])
    })
    await Effect.runPromise(program)
  })

  test("two slots allow two children and queue the third", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      expect((yield* acquire(scheduler, "call-1", { slots: 2 })).ok).toBe(true)
      expect((yield* acquire(scheduler, "call-2", { slots: 2 })).ok).toBe(true)

      const third = yield* acquire(scheduler, "call-3", { slots: 2 }).pipe(
        Effect.forkChild({ startImmediately: true }),
      )
      yield* waitFor(queued(scheduler, "call-3"))
      expect((yield* scheduler.status())[0]?.active).toBe(2)

      yield* scheduler.release("call-1")
      expect((yield* Fiber.join(third)).ok).toBe(true)
      expect((yield* scheduler.status())[0]?.active).toBe(2)
    })
    await Effect.runPromise(program)
  })

  test("a failed child releases its slot to the next waiter", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      yield* acquire(scheduler, "call-1")
      const next = yield* acquire(scheduler, "call-2").pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(scheduler, "call-2"))

      // `execute.after` status "error" releases by tool call id.
      yield* scheduler.release("call-1")
      expect((yield* Fiber.join(next)).ok).toBe(true)
      expect(yield* scheduler.held("call-2")).toBe(true)
    })
    await Effect.runPromise(program)
  })

  test("a cancelled child releases its slot, and an interrupted waiter leaves the queue", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      yield* acquire(scheduler, "call-1")
      yield* scheduler.bindChild("call-1", "child-1")
      expect(yield* scheduler.holdsChild("child-1")).toBe(true)

      // The stop hook and session events release by child session id.
      yield* scheduler.releaseChild("child-1")
      expect(yield* scheduler.held("call-1")).toBe(false)
      expect(yield* scheduler.holdsChild("child-1")).toBe(false)
      expect((yield* acquire(scheduler, "call-2")).ok).toBe(true)

      const waiting = yield* acquire(scheduler, "call-3", { timeout: Duration.seconds(60) }).pipe(
        Effect.forkChild({ startImmediately: true }),
      )
      yield* waitFor(queued(scheduler, "call-3"))
      // A parent abort interrupts the pending spawn.
      yield* Fiber.interrupt(waiting)
      expect(yield* queued(scheduler, "call-3")).toBe(false)
      expect(yield* scheduler.held("call-3")).toBe(false)

      // A held slot that never bound a child is released by the session's
      // terminal event (the pre-child safety net in the plugin).
      yield* scheduler.release("call-2")
      yield* acquire(scheduler, "call-4")
      yield* scheduler.releaseUnbound("root")
      expect(yield* scheduler.held("call-4")).toBe(false)
    })
    await Effect.runPromise(program)
  })

  test("a subagent start event does not bind a delegate-owned slot", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      yield* acquire(scheduler, "delegate-call", { slots: 2, origin: "delegate" })
      yield* acquire(scheduler, "subagent-call", { slots: 2 })

      // `bindOldestChild` must skip the older delegate entry and bind the
      // subagent entry, so releasing the child frees only the subagent slot.
      yield* scheduler.bindOldestChild("root", "child-1")
      expect(yield* scheduler.holdsChild("child-1")).toBe(true)
      yield* scheduler.releaseChild("child-1")
      expect(yield* scheduler.held("delegate-call")).toBe(true)
      expect(yield* scheduler.held("subagent-call")).toBe(false)
      yield* scheduler.release("delegate-call")
      expect(yield* scheduler.status()).toEqual([])
    })
    await Effect.runPromise(program)
  })

  test("queue_timeout_s denies the spawn instead of waiting forever", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      yield* acquire(scheduler, "call-1", { timeout: Duration.seconds(60) })
      const denied = yield* acquire(scheduler, "call-2", { timeout: Duration.millis(500) }).pipe(
        Effect.forkChild({ startImmediately: true }),
      )
      yield* waitFor(queued(scheduler, "call-2"))

      yield* TestClock.adjust(Duration.millis(500))
      const result = yield* Fiber.join(denied)
      expect(result).toMatchObject({ ok: false, timedOut: true, position: 1 })
      expect(yield* queued(scheduler, "call-2")).toBe(false)
      expect(yield* scheduler.held("call-2")).toBe(false)
      // The holder is untouched.
      expect((yield* scheduler.status())[0]?.active).toBe(1)
    })
    await Effect.runPromise(Effect.provide(program, TestClock.layer()))
  })
})

describe("local provider config", () => {
  test("the config schema accepts slots and queue_timeout_s and enforces their bounds", () => {
    const decode = Schema.decodeUnknownSync(Info)
    const decoded = decode({
      banyancode_local_providers: { "qwen4-local": { slots: 2, queue_timeout_s: 120 } },
    })
    expect(decoded.banyancode_local_providers).toEqual({ "qwen4-local": { slots: 2, queue_timeout_s: 120 } })
    expect(() => decode({ banyancode_local_providers: { "qwen4-local": { slots: 9 } } })).toThrow()
    expect(() => decode({ banyancode_local_providers: { "qwen4-local": { slots: 0 } } })).toThrow()
    expect(() => decode({ banyancode_local_providers: { "qwen4-local": { queue_timeout_s: 5 } } })).toThrow()
    expect(() =>
      decode({ banyancode_local_providers: { "qwen4-local": { queue_timeout_s: 86401 } } }),
    ).toThrow()
  })

  test("limits snapshot carries the provider map", () => {
    const limits = readLimits({ banyancode_local_providers: { "qwen4-local": { slots: 1 } } })
    expect(limits.localProviders.get("qwen4-local")).toEqual({ slots: 1, queueTimeoutS: 3600 })
    expect(readLimits({}).localProviders.size).toBe(0)
  })

  test("reads slots and timeout with defaults and clamps", () => {
    const providers = readLocalProviders({
      banyancode_local_providers: {
        "qwen4-local": { slots: 2 },
        "second-local": { queue_timeout_s: 30 },
        "wild-local": { slots: 99, queue_timeout_s: 5 },
      },
    })
    expect(providers.get("qwen4-local")).toEqual({ slots: 2, queueTimeoutS: 3600 })
    expect(providers.get("second-local")).toEqual({ slots: 1, queueTimeoutS: 30 })
    expect(providers.get("wild-local")).toEqual({ slots: 8, queueTimeoutS: 10 })
    expect(providers.size).toBe(3)
  })

  test("providers not listed are untouched", () => {
    const providers = readLocalProviders({ banyancode_local_providers: { "qwen4-local": { slots: 1 } } })
    const local = { providerID: "qwen4-local", id: "qwen4-35b-a3b" }
    const cloud = { providerID: "openai", id: "gpt-5" }
    expect(localProviderFor(local, providers)).toEqual({ slots: 1, queueTimeoutS: 3600 })
    expect(localProviderFor(cloud, providers)).toBeUndefined()
    expect(localProviderFor(undefined, providers)).toBeUndefined()
  })
})

describe("subagent target model precedence", () => {
  test("call model wins over the agent config, then the parent model", () => {
    const parent = { providerID: "anthropic", id: "parent-model" }
    const agent = { providerID: "qwen4-local", id: "agent-model" }

    expect(
      resolveSubagentModel({
        callModel: "openai/gpt-5#high",
        agentModel: agent,
        parentModel: parent,
      }),
    ).toEqual({ providerID: "openai", id: "gpt-5", variant: "high" })
    expect(resolveSubagentModel({ agentModel: agent, parentModel: parent })).toEqual(agent)
    expect(resolveSubagentModel({ parentModel: parent })).toEqual(parent)
    expect(resolveSubagentModel({})).toBeUndefined()
  })

  test("parses provider/model#variant the way core does", () => {
    expect(parseModelRef("qwen4-local/qwen4-35b-a3b")).toEqual({
      providerID: "qwen4-local",
      id: "qwen4-35b-a3b",
    })
    expect(parseModelRef("openrouter/qwen/qwen4#low")).toEqual({
      providerID: "openrouter",
      id: "qwen/qwen4",
      variant: "low",
    })
    expect(parseModelRef("no-provider")).toBeUndefined()
    expect(parseModelRef("/missing-provider")).toBeUndefined()
    expect(parseModelRef("provider/")).toBeUndefined()
    expect(parseModelRef("provider/model#")).toBeUndefined()
  })
})
