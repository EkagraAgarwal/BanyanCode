const calc = (await import("../calc")) as unknown as {
  multiply?: (a: number, b: number) => number
}

if (typeof calc.multiply !== "function") throw new Error("multiply is missing")
if (calc.multiply(6, 7) !== 42) throw new Error("multiply(6, 7) must be 42")
if (calc.multiply(-2, 3) !== -6) throw new Error("multiply(-2, 3) must be -6")

console.log("ok")
