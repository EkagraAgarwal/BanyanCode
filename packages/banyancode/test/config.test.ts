import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { globalConfigDir, load } from "../src/config/loader.js"
import { modelNotices } from "../src/config/notices.js"
import { update } from "../src/config/writer.js"
import { parseJsonc, stripJsonc } from "../src/config/jsonc.js"

const withTemp = async (fn: (directory: string) => Promise<void>) => {
  const directory = await mkdtemp(join(tmpdir(), "banyancode-config-"))
  try {
    await fn(directory)
  } finally {
    await rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
}

describe("banyancode config", () => {
  test("project config wins over global and unknown keys are reported", async () => {
    await withTemp(async (directory) => {
      const globalDir = join(directory, "global")
      const project = join(directory, "project")
      await mkdir(globalDir, { recursive: true })
      await mkdir(join(project, ".banyancode"), { recursive: true })
      await writeFile(
        join(globalDir, "banyancode.json"),
        JSON.stringify({ banyancode_max_subagents: 3, banyancode_yolo_mode: true }),
      )
      const projectFile = join(project, ".banyancode", "banyancode.json")
      await writeFile(
        projectFile,
        JSON.stringify({
          banyancode_max_subagents: 7,
          banyancode_unknown_key: true,
          agent: { coder: { thinking: "high", thinkingg: "typo" } },
        }),
      )

      const loaded = await load({ directory: project, projectRoot: project, globalDir })
      expect(loaded.config.banyancode_max_subagents).toBe(7)
      expect(loaded.config.banyancode_yolo_mode).toBe(true)
      expect(loaded.config.agent?.coder?.thinking).toBe("high")
      expect(loaded.sources.map((source) => source.scope)).toEqual(["global", "project"])
      expect(loaded.unknownKeys).toEqual([
        { file: projectFile, keys: ["banyancode_unknown_key", "agent.coder.thinkingg"] },
      ])
      expect(loaded.errors).toEqual([])
    })
  })

  test("host-owned keys from the host config schema are not reported as unknown", async () => {
    await withTemp(async (directory) => {
      const project = join(directory, "project")
      await mkdir(project, { recursive: true })
      const projectFile = join(project, "banyancode.json")
      await writeFile(
        projectFile,
        JSON.stringify({
          $schema: "https://banyan.dev/schema/banyancode.json",
          model: "opencode-go/deepseek-v4.1-flash",
          default_agent: "build",
          permissions: { edit: "allow" },
          agents: { plan: { model: "x/y" } },
          mcp: { server: { type: "local" } },
          providers: {},
          instructions: ["AGENTS.md"],
          banyancode_yolo_mode: true,
          banyancode_only_typo: 1,
        }),
      )

      const loaded = await load({ directory: project, projectRoot: project, globalDir: join(directory, "missing") })
      expect(loaded.unknownKeys).toEqual([{ file: projectFile, keys: ["banyancode_only_typo"] }])
      expect(loaded.errors).toEqual([])
      expect(loaded.config.banyancode_yolo_mode).toBe(true)
    })
  })

  test("one invalid value drops only that key and names it in errors", async () => {
    await withTemp(async (directory) => {
      const project = join(directory, "project")
      await mkdir(project, { recursive: true })
      const projectFile = join(project, "banyancode.json")
      await writeFile(
        projectFile,
        JSON.stringify({
          banyancode_disable_websearch: true,
          banyancode_router: "bogus",
          banyancode_max_subagents: "lots",
          agent: { coder: { thinking: "high", enabled: "yes" } },
        }),
      )

      const loaded = await load({ directory: project, projectRoot: project, globalDir: join(directory, "missing") })
      expect(loaded.config.banyancode_disable_websearch).toBe(true)
      expect(loaded.config.banyancode_router).toBeUndefined()
      expect(loaded.config.banyancode_max_subagents).toBeUndefined()
      expect(loaded.config.agent?.coder?.thinking).toBe("high")
      expect(loaded.config.agent?.coder?.enabled).toBeUndefined()
      expect(loaded.errors.map((error) => error.file)).toEqual([projectFile, projectFile, projectFile])
      expect(loaded.errors.map((error) => error.message.split(":")[0])).toEqual([
        "banyancode_router",
        "banyancode_max_subagents",
        "agent.coder.enabled",
      ])
      expect(loaded.errors[0]?.message).toContain("off")
      expect(loaded.errors[0]?.message).toContain("banyancode_router")
    })
  })

  test("settings nothing reads are named once with what to do instead", async () => {
    await withTemp(async (directory) => {
      const project = join(directory, "project")
      await mkdir(project, { recursive: true })
      const file = join(project, "banyancode.json")
      await writeFile(
        file,
        JSON.stringify({
          // Older names the host still converts: they work, so nothing is said.
          provider: { opencode: { whitelist: ["a"], options: {} } },
          permission: { edit: "allow" },
          autoupdate: false,
          small_model: "opencode/x",
          tools: { bash: true },
          logLevel: "DEBUG",
          theme: "dark",
          banyancode_telemetri: "off",
          zzzz: 1,
          agent: { build: { thinkin: "high" } },
        }),
      )

      const loaded = await load({ directory: project, projectRoot: project, globalDir: join(directory, "missing") })
      expect(loaded.notices).toEqual([
        { file, key: "logLevel", message: "is no longer supported and is ignored. Use --print-logs to see logs." },
        {
          file,
          key: "theme",
          message: "is a terminal UI setting and is ignored here. Set it in cli.json in the global config folder.",
        },
        {
          file,
          key: "banyancode_telemetri",
          message: 'is not a known setting and is ignored. Did you mean "banyancode_telemetry"?',
        },
        { file, key: "zzzz", message: "is not a known setting and is ignored." },
        {
          file,
          key: "agent.build.thinkin",
          message: 'is not a known setting and is ignored. Did you mean "thinking"?',
        },
        {
          file,
          key: "provider.opencode.whitelist",
          message:
            'is no longer supported and is ignored. To hide a model, set "providers.opencode.models.<model>.disabled": true.',
        },
      ])
      expect(loaded.unknownKeys).toEqual([{ file, keys: loaded.notices.map((notice) => notice.key) }])
    })
  })

  test("misplaced keys in a model's cost are named with the key that works", async () => {
    await withTemp(async (directory) => {
      const file = join(directory, "banyancode.json")
      await writeFile(
        file,
        JSON.stringify({
          providers: {
            custom: {
              models: {
                good: { cost: { input: 1, output: 2, cache: { read: 0.1, write: 1.25 } } },
                bad: { cost: [{ input: 1, output: 2, cache_read: 0.1, cache: { reads: 0.1 } }] },
              },
            },
          },
          provider: {
            legacy: {
              models: {
                good: { cost: { input: 1, output: 2, cache_read: 0.1, context_over_200k: { input: 2, output: 4 } } },
                bad: { cost: { input: 1, output: 2, cache: { read: 0.1 }, context_over_200k: { cache_raed: 0.2 } } },
              },
            },
          },
        }),
      )

      const loaded = await load({ directory, projectRoot: directory, globalDir: join(directory, "missing") })
      const ignored = "is not a known cost setting and is ignored, so spend is counted without it."
      expect(loaded.notices).toEqual([
        {
          file,
          key: "provider.legacy.models.bad.cost.cache",
          message: `${ignored} Did you mean "cache_read" and "cache_write"?`,
        },
        {
          file,
          key: "provider.legacy.models.bad.cost.context_over_200k.cache_raed",
          message: `${ignored} Did you mean "cache_read"?`,
        },
        {
          file,
          key: "providers.custom.models.bad.cost[0].cache_read",
          message: `${ignored} Did you mean "cache.read"?`,
        },
        { file, key: "providers.custom.models.bad.cost[0].cache.reads", message: `${ignored} Did you mean "read"?` },
      ])
    })
  })

  test("configured models are collected per setting, the nearest file winning", async () => {
    await withTemp(async (directory) => {
      const globalDir = join(directory, "global")
      const project = join(directory, "project")
      await mkdir(globalDir, { recursive: true })
      await mkdir(project, { recursive: true })
      const globalFile = join(globalDir, "banyancode.json")
      const projectFile = join(project, "banyancode.json")
      await writeFile(
        globalFile,
        JSON.stringify({ model: "opencode/global", agent: { plan: { model: "opencode/plan-model#high" } } }),
      )
      await writeFile(
        projectFile,
        JSON.stringify({
          model: { providerID: "azure-cognitive-services", model: "gpt-x" },
          agents: { review: { model: "opencode/review-model" }, other: { steps: 3 } },
          agent: { build: { model: "not a model ref" } },
        }),
      )

      const loaded = await load({ directory: project, projectRoot: project, globalDir })
      expect(loaded.models).toEqual([
        { file: projectFile, key: "model", model: "azure/gpt-x" },
        { file: globalFile, key: "agent.plan.model", model: "opencode/plan-model" },
        { file: projectFile, key: "agents.review.model", model: "opencode/review-model" },
      ])
    })
  })

  test("only unavailable models are reported, with the model used instead", () => {
    const settings = [
      { file: "/p/banyancode.json", key: "model", model: "opencode/deepseek-v4.1-flash-fre" },
      { file: "/p/banyancode.json", key: "agent.build.model", model: "acme/nothing-like-it" },
      { file: "/p/banyancode.json", key: "agent.plan.model", model: "opencode/big-pickle" },
    ]
    const available = ["opencode/big-pickle", "opencode/deepseek-v4.1-flash-free"]

    expect(modelNotices(settings, available, "opencode/big-pickle")).toEqual([
      {
        file: "/p/banyancode.json",
        key: "model",
        kind: "model",
        message:
          'is "opencode/deepseek-v4.1-flash-fre", which is not available. Did you mean "opencode/deepseek-v4.1-flash-free"? BanyanCode uses opencode/big-pickle for now.',
      },
      {
        file: "/p/banyancode.json",
        key: "agent.build.model",
        kind: "model",
        message:
          'is "acme/nothing-like-it", which is not available. Unknown model, or its provider is not connected. BanyanCode uses opencode/big-pickle for now. Run `banyancode models` to list the available models.',
      },
    ])
    expect(modelNotices(settings.slice(2), available, "opencode/big-pickle")).toEqual([])
    expect(modelNotices(settings.slice(1, 2), [], undefined)[0]?.message).toContain("No other model is available.")
    // A typo whose closest match is also the fallback names that model once.
    expect(modelNotices(settings.slice(0, 1), available, "opencode/deepseek-v4.1-flash-free")[0]?.message).toBe(
      'is "opencode/deepseek-v4.1-flash-fre", which is not available. Did you mean "opencode/deepseek-v4.1-flash-free"? BanyanCode uses it for now.',
    )
  })

  test("a fallback model that is not available is reported as skipped", async () => {
    await withTemp(async (directory) => {
      const file = join(directory, "banyancode.json")
      await writeFile(file, JSON.stringify({ banyancode_fallback_models: ["opencode/big-pickle", "acme/nothing"] }))
      const loaded = await load({ directory, projectRoot: directory, globalDir: join(directory, "global") })
      expect(loaded.config.banyancode_fallback_models).toEqual(["opencode/big-pickle", "acme/nothing"])
      expect(modelNotices(loaded.models ?? [], ["opencode/big-pickle"], "opencode/big-pickle")).toEqual([
        {
          file,
          key: "banyancode_fallback_models",
          kind: "model",
          message:
            'is "acme/nothing", which is not available. Unknown model, or its provider is not connected. It is skipped for now. Run `banyancode models` to list the available models.',
        },
      ])
    })
  })

  test("telemetry off in any file wins, and a value that cannot be read counts as off", async () => {
    await withTemp(async (directory) => {
      const globalDir = join(directory, "global")
      const project = join(directory, "project")
      await mkdir(globalDir, { recursive: true })
      await mkdir(project, { recursive: true })
      const globalFile = join(globalDir, "banyancode.json")
      const projectFile = join(project, "banyancode.json")
      const input = { directory: project, projectRoot: project, globalDir }

      await writeFile(globalFile, JSON.stringify({ banyancode_telemetry: "off" }))
      await writeFile(projectFile, JSON.stringify({ banyancode_telemetry: "on" }))
      const globalOff = await load(input)
      expect(globalOff.config.banyancode_telemetry).toBe("off")
      expect(globalOff.telemetrySource).toBe(globalFile)

      await writeFile(globalFile, JSON.stringify({ banyancode_telemetry: false }))
      const invalid = await load(input)
      expect(invalid.config.banyancode_telemetry).toBe("off")
      expect(invalid.errors.map((error) => error.message.split(".")[0])).toEqual([
        'banyancode_telemetry: treated as "off"',
      ])

      await writeFile(globalFile, "{ not json")
      const broken = await load(input)
      expect(broken.config.banyancode_telemetry).toBe("off")
      expect(broken.errors.map((error) => error.file)).toEqual([globalFile])

      await writeFile(globalFile, "{}")
      expect((await load(input)).config.banyancode_telemetry).toBe("on")
    })
  })

  test("a global opt-out lands in the banyancode.jsonc the loader reads", async () => {
    await withTemp(async (directory) => {
      const globalDir = join(directory, "global")
      const project = join(directory, "project")
      await mkdir(globalDir, { recursive: true })
      await mkdir(project, { recursive: true })
      await writeFile(join(globalDir, "banyancode.jsonc"), '{\n  // mine\n  "banyancode_max_subagents": 3,\n}\n')
      await writeFile(join(globalDir, "banyancode.json"), JSON.stringify({ banyancode_telemetry: "on" }))

      const written = await update({ scope: "global", globalDir }, { banyancode_telemetry: "off" })
      expect(written.file).toBe(join(globalDir, "banyancode.jsonc"))
      const loaded = await load({ directory: project, projectRoot: project, globalDir })
      expect(loaded.config.banyancode_telemetry).toBe("off")
      expect(loaded.config.banyancode_max_subagents).toBe(3)
    })
  })

  test("a notification address comes only from the global config and is never quoted", async () => {
    await withTemp(async (directory) => {
      const globalDir = join(directory, "global")
      const project = join(directory, "project")
      await mkdir(globalDir, { recursive: true })
      await mkdir(project, { recursive: true })
      const write = (folder: string, value: unknown) =>
        writeFile(join(folder, "banyancode.json"), JSON.stringify({ banyancode_notify: value }))
      const read = () => load({ directory: project, projectRoot: project, globalDir })

      await write(globalDir, "https://ntfy.sh/mine")
      await write(project, "https://example.com/theirs")
      const loaded = await read()
      expect(loaded.config.banyancode_notify).toBe("https://ntfy.sh/mine")
      expect(loaded.errors.map((error) => error.file)).toEqual([join(project, "banyancode.json")])

      await write(project, undefined)
      for (const value of ["ftp://host/secret", "secret", { url: "https://ntfy.sh/secret", min_seconds: -1 }]) {
        await write(globalDir, value)
        const invalid = await read()
        expect(invalid.config.banyancode_notify).toBeUndefined()
        expect(invalid.errors).toHaveLength(1)
        expect(invalid.errors[0]?.message).not.toContain("secret")
      }
    })
  })

  test("nearest project config wins over an ancestor config", async () => {
    await withTemp(async (directory) => {
      const project = join(directory, "project")
      const nested = join(project, "packages", "app")
      await mkdir(nested, { recursive: true })
      await writeFile(join(project, "banyancode.json"), JSON.stringify({ banyancode_max_subagents: 4 }))
      await writeFile(join(nested, "banyancode.json"), JSON.stringify({ banyancode_max_subagents: 9 }))

      const loaded = await load({ directory: nested, projectRoot: project, globalDir: join(directory, "missing") })
      expect(loaded.config.banyancode_max_subagents).toBe(9)
      expect(loaded.sources.map((source) => source.file)).toEqual([
        join(project, "banyancode.json"),
        join(nested, "banyancode.json"),
      ])
    })
  })

  test("jsonc comments and trailing commas parse without touching strings", () => {
    expect(
      parseJsonc(`{
        // line comment
        "banyancode_max_subagents": 4,
        /* block comment */
        "agent": { "coder": { "thinking": "high", }, },
      }`),
    ).toEqual({ banyancode_max_subagents: 4, agent: { coder: { thinking: "high" } } })
    expect(parseJsonc(`{"url":"https://example.com//path"}`)).toEqual({ url: "https://example.com//path" })
    expect(stripJsonc('{"text":"a /* not a comment */ b"}')).toBe('{"text":"a /* not a comment */ b"}')
  })

  test("global config dir follows BANYANCODE_CONFIG_DIR, XDG, then ~/.config", () => {
    expect(globalConfigDir({ BANYANCODE_CONFIG_DIR: join("/custom", "banyan") } as NodeJS.ProcessEnv, "/home/u")).toBe(
      join("/custom", "banyan"),
    )
    expect(globalConfigDir({ XDG_CONFIG_HOME: join("/xdg", "config") } as NodeJS.ProcessEnv, "/home/u")).toBe(
      join("/xdg", "config", "banyancode"),
    )
    expect(globalConfigDir({} as NodeJS.ProcessEnv, "/home/u")).toBe(join("/home/u", ".config", "banyancode"))
  })
})
