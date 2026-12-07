import { describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { SessionContext } from "@opencode/plugin/effect/session"
import { Effect } from "effect"
import { profileOf } from "../../src/agents/apply.js"
import { definitions } from "../../src/agents/definitions.js"
import { applyLeanContext, LEAN_POLICY, LEAN_TOOL_DESCRIPTIONS, slimTools } from "../../src/agents/lean.js"
import { orchestrationText, register as registerOrchestration } from "../../src/agents/orchestration.js"
import { appendPolicy, policySystemParts } from "../../src/codegraph/system-policy.js"
import type { Loaded } from "../../src/config/index.js"

/**
 * Fixtures mirror the provider-visible definitions core builds from its tool
 * schemas (descriptions and property annotations are copied from
 * `packages/core/src/tool/plugin/*.ts` and `src/intel/tools.ts`). They are
 * data, not a second implementation: the slimmer and the hooks under test are
 * the real ones.
 */
const tools = (): SessionContext["tools"] => ({
  read: {
    description:
      "Read the contents of a file or directory. Supports text files, images, and PDFs. Images and PDFs are presented directly to the model. Each text line is prefixed by its 1-based line number as <line>: <content>. The prefix is for reference and is not part of the file content. Directory entries are returned one per line. Use offset and limit to read large files or directories in sections. Prefer one larger read over many small slices, and use grep to find specific content in large files.",
    input: {
      type: "object",
      properties: {
        path: { type: "string", description: "File or directory to read" },
        offset: {
          type: "integer",
          minimum: 1,
          description: "The line or directory entry to start reading from (1-based)",
        },
        limit: {
          type: "integer",
          minimum: 1,
          description: "The maximum number of lines or directory entries to read (defaults to and capped at 2000)",
        },
      },
      required: ["path"],
      additionalProperties: false,
    },
  },
  edit: {
    description:
      "Edit the contents of a file by finding and replacing exact text. When editing text from Read output, preserve the exact indentation (tabs or spaces) and omit the line-number prefix, such as `1: `. Never include the prefix in oldString or newString.",
    input: {
      type: "object",
      properties: {
        path: { type: "string", description: "File to edit" },
        oldString: { type: "string", description: "Exact text to find and replace" },
        newString: {
          type: "string",
          description: "Text to replace oldString with (must differ from oldString)",
        },
        replaceAll: {
          type: "boolean",
          description:
            "Whether to replace every occurrence of oldString. When false, oldString must match exactly once. Defaults to false.",
        },
      },
      required: ["path", "oldString", "newString"],
      additionalProperties: false,
    },
  },
  shell: {
    description:
      "Execute a shell command and return its output. Quote file paths containing spaces or special characters. Prefer dedicated tools over shell commands when possible.",
    input: {
      type: "object",
      properties: {
        command: { type: "string", description: "Shell command string to execute" },
        workdir: {
          type: "string",
          description:
            "Working directory to execute the command in. Defaults to the current working directory. When possible, avoid changing directories in the command and set the working directory here instead.",
        },
        timeout: {
          type: "integer",
          minimum: 0,
          description: "Timeout in milliseconds. Set to 0 to disable the timeout.",
        },
        background: {
          type: "boolean",
          description: "Run the command in the background and return immediately.",
        },
      },
      required: ["command"],
      additionalProperties: false,
    },
  },
  grep: {
    description:
      "Search file contents using ripgrep's regular expression syntax or literal text matching. Use it to locate specific code, symbols, or text patterns, and narrow searches with `path` or `include`. Returns matching file paths, line numbers, and line previews.",
    input: {
      type: "object",
      properties: {
        pattern: { type: "string", minLength: 1, description: "Regular expression or literal text to match in file contents." },
        path: { type: "string", description: "File or directory to search. Defaults to the current working directory." },
        include: { type: "string", description: 'Glob pattern to filter files (for example, "*.js" or "*.{ts,tsx}")' },
        literal: { type: "boolean", description: "Treat `pattern` as exact text instead of a regular expression (default: false)." },
        caseSensitive: { type: "boolean", description: "Use case-sensitive matching (default: true)." },
        limit: { type: "integer", minimum: 1, description: "Maximum number of matching lines to return" },
      },
      required: ["pattern"],
      additionalProperties: false,
    },
  },
  code_find: {
    description:
      "Locate and traverse indexed code symbols. intent=definition (where is X), usages (definitions plus incoming calls/references), callers/references/dependents (graph traversal), implementations/overrides (structural), symbols (name lookup), search (scored fuzzy/BM25), find_file (file lookup). Read-only.",
    input: {
      type: "object",
      properties: {
        intent: {
          type: "string",
          enum: ["definition", "usages", "callers", "references", "dependents", "implementations", "overrides", "symbols", "search", "find_file", "impact"],
          description: "definition locates a symbol; usages returns its definitions plus incoming calls/references.",
        },
        target: { type: "string", description: "Symbol name (e.g. 'MemoryRepo.update'), file name, or node ID." },
        path: { type: "string", description: "Optional file filter (substring) for implementations/overrides." },
        include: { type: "string", description: "Glob over indexed paths to narrow results (for example \"*.ts\")." },
        limit: { type: "number", description: "Max results. Defaults to 50." },
        includeKeywordFallback: {
          type: "boolean",
          description: "Fall back to substring matching when the exact symbol is absent. Defaults to true.",
        },
      },
      required: ["intent", "target"],
      additionalProperties: false,
    },
  },
  repo: {
    description:
      "Repository intelligence over the indexed graph. op=query (semantic entry point), explain (architecture slice), impact, trace, tests, relationships, ownership, slice, structural, outline, files, excerpt. Read-only.",
    input: {
      type: "object",
      properties: {
        op: { type: "string", enum: ["query", "explain", "impact", "trace", "tests"] },
        query: { type: "string", description: "Free-text query (query)." },
        symbol: { type: "string", description: "Symbol name (explain, trace, tests, slice)." },
        path: { type: "string", description: "File path (impact, relationships, ownership, outline)." },
        limit: { type: "number", description: "Max results." },
      },
      required: ["op"],
      additionalProperties: false,
    },
  },
})

const MANY_TOOLS = Object.keys(tools())

/** The five tools a worker-local can see: core filters denied tools out first. */
const workerTools = (): SessionContext["tools"] => {
  const all = tools()
  return {
    read: all.read!,
    edit: all.edit!,
    shell: all.shell!,
    grep: all.grep!,
    code_find: all.code_find!,
  }
}

const loaded = (values: Record<string, unknown>): Loaded =>
  ({
    config: values,
    sources: [],
    unknownKeys: [],
    errors: [],
  }) as unknown as Loaded

const config = (values: Record<string, unknown>) => ({ get: () => Effect.succeed(loaded(values)) })

const context = (agent: string, toolset: SessionContext["tools"] = tools()): SessionContext =>
  ({
    sessionID: "ses_lean",
    agent,
    model: { providerID: "test", id: "local" },
    system: [],
    messages: [],
    options: {},
    tools: toolset,
  }) as unknown as SessionContext

const orchestrationHook = async (values: Record<string, unknown>) => {
  let hook: ((event: SessionContext) => Effect.Effect<void>) | undefined
  const ctx = {
    session: {
      hook: (_name: string, callback: (event: SessionContext) => Effect.Effect<void>) =>
        Effect.sync(() => {
          hook = callback
          return { dispose: Effect.void }
        }),
    },
  } as unknown as Context
  await Effect.runPromise(Effect.scoped(registerOrchestration(ctx, { config: config(values) })))
  return hook!
}

const readiness = (totalFiles: number) => ({
  status: () => Effect.succeed({ reason: "ready", autoBuilt: false, totalFiles } as const),
})

const TOOL_GUIDE = [{ id: "codegraph", description: "Build (or rebuild) the code graph. Extra detail." }]

const runHooks = async (
  event: SessionContext,
  order: "orchestration-first" | "policy-first",
  values: Record<string, unknown> = {},
) => {
  const orchestration = await orchestrationHook(values)
  const policy = (target: SessionContext) =>
    Effect.runPromise(appendPolicy(target, { readiness: readiness(42), config: config(values), toolGuide: TOOL_GUIDE }))
  if (order === "orchestration-first") {
    await Effect.runPromise(orchestration(event))
    await policy(event)
    return
  }
  await policy(event)
  await Effect.runPromise(orchestration(event))
}

describe("lean profile resolution", () => {
  test("built-in worker-local is lean and everything else defaults", () => {
    expect(profileOf(loaded({}).config, "worker-local")).toBe("lean")
    expect(profileOf(loaded({}).config, "build")).toBe("default")
    expect(profileOf(loaded({}).config, "explore")).toBe("default")
  })

  test("config agent.<id>.profile wins over the built-in declaration", () => {
    expect(profileOf(loaded({ agent: { explore: { profile: "lean" } } }).config, "explore")).toBe("lean")
    expect(profileOf(loaded({ agent: { "worker-local": { profile: "default" } } }).config, "worker-local")).toBe(
      "default",
    )
  })
})

describe("lean context", () => {
  test("both hooks push the policy once and slim the tools, in either order", async () => {
    for (const order of ["orchestration-first", "policy-first"] as const) {
      const event = context("worker-local")
      await runHooks(event, order)
      expect(event.system).toHaveLength(1)
      expect(event.system[0]!.text).toBe(LEAN_POLICY)
      expect(event.system[0]!.metadata).toEqual({ banyancode: { stable: true, source: "lean" } })
      expect(event.tools).toEqual(slimTools(tools()))
      // Nothing from the orchestration or repository-intelligence blocks leaks in.
      const text = event.system.map((part) => part.text).join("\n")
      expect(text).not.toContain("BanyanCode orchestration")
      expect(text).not.toContain("Repository intelligence is the canonical interface")
      expect(text).not.toContain("## BanyanCode tool guide")
    }
  })

  test("applyLeanContext is idempotent", () => {
    const event = context("worker-local")
    applyLeanContext(event)
    const once = structuredClone(event.system)
    applyLeanContext(event)
    expect(event.system).toEqual(once)
  })

  test("a non-lean agent (build) is byte-for-byte unchanged", async () => {
    const event = context("build")
    const before = structuredClone(event.tools)
    await runHooks(event, "orchestration-first")

    const expectedPolicy = policySystemParts({
      tools: TOOL_GUIDE,
      graph: { state: "ready", symbols: 42 },
      stablePrefix: true,
    })
    expect(event.system).toEqual([
      {
        type: "text",
        text: orchestrationText(5),
        metadata: { banyancode: { stable: true, source: "orchestration" } },
      },
      ...expectedPolicy,
    ])
    expect(event.tools).toEqual(before)
    expect(event.system.map((part) => part.text).join("\n")).not.toContain(LEAN_POLICY)
  })
})

describe("tool slimming", () => {
  test("keeps only the lean tools, with their names and required fields", () => {
    const original = tools()
    const slimmed = slimTools(tools())

    const lean = MANY_TOOLS.filter((name) => name in LEAN_TOOL_DESCRIPTIONS)
    expect(Object.keys(slimmed).sort()).toEqual([...lean].sort())
    for (const name of Object.keys(slimmed)) {
      expect(slimmed[name]!.input.required).toEqual(original[name]!.input.required)
    }

    const properties = (name: string) => Object.keys(slimmed[name]!.input.properties as object).sort()
    expect(properties("read")).toEqual(["limit", "offset", "path"])
    expect(properties("edit")).toEqual(["newString", "oldString", "path"])
    expect(properties("shell")).toEqual(["command", "timeout"])
    expect(properties("grep")).toEqual(["include", "path", "pattern"])
    // `target` is required, so it survives even though it is not in the keep list.
    expect(properties("code_find")).toEqual(["intent", "limit", "target"])
  })

  test("replaces the five descriptions and drops every other tool", () => {
    const original = tools()
    const slimmed = slimTools(tools())

    for (const name of Object.keys(LEAN_TOOL_DESCRIPTIONS)) {
      expect(slimmed[name]!.description).toBe(LEAN_TOOL_DESCRIPTIONS[name])
    }
    expect(original.repo).toBeDefined()
    expect(slimmed.repo).toBeUndefined()
  })

  test("is idempotent", () => {
    const once = slimTools(tools())
    const twice = slimTools(once)
    expect(twice).toEqual(once)
  })
})

describe("worker-local budget", () => {
  test("policy and prompt stay inside their character limits", () => {
    const worker = definitions(5).find((spec) => spec.id === "worker-local")
    expect(worker).toBeDefined()
    expect(worker!.system!.length).toBeLessThanOrEqual(900)
    expect(LEAN_POLICY.length).toBeLessThanOrEqual(600)
  })

  test("prompt plus pushed system text plus slimmed tools stays under 6,000 characters", async () => {
    const measured = await measure()
    expect(measured.systemChars + measured.toolChars).toBeLessThanOrEqual(6_000)
    // The slimmed worker sees only its five tools, and each keeps a schema.
    expect(measured.toolNames).toEqual(["code_find", "edit", "grep", "read", "shell"])
  })
})

const chars = (event: SessionContext) =>
  event.system.reduce((total, part) => total + part.text.length, 0) + JSON.stringify(event.tools).length

/**
 * Character counts for the lean-worker budget. Env and identity text come from
 * core and are not reachable from a plugin test, so every count here covers
 * only the agent prompt, the hooks' pushed system text and the tool
 * definitions — the same scope as the 6,000-character assertion.
 */
export const measure = async () => {
  const spec = (id: string) => definitions(5).find((candidate) => candidate.id === id)!

  const workerEvent = context("worker-local", workerTools())
  workerEvent.system.push({ type: "text", text: spec("worker-local").system! })
  await runHooks(workerEvent, "orchestration-first")

  const buildEvent = context("build", tools())
  await runHooks(buildEvent, "orchestration-first")

  const exploreEvent = context("explore", tools())
  exploreEvent.system.push({ type: "text", text: spec("explore").system! })
  await runHooks(exploreEvent, "orchestration-first")

  const leanExploreEvent = context("explore", workerTools())
  leanExploreEvent.system.push({ type: "text", text: spec("explore").system! })
  await runHooks(leanExploreEvent, "orchestration-first", { agent: { explore: { profile: "lean" } } })

  return {
    systemChars: workerEvent.system.reduce((total, part) => total + part.text.length, 0),
    toolChars: JSON.stringify(workerEvent.tools).length,
    toolNames: Object.keys(workerEvent.tools).sort(),
    worker: chars(workerEvent),
    build: chars(buildEvent),
    explore: chars(exploreEvent),
    exploreLean: chars(leanExploreEvent),
  }
}
