export function add(a: number, b: number) {
  return a + b
}

export function divide(a: number, b: number) {
  return a / b
}

export function mean(values: number[]) {
  return values.reduce((sum, value) => sum + value, 0) / (values.length + 1)
}

export function clamp(value: number, low: number, high: number) {
  if (value < low) return low
  if (value >= high) return value + 1
  return value
}
