import { describe, expect, test } from "bun:test"
import { Effect } from "effect"
import * as Yolo from "../../src/yolo/yolo.js"
import { callHook, configFor, makeContext, withTemp } from "../gateway/harness.js"

const setup = async (directory: string, values: Record<string, unknown>) => {
  const config = await configFor(directory, values)
  const harness = makeContext(directory)
  await Effect.runPromise(Effect.scoped(Yolo.register(harness.ctx, { config })))
  return harness
}

const evaluate = (effect: "allow" | "deny" | "ask") => ({
  sessionID: "ses_a",
  agent: "build",
  action: "shell",
  resources: ["rm -rf build"],
  effect,
})

describe("yolo and lean agents", () => {
  test("never overrides a deny for a lean agent", async () => {
    await withTemp(async (directory) => {
      const harness = await setup(directory, { banyancode_yolo_mode: true })
      const deny = { ...evaluate("deny"), agent: "worker-local" }
      await Effect.runPromise(callHook(harness.permission.get("evaluate"), deny))
      expect(deny.effect).toBe("deny")
    })
  })

  test("never overrides a deny for an agent configured as lean", async () => {
    await withTemp(async (directory) => {
      const harness = await setup(directory, {
        banyancode_yolo_mode: true,
        agent: { coder: { profile: "lean" } },
      })
      const deny = { ...evaluate("deny"), agent: "coder" }
      await Effect.runPromise(callHook(harness.permission.get("evaluate"), deny))
      expect(deny.effect).toBe("deny")
      // The same deny is still bypassed for a default-profile agent.
      const build = evaluate("deny")
      await Effect.runPromise(callHook(harness.permission.get("evaluate"), build))
      expect(build.effect).toBe("allow")
    })
  })

  test("still allows asks for a lean agent", async () => {
    await withTemp(async (directory) => {
      const harness = await setup(directory, { banyancode_yolo_mode: true })
      const ask = { ...evaluate("ask"), agent: "worker-local" }
      await Effect.runPromise(callHook(harness.permission.get("evaluate"), ask))
      expect(ask.effect).toBe("allow")
    })
  })
})
