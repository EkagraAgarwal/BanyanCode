import { Cart } from "../cart"

const cart = new Cart()
cart.addItem("a", 0.1)
cart.addItem("b", 0.2)

if (cart.total() !== 0.3) throw new Error(`total should round to cents, got ${cart.total()}`)

console.log("ok")
