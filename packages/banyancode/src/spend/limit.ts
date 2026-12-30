export const MAX_SPENDING_LIMIT = 10_000

export interface Override {
  readonly limit: number | null
}

export interface Resolved {
  readonly limit: number | null
  readonly source: "session" | "config" | "none"
}

export interface SessionCost {
  readonly id: string
  readonly parentID?: string
  readonly cost: number
}

export const configLimit = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) && value > 0 ? value : null

export const resolveLimit = (config: unknown, override: Override | undefined): Resolved => {
  if (override !== undefined) return { limit: override.limit, source: "session" }
  const limit = configLimit(config)
  return limit === null ? { limit: null, source: "none" } : { limit, source: "config" }
}

export const parseOverride = (value: unknown): Override | undefined => {
  if (typeof value !== "object" || value === null || !("limit" in value)) return undefined
  const limit = (value as { readonly limit: unknown }).limit
  if (limit === null) return { limit: null }
  return typeof limit === "number" && Number.isFinite(limit) && limit > 0 ? { limit } : undefined
}

export type LimitValidation =
  | { readonly ok: true; readonly value: number | null | undefined }
  | { readonly ok: false; readonly error: string }

export const validateLimit = (value: number | null | undefined, useDefault?: boolean): LimitValidation => {
  if (useDefault === true) return { ok: true, value: undefined }
  if (value === undefined)
    return {
      ok: false,
      error: "A limit is required. Send a number, null for no limit, or useDefault to clear the session override.",
    }
  if (value === null) return { ok: true, value: null }
  if (!Number.isFinite(value)) return { ok: false, error: "The limit must be a finite number of US dollars." }
  if (value <= 0) return { ok: false, error: "The limit must be above 0. Send null for no limit for this session." }
  if (value > MAX_SPENDING_LIMIT) return { ok: false, error: `The limit must be at most $${MAX_SPENDING_LIMIT}.` }
  return { ok: true, value }
}

export const formatMoney = (value: number): string => `$${value.toFixed(2)}`

export const parseAmount = (text: unknown): number | null => {
  if (typeof text !== "string") return null
  const trimmed = text.trim().replace(/^\$/, "").trim()
  if (!/^(?:\d+(?:\.\d*)?|\.\d+)$/.test(trimmed)) return null
  const value = Number(trimmed)
  return Number.isFinite(value) && value > 0 ? value : null
}

export const raisedLimit = (limit: number, step: number, spent: number): number => {
  const raised = limit + step
  if (raised > spent) return raised
  return (Math.floor(spent / step) + 1) * step
}

export const rootOf = (sessions: ReadonlyArray<SessionCost>, sessionID: string): string => {
  const byID = new Map(sessions.map((session) => [session.id, session]))
  let current = byID.get(sessionID) ?? { id: sessionID, cost: 0 }
  const seen = new Set<string>([current.id])
  while (current.parentID !== undefined && !seen.has(current.parentID)) {
    const parent = byID.get(current.parentID)
    if (parent === undefined) return current.parentID
    seen.add(parent.id)
    current = parent
  }
  return current.id
}

export const spentOf = (sessions: ReadonlyArray<SessionCost>, rootID: string): number => {
  const children = new Map<string, Array<SessionCost>>()
  for (const session of sessions) {
    if (session.parentID === undefined) continue
    const list = children.get(session.parentID) ?? []
    list.push(session)
    children.set(session.parentID, list)
  }
  let total = 0
  const queue = [rootID]
  const seen = new Set<string>()
  const byID = new Map(sessions.map((session) => [session.id, session]))
  while (queue.length > 0) {
    const id = queue.shift() as string
    if (seen.has(id)) continue
    seen.add(id)
    const session = byID.get(id)
    if (session !== undefined && Number.isFinite(session.cost)) total += session.cost
    for (const child of children.get(id) ?? []) queue.push(child.id)
  }
  return total
}

export type AnswerDecision =
  | { readonly type: "raise"; readonly limit: number }
  | { readonly type: "none" }
  | { readonly type: "stop" }
  | { readonly type: "retry"; readonly reason: string }

export const decideAnswer = (
  value: unknown,
  input: { readonly limit: number; readonly spent: number; readonly step: number },
): AnswerDecision => {
  if (value === "raise") return { type: "raise", limit: raisedLimit(input.limit, input.step, input.spent) }
  if (value === "none") return { type: "none" }
  if (value === "stop") return { type: "stop" }
  const amount = parseAmount(value)
  if (amount === null) return { type: "retry", reason: "That amount is not a number." }
  if (amount <= input.spent)
    return { type: "retry", reason: `That amount is not above the ${formatMoney(input.spent)} already spent.` }
  return { type: "raise", limit: amount }
}

export const questionTitle = (limit: number, spent: number, reason?: string): string =>
  `${reason === undefined ? "" : `${reason} `}This session has spent ${formatMoney(spent)} of its ${formatMoney(limit)} limit. Agents are waiting.`
