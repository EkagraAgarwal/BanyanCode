import { describe, expect, test } from "bun:test"
import { rateLimitMessage } from "../../src/util/rate-limit"

const free = [{ input: 0, output: 0 }]
const paid = [{ input: 1, output: 2 }]
const model = (providerID: string, id: string, name: string, cost: typeof free, extra = {}) => ({
  providerID,
  id,
  name,
  cost,
  enabled: true,
  status: "active",
  ...extra,
})

const stub = model("stub", "stub-model", "Stub Model", paid)
const deepseek = model("opencode", "deepseek-v4.1-flash-free", "DeepSeek V4.1 Flash Free", free)
const muse = model("opencode", "muse-ember-1.1-free", "Muse Ember 1.1 Free", free)
const rateLimit = { type: "provider.rate-limit", message: "Rate limit reached for requests" }

describe("rateLimitMessage", () => {
  test("leaves other errors to the caller", () => {
    expect(
      rateLimitMessage({
        error: { type: "provider.auth", message: "Invalid API key" },
        model: stub,
        models: [stub],
        command: "/models",
      }),
    ).toBeUndefined()
  })

  test("names the rate limited model and how to switch in the TUI", () => {
    expect(rateLimitMessage({ error: rateLimit, model: stub, models: [stub, deepseek], command: "/models" })).toBe(
      "Stub Model is rate limited. Wait a minute and retry, or switch model with /models.",
    )
  })

  test("uses model IDs and --model in run", () => {
    expect(rateLimitMessage({ error: rateLimit, model: stub, models: [stub], command: "--model" })).toBe(
      "stub/stub-model is rate limited. Wait a minute and retry, or rerun with --model <provider/model>.",
    )
  })

  test("suggests another enabled free OpenCode model when a free one is limited", () => {
    const models = [
      deepseek,
      model("opencode", "big-pickle", "Big Pickle", free, { enabled: false }),
      model("opencode", "old-free", "Old Free", free, { status: "deprecated" }),
      model("opencode", "paid", "Paid", paid),
      model("other", "free-elsewhere", "Free Elsewhere", free),
      muse,
    ]
    expect(rateLimitMessage({ error: rateLimit, model: deepseek, models, command: "/models" })).toBe(
      "DeepSeek V4.1 Flash Free is rate limited. Wait a minute and retry, or switch to Muse Ember 1.1 Free with /models.",
    )
    expect(rateLimitMessage({ error: rateLimit, model: deepseek, models, command: "--model" })).toBe(
      "opencode/deepseek-v4.1-flash-free is rate limited. Wait a minute and retry, or rerun with --model opencode/muse-ember-1.1-free.",
    )
  })

  test("does not offer a free model for a paid one", () => {
    const paidOpencode = model("opencode", "paid", "Paid", paid)
    expect(
      rateLimitMessage({ error: rateLimit, model: paidOpencode, models: [paidOpencode, muse], command: "/models" }),
    ).toBe("Paid is rate limited. Wait a minute and retry, or switch model with /models.")
  })

  test("follows the provider's retry-after", () => {
    const at = (retryAfterMs: number) =>
      rateLimitMessage({ error: { ...rateLimit, retryAfterMs }, model: stub, models: [stub], command: "/models" })
    expect(at(30_000)).toStartWith("Stub Model is rate limited. Wait 30s and retry")
    expect(at(5 * 60_000)).toStartWith("Stub Model is rate limited. Wait 5 min and retry")
  })

  test("keeps the provider's words for an exhausted quota", () => {
    expect(
      rateLimitMessage({
        error: { type: "provider.quota", message: "You exceeded your current quota, check your plan" },
        model: stub,
        models: [stub],
        command: "/models",
      }),
    ).toBe("Stub Model is out of quota: You exceeded your current quota, check your plan. Switch model with /models.")
  })

  test("falls back to the model ID when the model is no longer listed", () => {
    const ref = { providerID: "stub", id: "stub-model" }
    expect(rateLimitMessage({ error: rateLimit, model: ref, models: [], command: "/models" })).toBe(
      "stub/stub-model is rate limited. Wait a minute and retry, or switch model with /models.",
    )
  })
})
