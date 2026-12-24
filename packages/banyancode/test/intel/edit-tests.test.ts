import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect } from "effect"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { Tool } from "@opencode/schema/tool"
import { Storage } from "../../src/storage/index.js"
import { make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import { make as makeIndexer } from "../../src/codegraph/codegraph-indexer.js"
import { make as makePort } from "../../src/integration/codegraph-port.js"
import { registerEditTestsHook } from "../../src/intel/edit-tests.js"

type HookEvent = { tool: string; status: string; input: unknown; result: Tool.Result }

const FILES = {
  "src/math.ts": "export function add(a: number, b: number) {\n  return a + b\n}\n",
  "src/cart.ts":
    'import { add } from "./math"\nexport function total(xs: number[]) {\n  return xs.reduce((sum, x) => add(sum, x), 0)\n}\n',
  "src/lonely.ts": "export function shout(text: string) {\n  return text.toUpperCase()\n}\n",
  "test/math.test.ts":
    'import { expect, test } from "bun:test"\nimport { add } from "../src/math"\ntest("add", () => expect(add(1, 2)).toBe(3))\n',
  "test/cart.test.ts":
    'import { expect, test } from "bun:test"\nimport { total } from "../src/cart"\ntest("total", () => expect(total([1, 2])).toBe(3))\n',
}

/** Writes the fixture project, optionally indexes it with the real indexer, then runs `body` against the hook. */
const withProject = async (
  options: { indexed: boolean },
  body: (
    run: (event: Omit<HookEvent, "status"> & { status?: string }) => Promise<Tool.Result>,
    root: string,
  ) => Promise<void>,
) => {
  const root = await mkdtemp(join(tmpdir(), "banyancode-edit-tests-"))
  try {
    await Promise.all(
      Object.entries(FILES).map(async ([file, text]) => {
        await mkdir(join(root, file, ".."), { recursive: true })
        await writeFile(join(root, file), text)
      }),
    )
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const storage = yield* Storage.open({ projectRoot: root, env: {} })
          const repo = makeRepo(storage)
          const indexer = yield* makeIndexer(repo, storage)
          if (options.indexed) yield* indexer.index({ root, force: true })
          let callback: ((event: HookEvent) => Effect.Effect<void>) | undefined
          const ctx = {
            location: { directory: root, project: { directory: root, canonical: root } },
            tool: {
              hook: (name: string, fn: (event: HookEvent) => Effect.Effect<void>) =>
                Effect.sync(() => {
                  if (name === "execute.after") callback = fn
                  return { dispose: Effect.void }
                }),
            },
          } as unknown as Context
          yield* registerEditTestsHook(ctx, makePort(repo))
          yield* Effect.promise(() =>
            body(async (input) => {
              const event = { status: "completed", ...input }
              await Effect.runPromise(callback!(event))
              return event.result
            }, root),
          )
        }),
      ),
    )
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}

// The runtime hands hooks content as parts and joins text parts with "\n" for the model.
const parts = (text: string) => [{ type: "text" as const, text }]
const edited = (path: string) => ({
  tool: "edit",
  input: { path },
  result: { output: {}, content: parts("Edit applied.") },
})

describe("registerEditTestsHook", () => {
  test("names the tests that cover an edited file, direct users first", async () => {
    await withProject({ indexed: true }, async (run) => {
      const result = await run(edited("src/math.ts"))
      expect(result.content).toEqual(
        parts("Edit applied.\n\nTests covering this file: test/math.test.ts, test/cart.test.ts."),
      )
    })
  })

  test("resolves an absolute path and a write the same way", async () => {
    await withProject({ indexed: true }, async (run, root) => {
      const result = await run({
        tool: "write",
        input: { path: join(root, "src/cart.ts") },
        result: { output: {}, content: parts("Wrote file.") },
      })
      expect(result.content).toEqual(parts("Wrote file.\n\nTests covering this file: test/cart.test.ts."))
    })
  })

  test("a patch over several files names the union", async () => {
    await withProject({ indexed: true }, async (run, root) => {
      const result = await run({
        tool: "patch",
        input: {},
        result: {
          output: {
            applied: [
              { type: "update", resource: "src/cart.ts", target: join(root, "src/cart.ts") },
              { type: "update", resource: "src/lonely.ts", target: join(root, "src/lonely.ts") },
            ],
          },
          content: parts("Success."),
        },
      })
      expect(result.content).toEqual(parts("Success.\n\nTests covering these files: test/cart.test.ts."))
    })
  })

  test("adds nothing when no test covers the file", async () => {
    await withProject({ indexed: true }, async (run) => {
      expect((await run(edited("src/lonely.ts"))).content).toEqual(parts("Edit applied."))
    })
  })

  test("adds nothing when the edited file is itself a test", async () => {
    await withProject({ indexed: true }, async (run) => {
      expect((await run(edited("test/math.test.ts"))).content).toEqual(parts("Edit applied."))
    })
  })

  test("adds nothing when the index has not been built", async () => {
    await withProject({ indexed: false }, async (run) => {
      expect((await run(edited("src/math.ts"))).content).toEqual(parts("Edit applied."))
    })
  })

  test("adds nothing for a failed edit or another tool", async () => {
    await withProject({ indexed: true }, async (run) => {
      expect((await run({ ...edited("src/math.ts"), status: "error" })).content).toEqual(parts("Edit applied."))
      expect((await run({ ...edited("src/math.ts"), tool: "read" })).content).toEqual(parts("Edit applied."))
    })
  })
})
