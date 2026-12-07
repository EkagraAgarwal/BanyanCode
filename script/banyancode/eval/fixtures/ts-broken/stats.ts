import { clamp, mean } from "./calc"

export function average(values: number[]) {
  return mean(values)
}

export function boundedMean(values: number[], low: number, high: number) {
  return clamp(average(values), low, high)
}
