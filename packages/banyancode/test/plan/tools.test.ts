import { expect, test } from "bun:test"
import { existsSync, readFileSync } from "node:fs"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, type Scope, Stream } from "effect"
import { register } from "../../src/plan/index.js"
import type { State } from "../../src/plan/rpc.js"

type Call = (name: string, input: unknown, sessionID?: string) => Promise<{ content: string; failed: boolean }>
interface Harness {
  readonly call: Call
  readonly names: () => string[]
  readonly rpc: { get: (id: string) => Promise<State>; approve: (id: string, version: number) => Promise<State> }
  readonly events: State[]
  readonly system: (agent: string, tools: string[]) => Promise<string[]>
}

/** The plugin's registrations against in-memory storage and sessions: `child` belongs to `lead`, `fork` was forked from it. */
async function withPlan(config: Record<string, unknown>, body: (harness: Harness) => Promise<void>) {
  const directory = await mkdtemp(join(tmpdir(), "banyancode-plan-"))
  const storage = new Map<string, unknown>()
  const tools = new Map<string, any>()
  const events: State[] = []
  let handlers: any
  let hook: any
  const sessions: Record<string, unknown> = { lead: {}, child: { parentID: "lead" }, fork: { fork: { sessionID: "lead" } } }
  const ctx = {
    storage: {
      get: (key: string) => Effect.sync(() => storage.get(key)),
      set: (key: string, value: unknown) => Effect.sync(() => void storage.set(key, structuredClone(value))),
      remove: (key: string) => Effect.sync(() => void storage.delete(key)),
    },
    session: {
      get: (input: { sessionID: string }) =>
        input.sessionID in sessions ? Effect.succeed(sessions[input.sessionID]) : Effect.fail(new Error("missing")),
      hook: (_: string, callback: unknown) => Effect.sync(() => void (hook = callback)),
    },
    rpc: {
      register: (_: unknown, given: unknown) =>
        Effect.sync(() => {
          handlers = given
          return { events: { emit: (_name: string, data: { state: State }) => Effect.sync(() => void events.push(data.state)) } }
        }),
    },
    tool: { transform: (edit: any) => Effect.sync(() => edit({ add: (tool: any) => tools.set(tool.name, tool) })) },
    event: { subscribe: () => Stream.never },
  } as unknown as Context
  const run = <A>(effect: Effect.Effect<A, unknown, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect) as Effect.Effect<A>)
  try {
    await run(register(ctx, { config: { get: () => Effect.succeed({ config } as never) }, directory }))
    await body({
      names: () => [...tools.keys()],
      call: (name, input, sessionID = "lead") =>
        run(
          tools.get(name).execute(input, { sessionID }).pipe(
            Effect.map((result: any) => ({ content: result.content, failed: false })),
            Effect.catch((error: any) => Effect.succeed({ content: error.message, failed: true })),
          ),
        ),
      rpc: {
        get: (sessionID) => run(handlers.get({ sessionID })),
        approve: (sessionID, version) => run(handlers.approve({ sessionID, version })),
      },
      events,
      system: async (agent, names) => {
        const event = { agent, tools: Object.fromEntries(names.map((name) => [name, {}])), system: [] as { text: string }[] }
        await run(hook(event))
        return event.system.map((part) => part.text)
      },
    })
  } finally {
    await rm(directory, { recursive: true, force: true })
  }
}

const plan = {
  title: "Add passkeys",
  summary: "<p>No more passwords.</p>",
  sections: [{ id: "server", title: "Server", html: "<p>Routes.</p>", step: true }],
}

test("a plan is stored, published, saved as a page and kept up to date by edits and the to-do list", () =>
  withPlan({}, async (h) => {
    const written = await h.call("plan_write", plan)
    expect(written.content).toContain("Plan written: Add passkeys. Sections: server.")
    expect(written.content).toContain("Page: file:")
    await h.call("todowrite", { todos: [{ content: "Write routes", status: "in_progress", section: "server" }] })
    const done = await h.call("todowrite", { todos: [{ content: "Write routes", status: "completed", section: "server" }] })
    expect(done.content).toContain("Everything on the list is done")

    const state = await h.rpc.get("lead")
    expect(state.todos).toEqual([{ content: "Write routes", status: "completed", section: "server" }])
    expect(h.events.at(-1)).toEqual(state)
    expect(readFileSync(state.page!, "utf8")).toContain('<i class="mark completed"></i><span>Server</span>')

    await h.rpc.approve("lead", 1)
    await h.call("plan_edit", { note: "One more route", sections: [{ id: "server", html: "<p>Five routes.</p>" }] })
    const edited = await h.rpc.get("lead")
    expect(edited.plan).toMatchObject({ version: 2, approved: 1, note: "One more route" })
    expect(readFileSync(edited.page!, "utf8")).toContain("Changed since you approved it")
  }))

test("a mistake is explained and leaves the plan alone", () =>
  withPlan({}, async (h) => {
    expect(await h.call("plan_edit", { note: "x" })).toEqual({
      content: "There is no plan yet. Write one with plan_write first.",
      failed: true,
    })
    await h.call("plan_write", plan)
    expect((await h.call("plan_edit", { note: "x", remove: ["client"] })).failed).toBe(true)
    expect((await h.rpc.get("lead")).plan?.version).toBe(1)
  }))

test("a subagent reads its lead's plan, and a fork starts from the plan it was forked with", () =>
  withPlan({}, async (h) => {
    expect((await h.call("plan_read", {}, "child")).content).toBe("There is no plan yet.")
    await h.call("plan_write", plan)
    expect((await h.call("plan_read", {}, "child")).content).toContain('<section id="server" step>')
    await h.call("plan_edit", { note: "Fork's own", title: "Another way" }, "fork")
    expect((await h.rpc.get("fork")).plan?.title).toBe("Another way")
    expect((await h.rpc.get("lead")).plan?.title).toBe("Add passkeys")
  }))

test("only agents that can write a plan are told how, and the planner is told not to build", () =>
  withPlan({}, async (h) => {
    expect(await h.system("explore", ["read"])).toEqual([])
    const [build] = await h.system("build", ["plan_write"])
    const [planner] = await h.system("plan", ["plan_write"])
    expect(build).toContain("## Plans and to-dos")
    expect(build).not.toContain("You are planning, not building")
    expect(planner).toContain("You are planning, not building")
  }))

test("banyancode_plans: false registers nothing", () =>
  withPlan({ banyancode_plans: false }, async (h) => {
    expect(h.names()).toEqual([])
    expect(existsSync(join(tmpdir(), "plans"))).toBe(false)
  }))
