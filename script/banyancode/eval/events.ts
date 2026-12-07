export type TokenTotals = {
  input: number
  output: number
  reasoning: number
  cacheRead: number
  cacheWrite: number
  total: number
}

export type ToolCall = {
  name: string
  status: string
}

export type ParsedRun = {
  events: number
  steps: number
  tools: ToolCall[]
  toolsUsed: string[]
  texts: string[]
  answer: string
  tokens: TokenTotals
  errors: string[]
}

export function emptyTokens(): TokenTotals {
  return { input: 0, output: 0, reasoning: 0, cacheRead: 0, cacheWrite: 0, total: 0 }
}

/**
 * Reads the line-delimited JSON that `banyancode run --format json` writes.
 * Unknown lines and unknown event types are ignored so a version skew shows up
 * as missing measurements, not as a parse failure.
 */
export function parseEventStream(output: string): ParsedRun {
  const parsed: ParsedRun = {
    events: 0,
    steps: 0,
    tools: [],
    toolsUsed: [],
    texts: [],
    answer: "",
    tokens: emptyTokens(),
    errors: [],
  }
  const stepIDs = new Set<string>()

  for (const line of output.split(/\r?\n/)) {
    const trimmed = line.trim()
    if (!trimmed.startsWith("{")) continue
    let event: unknown
    try {
      event = JSON.parse(trimmed)
    } catch {
      continue
    }
    if (!isRecord(event)) continue
    parsed.events++
    const type = typeof event.type === "string" ? event.type : ""
    const part = isRecord(event.part) ? event.part : undefined

    if (type === "step_start" || type === "step_finish") {
      const messageID = part && typeof part.messageID === "string" ? part.messageID : undefined
      stepIDs.add(messageID ?? `${type}:${parsed.events}`)
      if (type === "step_finish" && part) addTokens(parsed.tokens, part.tokens)
      continue
    }

    if (type === "text" && part && typeof part.text === "string") {
      parsed.texts.push(part.text)
      continue
    }

    if (type === "tool_use" && part) {
      const state = isRecord(part.state) ? part.state : undefined
      const tool: ToolCall = {
        name: typeof part.tool === "string" ? part.tool : "tool",
        status: state && typeof state.status === "string" ? state.status : "unknown",
      }
      parsed.tools.push(tool)
      if (!parsed.toolsUsed.includes(tool.name)) parsed.toolsUsed.push(tool.name)
      for (const nested of nestedTools(state)) {
        parsed.tools.push(nested)
        if (!parsed.toolsUsed.includes(nested.name)) parsed.toolsUsed.push(nested.name)
      }
      continue
    }

    if (type === "error") {
      const error = isRecord(event.error) ? event.error : undefined
      parsed.errors.push(error && typeof error.message === "string" ? error.message : "unknown error")
    }
  }

  parsed.steps = stepIDs.size
  parsed.answer = parsed.texts.join("\n").trim()
  return parsed
}

function nestedTools(state: Record<string, unknown> | undefined): ToolCall[] {
  if (!state) return []
  const metadata = isRecord(state.metadata) ? state.metadata : undefined
  const inner = metadata && isRecord(metadata.metadata) ? metadata.metadata.toolCalls : undefined
  const calls = Array.isArray(metadata?.toolCalls) ? metadata.toolCalls : Array.isArray(inner) ? inner : []
  return calls.flatMap((call) => {
    if (!isRecord(call) || typeof call.tool !== "string") return []
    return [{ name: call.tool, status: typeof call.status === "string" ? call.status : "unknown" }]
  })
}

function addTokens(total: TokenTotals, value: unknown) {
  if (!isRecord(value)) return
  total.input += number(value.input)
  total.output += number(value.output)
  total.reasoning += number(value.reasoning)
  const cache = isRecord(value.cache) ? value.cache : {}
  total.cacheRead += number(cache.read)
  total.cacheWrite += number(cache.write)
  total.total = total.input + total.output + total.reasoning + total.cacheRead + total.cacheWrite
}

function number(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
}
