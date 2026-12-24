import { expect, test } from "bun:test"
import type { Context, KeymapCommand, SlotClaim } from "@opencode/plugin/tui/context"
import BanyanTui from "../src/tui"
import { context } from "./harness"

interface Call {
  readonly target: string
  readonly input: unknown
  readonly location: unknown
}

function recordingContext(config: object = { config: {}, sources: [], unknownKeys: [], errors: [] }) {
  const calls: Call[] = []
  const toasts: unknown[] = []
  const synced: string[] = []
  const commands: KeymapCommand[] = []
  const base = context()
  const rpc = (definition: { readonly id: string }) =>
    new Proxy(
      {},
      {
        get: (_target, property) => {
          if (property === "events") {
            return new Proxy({}, { get: () => () => () => {} })
          }
          return async (input?: unknown, options?: { readonly location?: unknown }) => {
            calls.push({ target: `${definition.id}.${String(property)}`, input, location: options?.location })
            if (property === "limits.set") {
              return {
                ok: true,
                limits: {
                  maxSubagents: 5,
                  backgroundSubagents: true,
                  swarmMode: true,
                  maxSubagentsLimit: 20,
                  maxSubagentsDefault: 5,
                },
              }
            }
            if (property === "yolo.set") return { enabled: true, env: false, config: true }
            if (property === "yolo.get") return { enabled: true, env: false, config: true }
            if (property === "config.get") return config
            if (property === "lsp.status") return { enabled: true, servers: [], idleTimeoutMs: 1 }
            if (property === "limits.get") {
              return {
                maxSubagents: 5,
                backgroundSubagents: true,
                swarmMode: false,
                maxSubagentsLimit: 20,
                maxSubagentsDefault: 5,
              }
            }
            return {}
          }
        },
      },
    )
  const value = {
    ...base,
    location: { directory: "D:/workspace" },
    client: { rpc } as unknown as Context["client"],
    data: {
      ...base.data,
      location: {
        ...base.data.location,
        model: {
          ...base.data.location.model,
          sync: async (location?: { readonly directory: string }) => {
            synced.push(location?.directory ?? "default")
          },
        },
      },
    },
    ui: {
      ...base.ui,
      slot: (_claim: SlotClaim) => () => {},
      router: { ...base.ui.router, register: () => () => {} },
      // Commands are executed directly in this test.
      toast: { show: (toast: unknown) => toasts.push(toast) },
    },
    keymap: {
      ...base.keymap,
      layer: (factory: () => { readonly commands?: readonly KeymapCommand[] }) => {
        commands.push(...(factory().commands ?? []))
      },
    },
  } as unknown as Context
  return { context: value, commands, calls, synced, toasts }
}

test("palette registers the v1 BanyanCode ids and slash intercepts", () => {
  const recorded = recordingContext()
  const cleanup = BanyanTui.setup(recorded.context)
  if (typeof cleanup === "function") void cleanup()
  const ids = recorded.commands.map((command) => command.id)
  for (const id of [
    "agent.model",
    "search.smart",
    "models.refresh",
    "yolo.toggle",
    "swarm.toggle",
    "subagents.max_subagents",
    "thinking.set",
  ]) {
    expect(ids).toContain(id)
  }
  expect(recorded.commands.find((command) => command.id === "agent.model")?.slash).toEqual({ name: "agent-model" })
  expect(recorded.commands.find((command) => command.id === "thinking.set")?.slash).toEqual({
    name: "thinking",
    aliases: ["variant", "reasoning"],
    arguments: true,
  })
})

test("view keys avoid ctrl+[, which most terminals send as escape", () => {
  const recorded = recordingContext()
  const cleanup = BanyanTui.setup(recorded.context)
  if (typeof cleanup === "function") void cleanup()
  const bind = (id: string) => recorded.commands.find((command) => command.id === id)?.bind
  expect(bind("tabs.next")).toBe("ctrl+]")
  expect(bind("tabs.previous")).toBe("ctrl+\\")
})

test("models.refresh re-syncs only the current location's model catalog", async () => {
  const recorded = recordingContext()
  const cleanup = BanyanTui.setup(recorded.context)
  try {
    const command = recorded.commands.find((item) => item.id === "models.refresh")
    // Setup reads the config once; only what the command itself sends counts.
    const before = recorded.calls.length
    await command?.run()
    expect(recorded.synced).toEqual(["D:/workspace"])
    expect(recorded.calls.slice(before).filter((call) => call.location !== undefined)).toEqual([])
  } finally {
    if (typeof cleanup === "function") await cleanup()
  }
})

test("yolo.toggle and swarm.toggle call the live RPCs", async () => {
  const recorded = recordingContext()
  const cleanup = BanyanTui.setup(recorded.context)
  try {
    await recorded.commands.find((item) => item.id === "yolo.toggle")?.run()
    expect(recorded.calls.some((call) => call.target === "banyancode.system.yolo.set")).toBe(true)
    await recorded.commands.find((item) => item.id === "swarm.toggle")?.run()
    expect(recorded.calls.some((call) => call.target === "banyancode.mesh.limits.set")).toBe(true)
  } finally {
    if (typeof cleanup === "function") await cleanup()
  }
})

test("settings commands run locally, so they never reach the model", () => {
  const recorded = recordingContext()
  const cleanup = BanyanTui.setup(recorded.context)
  if (typeof cleanup === "function") void cleanup()
  const names = recorded.commands.flatMap((command) => (command.slash ? [command.slash.name] : []))
  for (const name of ["yolo", "swarm", "max-subagents", "lsp", "codegraph-build", "codegraph-cancel", "codegraph-remove"]) {
    expect(names).toContain(name)
  }
})

test("an unavailable model is told as not available, not as an ignored setting", async () => {
  const recorded = recordingContext({
    config: {},
    sources: [],
    unknownKeys: [],
    errors: [],
    notices: [
      {
        file: "/cfg/banyancode.json",
        key: "model",
        kind: "model",
        message: 'is "acme/nope", which is not available. BanyanCode uses opencode/big-pickle for now.',
      },
    ],
  })
  const cleanup = BanyanTui.setup(recorded.context)
  try {
    await Bun.sleep(0)
    expect(recorded.toasts).toEqual([
      {
        title: "Model not available",
        message: [
          "/cfg/banyancode.json:",
          '• "model" is "acme/nope", which is not available. BanyanCode uses opencode/big-pickle for now.',
        ].join("\n"),
        variant: "warning",
        duration: 12000,
      },
    ])
  } finally {
    if (typeof cleanup === "function") await cleanup()
  }
})

test("ignored config settings are told once, grouped under their file", async () => {
  const recorded = recordingContext({
    config: {},
    sources: [],
    unknownKeys: [],
    errors: [
      { file: "/cfg/banyancode.json", message: 'banyancode_telemetry: treated as "off". Expected "on" | "off"' },
    ],
    notices: [
      { file: "/cfg/banyancode.json", key: "logLevel", message: "is no longer supported and is ignored." },
      { file: "/proj/banyancode.json", key: "zzzz", message: "is not a known setting and is ignored." },
      { file: "/proj/banyancode.json", key: "yyyy", message: "is not a known setting and is ignored." },
    ],
  })
  const cleanup = BanyanTui.setup(recorded.context)
  try {
    await Bun.sleep(0)
    expect(recorded.toasts).toEqual([
      {
        title: "Config settings ignored",
        message: [
          "/cfg/banyancode.json:",
          '• banyancode_telemetry: treated as "off". Expected "on" | "off"',
          '• "logLevel" is no longer supported and is ignored.',
          "/proj/banyancode.json:",
          '• "zzzz" is not a known setting and is ignored.',
          "and 1 more (banyancode debug config)",
        ].join("\n"),
        variant: "warning",
        duration: 12000,
      },
    ])
    // Writing a setting reads the config again; the same settings are not told twice.
    await recorded.commands.find((item) => item.id === "lsp.toggle")?.run("off")
    await Bun.sleep(0)
    expect(recorded.calls.filter((call) => call.target.endsWith(".config.get"))).toHaveLength(2)
    expect(recorded.toasts.filter((toast) => (toast as { variant?: string }).variant === "warning")).toHaveLength(1)
  } finally {
    if (typeof cleanup === "function") await cleanup()
  }
})
