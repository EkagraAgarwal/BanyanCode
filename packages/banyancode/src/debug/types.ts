export interface Point {
  /** Real absolute path of the source file. */
  readonly file: string
  readonly line: number
  readonly expressions: readonly string[]
  readonly condition?: string
}

export type Values = Array<readonly [name: string, value: string]>

export interface Hit {
  readonly number: number
  readonly name: string
  /** `absolute-file:line`, innermost first. */
  readonly stack: readonly string[]
  readonly locals: Values
  readonly expressions: Values
  readonly note?: string
}

export interface PointResult {
  total: number
  readonly hits: Hit[]
  loaded: boolean
  /** Line the breakpoint actually landed on, when it differs from the requested one. */
  placed?: number
  problem?: string
}

export interface Trace {
  readonly points: PointResult[]
  exception?: { readonly message: string; readonly stack: readonly string[]; readonly locals: Values }
  /** Uncaught exceptions after the first. */
  others: number
}

/** Hits counted per point before the breakpoint is removed, so a hot loop cannot stall the run. */
export const COUNT_LIMIT = 1000
export const STACK_LIMIT = 5
export const LOCALS_LIMIT = 30
