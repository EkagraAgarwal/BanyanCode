import { expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect } from "effect"
import { LEAN_TOOL_DESCRIPTIONS, slimTools } from "../../src/agents/lean.js"
import plugin from "../../src/server.js"

/**
 * Tool-description contract (research R4): every BanyanCode tool the plugin
 * registers must tell the model when to use it, what it returns, and what each
 * input property means, and stay inside the prompt-token budget.
 *
 * Core's test harness lives outside this package (banyancode must not depend on
 * core in production). The cross-package imports stay dynamic so the package
 * typecheck program stays scoped to banyancode, as in
 * `test/agents/tool-budget.test.ts`.
 */
const core = (path: string) => import(["..", "..", "..", "core", path].join("/"))
const { Tool } = await core("src/tool.ts")
const { PluginHost } = await core("src/plugin/host.ts")
const { PluginTestLayer } = await core("test/plugin/fixture.ts")
const { definition } = await core("src/tool/runtime.ts")

type Definition = {
  readonly name: string
  readonly description: string
  readonly inputSchema?: unknown
}

/** Every character here is prompt tokens on every request. */
const MAX_DESCRIPTION_CHARS = 1_200

/** `Use when` / `Use to`, or the older `Use this tool when` wording. */
const WHEN_TO_USE = /\buse (when|to)\b|\buse this tool when\b/i

/** A clause naming the output (`Returns`, `returns the ...`). */
const RETURNS = /\breturns?\b/i

/**
 * The registered BanyanCode tool ids. The loop below covers whatever the
 * plugin registered, and this list proves the contract still covers every
 * workstream: a tool that stops being registered fails here instead of
 * silently escaping the checks.
 */
const EXPECTED_TOOL_IDS = [
  "banyan_compile",
  "banyan_lint",
  "banyan_status",
  "banyan_test",
  "banyan_tool_search",
  "banyan_typecheck",
  "change_check",
  "code_find",
  "codegraph",
  "debug",
  "delegate_local",
  "goal",
  "guard_claims",
  "guard_report",
  "look",
  "lsp",
  "mesh_control",
  "mesh_status",
  "mesh_subscribe",
  "plan_edit",
  "plan_read",
  "plan_write",
  "repo",
  "safe_rename",
  "shared_memory",
  "subagent_message",
  "system_status",
  "systeminfo",
  "todowrite",
] as const

/**
 * The five descriptions the lean profile deliberately replaces with one-liners
 * for ~20 tok/s local models (`src/agents/lean.ts`). The allowlist applies to
 * that slim view only; the full definitions below must still pass the contract.
 */
const LEAN_ONE_LINERS = Object.keys(LEAN_TOOL_DESCRIPTIONS)

const load = async (): Promise<ReadonlyArray<Definition>> => {
  const directory = await mkdtemp(join(tmpdir(), "banyancode-descriptions-"))
  const previous = process.env.BANYANCODE_PROJECT_DB_DIR
  // The lsp tool is gated behind the experimental flag; enable it so its
  // description is covered too.
  const previousLspTool = process.env.BANYANCODE_EXPERIMENTAL_LSP_TOOL
  process.env.BANYANCODE_PROJECT_DB_DIR = join(directory, "db")
  process.env.BANYANCODE_EXPERIMENTAL_LSP_TOOL = "1"
  try {
    return (await Effect.runPromise(
      Effect.gen(function* () {
        const ctx = yield* PluginHost.make({ list: () => Effect.succeed([]) })
        yield* plugin.effect(ctx)
        const tools = yield* Tool.Service
        return (yield* tools.list())
          .map((tool: never) => {
            const item = definition(tool) as Definition
            return { name: item.name, description: item.description, inputSchema: item.inputSchema }
          })
          .sort((left: Definition, right: Definition) => left.name.localeCompare(right.name))
      }).pipe(Effect.scoped, Effect.provide(PluginTestLayer)) as Effect.Effect<ReadonlyArray<Definition>>,
    )) as ReadonlyArray<Definition>
  } finally {
    if (previous === undefined) delete process.env.BANYANCODE_PROJECT_DB_DIR
    else process.env.BANYANCODE_PROJECT_DB_DIR = previous
    if (previousLspTool === undefined) delete process.env.BANYANCODE_EXPERIMENTAL_LSP_TOOL
    else process.env.BANYANCODE_EXPERIMENTAL_LSP_TOOL = previousLspTool
    await rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
}

let registered: Promise<ReadonlyArray<Definition>> | undefined
const tools = () => (registered ??= load())

/** Collects a tool name and property path for every gap, including nested properties. */
const schemaGaps = (schema: unknown, path: string, gaps: string[]): void => {
  if (Array.isArray(schema)) {
    schema.forEach((item, index) => schemaGaps(item, `${path}[${index}]`, gaps))
    return
  }
  if (typeof schema !== "object" || schema === null) return
  const value = schema as Record<string, unknown>
  const properties = value.properties
  if (typeof properties === "object" && properties !== null && !Array.isArray(properties)) {
    for (const [name, property] of Object.entries(properties as Record<string, unknown>)) {
      const at = path === "" ? name : `${path}.${name}`
      const description = (property as { description?: unknown } | null)?.description
      if (typeof description !== "string" || description.trim().length === 0) gaps.push(`${at}: missing description`)
      schemaGaps(property, at, gaps)
    }
  }
  if (value.items !== undefined) schemaGaps(value.items, `${path}[]`, gaps)
  for (const key of ["anyOf", "oneOf", "allOf"] as const) {
    const branch = value[key]
    if (Array.isArray(branch)) branch.forEach((item, index) => schemaGaps(item, `${path}<${key}[${index}]>`, gaps))
  }
}

/** Contract failures for one definition list. `slimmed` turns on the lean allowlist. */
const contractGaps = (definitions: ReadonlyArray<Definition>, slimmed: boolean): string[] => {
  const exempt = slimmed ? new Set(LEAN_ONE_LINERS) : new Set<string>()
  const failures: string[] = []
  for (const tool of definitions) {
    if (exempt.has(tool.name)) continue
    if (tool.description.length > MAX_DESCRIPTION_CHARS) {
      failures.push(
        `${tool.name}: description is ${tool.description.length} chars, over the ${MAX_DESCRIPTION_CHARS} limit`,
      )
    }
    if (!WHEN_TO_USE.test(tool.description)) {
      failures.push(`${tool.name}: description does not say when to use it ("Use when" / "Use to")`)
    }
    if (!RETURNS.test(tool.description)) failures.push(`${tool.name}: description does not say what it returns`)
    schemaGaps(tool.inputSchema, tool.name, failures)
  }
  return failures
}

test(
  "every registered BanyanCode tool satisfies the description contract",
  async () => {
    const definitions = await tools()
    const names = definitions.map((item) => item.name)

    for (const id of EXPECTED_TOOL_IDS) expect(names, `tool ${id} is not registered`).toContain(id)

    expect(contractGaps(definitions, false)).toEqual([])
  },
  { timeout: 60_000 },
)

test("the lean one-liners are exempt only in the slim view", () => {
  // A stand-in for the provider-visible tool map: full definitions are those
  // above, so the exempt texts must never leak into a full registration.
  const map = Object.fromEntries(
    LEAN_ONE_LINERS.map((name) => [name, { description: `full ${name} description`, input: { type: "object" } }]),
  ) as Parameters<typeof slimTools>[0]
  slimTools(map)

  expect(Object.keys(map).sort()).toEqual([...LEAN_ONE_LINERS].sort())
  for (const [name, description] of Object.entries(LEAN_TOOL_DESCRIPTIONS)) {
    expect(map[name]?.description).toBe(description)
    expect(description).not.toContain("\n")
    expect(description.length).toBeLessThanOrEqual(MAX_DESCRIPTION_CHARS)
  }

  const slimmed: Definition[] = Object.entries(map).map(([name, tool]) => ({
    name,
    description: tool.description,
    inputSchema: tool.input,
  }))
  // The allowlist is what makes the one-liners acceptable *only* here: checked
  // as full definitions they fail the same contract.
  expect(contractGaps(slimmed, true)).toEqual([])
  const unexempt = contractGaps(slimmed, false)
  for (const name of LEAN_ONE_LINERS) expect(unexempt.some((failure) => failure.startsWith(`${name}:`))).toBe(true)
})
