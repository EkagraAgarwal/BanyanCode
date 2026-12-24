/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import type { AgentInfo, ModelInfo } from "@opencode/client"
import { ConfigView } from "../src/components/panels/config"
import type { BanyanConfig } from "../src/data/pending-rpc"
import { context, live, mount } from "./harness"

function agent(input: {
  readonly id?: string
  readonly name: string
  readonly mode: AgentInfo["mode"]
  readonly description?: string
  readonly model?: { readonly providerID: string; readonly modelID: string }
  readonly system?: string
}): AgentInfo {
  return {
    id: input.id ?? input.name,
    name: input.name,
    mode: input.mode,
    hidden: false,
    description: input.description,
    system: input.system,
    model: input.model ? { providerID: input.model.providerID, id: input.model.modelID } : undefined,
    request: {},
    permissions: [],
  } as unknown as AgentInfo
}

const models: ModelInfo[] = [
  { providerID: "anthropic", modelID: "claude-sonnet", name: "Claude Sonnet" },
  { providerID: "openai", modelID: "gpt-5", name: "GPT-5" },
] as unknown as ModelInfo[]

const config = {
  banyancode_thinking_default: "medium",
  agent: {
    coder: { enabled: false, model: "anthropic/claude-sonnet", thinking: "high", prompt: "You are a coder." },
  },
} as unknown as BanyanConfig

test("config view lists each primary agent under its own name, default first", async () => {
  const app = await mount(
    () => (
      <ConfigView
        context={context({
          // As the server sends them: the default agent first, display names differ from ids.
          agents: [
            agent({ id: "build", name: "Build", mode: "primary", description: "The default agent." }),
            agent({ name: "orchestrator", mode: "primary", description: "Decomposes complex tasks." }),
            agent({ name: "coder", mode: "subagent", description: "Focused code changes." }),
          ],
          models,
        })}
        live={live({
          core: {
            config: {
              ...config,
              agent: { ...config.agent, build: { model: "openai/gpt-5" } },
            } as unknown as BanyanConfig,
          },
        })}
      />
    ),
    { width: 100, height: 40 },
  )

  try {
    const frame = app.captureCharFrame()
    const lines = frame.split("\n")
    const build = lines.findIndex((line) => line.includes("Build [primary]"))
    const orchestrator = lines.findIndex((line) => line.includes("orchestrator [primary]"))
    expect(frame).toContain("Agents")
    expect(frame).toContain("PRIMARY")
    expect(frame).not.toContain("ORCHESTRATOR")
    expect(build).toBeGreaterThan(-1)
    expect(orchestrator).toBeGreaterThan(build)
    expect(lines[build + 1]).toContain("The default agent")
    expect(lines[orchestrator + 1]).toContain("Decomposes complex tasks")
    // The override is keyed by id (`agent.build`), not by the display name.
    expect(lines.slice(build, orchestrator).join("\n")).toContain("openai/gpt-5")
    expect(frame).toContain("SUBAGENTS")
    expect(frame).toContain("coder")
    expect(frame).toContain("[off]")
    expect(frame).toContain("anthropic/claude-sonnet")
    expect(frame).toContain("high")
    expect(frame).toContain("edit system prompt")
  } finally {
    app.renderer.destroy()
  }
})

test("a long model id keeps the model row on one line", async () => {
  const longModel = "provider/this-model-id-is-deliberately-long-enough-to-overflow-the-row"
  const longConfig = {
    banyancode_thinking_default: "medium",
    agent: {
      coder: { model: longModel, thinking: "high" },
    },
  } as unknown as BanyanConfig
  const app = await mount(
    () => (
      <ConfigView
        context={context({
          agents: [
            agent({ name: "build", mode: "primary" }),
            agent({ name: "coder", mode: "subagent" }),
          ],
          models,
        })}
        live={live({ core: { config: longConfig } })}
      />
    ),
    { width: 90, height: 20 },
  )

  try {
    const lines = app.captureCharFrame().split("\n")
    const modelRow = lines.find((line) => line.includes("Model") && line.includes("Thinking"))
    expect(modelRow).toBeDefined()
    expect(modelRow).toContain("Prompt")
    expect(modelRow).not.toContain(longModel)
  } finally {
    app.renderer.destroy()
  }
})

test("config view shows the unavailable hint when config RPC is missing", async () => {
  const app = await mount(
    () => (
      <ConfigView
        context={context({ agents: [agent({ name: "build", mode: "primary" })] })}
        live={live({ core: { availability: "unavailable" } })}
      />
    ),
    { width: 100, height: 20 },
  )

  try {
    expect(app.captureCharFrame()).toContain("Config RPC is not available")
  } finally {
    app.renderer.destroy()
  }
})
