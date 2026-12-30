import { describe, expect, test } from "bun:test"
import {
  configLimit,
  decideAnswer,
  formatMoney,
  parseAmount,
  parseOverride,
  questionTitle,
  raisedLimit,
  resolveLimit,
  rootOf,
  spentOf,
  validateLimit,
} from "../../src/spend/limit.js"

describe("resolveLimit", () => {
  test("uses the config value when there is no override", () => {
    expect(resolveLimit(5, undefined)).toEqual({ limit: 5, source: "config" })
  })

  test("treats 0, negative and non-finite config values as no limit", () => {
    for (const value of [0, -1, Number.NaN, Number.POSITIVE_INFINITY, "5", undefined, null])
      expect(resolveLimit(value, undefined)).toEqual({ limit: null, source: "none" })
    expect(configLimit(2.5)).toBe(2.5)
  })

  test("a session override always wins, including an explicit no limit", () => {
    expect(resolveLimit(5, { limit: 9 })).toEqual({ limit: 9, source: "session" })
    expect(resolveLimit(5, { limit: null })).toEqual({ limit: null, source: "session" })
    expect(resolveLimit(undefined, { limit: 3 })).toEqual({ limit: 3, source: "session" })
  })
})

describe("parseOverride", () => {
  test("reads stored overrides and rejects anything else", () => {
    expect(parseOverride({ limit: 4 })).toEqual({ limit: 4 })
    expect(parseOverride({ limit: null })).toEqual({ limit: null })
    expect(parseOverride({ limit: 0 })).toBeUndefined()
    expect(parseOverride({ limit: "4" })).toBeUndefined()
    expect(parseOverride({})).toBeUndefined()
    expect(parseOverride(undefined)).toBeUndefined()
    expect(parseOverride("spend")).toBeUndefined()
  })
})

describe("validateLimit", () => {
  test("accepts a positive finite limit up to the maximum, null, and useDefault", () => {
    expect(validateLimit(5)).toEqual({ ok: true, value: 5 })
    expect(validateLimit(10_000)).toEqual({ ok: true, value: 10_000 })
    expect(validateLimit(null)).toEqual({ ok: true, value: null })
    expect(validateLimit(undefined, true)).toEqual({ ok: true, value: undefined })
    expect(validateLimit(5, true)).toEqual({ ok: true, value: undefined })
  })

  test("rejects missing, non-positive, non-finite and over-maximum limits", () => {
    for (const value of [undefined, 0, -2, Number.NaN, Number.POSITIVE_INFINITY, 10_001]) {
      const result = validateLimit(value)
      expect(result.ok).toBe(false)
      if (!result.ok) expect(result.error.length).toBeGreaterThan(0)
    }
  })
})

describe("raisedLimit", () => {
  test("adds the step to the current limit", () => {
    expect(raisedLimit(5, 5, 5.03)).toBe(10)
    expect(raisedLimit(10, 5, 9.99)).toBe(15)
  })

  test("rounds spent up to the next multiple of the step when the raise is still spent", () => {
    expect(raisedLimit(5, 5, 12)).toBe(15)
    expect(raisedLimit(5, 5, 10)).toBe(15)
    expect(raisedLimit(5, 2, 6.5)).toBe(7)
    expect(raisedLimit(5, 2, 7.5)).toBe(8)
  })
})

describe("parseAmount", () => {
  test("parses plain and dollar amounts", () => {
    expect(parseAmount("12")).toBe(12)
    expect(parseAmount("$12")).toBe(12)
    expect(parseAmount(" 12.50 ")).toBe(12.5)
    expect(parseAmount("$ 3")).toBe(3)
    expect(parseAmount(".5")).toBe(0.5)
  })

  test("rejects anything that is not a positive number", () => {
    for (const value of ["", "abc", "-3", "0", "$", "1,000", "12.5.5", 12, undefined, null])
      expect(parseAmount(value)).toBeNull()
  })
})

describe("tree sums", () => {
  const sessions = [
    { id: "root", cost: 3 },
    { id: "child", parentID: "root", cost: 2.5 },
    { id: "grandchild", parentID: "child", cost: 1 },
    { id: "other", cost: 100 },
    { id: "other-child", parentID: "other", cost: 50 },
  ]

  test("spent is the root plus every descendant, and nothing else", () => {
    expect(spentOf(sessions, "root")).toBe(6.5)
    expect(spentOf(sessions, "other")).toBe(150)
    expect(spentOf(sessions, "missing")).toBe(0)
  })

  test("the root is found by walking parents, even past a missing parent", () => {
    expect(rootOf(sessions, "grandchild")).toBe("root")
    expect(rootOf(sessions, "root")).toBe("root")
    expect(rootOf([{ id: "a", parentID: "gone", cost: 1 }], "a")).toBe("gone")
    expect(rootOf(sessions, "unknown")).toBe("unknown")
  })
})

describe("decideAnswer", () => {
  test("raise, none and stop map to their outcomes", () => {
    expect(decideAnswer("raise", { limit: 5, spent: 5.5, step: 5 })).toEqual({ type: "raise", limit: 10 })
    expect(decideAnswer("raise", { limit: 5, spent: 12, step: 5 })).toEqual({ type: "raise", limit: 15 })
    expect(decideAnswer("none", { limit: 5, spent: 5.5, step: 5 })).toEqual({ type: "none" })
    expect(decideAnswer("stop", { limit: 5, spent: 5.5, step: 5 })).toEqual({ type: "stop" })
  })

  test("a typed amount above spent becomes the limit", () => {
    expect(decideAnswer("12", { limit: 5, spent: 5.5, step: 5 })).toEqual({ type: "raise", limit: 12 })
    expect(decideAnswer("$12.50", { limit: 5, spent: 5.5, step: 5 })).toEqual({ type: "raise", limit: 12.5 })
  })

  test("a typed amount that is not above spent, or not a number, asks again with a reason", () => {
    expect(decideAnswer("5", { limit: 5, spent: 5.5, step: 5 })).toEqual({
      type: "retry",
      reason: "That amount is not above the $5.50 already spent.",
    })
    expect(decideAnswer("lots", { limit: 5, spent: 5.5, step: 5 })).toEqual({
      type: "retry",
      reason: "That amount is not a number.",
    })
  })
})

describe("copy", () => {
  test("amounts always show two decimals and the title is plain", () => {
    expect(formatMoney(5)).toBe("$5.00")
    expect(formatMoney(5.03)).toBe("$5.03")
    expect(questionTitle(5, 5.03)).toBe("This session has spent $5.03 of its $5.00 limit. Agents are waiting.")
    expect(questionTitle(5, 5.03, "That amount is not a number.")).toBe(
      "That amount is not a number. This session has spent $5.03 of its $5.00 limit. Agents are waiting.",
    )
  })
})
