import { describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import { leaveReason, register } from "../../src/fallback/index.js"
import { callHook, configFor, type Hook, withTemp } from "../gateway/harness.js"

const ref = (value: string) => {
  const [providerID, ...id] = value.split("/")
  return { providerID, id: id.join("/") }
}

const setup = async (
  directory: string,
  input: { fallback?: string[]; available: string[]; current?: string },
) => {
  const config = await configFor(directory, input.fallback ? { banyancode_fallback_models: input.fallback } : {})
  const hooks = new Map<string, Hook>()
  const switched: unknown[] = []
  const session = { model: input.current === undefined ? undefined : ref(input.current) }
  const ctx = {
    model: { list: () => Effect.succeed({ data: input.available.map(ref) }) },
    session: {
      hook: (name: string, callback: Hook) =>
        Effect.sync(() => {
          hooks.set(name, callback)
          return { dispose: Effect.void }
        }),
      get: () => Effect.succeed(session),
      switchModel: (next: { model: ReturnType<typeof ref>; reason?: string }) =>
        Effect.sync(() => {
          switched.push({ model: next.model, reason: next.reason })
          session.model = next.model
        }),
    },
  } as unknown as Context
  await Effect.runPromise(Effect.scoped(register(ctx, { config })))
  const fail = async (
    model: string,
    error: { type: string; message?: string; retryAfterMs?: number },
    options: { attempt?: number; kind?: "primary" | "compaction" } = {},
  ) => {
    const event = {
      sessionID: "ses_a",
      agent: "build",
      model: ref(model),
      kind: options.kind ?? "primary",
      error: { message: "", ...error },
      attempt: options.attempt ?? 2,
      decision: { retry: false } as { retry: boolean; delay?: number },
    }
    await Effect.runPromise(callHook(hooks.get("retry"), event))
    return event.decision
  }
  return { fail, switched, session }
}

describe("leaveReason", () => {
  const event = (type: string, attempt = 2, delay = 2_000) => ({
    error: { type, message: "" },
    attempt,
    decision: { retry: true as const, delay },
  })

  test("leaves at once for limits and only after repeated failures for rate limits and outages", () => {
    expect(leaveReason(event("provider.go-limit"))).toBe("reached its OpenCode Go usage limit")
    expect(leaveReason(event("provider.quota"))).toBe("is out of quota")
    expect(leaveReason(event("provider.rate-limit"))).toBeUndefined()
    expect(leaveReason(event("provider.rate-limit", 5))).toBe("is rate limited")
    expect(leaveReason(event("provider.rate-limit", 2, 120_000))).toBe("is rate limited")
    expect(leaveReason(event("provider.internal", 4))).toBeUndefined()
    expect(leaveReason(event("provider.internal", 5))).toBe("keeps failing")
  })

  test("keeps the model for errors another model would not fix", () => {
    for (const type of ["provider.invalid-request", "provider.auth", "provider.transport", "provider.content-filter"])
      expect(leaveReason(event(type, 9))).toBeUndefined()
  })
})

describe("model fallback", () => {
  test("switches to the first available model and repeats the step at once", async () => {
    await withTemp(async (directory) => {
      const t = await setup(directory, {
        fallback: ["gone/a", "opencode/free#high", "local/m"],
        available: ["go/main", "opencode/free", "local/m"],
        current: "go/main",
      })
      expect(await t.fail("go/main", { type: "provider.go-limit" })).toEqual({ retry: true, delay: 0 })
      expect(t.switched).toEqual([
        {
          model: { providerID: "opencode", id: "free", variant: "high" },
          reason: "go/main reached its OpenCode Go usage limit",
        },
      ])
      // The fallback runs out too: the next one takes over instead of going back to a used-up model.
      expect(await t.fail("opencode/free", { type: "provider.free-limit" })).toEqual({ retry: true, delay: 0 })
      expect(t.session.model).toEqual({ providerID: "local", id: "m" })
      expect(await t.fail("local/m", { type: "provider.quota" })).toEqual({ retry: false })
      expect(t.switched).toHaveLength(2)
    })
  })

  test("works for a session that runs its agent's model and stores none itself", async () => {
    await withTemp(async (directory) => {
      const t = await setup(directory, { fallback: ["local/m"], available: ["local/m"] })
      expect(await t.fail("go/main", { type: "provider.quota" })).toEqual({ retry: true, delay: 0 })
      expect(t.session.model).toEqual({ providerID: "local", id: "m" })
    })
  })

  test("does nothing without a list of models, or for other errors", async () => {
    await withTemp(async (directory) => {
      const off = await setup(directory, { available: ["go/main", "local/m"], current: "go/main" })
      expect(await off.fail("go/main", { type: "provider.go-limit" })).toEqual({ retry: false })
      expect(off.switched).toEqual([])
    })
    await withTemp(async (directory) => {
      const on = await setup(directory, { fallback: ["local/m"], available: ["local/m"], current: "go/main" })
      expect(await on.fail("go/main", { type: "provider.auth" })).toEqual({ retry: false })
      expect(on.switched).toEqual([])
    })
  })

  test("follows a model the user picked while the request was failing", async () => {
    await withTemp(async (directory) => {
      const t = await setup(directory, {
        fallback: ["local/m"],
        available: ["local/m", "openai/picked"],
        current: "openai/picked",
      })
      expect(await t.fail("go/main", { type: "provider.go-limit" })).toEqual({ retry: true, delay: 0 })
      expect(t.switched).toEqual([])
    })
  })

  test("moves the session but does not resend a compaction, which is built for the old model", async () => {
    await withTemp(async (directory) => {
      const t = await setup(directory, { fallback: ["local/m"], available: ["local/m"], current: "go/main" })
      expect(await t.fail("go/main", { type: "provider.go-limit" }, { kind: "compaction" })).toEqual({ retry: false })
      expect(t.session.model).toEqual({ providerID: "local", id: "m" })
      expect(await t.fail("go/main", { type: "provider.go-limit" }, { kind: "compaction" })).toEqual({ retry: false })
      expect(t.switched).toHaveLength(1)
    })
  })
})
