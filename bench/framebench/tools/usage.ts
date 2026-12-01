import { record } from "./common"

function parsed(line: string): unknown {
  try {
    return JSON.parse(line)
  } catch {
    return null // Diagnostics and a truncated last NDJSON line aren't events.
  }
}

function number(value: unknown) {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null
}

function summarize(parts: Record<string, unknown>[]) {
  const sum = (values: (number | null)[]) =>
    values.length && values.every((x) => x !== null)
      ? values.reduce<number>((total, value) => total + (value ?? 0), 0)
      : null
  const tokens = parts.map((part) => {
    const t = record(part.tokens)
    const cache = record(t.cache)
    return (
      sum([number(t.input), number(t.output), number(t.reasoning), number(cache.read), number(cache.write)]) ??
      number(t.total)
    )
  })
  return {
    steps: parts.length,
    tokens: sum(tokens),
    costUSD: sum(parts.map((part) => number(part.cost))),
    safeguards: safeguards(parts),
  }
}

/**
 * Provider safeguard events per run: refusals (finish content-filter or a
 * refusal category), model fallbacks, and every model that actually served a
 * step. BanyanCode 26.12+ records these as `outcome` on each step; older
 * harness output simply yields zero events and an empty served list.
 */
function safeguards(parts: Record<string, unknown>[]) {
  const categories: Record<string, number> = {}
  const served = new Set<string>()
  const outcomes = parts.map((part) => ({ part, outcome: record(part.outcome) }))
  const refusals = outcomes.filter(({ part, outcome }) => {
    const finish = part.finish ?? part.reason
    const category = typeof outcome.refusalCategory === "string" ? outcome.refusalCategory : undefined
    const fallbackCategory = record(record(outcome.fallback).trigger).category
    if (typeof outcome.servedModel === "string") served.add(outcome.servedModel)
    const named = category ?? (typeof fallbackCategory === "string" ? fallbackCategory : undefined)
    if (named !== undefined) categories[named] = (categories[named] ?? 0) + 1
    return finish === "content-filter" || category !== undefined
  }).length
  const fallbacks = outcomes.filter(({ outcome }) => outcome.fallback !== undefined && outcome.fallback !== null).length
  return { refusals, fallbacks, categories, servedModels: [...served].sort() }
}

export async function sessionLog(path: string) {
  const file = Bun.file(path)
  const steps = new Map<string, Record<string, unknown>>()
  const state: { streamError: boolean; sessionID: string | null } = { streamError: false, sessionID: null }
  let pending = ""
  const readLine = (line: string) => {
    const row = record(parsed(line))
    if (typeof row.sessionID === "string" && /^ses_[\w-]+$/.test(row.sessionID)) state.sessionID ??= row.sessionID
    if (state.sessionID === null || row.sessionID !== state.sessionID) return
    if (row.type === "error") state.streamError = true
    if (row.type !== "step_finish") return
    const part = record(row.part)
    const key = part.messageID ?? part.id
    if (typeof key === "string") steps.set(key, part)
  }
  if (await file.exists()) {
    for await (const chunk of file.stream().pipeThrough(new TextDecoderStream())) {
      const lines = (pending + chunk).split("\n")
      pending = lines.pop() ?? ""
      lines.forEach(readLine)
    }
    readLine(pending)
  }
  return { ...state, effort: steps.size ? { source: "stream", ...summarize([...steps.values()]) } : null }
}

export function exportUsage(value: string, sessionID: string) {
  const data = record(parsed(value))
  if (record(data.info).id !== sessionID || !Array.isArray(data.messages)) return null
  const steps = data.messages.flatMap((entry: unknown) => {
    const row = record(entry)
    if (row.type === "assistant" && (row.tokens !== undefined || row.cost !== undefined || row.finish !== undefined))
      return [row]
    if (record(row.info).role !== "assistant" || !Array.isArray(row.parts)) return []
    return row.parts.map(record).filter((part) => part.type === "step-finish")
  })
  return steps.length ? { source: "export", ...summarize(steps) } : null
}
