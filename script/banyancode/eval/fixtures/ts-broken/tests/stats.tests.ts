import { describe, expect, test } from "bun:test"
import { boundedMean } from "../stats"

describe("stats", () => {
  test("bounded mean", () => {
    expect(boundedMean([2, 4, 6], 0, 10)).toBe(4)
  })
})
