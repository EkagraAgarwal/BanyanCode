import { Cart } from "../cart"

const cart = new Cart()
cart.addItem("apple", 10)

for (const percent of [-1, 101]) {
  let rejected = false
  try {
    cart.applyDiscount(percent)
  } catch (error) {
    rejected = error instanceof RangeError
  }
  if (!rejected) throw new Error(`applyDiscount(${percent}) did not raise RangeError`)
}

console.log("ok")
