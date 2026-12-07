import { expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect } from "effect"
import { definitions } from "../../src/agents/definitions.js"
import plugin from "../../src/server.js"

// Core's test harness lives outside this package (banyancode must not depend on
// core in production). Keep the cross-package imports dynamic so the package
// typecheck program stays scoped to banyancode, as in test/integration/boot.test.ts.
const core = (path: string) => import(["..", "..", "..", "core", path].join("/"))
const { Tool } = await core("src/tool.ts")
const { PluginHost } = await core("src/plugin/host.ts")
const { PluginTestLayer } = await core("test/plugin/fixture.ts")
const { definition } = await core("src/tool/runtime.ts")
const read = await core("src/tool/plugin/read.ts")
const grep = await core("src/tool/plugin/grep.ts")
const glob = await core("src/tool/plugin/glob.ts")
const webfetch = await core("src/tool/plugin/webfetch.ts")

const spec = (id: string) => definitions(5).find((candidate) => candidate.id === id)!.permissions

const chars = (defs: ReadonlyArray<{ description: string; inputSchema?: unknown }>) =>
  defs.reduce((sum, def) => sum + def.description.length + JSON.stringify(def.inputSchema ?? {}).length, 0)

// Descriptions for the three primitives whose modules keep them inline, copied
// verbatim from `packages/core/src/tool/plugin/{read,grep,glob}.ts`; schemas are
// the modules' real `Input`, rendered through core's own `definition`.
const primitive = (name: string, description: string, input: unknown) =>
  definition({ name, description, input, options: { codemode: false } } as never)
const primitives = [
  primitive("read", "Read the contents of a file or directory. Supports text files, images, and PDFs. Images and PDFs are presented directly to the model. Each text line is prefixed by its 1-based line number as <line>: <content>. The prefix is for reference and is not part of the file content. Directory entries are returned one per line. Use offset and limit to read large files or directories in sections. Prefer one larger read over many small slices, and use grep to find specific content in large files.", read.Input),
  primitive("grep", "Search file contents using ripgrep's regular expression syntax or literal text matching. Use it to locate specific code, symbols, or text patterns, and narrow searches with `path` or `include`. Returns matching file paths, line numbers, and line previews.", grep.Input),
  primitive("glob", 'Search file paths using a glob pattern (examples: "**/*.ts", "src/**/*.tsx").', glob.Input),
  primitive("webfetch", webfetch.description, webfetch.Input),
]

test("recon agents stay inside the inline tool-definition budget", async () => {
  const directory = await mkdtemp(join(tmpdir(), "banyancode-tool-budget-"))
  const previous = process.env.BANYANCODE_PROJECT_DB_DIR
  process.env.BANYANCODE_PROJECT_DB_DIR = join(directory, "db")
  try {
    await Effect.runPromise(
      Effect.gen(function* () {
        const ctx = yield* PluginHost.make({ list: () => Effect.succeed([]) })
        yield* plugin.effect(ctx)
        const tools = yield* Tool.Service

        for (const [id, expected, localNames] of [
          ["explore", ["code_find", "codegraph", "glob", "grep", "read", "repo", "webfetch"], ["read", "grep", "glob", "webfetch"]],
          ["scout", ["code_find", "codegraph", "glob", "grep", "read", "repo"], ["read", "grep", "glob"]],
        ] as const) {
          const snapshot = yield* tools.snapshot(spec(id))
          const names = snapshot.definitions.map((item: { name: string }) => item.name).sort()
          const total =
            chars(snapshot.definitions) + chars(primitives.filter((item) => (localNames as readonly string[]).includes(item.name)))
          expect([...names, ...localNames].sort()).toEqual([...expected])
          // Same accounting as script/banyancode/prompt-budget.ts: description +
          // input schema; 2,500 tokens at its chars/4 estimate.
          expect(total).toBeLessThanOrEqual(10_000)
        }
      }).pipe(Effect.scoped, Effect.provide(PluginTestLayer)) as Effect.Effect<void>,
    )
  } finally {
    if (previous === undefined) delete process.env.BANYANCODE_PROJECT_DB_DIR
    else process.env.BANYANCODE_PROJECT_DB_DIR = previous
    await rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
})
