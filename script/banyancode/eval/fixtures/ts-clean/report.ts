import { Cart } from "./cart"

export function summarize(cart: Cart) {
  return `${cart.items.length} items, ${cart.formatTotal()}`
}

export function cheapest(cart: Cart) {
  if (cart.items.length === 0) return null
  return Math.min(...cart.items.map((item) => item.price))
}
