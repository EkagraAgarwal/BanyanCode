import { describe, expect, test } from "bun:test"
import { Cart } from "../cart"
import { cheapest, summarize } from "../report"

describe("report", () => {
  test("summarize", () => {
    const cart = new Cart()
    cart.addItem("apple", 2.5, 2)
    expect(summarize(cart)).toBe("1 items, $5.00")
  })

  test("cheapest", () => {
    const cart = new Cart()
    cart.addItem("apple", 2.5)
    cart.addItem("pear", 1.5)
    expect(cheapest(cart)).toBe(1.5)
  })
})
