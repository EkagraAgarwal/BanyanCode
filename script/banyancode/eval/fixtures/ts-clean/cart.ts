export type Item = {
  name: string
  price: number
  qty: number
}

export class Cart {
  items: Item[] = []

  addItem(name: string, price: number, qty = 1) {
    this.items.push({ name, price, qty })
  }

  total() {
    return this.items.reduce((sum, item) => sum + item.price * item.qty, 0)
  }

  formatTotal() {
    return `$${this.total().toFixed(2)}`
  }

  applyDiscount(percent: number) {
    return this.total() * (1 - percent / 100)
  }
}
