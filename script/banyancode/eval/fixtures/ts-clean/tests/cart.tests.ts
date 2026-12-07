import { describe, expect, test } from "bun:test"
import { Cart } from "../cart"

describe("Cart", () => {
  test("empty total", () => {
    expect(new Cart().total()).toBe(0)
  })

  test("total", () => {
    const cart = new Cart()
    cart.addItem("apple", 2.5, 2)
    expect(cart.total()).toBe(5)
  })

  test("discount", () => {
    const cart = new Cart()
    cart.addItem("apple", 100)
    expect(cart.applyDiscount(10)).toBe(90)
  })
})
