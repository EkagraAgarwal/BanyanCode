import { describe, expect, test } from "bun:test"
import {
  estimateTokens,
  formatTable,
  inlineConfig,
  measureRequest,
  messageText,
  overBudget,
  parseArgs,
  pickAgentRequest,
  sizeTool,
  sseCompletion,
  splitSystemSections,
  type ChatRequest,
} from "./prompt-budget"

const countChars = async (text: string) => text.length

describe("splitSystemSections", () => {
  test("splits at markdown headings and opening tag lines, keeping the heading in its section", () => {
    const text = [
      "You are an agent.",
      "",
      "# Identity",
      "Be terse.",
      "## Rules",
      "No emojis.",
      "<env>",
      "cwd=/repo",
      "</env>",
      "### Extra",
      "tail",
    ].join("\n")
    const sections = splitSystemSections(text)
    expect(sections.map((section) => section.label)).toEqual(["(preamble)", "# Identity", "## Rules", "<env>", "### Extra"])
    expect(sections.map((section) => section.text)).toEqual([
      "You are an agent.\n",
      "# Identity\nBe terse.",
      "## Rules\nNo emojis.",
      "<env>\ncwd=/repo\n</env>",
      "### Extra\ntail",
    ])
  })

  test("does not split at four hashes, indented tags, or inline tag mentions", () => {
    const sections = splitSystemSections("#### deep\n#### more\ntext <env> inline\n  <skills>")
    expect(sections).toEqual([{ label: "(preamble)", text: "#### deep\n#### more\ntext <env> inline\n  <skills>" }])
  })

  test("returns nothing for empty text", () => {
    expect(splitSystemSections("")).toEqual([])
  })
})

describe("messageText", () => {
  test("reads strings, content-part arrays, and ignores unknown parts", () => {
    expect(messageText("hello")).toBe("hello")
    expect(messageText([{ type: "text", text: "a" }, "b", { type: "image" }, null])).toBe("a\nb")
    expect(messageText(undefined)).toBe("")
  })
})

describe("sizeTool", () => {
  test("measures a function tool's description and JSON schema separately", async () => {
    const parameters = { type: "object", properties: { path: { type: "string" } } }
    const tool = { type: "function", function: { name: "read", description: "Read a file.", parameters } }
    const sized = await sizeTool(tool, countChars)
    expect(sized.name).toBe("read")
    expect(sized.description).toEqual({ chars: "Read a file.".length, tokens: "Read a file.".length })
    expect(sized.schema).toEqual({ chars: JSON.stringify(parameters).length, tokens: JSON.stringify(parameters).length })
    expect(sized.chars).toBe(sized.description.chars + sized.schema.chars)
    expect(sized.tokens).toBe(sized.description.tokens + sized.schema.tokens)
  })

  test("handles flat tools and tools without a schema", async () => {
    const sized = await sizeTool({ name: "done", description: "Finish." }, countChars)
    expect(sized.name).toBe("done")
    expect(sized.schema).toEqual({ chars: 0, tokens: 0 })
    expect(await sizeTool({}, countChars)).toMatchObject({ name: "(unnamed)", chars: 0 })
  })
})

describe("pickAgentRequest", () => {
  const tools = [{ function: { name: "a" } }, { function: { name: "b" } }]

  test("prefers the request with the most tools", () => {
    const lean = { tools, messages: [{ role: "user", content: "x" }] }
    const heavy = { messages: [{ role: "system", content: "z".repeat(5000) }] }
    expect(pickAgentRequest([heavy, lean])).toBe(lean)
  })

  test("falls back to the largest request when tool counts tie or are absent", () => {
    const small = { tools: [{ function: { name: "a" } }], messages: [{ role: "user", content: "x" }] }
    const large = { tools: [{ function: { name: "b" } }], messages: [{ role: "user", content: "x".repeat(500) }] }
    expect(pickAgentRequest([small, large])).toBe(large)
    const noToolsSmall = { messages: [{ role: "user", content: "x" }] }
    const noToolsLarge = { messages: [{ role: "user", content: "y".repeat(500) }] }
    expect(pickAgentRequest([noToolsSmall, noToolsLarge])).toBe(noToolsLarge)
  })

  test("returns undefined when nothing was recorded", () => {
    expect(pickAgentRequest([])).toBeUndefined()
  })
})

describe("sseCompletion", () => {
  test("emits content, stop, a usage chunk, and ends with [DONE]", () => {
    const frames = sseCompletion().trimEnd().split("\n\n").map((frame) => frame.slice("data: ".length))
    expect(frames.at(-1)).toBe("[DONE]")
    const chunks = frames.slice(0, -1).map((frame) => JSON.parse(frame))
    expect(chunks[0].choices[0].delta.content).toBe("done")
    expect(chunks[0].choices[0].finish_reason).toBeNull()
    expect(chunks[1].choices[0].finish_reason).toBe("stop")
    expect(chunks[2].usage).toEqual({ prompt_tokens: 0, completion_tokens: 1, total_tokens: 1 })
    expect(chunks.every((chunk) => chunk.object === "chat.completion.chunk")).toBe(true)
  })
})

describe("measureRequest", () => {
  test("sizes sections, tools and messages and sums all three", async () => {
    const request: ChatRequest = {
      model: "budget/dummy",
      messages: [
        { role: "system", content: "# One\nalpha" },
        { role: "system", content: "<env>\nbeta\n</env>" },
        { role: "user", content: "task" },
      ],
      tools: [{ function: { name: "t", description: "d", parameters: { type: "object" } } }],
    }
    const report = await measureRequest(request, countChars, false, "explore")
    expect(report.agent).toBe("explore")
    expect(report.model).toBe("budget/dummy")
    expect(report.sections.map((section) => section.label)).toEqual(["<env>", "# One"])
    expect(report.tools).toHaveLength(1)
    expect(report.messages.map((message) => message.role)).toEqual(["user"])
    expect(report.totals.grand.tokens).toBe(
      report.totals.system.tokens + report.totals.tools.tokens + report.totals.messages.tokens,
    )
    expect(formatTable(report)).toContain("grand total")
  })
})

describe("budget check", () => {
  test("only fails when the grand total is strictly above the cap", () => {
    expect(estimateTokens(5)).toBe(2)
    expect(overBudget({ chars: 0, tokens: 100 }, undefined)).toBe(false)
    expect(overBudget({ chars: 0, tokens: 100 }, 100)).toBe(false)
    expect(overBudget({ chars: 0, tokens: 101 }, 100)).toBe(true)
  })
})

describe("arguments and inline config", () => {
  test("parses flags with cwd and offline defaults", () => {
    const parsed = parseArgs(["--agent", "explore", "--dir", ".", "--json", "--max-tokens", "5"])
    expect(parsed.agent).toBe("explore")
    expect(parsed.json).toBe(true)
    expect(parsed.maxTokens).toBe(5)
    expect(parsed.tokenizeUrl).toBeUndefined()
    expect(parsed.bin).toBe("banyancode")
    expect(() => parseArgs(["--dir", "."])).toThrow("--agent is required")
  })

  test("builds a budget provider with a dummy model and a disabled title agent", () => {
    const config = inlineConfig("http://127.0.0.1:1234")
    expect(config.provider.budget).toEqual({
      npm: "@ai-sdk/openai-compatible",
      options: { baseURL: "http://127.0.0.1:1234" },
      models: { dummy: { tool_call: true, limit: { context: 131072, output: 32768 } } },
    })
    expect(config.agents.title.disabled).toBe(true)
  })
})
