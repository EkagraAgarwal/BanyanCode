/**
 * Import and cross-file edge derivation tests against the real indexer and
 * SQLite repo (no mocks), covering file-level callers, workspace packages,
 * barrel re-exports, precision rules, incremental parity and staleness.
 */
import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, relative } from "node:path"
import { Effect } from "effect"
import { Storage } from "../../src/storage/index.js"
import { CODEGRAPH_SCHEMA_VERSION, make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import { make as makeIndexer } from "../../src/codegraph/codegraph-indexer.js"
import { statusFromMeta } from "../../src/codegraph/codegraph-readiness.js"

const withTemp = async (fn: (directory: string) => Promise<void>) => {
  const directory = await mkdtemp(join(tmpdir(), "banyancode-codegraph-import-edges-"))
  try {
    await fn(directory)
  } finally {
    await rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
}

const write = async (root: string, path: string, content: string) => {
  const absolute = join(root, path)
  await mkdir(join(absolute, ".."), { recursive: true })
  await writeFile(absolute, content, "utf8")
  return absolute
}

const withIndexer = async (
  root: string,
  fn: (services: {
    repo: ReturnType<typeof makeRepo>
    indexer: Effect.Success<ReturnType<typeof makeIndexer>>
  }) => Effect.Effect<void, unknown, never>,
) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const storage = yield* Storage.open({ projectRoot: root, env: {} })
        const repo = makeRepo(storage)
        const indexer = yield* makeIndexer(repo, storage)
        yield* fn({ repo, indexer })
      }),
    ),
  )

type Relation = {
  readonly kind: string
  readonly fromPath: string
  readonly fromName: string
  readonly fromKind: string
  readonly toPath: string
  readonly toName: string
  readonly toKind: string
}

const readGraph = (repo: ReturnType<typeof makeRepo>, root: string) =>
  Effect.gen(function* () {
    const files = yield* repo.listAllFiles()
    const nodes = yield* repo.listAllNodes()
    const edges = yield* repo.listAllEdges()
    const pathByFileID = new Map(files.map((file) => [file.id, relative(root, file.path).replace(/\\/g, "/")]))
    const nodeByID = new Map(nodes.map((node) => [node.id, node]))
    const relations: Relation[] = edges.flatMap((edge) => {
      const from = nodeByID.get(edge.fromNodeID)
      const to = nodeByID.get(edge.toNodeID)
      if (!from || !to) return []
      return [
        {
          kind: edge.kind,
          fromPath: pathByFileID.get(from.fileID) ?? from.fileID,
          fromName: from.name,
          fromKind: from.kind,
          toPath: pathByFileID.get(to.fileID) ?? to.fileID,
          toName: to.name,
          toKind: to.kind,
        },
      ]
    })
    const relationKey = (relation: Relation) =>
      `${relation.kind}:${relation.fromPath}|${relation.fromKind}:${relation.fromName}->${relation.toPath}|${relation.toKind}:${relation.toName}`
    return {
      files,
      nodes,
      relations,
      edgeKeys: new Set(relations.map(relationKey)),
      fileID: (path: string) => files.find((file) => relative(root, file.path).replace(/\\/g, "/") === path)?.id,
    }
  })

describe("codegraph cross-file caller edges", () => {
  test("a call in a top-level test() callback is attributed to the test file node", async () => {
    await withTemp(async (directory) => {
      await write(directory, "src/math.ts", "export function double(n: number) { return n * 2 }\n")
      await write(
        directory,
        "test/math.test.ts",
        ['import { double } from "../src/math"', 'test("doubles", () => {', "  double(2)", "})"].join("\n"),
      )
      await withIndexer(directory, ({ repo, indexer }) =>
        Effect.gen(function* () {
          yield* indexer.index({ root: directory, force: true })
          const graph = yield* readGraph(repo, directory)
          const testFileID = graph.fileID("test/math.test.ts")
          expect(
            graph.relations.some(
              (r) =>
                r.kind === "calls" &&
                r.fromPath === "test/math.test.ts" &&
                r.fromKind === "file" &&
                r.toPath === "src/math.ts" &&
                r.toName === "double",
            ),
          ).toBe(true)
          const testFileNodeID = `${testFileID}:file`
          expect(graph.relations.some((r) => r.kind === "calls" && r.fromPath === "test/math.test.ts")).toBe(true)
          expect(testFileNodeID.length).toBeGreaterThan(0)
        }),
      )
    })
  })

  test("a module-level call is attributed to the module's file node", async () => {
    await withTemp(async (directory) => {
      await write(directory, "src/math.ts", "export function double(n: number) { return n * 2 }\n")
      await write(directory, "src/run.ts", ['import { double } from "./math"', "double(3)"].join("\n"))
      await withIndexer(directory, ({ repo, indexer }) =>
        Effect.gen(function* () {
          yield* indexer.index({ root: directory, force: true })
          const graph = yield* readGraph(repo, directory)
          expect(
            graph.relations.some(
              (r) =>
                r.kind === "calls" &&
                r.fromPath === "src/run.ts" &&
                r.fromKind === "file" &&
                r.toPath === "src/math.ts" &&
                r.toName === "double",
            ),
          ).toBe(true)
        }),
      )
    })
  })

  test("workspace package imports resolve through package.json exports wildcard", async () => {
    await withTemp(async (directory) => {
      await write(
        directory,
        "packages/core/package.json",
        JSON.stringify({ name: "@opencode/core", exports: { "./*": "./src/*.ts" } }, null, 2),
      )
      await write(
        directory,
        "packages/core/src/models-dev.ts",
        "export function describeModel() { return 'model' }\n",
      )
      await write(
        directory,
        "src/app.ts",
        [
          'import { describeModel } from "@opencode/core/models-dev"',
          "export function run() { return describeModel() }",
        ].join("\n"),
      )
      await withIndexer(directory, ({ repo, indexer }) =>
        Effect.gen(function* () {
          yield* indexer.index({ root: directory, force: true })
          const graph = yield* readGraph(repo, directory)
          expect(
            graph.relations.some(
              (r) =>
                r.kind === "calls" &&
                r.fromPath === "src/app.ts" &&
                r.fromName === "run" &&
                r.toPath === "packages/core/src/models-dev.ts" &&
                r.toName === "describeModel",
            ),
          ).toBe(true)
          const appFileID = graph.fileID("src/app.ts")
          const targetFileID = graph.fileID("packages/core/src/models-dev.ts")
          expect(
            graph.relations.some(
              (r) =>
                r.kind === "imports" &&
                r.fromPath === "src/app.ts" &&
                r.toPath === "packages/core/src/models-dev.ts" &&
                appFileID !== undefined &&
                targetFileID !== undefined,
            ),
          ).toBe(true)
        }),
      )
    })
  })

  test("barrel re-exports resolve plain, renamed and star imports to the declaring file", async () => {
    await withTemp(async (directory) => {
      await write(directory, "src/impl-plain.ts", "export function alpha() { return 1 }\n")
      await write(directory, "src/barrel-plain.ts", 'export { alpha } from "./impl-plain"\n')
      await write(
        directory,
        "src/consumer-plain.ts",
        ['import { alpha } from "./barrel-plain"', "export function useAlpha() { return alpha() }"].join("\n"),
      )
      await write(directory, "src/impl-renamed.ts", "export function beta() { return 1 }\n")
      await write(directory, "src/barrel-renamed.ts", 'export { beta as gamma } from "./impl-renamed"\n')
      await write(
        directory,
        "src/consumer-renamed.ts",
        ['import { gamma } from "./barrel-renamed"', "export function useGamma() { return gamma() }"].join("\n"),
      )
      await write(directory, "src/impl-star.ts", "export function delta() { return 1 }\n")
      await write(directory, "src/barrel-star.ts", 'export * from "./impl-star"\n')
      await write(
        directory,
        "src/consumer-star.ts",
        ['import { delta } from "./barrel-star"', "export function useDelta() { return delta() }"].join("\n"),
      )
      await withIndexer(directory, ({ repo, indexer }) =>
        Effect.gen(function* () {
          yield* indexer.index({ root: directory, force: true })
          const graph = yield* readGraph(repo, directory)
          const expected: Array<{ consumer: string; caller: string; target: string; symbol: string }> = [
            { consumer: "src/consumer-plain.ts", caller: "useAlpha", target: "src/impl-plain.ts", symbol: "alpha" },
            { consumer: "src/consumer-renamed.ts", caller: "useGamma", target: "src/impl-renamed.ts", symbol: "beta" },
            { consumer: "src/consumer-star.ts", caller: "useDelta", target: "src/impl-star.ts", symbol: "delta" },
          ]
          for (const item of expected) {
            expect(
              graph.relations.some(
                (r) =>
                  r.kind === "calls" &&
                  r.fromPath === item.consumer &&
                  r.fromName === item.caller &&
                  r.toPath === item.target &&
                  r.toName === item.symbol,
              ),
            ).toBe(true)
          }
        }),
      )
    })
  })

  test("a local declaration shadows an import and an unused import adds no edge", async () => {
    await withTemp(async (directory) => {
      await write(directory, "src/math.ts", "export function double(n: number) { return n * 2 }\n")
      await write(
        directory,
        "src/shadow.ts",
        [
          'import { double } from "./math"',
          "function double(n: number) { return n }",
          "export function useLocal() { return double(1) }",
        ].join("\n"),
      )
      await write(
        directory,
        "src/unused.ts",
        ['import { double } from "./math"', "export function noop() { return 1 }"].join("\n"),
      )
      await withIndexer(directory, ({ repo, indexer }) =>
        Effect.gen(function* () {
          yield* indexer.index({ root: directory, force: true })
          const graph = yield* readGraph(repo, directory)
          const referencesToMathDouble = graph.relations.filter(
            (r) =>
              r.toPath === "src/math.ts" &&
              r.toName === "double" &&
              r.kind !== "imports" &&
              (r.fromPath === "src/shadow.ts" || r.fromPath === "src/unused.ts"),
          )
          expect(referencesToMathDouble).toEqual([])
        }),
      )
    })
  })

  test("incremental update produces the same edges as a full rebuild", async () => {
    const files: Record<string, string> = {
      "packages/core/package.json": JSON.stringify({ name: "@opencode/core", exports: { "./*": "./src/*.ts" } }),
      "packages/core/src/models-dev.ts": "export function describeModel() { return 'model' }\n",
      "src/impl.ts": ["export function alpha() { return 1 }", "export function beta() { return 2 }"].join("\n"),
      "src/barrel.ts": ['export { alpha, beta as gamma } from "./impl"', 'export * from "./other"'].join("\n"),
      "src/other.ts": "export function delta() { return 3 }\n",
      "src/consumer.ts": [
        'import { alpha, gamma } from "./barrel"',
        "export function useAll() { return alpha() + gamma() }",
      ].join("\n"),
      "src/entry.ts": [
        'import { alpha, gamma } from "./barrel"',
        'import * as Other from "./other"',
        'import { describeModel } from "@opencode/core/models-dev"',
        "alpha()",
        "Other.delta()",
        "describeModel()",
      ].join("\n"),
    }
    const changed: Record<string, string> = {
      ...files,
      "src/impl.ts": ["export function alpha2() { return 1 }", "export function beta() { return 2 }"].join("\n"),
      "src/barrel.ts": ['export { alpha2, beta as gamma2 } from "./impl"', 'export * from "./other"'].join("\n"),
    }

    await withTemp(async (directory) => {
      for (const [path, content] of Object.entries(files)) await write(directory, path, content)
      await withIndexer(directory, ({ repo, indexer }) =>
        Effect.gen(function* () {
          yield* indexer.index({ root: directory, force: true })
          yield* Effect.promise(() => write(directory, "src/impl.ts", changed["src/impl.ts"]!))
          yield* Effect.promise(() => write(directory, "src/barrel.ts", changed["src/barrel.ts"]!))
          yield* indexer.applyChanges({
            root: directory,
            addedOrChanged: [join(directory, "src/impl.ts"), join(directory, "src/barrel.ts")],
            removed: [],
          })
          const incremental = yield* readGraph(repo, directory)
          const incrementalEdges = incremental.edgeKeys

          // Fresh full rebuild of the same final files.
          yield* Effect.promise(() =>
            withTemp(async (fresh) => {
              for (const [path, content] of Object.entries(changed)) await write(fresh, path, content)
              await withIndexer(fresh, ({ repo: freshRepo, indexer: freshIndexer }) =>
                Effect.gen(function* () {
                  yield* freshIndexer.index({ root: fresh, force: true })
                  const full = yield* readGraph(freshRepo, fresh)
                  expect(incrementalEdges).toEqual(full.edgeKeys)
                }),
              )
            }),
          )
        }),
      )
    })
  })
})

describe("codegraph freshness ignores build age", () => {
  test("an old build time with good coverage is ready and gives no warning", () => {
    const old = Date.now() - 9 * 24 * 60 * 60 * 1000
    const result = statusFromMeta({
      graphBuiltAt: old,
      graphVersion: 3,
      graphCoverage: 1,
      totalFiles: 2,
      totalNodes: 3,
      totalEdges: 2,
      schemaVersion: CODEGRAPH_SCHEMA_VERSION,
    })
    expect(result.reason).toBe("ready")
    expect(result.warning).toBeUndefined()
  })
})
