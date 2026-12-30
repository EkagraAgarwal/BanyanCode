/**
 * Code-map aggregate (`repo.fileMap` + the `map` RPC handler): per-file
 * symbol counts and file-to-file link totals summed in the service, with the
 * version handshake. Real temp SQLite, no mocks — the handler under test is
 * the same factory `register()` wires into the RPC surface.
 */
import { describe, expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect, Scope } from "effect"
import { Storage } from "../../src/storage/index.js"
import { make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import { make as makeIndexer } from "../../src/codegraph/codegraph-indexer.js"
import { make as makeBuildService } from "../../src/codegraph/codegraph-build-service.js"
import { makeMapHandler } from "../../src/codegraph/index.js"
import type { CodegraphEdge, CodegraphFile, CodegraphNode } from "../../src/codegraph/types.js"

const withTemp = async (fn: (directory: string) => Promise<void>) => {
  const directory = await mkdtemp(join(tmpdir(), "banyancode-codegraph-map-"))
  try {
    await fn(directory)
  } finally {
    await rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
}

type Repo = ReturnType<typeof makeRepo>

const withRepo = async (
  root: string,
  fn: (services: {
    storage: Storage.Interface
    repo: Repo
    map: ReturnType<typeof makeMapHandler>
  }) => Effect.Effect<void, unknown, Scope.Scope>,
) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const storage = yield* Storage.open({ projectRoot: root, env: {} })
        const repo = makeRepo(storage)
        const indexer = yield* makeIndexer(repo, storage)
        const buildService = yield* makeBuildService({ indexer, repo, dbPath: () => storage.path })
        const map = makeMapHandler({ repo, buildService })
        yield* fn({ storage, repo, map })
      }),
    ),
  )

const file = (id: string, path: string, sizeBytes: number): CodegraphFile => ({
  id,
  path,
  contentHash: `hash-${id}`,
  language: "typescript",
  indexedAt: 1,
  sizeBytes,
  mtimeMs: 1,
})

const node = (id: string, fileID: string, name: string, kind: CodegraphNode["kind"] = "function"): CodegraphNode => ({
  id,
  fileID,
  kind,
  name,
  startLine: 1,
  endLine: 1,
})

const edge = (fromNodeID: string, toNodeID: string, kind: CodegraphEdge["kind"]): CodegraphEdge => ({
  id: `${fromNodeID}->${toNodeID}:${kind}`,
  fromNodeID,
  toNodeID,
  kind,
})

/**
 * Files in path order: a.test.ts (idx 0), a.ts (1), b.ts (2), c.ts (3).
 * a.ts uses b.ts twice via `calls`; b.ts references a.ts once; the test file
 * uses a.ts via `tested_by` (stored code→test, swapped). An intra-file call
 * and edges to missing symbols/files must not appear.
 */
const seedGraph = (storage: Storage.Interface, repo: Repo) =>
  Effect.gen(function* () {
    yield* repo.putFile(file("file-test", "a.test.ts", 5))
    yield* repo.putFile(file("file-a", "a.ts", 10))
    yield* repo.putFile(file("file-b", "b.ts", 20))
    yield* repo.putFile(file("file-c", "c.ts", 30))
    yield* repo.putNodes([
      node("n-test-file", "file-test", "a.test.ts", "file"),
      node("n-test", "file-test", "aTest", "test"),
      node("n-a-file", "file-a", "a.ts", "file"),
      node("n-a-run", "file-a", "runA"),
      node("n-a-help", "file-a", "helpA"),
      node("n-b-file", "file-b", "b.ts", "file"),
      node("n-b-run", "file-b", "runB"),
      node("n-c-file", "file-c", "c.ts", "file"),
    ])
    yield* repo.putEdges([
      edge("n-a-run", "n-b-run", "calls"),
      edge("n-a-help", "n-b-run", "calls"),
      edge("n-b-run", "n-a-run", "references"),
      // Stored code -> test; the map must read test -> code.
      edge("n-a-run", "n-test", "tested_by"),
      // Inside one file: left out.
      edge("n-a-run", "n-a-help", "calls"),
    ])
    // Missing endpoints need the FK off; both shapes must be left out.
    yield* storage.query("PRAGMA foreign_keys = OFF")
    yield* repo.putNode(node("n-orphan", "ghost-file", "orphan"))
    yield* repo.putEdges([edge("n-a-run", "n-ghost", "calls"), edge("n-a-run", "n-orphan", "calls")])
    yield* storage.query("PRAGMA foreign_keys = ON")
  })

const expectedFiles: Array<[string, string, string, number, number]> = [
  ["file-test", "a.test.ts", "typescript", 5, 2],
  ["file-a", "a.ts", "typescript", 10, 3],
  ["file-b", "b.ts", "typescript", 20, 2],
  ["file-c", "c.ts", "typescript", 30, 1],
]

const expectedLinks: number[] = [
  0, 1, 2, 1, // a.test.ts -> a.ts, tested_by x1
  1, 2, 0, 2, // a.ts -> b.ts, calls x2
  2, 1, 1, 1, // b.ts -> a.ts, references x1
]

describe("codegraph fileMap", () => {
  test("counts symbols per file and aggregates links with tested_by swapped", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ storage, repo }) =>
        Effect.gen(function* () {
          yield* seedGraph(storage, repo)
          const map = yield* repo.fileMap()
          expect(map.files).toEqual(expectedFiles)
          expect(map.kinds).toEqual(["calls", "references", "tested_by"])
          expect(map.links).toEqual(expectedLinks)
        }),
      )
    })
  })

  test("the same input gives byte-for-byte the same answer", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ storage, repo }) =>
        Effect.gen(function* () {
          yield* seedGraph(storage, repo)
          const first = yield* repo.fileMap()
          const second = yield* repo.fileMap()
          expect(JSON.stringify(second)).toBe(JSON.stringify(first))
          expect(second).toEqual(first)
        }),
      )
    })
  })

  test("sums more rows than one page of nodes and edges", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ repo }) =>
        Effect.gen(function* () {
          yield* repo.putFile(file("file-a", "a.ts", 10))
          yield* repo.putFile(file("file-b", "b.ts", 20))
          yield* repo.putNode(node("n-b-file", "file-b", "b.ts", "file"))
          yield* repo.putNode(node("n-b-run", "file-b", "runB"))
          const nodes: CodegraphNode[] = [node("n-a-file", "file-a", "a.ts", "file")]
          const edges: CodegraphEdge[] = []
          for (let i = 0; i < 20001; i++) {
            const id = "n-a-" + i
            nodes.push(node(id, "file-a", "fn" + i))
            edges.push(edge(id, "n-b-run", "calls"))
          }
          yield* repo.putNodes(nodes)
          yield* repo.putEdges(edges)
          const map = yield* repo.fileMap()
          expect(map.files).toEqual([
            ["file-a", "a.ts", "typescript", 10, 20002],
            ["file-b", "b.ts", "typescript", 20, 2],
          ])
          expect(map.kinds).toEqual(["calls"])
          expect(map.links).toEqual([0, 1, 0, 20001])
        }),
      )
    })
  }, 120_000)
})

describe("codegraph map handler", () => {
  test("a graph that was never built is empty and never unchanged", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ map }) =>
        Effect.gen(function* () {
          const empty = { version: "", unchanged: false, files: [], kinds: [], links: [] }
          expect(yield* map({})).toEqual(empty)
          expect(yield* map({ version: "" })).toEqual(empty)
        }),
      )
    })
  })

  test("unchanged with the current version; full answer otherwise", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ storage, repo, map }) =>
        Effect.gen(function* () {
          yield* seedGraph(storage, repo)
          yield* repo.bumpVersion({})
          const full = yield* map({})
          expect(full).toEqual({
            version: expect.stringMatching(/^1\.\d+$/),
            unchanged: false,
            files: expectedFiles,
            kinds: ["calls", "references", "tested_by"],
            links: expectedLinks,
          })
          expect(yield* map({ version: full.version })).toEqual({
            version: full.version,
            unchanged: true,
            files: [],
            kinds: [],
            links: [],
          })
          expect(yield* map({})).toBe(full)
          expect(yield* map({ version: "0.1" })).toBe(full)
        }),
      )
    })
  })

  test("the answer changes after the version is bumped", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ storage, repo, map }) =>
        Effect.gen(function* () {
          yield* seedGraph(storage, repo)
          yield* repo.bumpVersion({})
          const before = yield* map({})
          yield* repo.putFile(file("file-d", "d.ts", 40))
          yield* repo.putNodes([node("n-d-file", "file-d", "d.ts", "file"), node("n-d-run", "file-d", "runD")])
          yield* repo.putEdge(edge("n-d-run", "n-a-run", "calls"))
          yield* repo.bumpVersion({})
          const after = yield* map({ version: before.version })
          expect(after.version).not.toBe(before.version)
          expect(after.unchanged).toBe(false)
          expect(after.files).toHaveLength(5)
          expect(after.files[4]).toEqual(["file-d", "d.ts", "typescript", 40, 2])
          expect(after.links.slice(-4)).toEqual([4, 1, 0, 1])
          expect((yield* map({ version: after.version })).unchanged).toBe(true)
        }),
      )
    })
  })

  test("a graph built again after it was removed is a new one", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ storage, repo, map }) =>
        Effect.gen(function* () {
          yield* seedGraph(storage, repo)
          yield* repo.bumpVersion({})
          const first = yield* map({})
          yield* repo.clearAll({ dropFile: false })
          yield* repo.putFile(file("file-d", "d.ts", 40))
          yield* Effect.sleep("2 millis")
          yield* repo.bumpVersion({})
          const second = yield* map({ version: first.version })
          expect(second.unchanged).toBe(false)
          expect(second.files).toHaveLength(1)
        }),
      )
    })
  })

  test("requests at the same time share one sum", async () => {
    await withTemp(async (directory) => {
      await withRepo(directory, ({ storage, repo, map }) =>
        Effect.gen(function* () {
          yield* seedGraph(storage, repo)
          yield* repo.bumpVersion({})
          const [a, b] = yield* Effect.all([map({}), map({})], { concurrency: 2 })
          expect(b).toBe(a)
          expect(a.unchanged).toBe(false)
        }),
      )
    })
  })
})
