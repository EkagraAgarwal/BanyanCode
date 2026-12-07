import { describe, expect, test } from "bun:test"
import { add, clamp, divide, mean } from "../calc"

describe("calc", () => {
  test("add", () => {
    expect(add(2, 3)).toBe(5)
  })

  test("divide", () => {
    expect(divide(6, 3)).toBe(2)
  })

  test("divide by zero", () => {
    expect(() => divide(1, 0)).toThrow(RangeError)
  })

  test("mean", () => {
    expect(mean([2, 4, 6])).toBe(4)
  })

  test("clamp bounds", () => {
    expect(clamp(5, 0, 10)).toBe(5)
    expect(clamp(-1, 0, 10)).toBe(0)
    expect(clamp(11, 0, 10)).toBe(10)
  })
})
