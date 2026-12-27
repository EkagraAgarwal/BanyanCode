import { afterAll, beforeEach, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, Queue, Stream } from "effect"
import { TestClock } from "effect/testing"
import { empty } from "../../src/config/loader.js"
import type { Notify } from "../../src/config/schema.js"
import { register } from "../../src/notify/index.js"

const received: string[] = []
const server = Bun.serve({
  port: 0,
  fetch: async (request) => {
    const body = await request.json()
    received.push(`${body.title} | ${body.body.replace("\n", " | ")}`)
    return new Response()
  },
})
const url = `http://localhost:${server.port}/hook`
afterAll(() => server.stop(true))
beforeEach(() => {
  received.length = 0
})

const sessions: Record<
  string,
  { parentID?: string; title?: string; metadata?: Record<string, string>; directory?: string }
> = {
  main: { title: "Fix login" },
  child: { parentID: "main" },
  delegated: { title: "Task", metadata: { origin: "banyan-mcp" } },
  verifier: { title: "Check", metadata: { banyancode_guard: "1" } },
  elsewhere: { title: "Other", directory: "/work/other" },
}

type Emit = (type: string, data: Record<string, unknown>) => Effect.Effect<void>

/** Runs `script` against the registered module and compares the messages that arrived. */
const expectMessages = (
  expected: string[],
  script: (emit: Emit) => Effect.Effect<void>,
  config: { banyancode_notify?: Notify } = { banyancode_notify: { url, min_seconds: 60 } },
) =>
  Effect.gen(function* () {
    const events = yield* Queue.unbounded<unknown>()
    const ctx = {
      location: { directory: "/work/shop" },
      session: {
        get: ({ sessionID }: { sessionID: string }) => {
          const { directory = "/work/shop", ...session } = sessions[sessionID] ?? {}
          return Effect.succeed({ id: sessionID, location: { directory }, ...session })
        },
      },
      event: { subscribe: () => Stream.fromQueue(events) },
    }
    yield* register(ctx as unknown as Context, {
      config: { get: () => Effect.succeed({ ...empty(), config }) },
    })
    yield* script((type, data) =>
      Queue.offer(events, { type, data }).pipe(Effect.andThen(TestClock.adjust("1 millis")), Effect.asVoid),
    )
    // The receiver runs in real time, outside the test clock, and requests can overtake each other.
    yield* Effect.promise(async () => {
      const deadline = Date.now() + 5_000
      while (received.length < expected.length && Date.now() < deadline) await Bun.sleep(5)
      // Leaves time for a message that should not have been sent.
      await Bun.sleep(100)
    })
    expect(received.toSorted()).toEqual(expected.toSorted())
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()), Effect.runPromise)

const started = (sessionID: string) => ["session.execution.started", { sessionID }] as const
const succeeded = (sessionID: string) => ["session.execution.succeeded", { sessionID }] as const

test("reports a long run and keeps quiet about a short one", async () => {
  await expectMessages(["Finished: Fix login | shop | after 5 min"], (emit) =>
    Effect.gen(function* () {
      yield* emit(...started("main"))
      yield* TestClock.adjust("59 seconds")
      yield* emit(...succeeded("main"))
      yield* emit(...started("main"))
      yield* TestClock.adjust("5 minutes")
      yield* emit(...succeeded("main"))
    }),
  )
})

test("waits for background subagents and counts their time", async () => {
  await expectMessages(["Finished: Fix login | shop | after 1 h 30 min"], (emit) =>
    Effect.gen(function* () {
      yield* emit(...started("main"))
      yield* emit(...started("child"))
      yield* emit(...succeeded("main"))
      yield* TestClock.adjust("90 minutes")
      yield* emit(...succeeded("child"))
      yield* emit(...started("main"))
      yield* emit(...succeeded("main"))
    }),
  )
})

test("reports failures, but not what the user stopped", async () => {
  await expectMessages(["Failed: Fix login | shop | Usage limit reached"], (emit) =>
    Effect.gen(function* () {
      yield* emit(...started("main"))
      yield* TestClock.adjust("2 minutes")
      yield* emit("session.execution.interrupted", { sessionID: "main", reason: "user" })
      yield* emit(...started("main"))
      yield* TestClock.adjust("2 minutes")
      yield* emit("session.execution.failed", { sessionID: "main", error: { message: "Usage limit reached" } })
    }),
  )
})

test("asks for attention only when a question stays unanswered", async () => {
  await expectMessages(["Needs permission: Fix login | shop", "Has a question: Fix login | shop"], (emit) =>
    Effect.gen(function* () {
      yield* emit("permission.asked", { sessionID: "main", id: "answered" })
      yield* TestClock.adjust("20 seconds")
      yield* emit("permission.replied", { sessionID: "main", requestID: "answered", reply: "once" })
      yield* TestClock.adjust("1 minute")
      yield* emit("permission.asked", { sessionID: "main", id: "stopped" })
      yield* emit("session.execution.interrupted", { sessionID: "main", reason: "user" })
      yield* TestClock.adjust("1 minute")
      // A subagent's request is shown in, and named after, the session the user has open.
      yield* emit("permission.asked", { sessionID: "child", id: "missed" })
      yield* TestClock.adjust("31 seconds")
      yield* emit("form.created", { form: { sessionID: "main", id: "question" } })
      yield* TestClock.adjust("31 seconds")
    }),
  )
})

test("says nothing for delegated tasks, guard checks, other projects, or without an address", async () => {
  const script = (names: string[]) => (emit: Emit) =>
    Effect.gen(function* () {
      for (const name of names) {
        yield* emit(...started(name))
        yield* emit("permission.asked", { sessionID: name, id: "p" })
        yield* TestClock.adjust("10 minutes")
        yield* emit(...succeeded(name))
      }
    })
  await expectMessages([], script(["delegated", "verifier", "elsewhere"]))
  await expectMessages([], script(["main"]), {})
})
