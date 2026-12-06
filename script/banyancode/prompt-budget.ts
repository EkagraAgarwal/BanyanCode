#!/usr/bin/env bun
// Phase 0 item 0.5: measure exactly what BanyanCode sends to a model for one agent turn.
//
// Usage: bun script/banyancode/prompt-budget.ts --agent <name> [--dir <project dir>] [--bin <executable>]
//          [--prompt "<task text>"] [--tokenize-url http://host:port/tokenize] [--max-tokens N] [--json]
//
// A dummy OpenAI-compatible endpoint records the request, the CLI runs one turn against it, and the
// report splits the system prompt into sections and sizes every tool description and schema.
//
// Exit codes: 0 = report printed, 1 = bad arguments, failed run, no request, or --max-tokens exceeded.
import path from "node:path"

export const DEFAULT_BIN = "banyancode"
export const DEFAULT_PROMPT = "Reply with done."
export const DUMMY_MODEL = "budget/dummy"
export const DUMMY_MODEL_ID = "dummy"
export const RUN_TIMEOUT_MS = 180_000

export type Measured = {
  chars: number
  tokens: number
}

export type CountTokens = (text: string) => Promise<number>

export type Options = {
  agent: string
  dir: string
  bin: string
  prompt: string
  tokenizeUrl?: string
  maxTokens?: number
  json: boolean
}

export type ChatMessage = {
  role?: string
  content?: unknown
  [key: string]: unknown
}

export type ToolLike = {
  name?: string
  description?: string
  parameters?: unknown
  function?: { name?: string; description?: string; parameters?: unknown }
  [key: string]: unknown
}

export type ChatRequest = {
  model?: string
  messages?: ChatMessage[]
  tools?: ToolLike[]
  stream?: boolean
  [key: string]: unknown
}

export type Section = {
  label: string
  text: string
}

export type ToolSize = Measured & {
  name: string
  description: Measured
  schema: Measured
}

export type BudgetReport = {
  agent: string
  model?: string
  estimated: boolean
  sections: Array<Measured & { label: string }>
  tools: ToolSize[]
  messages: Array<Measured & { role: string }>
  totals: {
    system: Measured
    tools: Measured
    messages: Measured
    grand: Measured
  }
}

const VALUE_FLAGS = ["--agent", "--dir", "--bin", "--prompt", "--tokenize-url", "--max-tokens"] as const

export function parseArgs(argv: readonly string[] = process.argv.slice(2)): Options {
  let agent: string | undefined
  let dir = process.cwd()
  let bin = DEFAULT_BIN
  let prompt = DEFAULT_PROMPT
  let tokenizeUrl: string | undefined
  let maxTokens: number | undefined
  let json = false

  for (let index = 0; index < argv.length; index++) {
    const flag = argv[index]
    if (flag === "--json") {
      json = true
      continue
    }
    if (!VALUE_FLAGS.includes(flag as (typeof VALUE_FLAGS)[number])) throw new Error(`unknown argument: ${flag}`)
    const value = argv[index + 1]
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`)
    if (flag === "--agent") agent = value
    if (flag === "--dir") dir = path.resolve(value)
    if (flag === "--bin") bin = value
    if (flag === "--prompt") prompt = value
    if (flag === "--tokenize-url") tokenizeUrl = value
    if (flag === "--max-tokens") {
      maxTokens = Number(value)
      if (!Number.isInteger(maxTokens) || maxTokens < 0) throw new Error("--max-tokens needs a non-negative integer")
    }
    index++
  }
  if (!agent) throw new Error("--agent is required")
  return { agent, dir, bin, prompt, tokenizeUrl, maxTokens, json }
}

const markdownHeading = /^#{1,3}\s+\S/
const xmlTagLine = /^<[A-Za-z][\w-]*(?:\s[^>]*)?>\s*$/

/** Splits one system prompt at markdown headings and standalone XML-ish tag lines. */
export function splitSystemSections(text: string): Section[] {
  const sections: Section[] = []
  let current: Section | undefined
  for (const line of text.split(/\r?\n/)) {
    if (markdownHeading.test(line) || xmlTagLine.test(line)) {
      if (current) sections.push(current)
      current = { label: line.trim(), text: line }
      continue
    }
    if (current) {
      current.text += `\n${line}`
      continue
    }
    if (line.trim()) current = { label: "(preamble)", text: line }
  }
  if (current) sections.push(current)
  return sections
}

/** Extracts text from a string or an OpenAI content-part array. */
export function messageText(content: unknown): string {
  if (typeof content === "string") return content
  if (!Array.isArray(content)) return ""
  return content
    .map((part: unknown) => {
      if (typeof part === "string") return part
      if (part !== null && typeof part === "object" && "text" in part && typeof part.text === "string") return part.text
      return ""
    })
    .filter((part) => part.length > 0)
    .join("\n")
}

export const toolCount = (request: ChatRequest): number => request.tools?.length ?? 0
export const requestChars = (request: ChatRequest): number => JSON.stringify(request).length

/** Most tools wins; a tie (including no tools at all) goes to the largest request. */
export function pickAgentRequest(requests: readonly ChatRequest[]): ChatRequest | undefined {
  if (requests.length === 0) return undefined
  return [...requests].sort((left, right) => toolCount(right) - toolCount(left) || requestChars(right) - requestChars(left))[0]
}

export async function sizeTool(tool: ToolLike, count: CountTokens): Promise<ToolSize> {
  const definition = tool.function ?? tool
  const name = definition.name ?? tool.name ?? "(unnamed)"
  const description = definition.description ?? tool.description ?? ""
  const schema = definition.parameters ?? tool.parameters
  const schemaText = schema === undefined ? "" : JSON.stringify(schema)
  const [descriptionTokens, schemaTokens] = await Promise.all([count(description), count(schemaText)])
  return {
    name,
    chars: description.length + schemaText.length,
    tokens: descriptionTokens + schemaTokens,
    description: { chars: description.length, tokens: descriptionTokens },
    schema: { chars: schemaText.length, tokens: schemaTokens },
  }
}

const measure = async (text: string, count: CountTokens): Promise<Measured> => ({ chars: text.length, tokens: await count(text) })

const sum = (items: readonly Measured[]): Measured => ({
  chars: items.reduce((total, item) => total + item.chars, 0),
  tokens: items.reduce((total, item) => total + item.tokens, 0),
})

export async function measureRequest(
  request: ChatRequest,
  count: CountTokens,
  estimated: boolean,
  agent: string,
): Promise<BudgetReport> {
  const messages = request.messages ?? []
  const systemText = messages.filter((message) => message.role === "system").map((message) => messageText(message.content)).join("\n")
  const sections = await Promise.all(
    splitSystemSections(systemText).map(async (section) => ({ ...(await measure(section.text, count)), label: section.label })),
  )
  const tools = await Promise.all((request.tools ?? []).map((tool) => sizeTool(tool, count)))
  const others = await Promise.all(
    messages
      .filter((message) => message.role !== "system")
      .map(async (message) => ({ ...(await measure(messageText(message.content), count)), role: message.role ?? "unknown" })),
  )
  const system = sum(sections)
  const toolTotals = sum(tools)
  const nonSystem = sum(others)
  const byTokens = <T extends Measured>(left: T, right: T) => right.tokens - left.tokens || right.chars - left.chars
  return {
    agent,
    model: request.model,
    estimated,
    sections: sections.sort(byTokens),
    tools: tools.sort(byTokens),
    messages: others.sort(byTokens),
    totals: { system, tools: toolTotals, messages: nonSystem, grand: sum([system, toolTotals, nonSystem]) },
  }
}

export const estimateTokens = (chars: number): number => Math.ceil(chars / 4)

export function makeCounter(url?: string): { count: CountTokens; estimated: boolean } {
  if (url === undefined) return { estimated: true, count: async (text) => estimateTokens(text.length) }
  return {
    estimated: false,
    count: async (text) => {
      if (text.length === 0) return 0
      const response = await fetch(url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ content: text }),
      })
      if (!response.ok) throw new Error(`tokenize endpoint ${url} returned ${response.status}`)
      const body: unknown = await response.json()
      if (body === null || typeof body !== "object" || !("tokens" in body) || !Array.isArray(body.tokens)) {
        throw new Error(`tokenize endpoint ${url} did not return a tokens array`)
      }
      return body.tokens.length
    },
  }
}

export const overBudget = (grand: Measured, maxTokens?: number): boolean =>
  maxTokens !== undefined && grand.tokens > maxTokens

export function sseCompletion(content = "done", model = DUMMY_MODEL_ID): string {
  const base = { id: "budget-dummy", object: "chat.completion.chunk", created: 0, model }
  const chunks = [
    { ...base, choices: [{ index: 0, delta: { role: "assistant", content }, finish_reason: null }] },
    { ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
    { ...base, choices: [], usage: { prompt_tokens: 0, completion_tokens: 1, total_tokens: 1 } },
  ]
  return `${chunks.map((chunk) => `data: ${JSON.stringify(chunk)}\n\n`).join("")}data: [DONE]\n\n`
}

export function inlineConfig(baseURL: string) {
  return {
    provider: {
      budget: {
        npm: "@ai-sdk/openai-compatible",
        options: { baseURL },
        models: {
          [DUMMY_MODEL_ID]: { tool_call: true, limit: { context: 131072, output: 32768 } },
        },
      },
    },
    agents: { title: { disabled: true } },
  }
}

export type Recorder = {
  requests: ChatRequest[]
  url: string
  stop: () => void
}

export function startDummy(): Recorder {
  const requests: ChatRequest[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      const pathname = new URL(request.url).pathname
      // openai-compatible appends /chat/completions to baseURL; other clients include /v1 themselves.
      if (request.method === "GET" && (pathname === "/v1/models" || pathname === "/models")) {
        return Response.json({
          object: "list",
          data: [{ id: DUMMY_MODEL_ID, object: "model", created: 0, owned_by: "budget" }],
        })
      }
      if (request.method === "POST" && (pathname === "/v1/chat/completions" || pathname === "/chat/completions")) {
        const body: unknown = await request.json()
        if (body === null || typeof body !== "object") return new Response("invalid body", { status: 400 })
        const chat = body as ChatRequest
        requests.push(chat)
        if (chat.stream) return new Response(sseCompletion(), { headers: { "content-type": "text/event-stream" } })
        return Response.json({
          id: "budget-dummy",
          object: "chat.completion",
          created: 0,
          model: chat.model ?? DUMMY_MODEL_ID,
          choices: [{ index: 0, message: { role: "assistant", content: "done" }, finish_reason: "stop" }],
          usage: { prompt_tokens: 0, completion_tokens: 1, total_tokens: 1 },
        })
      }
      return new Response(`not found: ${pathname}`, { status: 404 })
    },
  })
  return { requests, url: `http://127.0.0.1:${server.port}`, stop: () => server.stop(true) }
}

export async function runTurn(options: Options, baseURL: string): Promise<{ exitCode: number; stdout: string; stderr: string }> {
  const content = JSON.stringify(inlineConfig(baseURL))
  const child = Bun.spawn([options.bin, "run", "--agent", options.agent, "-m", DUMMY_MODEL, "--standalone", options.prompt], {
    cwd: options.dir,
    env: {
      ...process.env,
      BANYANCODE_CONFIG_CONTENT: content,
      OPENCODE_CONFIG_CONTENT: content,
      BANYANCODE_DISABLE_MODELS_FETCH: "1",
      OPENCODE_DISABLE_MODELS_FETCH: "1",
    },
    stdout: "pipe",
    stderr: "pipe",
    signal: AbortSignal.timeout(RUN_TIMEOUT_MS),
  })
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  return { exitCode, stdout, stderr }
}

const pad = (value: string, width: number) => value.padEnd(width)

export function formatTable(report: BudgetReport): string {
  const unit = report.estimated ? "TOKENS~" : "TOKENS"
  const lines = [
    `agent: ${report.agent}  model: ${report.model ?? "(unknown)"}  tokens: ${
      report.estimated ? "estimated (ceil chars/4)" : "counted by /tokenize"
    }`,
    "",
    `System sections (sorted by ${unit.toLowerCase()}):`,
    `  ${pad("SECTION", 42)} ${pad("CHARS", 10)} ${unit}`,
    ...report.sections.map((section) => `  ${pad(section.label.slice(0, 42), 42)} ${pad(String(section.chars), 10)} ${pad(String(section.tokens), unit.length)}`),
    "",
    `Tools (sorted by ${unit.toLowerCase()}):`,
    `  ${pad("NAME", 28)} ${pad("DESC", 10)} ${pad("SCHEMA", 10)} ${unit}`,
    ...report.tools.map(
      (tool) =>
        `  ${pad(tool.name.slice(0, 28), 28)} ${pad(String(tool.description.chars), 10)} ${pad(String(tool.schema.chars), 10)} ${pad(String(tool.tokens), unit.length)}`,
    ),
    "",
    "Non-system messages:",
    `  ${pad("ROLE", 28)} ${pad("CHARS", 10)} ${unit}`,
    ...report.messages.map((message) => `  ${pad(message.role.slice(0, 28), 28)} ${pad(String(message.chars), 10)} ${pad(String(message.tokens), unit.length)}`),
    "",
    "Totals:",
    `  ${pad("system", 16)} chars=${report.totals.system.chars}  ${unit.toLowerCase()}=${report.totals.system.tokens}`,
    `  ${pad("tools", 16)} chars=${report.totals.tools.chars}  ${unit.toLowerCase()}=${report.totals.tools.tokens}`,
    `  ${pad("messages", 16)} chars=${report.totals.messages.chars}  ${unit.toLowerCase()}=${report.totals.messages.tokens}`,
    `  ${pad("grand total", 16)} chars=${report.totals.grand.chars}  ${unit.toLowerCase()}=${report.totals.grand.tokens}`,
  ]
  return lines.join("\n")
}

export function formatReport(report: BudgetReport, json: boolean): string {
  return json ? JSON.stringify(report, null, 2) : formatTable(report)
}

export async function main(argv: string[] = process.argv.slice(2)): Promise<number> {
  let options: Options
  try {
    options = parseArgs(argv)
  } catch (error) {
    console.error(`prompt-budget: ${error instanceof Error ? error.message : String(error)}`)
    return 1
  }

  const recorder = startDummy()
  try {
    const run = await runTurn(options, recorder.url)
    if (run.exitCode !== 0) {
      console.error(`prompt-budget: ${options.bin} run exited ${run.exitCode}`)
      console.error(run.stderr.trim().slice(-4000))
      return 1
    }
    const request = pickAgentRequest(recorder.requests)
    if (!request) {
      console.error("prompt-budget: no chat completion request was recorded")
      return 1
    }
    const counter = makeCounter(options.tokenizeUrl)
    const report = await measureRequest(request, counter.count, counter.estimated, options.agent)
    console.log(formatReport(report, options.json))
    if (overBudget(report.totals.grand, options.maxTokens)) {
      console.error(`prompt-budget: grand total ${report.totals.grand.tokens} exceeds --max-tokens ${options.maxTokens}`)
      return 1
    }
    return 0
  } finally {
    recorder.stop()
  }
}

if (import.meta.main) {
  main()
    .then((code) => process.exit(code))
    .catch((error: unknown) => {
      console.error(`prompt-budget: ${error instanceof Error ? error.message : String(error)}`)
      process.exit(1)
    })
}
