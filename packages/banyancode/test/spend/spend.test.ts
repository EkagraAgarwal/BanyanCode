import { expect, test } from "bun:test"
import { Cause, Deferred, Effect, Exit, Fiber } from "effect"
import { register, SPENDING_LIMIT_COMMAND } from "../../src/spend/index.js"
import type { State } from "../../src/spend/rpc.js"

interface FakeSession {
  readonly id: string
  readonly parentID?: string
  readonly cost: number
}

interface AskCall {
  readonly sessionID: string
  readonly title: string
  readonly metadata?: Record<string, unknown>
  readonly fields: ReadonlyArray<{
    readonly key: string
    readonly title?: string
    readonly custom?: boolean
    readonly options?: ReadonlyArray<{ readonly value: string; readonly label: string; readonly description?: string }>
  }>
}

type AskResult =
  | { readonly status: "answered"; readonly answer: Record<string, string> }
  | { readonly status: "cancelled"; readonly message?: string }

const makeHarness = (input: {
  readonly sessions: ReadonlyArray<FakeSession>
  readonly config: number | undefined
  readonly storage?: Map<string, unknown>
}) => {
  const sessions = new Map(input.sessions.map((session) => [session.id, session]))
  const storage = input.storage ?? new Map<string, unknown>()
  const fibers = new Map<string, Fiber.Fiber<void, unknown>>()
  const asks: AskCall[] = []
  const pendingAsks: Array<Deferred.Deferred<AskResult>> = []
  const interrupted: string[] = []
  const synthetics: Array<{ readonly sessionID: string; readonly text: string }> = []
  const emitted: State[] = []
  const commands = new Map<string, { execute: (input: never) => Effect.Effect<void, unknown> }>()
  let listCalls = 0
  let hook: ((event: { readonly sessionID: string }) => Effect.Effect<void, unknown>) | undefined
  let handlers:
    | {
        readonly get: (input: { readonly sessionID: string }) => Effect.Effect<State, unknown>
        readonly set: (input: {
          readonly sessionID: string
          readonly limit?: number | null
          readonly useDefault?: boolean
        }) => Effect.Effect<unknown, unknown>
      }
    | undefined
  const watchers: Array<() => void> = []
  const notify = () => {
    for (const watcher of watchers.splice(0)) watcher()
  }
  const until = async (check: () => boolean) => {
    while (!check()) await new Promise<void>((resolve) => watchers.push(resolve))
  }
  const ctx = {
    storage: {
      get: (key: string) => Effect.succeed(storage.get(key)),
      set: (key: string, value: unknown) =>
        Effect.sync(() => {
          storage.set(key, value)
          notify()
        }),
      remove: (key: string) =>
        Effect.sync(() => {
          storage.delete(key)
          notify()
        }),
      scan: () => Effect.succeed({ entries: [] }),
    },
    session: {
      get: (input: { readonly sessionID: string }) => {
        const session = sessions.get(input.sessionID)
        return session === undefined ? Effect.fail(new Error("missing session")) : Effect.succeed(session)
      },
      // Like the real one: only the newest 50 unless asked for more, and only direct children for a parent.
      list: (input: { readonly parentID?: string; readonly limit?: number } = {}) =>
        Effect.sync(() => {
          listCalls += 1
          const found = [...sessions.values()].filter(
            (session) => input.parentID === undefined || session.parentID === input.parentID,
          )
          return { data: found.slice(0, input.limit ?? 50) }
        }),
      hook: (_name: string, callback: (event: { readonly sessionID: string }) => Effect.Effect<void, unknown>) =>
        Effect.sync(() => {
          hook = callback
          return { dispose: Effect.void }
        }),
      ask: (askInput: AskCall) =>
        Effect.gen(function* () {
          const deferred = yield* Deferred.make<AskResult>()
          asks.push(askInput)
          pendingAsks.push(deferred)
          notify()
          return yield* Deferred.await(deferred)
        }),
      interrupt: (interruptInput: { readonly sessionID: string }) =>
        Effect.gen(function* () {
          interrupted.push(interruptInput.sessionID)
          notify()
          const fiber = fibers.get(interruptInput.sessionID)
          if (fiber !== undefined) yield* Fiber.interrupt(fiber)
          return { interrupted: fiber !== undefined }
        }),
      synthetic: (syntheticInput: { readonly sessionID: string; readonly text: string }) =>
        Effect.sync(() => {
          synthetics.push({ sessionID: syntheticInput.sessionID, text: syntheticInput.text })
          notify()
        }),
    },
    rpc: {
      register: (
        _definition: unknown,
        registered: {
          readonly get: (input: { readonly sessionID: string }) => Effect.Effect<State, unknown>
          readonly set: (input: {
            readonly sessionID: string
            readonly limit?: number | null
            readonly useDefault?: boolean
          }) => Effect.Effect<unknown, unknown>
        },
      ) =>
        Effect.sync(() => {
          handlers = registered
          return {
            events: {
              emit: (_name: string, data: { readonly state: State }) =>
                Effect.sync(() => {
                  emitted.push(data.state)
                  notify()
                }),
            },
          }
        }),
    },
    command: {
      transform: (
        add: (editor: {
          add: (definition: {
            readonly name: string
            readonly execute: (input: never) => Effect.Effect<void, unknown>
          }) => void
        }) => void,
      ) =>
        Effect.sync(() => {
          add({
            add: (definition) => commands.set(definition.name, definition),
          })
          return { dispose: Effect.void }
        }),
    },
  }
  const config = {
    get: () => Effect.succeed({ config: { banyancode_spending_limit: input.config } }),
    summary: () => Effect.die("unused"),
  }
  return {
    ctx: ctx as never,
    config: config as never,
    storage,
    asks,
    interrupted,
    synthetics,
    emitted,
    until,
    listCalls: () => listCalls,
    start: async () => {
      await Effect.runPromise(Effect.scoped(register(ctx as never, { config: config as never })))
      if (handlers === undefined || hook === undefined) throw new Error("spend did not register")
      return { handlers, hook }
    },
    begin: (
      registered: { readonly hook: (event: { readonly sessionID: string }) => Effect.Effect<void, unknown> },
      sessionID: string,
    ) => {
      const fiber = Effect.runFork(registered.hook({ sessionID }))
      fibers.set(sessionID, fiber)
      return fiber
    },
    answerNext: (result: AskResult) => {
      const deferred = pendingAsks.pop()
      if (deferred === undefined) throw new Error("no pending ask")
      return Effect.runPromise(Deferred.succeed(deferred, result))
    },
    interruptSession: (sessionID: string) => {
      const fiber = fibers.get(sessionID)
      if (fiber === undefined) throw new Error("no fiber for session")
      return Effect.runPromise(Fiber.interrupt(fiber))
    },
    executeCommand: async (sessionID: string, text: string) => {
      const command = commands.get(SPENDING_LIMIT_COMMAND)
      if (command === undefined) throw new Error("command not registered")
      await Effect.runPromise(command.execute({ sessionID, prompt: { text } } as never))
    },
  }
}

const tree = (root: string, child: string) => [
  { id: root, cost: 3 },
  { id: child, parentID: root, cost: 2.5 },
  { id: "ses_unrelated", cost: 100 },
]

const settled = (fiber: Fiber.Fiber<void, unknown>) => Effect.runPromise(Fiber.await(fiber))

const wasInterrupted = (exit: Exit.Exit<void, unknown>) => Exit.isFailure(exit) && Cause.hasInterruptsOnly(exit.cause)

test("no limit returns at once without listing sessions", async () => {
  const harness = makeHarness({ sessions: tree("ses_nolimit_root", "ses_nolimit_child"), config: undefined })
  const registered = await harness.start()
  const exit = await settled(harness.begin(registered, "ses_nolimit_root"))
  expect(Exit.isSuccess(exit)).toBe(true)
  expect(harness.asks).toHaveLength(0)
  expect(harness.listCalls()).toBe(0)
})

test("under the limit returns at once", async () => {
  const harness = makeHarness({ sessions: tree("ses_under_root", "ses_under_child"), config: 100 })
  const registered = await harness.start()
  const exit = await settled(harness.begin(registered, "ses_under_root"))
  expect(Exit.isSuccess(exit)).toBe(true)
  expect(harness.asks).toHaveLength(0)
})

test("every agent of a large tree counts, at any depth", async () => {
  const agents = Array.from({ length: 80 }, (_, index) => ({
    id: `ses_large_${index}`,
    parentID: "ses_large",
    cost: 1,
  }))
  const nested = { id: "ses_large_nested", parentID: "ses_large_79", cost: 1 }
  const harness = makeHarness({ sessions: [{ id: "ses_large", cost: 0 }, ...agents, nested], config: 200 })
  const registered = await harness.start()
  const state = await Effect.runPromise(registered.handlers.get({ sessionID: "ses_large_nested" as never }))
  expect(state).toMatchObject({ rootSessionID: "ses_large", spent: 81 })
})

test("two sessions of one root over the limit get one question and both go on after raise", async () => {
  const harness = makeHarness({ sessions: tree("ses_raise_root", "ses_raise_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_raise_root")
  await harness.until(() => harness.asks.length === 1)
  const ask = harness.asks[0] as AskCall
  expect(ask.sessionID).toBe("ses_raise_root")
  expect(ask.title).toBe("Spending limit reached")
  expect(ask.metadata).toEqual({ kind: "spending-limit", limit: 5, spent: 5.5 })
  expect(ask.fields[0]?.title).toBe("This session has spent $5.50 of its $5.00 limit. Agents are waiting.")
  expect(ask.fields[0]?.custom).toBe(true)
  expect(ask.fields[0]?.options).toEqual([
    { value: "raise", label: "Raise to $10.00", description: "Agents go on from where they stopped." },
    { value: "none", label: "No limit for this session" },
    { value: "stop", label: "Stop the agents" },
  ])
  const child = harness.begin(registered, "ses_raise_child")
  await harness.until(() => harness.emitted.some((state) => state.waiting.length === 2))
  expect(harness.asks).toHaveLength(1)
  await harness.answerNext({ status: "answered", answer: { next: "raise" } })
  expect(Exit.isSuccess(await settled(lead))).toBe(true)
  expect(Exit.isSuccess(await settled(child))).toBe(true)
  const state = await Effect.runPromise(registered.handlers.get({ sessionID: "ses_raise_child" }))
  expect(state).toMatchObject({
    rootSessionID: "ses_raise_root",
    spent: 5.5,
    limit: 10,
    source: "session",
    waiting: [],
  })
})

test("none removes the limit for this session", async () => {
  const harness = makeHarness({ sessions: tree("ses_none_root", "ses_none_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_none_root")
  await harness.until(() => harness.asks.length === 1)
  await harness.answerNext({ status: "answered", answer: { next: "none" } })
  expect(Exit.isSuccess(await settled(lead))).toBe(true)
  const state = await Effect.runPromise(registered.handlers.get({ sessionID: "ses_none_root" }))
  expect(state.limit).toBeNull()
  expect(state.source).toBe("session")
})

test("a bad typed amount asks again with the reason, then a good amount sets the limit", async () => {
  const harness = makeHarness({ sessions: tree("ses_typed_root", "ses_typed_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_typed_root")
  await harness.until(() => harness.asks.length === 1)
  await harness.answerNext({ status: "answered", answer: { next: "lots" } })
  await harness.until(() => harness.asks.length === 2)
  expect(harness.asks[1]?.fields[0]?.title).toContain("That amount is not a number.")
  await harness.answerNext({ status: "answered", answer: { next: "5" } })
  await harness.until(() => harness.asks.length === 3)
  expect(harness.asks[2]?.fields[0]?.title).toContain("That amount is not above the $5.50 already spent.")
  await harness.answerNext({ status: "answered", answer: { next: "$12.50" } })
  expect(Exit.isSuccess(await settled(lead))).toBe(true)
  const state = await Effect.runPromise(registered.handlers.get({ sessionID: "ses_typed_root" }))
  expect(state.limit).toBe(12.5)
})

test("stop interrupts every waiting session and leaves the limit in place", async () => {
  const harness = makeHarness({ sessions: tree("ses_stop_root", "ses_stop_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_stop_root")
  await harness.until(() => harness.asks.length === 1)
  const child = harness.begin(registered, "ses_stop_child")
  await harness.until(() => harness.emitted.some((state) => state.waiting.length === 2))
  await harness.answerNext({ status: "answered", answer: { next: "stop" } })
  await harness.until(() => harness.interrupted.length === 2)
  expect([...harness.interrupted].sort()).toEqual(["ses_stop_child", "ses_stop_root"])
  expect(wasInterrupted(await settled(lead))).toBe(true)
  expect(wasInterrupted(await settled(child))).toBe(true)
  const state = await Effect.runPromise(registered.handlers.get({ sessionID: "ses_stop_root" }))
  expect(state.limit).toBe(5)
  expect(state.source).toBe("config")
})

test("after stop, the next prompt asks again", async () => {
  const harness = makeHarness({ sessions: tree("ses_again_root", "ses_again_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_again_root")
  await harness.until(() => harness.asks.length === 1)
  await harness.answerNext({ status: "answered", answer: { next: "stop" } })
  await harness.until(() => harness.interrupted.includes("ses_again_root"))
  expect(wasInterrupted(await settled(lead))).toBe(true)
  const again = harness.begin(registered, "ses_again_root")
  await harness.until(() => harness.asks.length === 2)
  await harness.answerNext({ status: "answered", answer: { next: "none" } })
  expect(Exit.isSuccess(await settled(again))).toBe(true)
})

test("a cancelled question also stops the waiting sessions", async () => {
  const harness = makeHarness({ sessions: tree("ses_cancel_root", "ses_cancel_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_cancel_root")
  await harness.until(() => harness.asks.length === 1)
  await harness.answerNext({ status: "cancelled", message: "no interactive form available" })
  await harness.until(() => harness.interrupted.includes("ses_cancel_root"))
  expect(wasInterrupted(await settled(lead))).toBe(true)
})

test("interrupting the owner hands the question to the other waiter", async () => {
  const harness = makeHarness({ sessions: tree("ses_handover_root", "ses_handover_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_handover_root")
  await harness.until(() => harness.asks.length === 1)
  const child = harness.begin(registered, "ses_handover_child")
  await harness.until(() => harness.emitted.some((state) => state.waiting.length === 2))
  await harness.interruptSession("ses_handover_root")
  await harness.until(() => harness.asks.length === 2)
  expect(wasInterrupted(await settled(lead))).toBe(true)
  await harness.answerNext({ status: "answered", answer: { next: "raise" } })
  expect(Exit.isSuccess(await settled(child))).toBe(true)
  expect(harness.asks).toHaveLength(2)
})

test("set releases waiters and cancels the pending question", async () => {
  const harness = makeHarness({ sessions: tree("ses_set_root", "ses_set_child"), config: 5 })
  const registered = await harness.start()
  const lead = harness.begin(registered, "ses_set_root")
  await harness.until(() => harness.asks.length === 1)
  const child = harness.begin(registered, "ses_set_child")
  await harness.until(() => harness.emitted.some((state) => state.waiting.length === 2))
  const result = (await Effect.runPromise(registered.handlers.set({ sessionID: "ses_set_child", limit: 20 }))) as {
    readonly ok: boolean
    readonly state: State
  }
  expect(result.ok).toBe(true)
  expect(Exit.isSuccess(await settled(lead))).toBe(true)
  expect(Exit.isSuccess(await settled(child))).toBe(true)
  expect(harness.asks).toHaveLength(1)
  const state = await Effect.runPromise(registered.handlers.get({ sessionID: "ses_set_root" }))
  expect(state.limit).toBe(20)
})

test("set validates the limit and returns the current state on failure", async () => {
  const harness = makeHarness({ sessions: tree("ses_valid_root", "ses_valid_child"), config: 5 })
  const registered = await harness.start()
  for (const limit of [0, -1, Number.NaN, Number.POSITIVE_INFINITY, 10_001, undefined]) {
    const result = (await Effect.runPromise(registered.handlers.set({ sessionID: "ses_valid_root", limit }))) as {
      readonly ok: boolean
      readonly error?: string
      readonly state: State
    }
    expect(result.ok).toBe(false)
    expect(result.error).toBeDefined()
    expect(result.state.limit).toBe(5)
  }
  const cleared = (await Effect.runPromise(
    registered.handlers.set({ sessionID: "ses_valid_root", useDefault: true }),
  )) as { readonly ok: boolean; readonly state: State }
  expect(cleared.ok).toBe(true)
  expect(cleared.state).toMatchObject({ limit: 5, source: "config" })
})

test("a session override outlives a new register over the same storage", async () => {
  const storage = new Map<string, unknown>()
  const first = makeHarness({ sessions: tree("ses_persist_root", "ses_persist_child"), config: 5, storage })
  const registered = await first.start()
  await Effect.runPromise(registered.handlers.set({ sessionID: "ses_persist_child", limit: 7 }))
  const second = makeHarness({ sessions: tree("ses_persist_root", "ses_persist_child"), config: 5, storage })
  const again = await second.start()
  const state = await Effect.runPromise(again.handlers.get({ sessionID: "ses_persist_child" }))
  expect(state).toMatchObject({ rootSessionID: "ses_persist_root", limit: 7, source: "session" })
})

test("the command prints, sets and removes the limit for this session", async () => {
  const harness = makeHarness({ sessions: tree("ses_command_root", "ses_command_child"), config: 5 })
  await harness.start()
  await harness.executeCommand("ses_command_child", "")
  expect(harness.synthetics.at(-1)?.text).toBe("This session has spent $5.50 of its $5.00 limit.")
  await harness.executeCommand("ses_command_child", "9")
  expect(harness.synthetics.at(-1)?.text).toBe("Spending limit set to $9.00 for this session.")
  await harness.executeCommand("ses_command_child", "off")
  expect(harness.synthetics.at(-1)?.text).toBe("Spending limit removed for this session.")
  await harness.executeCommand("ses_command_child", "")
  expect(harness.synthetics.at(-1)?.text).toBe(
    "This session has spent $5.50. There is no spending limit for this session.",
  )
  await harness.executeCommand("ses_command_child", "abc")
  expect(harness.synthetics.at(-1)?.text).toBe("That is not a valid limit. Usage: /spending-limit <amount|off>")
})
