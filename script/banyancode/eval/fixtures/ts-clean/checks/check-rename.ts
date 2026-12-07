import { Cart } from "../cart"
import { summarize } from "../report"

const prototype = Cart.prototype as unknown as Record<string, unknown>
if ("formatTotal" in prototype) throw new Error("Cart.formatTotal still exists")
if (typeof prototype.renderTotal !== "function") throw new Error("Cart.renderTotal is missing")

const cart = new Cart()
cart.addItem("apple", 2.5, 2)
if (summarize(cart) !== "1 items, $5.00") throw new Error(`summarize returned ${summarize(cart)}`)

console.log("ok")
