import { describe, expect, test } from "bun:test"
import { Duration, Effect, Fiber } from "effect"
import { TestClock } from "effect/testing"
import {
  applySubagentPermissionDecision,
  makeSubagentSlotLedger,
  SUBAGENT_SLOT_WAIT_MS,
  type SubagentSlotLedger,
} from "../../src/mesh/limits.js"
import { makeLocalSlotScheduler } from "../../src/mesh/local-slots.js"
import { handlers } from "../../src/mesh/rpc.js"
import { emptyTokens, type MeshSessionSnapshot } from "../../src/mesh/types.js"

/** Let forked fibers run until the condition holds. */
const waitFor = (condition: Effect.Effect<boolean>) =>
  Effect.gen(function* () {
    let remaining = 200
    while (remaining > 0) {
      remaining -= 1
      if (yield* condition) return
      yield* Effect.yieldNow
    }
    return yield* Effect.die("condition not reached")
  })

interface AttemptState {
  max: number
  running: ReadonlySet<string>
}

const reserveAttempt = (ledger: SubagentSlotLedger, toolCallID: string, state: AttemptState) => () =>
  ledger.reserve({
    toolCallID,
    rootSessionID: "root",
    runningSessionIDs: state.running,
    maxSubagents: state.max,
  })

const queued = (ledger: SubagentSlotLedger, count: number) =>
  ledger.waitingFor("root").pipe(Effect.map((waiting) => waiting.length === count))

const holdSlot = (ledger: SubagentSlotLedger, toolCallID: string, childSessionID: string) =>
  Effect.gen(function* () {
    const decision = yield* ledger.reserve({
      toolCallID,
      rootSessionID: "root",
      runningSessionIDs: new Set(),
      maxSubagents: 1,
    })
    expect(decision.deny).toBe(false)
    yield* ledger.bind(toolCallID, childSessionID)
  })

describe("subagent slot queue", () => {
  test("waits and starts when a child ends", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const waiter = yield* ledger
        .waitForSlot({
          toolCallID: "call-2",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          description: "do the work",
          attempt: reserveAttempt(ledger, "call-2", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      const waiting = yield* ledger.waitingFor("root")
      expect(waiting[0]).toMatchObject({ toolCallID: "call-2", sessionID: "root", agent: "coder" })
      expect(waiting[0]?.description).toBe("do the work")
      expect(typeof waiting[0]?.since).toBe("number")
      yield* ledger.releaseChild("child-1")
      const result = yield* Fiber.join(waiter)
      expect(result.ok).toBe(true)
      expect(yield* ledger.hasReservation("call-2")).toBe(true)
      expect(yield* ledger.reservedFor("root")).toBe(1)
      expect(yield* ledger.waitingFor("root")).toEqual([])
    })
    await Effect.runPromise(program)
  })
  test("a session that ends frees the slots of calls that never started a child", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const reserve = (toolCallID: string, sessionID: string) =>
        ledger.reserve({ toolCallID, sessionID, rootSessionID: "root", runningSessionIDs: new Set(), maxSubagents: 9 })
      yield* reserve("stopped", "root")
      yield* reserve("started", "root")
      yield* ledger.bind("started", "child-1")
      yield* reserve("other", "child-1")
      yield* ledger.releaseUnbound("root")
      expect([...(yield* ledger.entries).keys()]).toEqual(["started", "other"])
    })
    await Effect.runPromise(program)
  })

  test("first come first served when one slot frees", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const first = yield* ledger
        .waitForSlot({
          toolCallID: "call-2",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          attempt: reserveAttempt(ledger, "call-2", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      const second = yield* ledger
        .waitForSlot({
          toolCallID: "call-3",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          attempt: reserveAttempt(ledger, "call-3", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 2))
      yield* ledger.releaseChild("child-1")
      expect((yield* Fiber.join(first)).ok).toBe(true)
      expect(yield* ledger.hasReservation("call-3")).toBe(false)
      expect((yield* ledger.waitingFor("root")).map((waiter) => waiter.toolCallID)).toEqual(["call-3"])
      yield* ledger.release("call-2")
      expect((yield* Fiber.join(second)).ok).toBe(true)
      expect(yield* ledger.reservedFor("root")).toBe(1)
    })
    await Effect.runPromise(program)
  })

  test("a raised limit wakes waiters", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const waiter = yield* ledger
        .waitForSlot({
          toolCallID: "call-2",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          attempt: reserveAttempt(ledger, "call-2", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      // What setMaxSubagents triggers in the plugin after the limit changes.
      state.max = 2
      yield* ledger.wake()
      expect((yield* Fiber.join(waiter)).ok).toBe(true)
      expect(yield* ledger.reservedFor("root")).toBe(2)
    })
    await Effect.runPromise(program)
  })

  test("interruption leaves no queue entry or reservation", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const waiter = yield* ledger
        .waitForSlot({
          toolCallID: "call-2",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          attempt: reserveAttempt(ledger, "call-2", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      yield* Fiber.interrupt(waiter)
      expect(yield* ledger.waitingFor("root")).toEqual([])
      expect(yield* ledger.hasReservation("call-2")).toBe(false)
      expect(yield* ledger.reservedFor("root")).toBe(1)
      expect(yield* ledger.hasReservation("call-1")).toBe(true)
    })
    await Effect.runPromise(program)
  })
  test("timeout refuses with the limit message and the time waited", async () => {
    expect(SUBAGENT_SLOT_WAIT_MS).toBe(600_000)
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const waiter = yield* ledger
        .waitForSlot({
          toolCallID: "call-2",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          timeoutMs: SUBAGENT_SLOT_WAIT_MS,
          attempt: reserveAttempt(ledger, "call-2", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      yield* TestClock.adjust(Duration.millis(SUBAGENT_SLOT_WAIT_MS))
      const result = yield* Fiber.join(waiter)
      expect(result.ok).toBe(false)
      if (!result.ok) {
        expect(result.timedOut).toBe(true)
        expect(result.message).toContain("Max 1 subagents reached")
        expect(result.message).toContain("Waited 600s")
      }
      expect(yield* ledger.waitingFor("root")).toEqual([])
      expect(yield* ledger.hasReservation("call-2")).toBe(false)
    })
    await Effect.runPromise(Effect.provide(program, TestClock.layer()))
  })

  test("a spawn that does not wait is refused at once at the limit", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      // The hook uses this path for a subagent caller, which never queues.
      const refused = yield* ledger.reserve({
        toolCallID: "call-2",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
      })
      expect(refused.deny).toBe(true)
      expect(refused.message).toContain("Max 1 subagents reached")
      expect(yield* ledger.waitingFor("root")).toEqual([])
      // While a root waiter holds the head of the queue, no other call jumps it.
      const waiter = yield* ledger
        .waitForSlot({
          toolCallID: "call-3",
          rootSessionID: "root",
          sessionID: "root",
          agent: "coder",
          attempt: reserveAttempt(ledger, "call-3", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      const blocked = yield* ledger.reserve({
        toolCallID: "call-4",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
      })
      expect(blocked.deny).toBe(true)
      yield* Fiber.interrupt(waiter)
    })
    await Effect.runPromise(program)
  })

  test("several waiters and one wake never exceed the limit", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const waiters = yield* Effect.forEach(
        ["call-2", "call-3", "call-4"],
        (toolCallID) =>
          ledger
            .waitForSlot({
              toolCallID,
              rootSessionID: "root",
              sessionID: "root",
              agent: "coder",
              attempt: reserveAttempt(ledger, toolCallID, state),
            })
            .pipe(Effect.forkChild({ startImmediately: true })),
        { concurrency: 1 },
      )
      yield* waitFor(queued(ledger, 3))
      yield* ledger.releaseChild("child-1")
      const first = waiters[0]
      if (first === undefined) return yield* Effect.die("missing waiter")
      expect((yield* Fiber.join(first)).ok).toBe(true)
      expect(yield* ledger.reservedFor("root")).toBe(1)
      expect(yield* ledger.hasReservation("call-3")).toBe(false)
      expect(yield* ledger.hasReservation("call-4")).toBe(false)
      expect((yield* ledger.waitingFor("root")).map((waiter) => waiter.toolCallID)).toEqual(["call-3", "call-4"])
      yield* Effect.forEach(waiters.slice(1), (waiter) => Fiber.interrupt(waiter), { discard: true })
    })
    await Effect.runPromise(program)
  })
  test("a stale bound reservation is dropped, an unbound one is not", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const at = 1_000_000
      yield* ledger.reserve({
        toolCallID: "call-1",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
        now: at,
      })
      yield* ledger.bind("call-1", "child-1")
      const fresh = yield* ledger.reserve({
        toolCallID: "call-2",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
        now: at + 30_000,
        endedSessionIDs: new Set(["child-1"]),
      })
      expect(fresh.deny).toBe(true)
      const stale = yield* ledger.reserve({
        toolCallID: "call-2",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
        now: at + 61_000,
        endedSessionIDs: new Set(["child-1"]),
      })
      expect(stale.deny).toBe(false)
      expect(yield* ledger.hasReservation("call-1")).toBe(false)
      expect(yield* ledger.reservedFor("root")).toBe(1)

      const other = yield* makeSubagentSlotLedger()
      yield* other.reserve({
        toolCallID: "call-u",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
        now: at,
      })
      const blocked = yield* other.reserve({
        toolCallID: "call-v",
        rootSessionID: "root",
        runningSessionIDs: new Set(),
        maxSubagents: 1,
        now: at + 120_000,
        endedSessionIDs: new Set(["child-1"]),
      })
      expect(blocked.deny).toBe(true)
      expect(yield* other.hasReservation("call-u")).toBe(true)
    })
    await Effect.runPromise(program)
  })

  test("a general waiter holds no local provider slot while it waits", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const scheduler = yield* makeLocalSlotScheduler()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      yield* scheduler.acquire({
        toolCallID: "call-1",
        providerID: "qwen4-local",
        slots: 1,
        timeout: Duration.seconds(60),
        sessionID: "root",
        agent: "worker-local",
      })
      yield* scheduler.bindChild("call-1", "child-1")
      const waiter = yield* ledger
        .waitForSlot({
          toolCallID: "call-2",
          rootSessionID: "root",
          sessionID: "root",
          agent: "worker-local",
          attempt: reserveAttempt(ledger, "call-2", state),
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(queued(ledger, 1))
      // General slot first: while waiting for it the call queued nowhere locally.
      expect(yield* scheduler.held("call-2")).toBe(false)
      expect((yield* scheduler.status())[0]?.queue).toEqual([])
      yield* ledger.releaseChild("child-1")
      expect((yield* Fiber.join(waiter)).ok).toBe(true)
      // Local slot second, after the general slot is held.
      const localWaiter = yield* scheduler
        .acquire({
          toolCallID: "call-2",
          providerID: "qwen4-local",
          slots: 1,
          timeout: Duration.seconds(60),
          sessionID: "root",
          agent: "worker-local",
        })
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(scheduler.status().pipe(Effect.map((providers) => (providers[0]?.queue.length ?? 0) === 1)))
      expect(yield* ledger.reservedFor("root")).toBe(1)
      yield* scheduler.releaseChild("child-1")
      expect((yield* Fiber.join(localWaiter)).ok).toBe(true)
      expect(yield* scheduler.held("call-2")).toBe(true)
    })
    await Effect.runPromise(program)
  })

  test("the permission hook does not deny a call holding a reservation", () => {
    const snapshot = (sessionID: string, overrides: Partial<MeshSessionSnapshot> = {}): MeshSessionSnapshot => ({
      sessionID,
      agent: "coder",
      cost: 0,
      tokens: emptyTokens(),
      createdAt: 1_000,
      updatedAt: 2_000,
      ...overrides,
    })
    const sessions = new Map<string, MeshSessionSnapshot>()
    sessions.set("root", snapshot("root", { agent: "orchestrator" }))
    sessions.set("child-0", snapshot("child-0", { parentID: "root", busyAt: 3_000, idleAt: 2_000 }))
    const makeEvent = () => ({
      sessionID: "root",
      agent: "orchestrator",
      action: "subagent",
      resources: ["coder"],
      source: { type: "tool" as const, messageID: "msg", id: "call-1" },
      effect: "allow" as "allow" | "deny" | "ask",
      message: undefined as string | undefined,
    })
    const denied = makeEvent()
    applySubagentPermissionDecision(denied, { sessions, maxSubagents: 1 })
    expect(denied.effect).toBe("deny")
    const held = makeEvent()
    applySubagentPermissionDecision(held, { sessions, maxSubagents: 1, hasReservation: true })
    expect(held.effect).toBe("allow")
  })

  test("the queue RPC lists waiters oldest first for the tree", async () => {
    const program = Effect.gen(function* () {
      const ledger = yield* makeSubagentSlotLedger()
      const state: AttemptState = { max: 1, running: new Set() }
      yield* holdSlot(ledger, "call-1", "child-1")
      const rpc = handlers({
        mesh: {} as never,
        background: () => Effect.void,
        queue: (sessionID) =>
          ledger.waitingFor(sessionID).pipe(
            Effect.map((waiting) => ({
              waiting: waiting.map((waiter) => ({
                callID: waiter.toolCallID,
                sessionID: waiter.sessionID,
                agent: waiter.agent,
                ...(waiter.description === undefined ? {} : { description: waiter.description }),
                since: waiter.since,
              })),
            })),
          ),
      })
      const waiterFor = (toolCallID: string, description?: string) =>
        ledger
          .waitForSlot({
            toolCallID,
            rootSessionID: "root",
            sessionID: "root",
            agent: "coder",
            ...(description === undefined ? {} : { description }),
            attempt: reserveAttempt(ledger, toolCallID, state),
          })
          .pipe(Effect.forkChild({ startImmediately: true }))
      const first = yield* waiterFor("call-2", "first job")
      yield* waitFor(queued(ledger, 1))
      const second = yield* waiterFor("call-3")
      yield* waitFor(queued(ledger, 2))
      const context = {
        error: () => {
          throw new Error("unexpected rpc error")
        },
      } as never
      const listed = yield* rpc.queue({ sessionID: "root" }, context)
      expect(listed.waiting.map((waiter) => waiter.callID)).toEqual(["call-2", "call-3"])
      expect(listed.waiting[0]).toMatchObject({ sessionID: "root", agent: "coder", description: "first job" })
      expect(listed.waiting[1]?.description).toBeUndefined()
      yield* Fiber.interrupt(first)
      yield* Fiber.interrupt(second)
    })
    await Effect.runPromise(program)
  })
})
