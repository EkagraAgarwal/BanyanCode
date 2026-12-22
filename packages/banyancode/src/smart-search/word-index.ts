import { createHash } from "node:crypto"
import { Effect } from "effect"
import type { Interface as CodegraphRepo } from "../codegraph/codegraph-repo.js"
import { isTestFilePath } from "../codegraph/codegraph-paths.js"
import type { GraphNode } from "../intel/types.js"
import type { Interface as Storage } from "../storage/service.js"
import { queryWords, splitWords } from "./words.js"

/** One file of a ranking, represented by its best matching symbol. */
export interface Hit {
  readonly node: GraphNode
  readonly path: string
}

export interface PendingText {
  readonly hash: string
  readonly text: string
}

const FILES_PER_BATCH = 100
const ROWS_PER_INSERT = 200
const WORD_CHARS = 6000
const EMBEDDED_CHARS = 1000
const WORD_KINDS = ["file", "function", "class", "method", "type", "variable", "route"]
const EMBEDDED_KINDS = new Set(["function", "class", "method", "type"])
const GENERATED = /(^|\/)(gen|generated|dist|vendor)\/|\.gen\.|\.d\.ts$|\.min\.js$/

interface NodeRow {
  readonly id: string
  readonly file_id: string
  readonly kind: GraphNode["kind"]
  readonly name: string
  readonly signature: string | null
  readonly start_line: number
  readonly end_line: number
  readonly path: string
}

const placeholders = (values: readonly unknown[]) => values.map(() => "?").join(", ")

export const relativePath = (path: string, root: string | undefined): string => {
  const file = path.replaceAll("\\", "/")
  const base = root?.replaceAll("\\", "/").replace(/\/+$/, "")
  if (base === undefined || base === "" || !file.toLowerCase().startsWith(`${base.toLowerCase()}/`)) return file
  return file.slice(base.length + 1)
}

const embeddingText = (path: string, node: { kind: string; name: string; signature: string | null; code: string | null }) =>
  `${path}\n${node.kind} ${node.name} ${(node.signature ?? "").slice(0, 200)}\n${(node.code ?? "").slice(0, EMBEDDED_CHARS)}`

const toHit = (row: NodeRow, root: string | undefined): Hit => ({
  path: relativePath(row.path, root),
  node: {
    id: row.id,
    fileID: row.file_id,
    kind: row.kind,
    name: row.name,
    ...(row.signature === null ? {} : { signature: row.signature }),
    startLine: row.start_line,
    endLine: row.end_line,
  },
})

/** Whole-word index over paths, names, signatures and code, brought up to date with the graph before each search. */
export const make = (storage: Storage, repo: Pick<CodegraphRepo, "transaction" | "getMeta">) => {
  const all = <A>(sql: string, params: readonly unknown[] = []) => storage.query<A>(sql, params).pipe(Effect.orDie)
  const root = repo.getMeta().pipe(Effect.map((meta) => meta?.indexedRoot))

  const drop = (fileIDs: readonly string[]) =>
    Effect.gen(function* () {
      yield* all(`DELETE FROM search_words WHERE rowid IN (SELECT id FROM search_nodes WHERE file_id IN (${placeholders(fileIDs)}))`, fileIDs)
      yield* all(`DELETE FROM search_nodes WHERE file_id IN (${placeholders(fileIDs)})`, fileIDs)
      yield* all(`DELETE FROM search_files WHERE file_id IN (${placeholders(fileIDs)})`, fileIDs)
    })

  const addFile = (file: { id: string; path: string; stamp: string }) =>
    Effect.gen(function* () {
      yield* all("INSERT INTO search_files (file_id, stamp) VALUES (?, ?)", [file.id, file.stamp])
      if (GENERATED.test(file.path)) return
      const isTest = isTestFilePath(file.path) || /(^|\/)(tests?|e2e|fixtures?)\//.test(file.path)
      const nodes = yield* all<{ id: string; kind: string; name: string; signature: string | null; code: string | null }>(
        `SELECT id, kind, name, signature, substr(code, 1, ${WORD_CHARS}) AS code FROM codegraph_nodes
         WHERE file_id = ? AND kind IN (${placeholders(WORD_KINDS)})`,
        [file.id, ...WORD_KINDS],
      )
      const words = splitWords(file.path.replace(/[/._-]/g, " "))
      const [last] = yield* all<{ id: number }>("SELECT COALESCE(MAX(id), 0) AS id FROM search_nodes")
      const rows = nodes.map((node, position) => ({
        node,
        id: last!.id + position + 1,
        hash:
          isTest || !EMBEDDED_KINDS.has(node.kind)
            ? null
            : createHash("sha256").update(embeddingText(file.path, node)).digest("hex").slice(0, 32),
      }))
      for (let start = 0; start < rows.length; start += ROWS_PER_INSERT) {
        const batch = rows.slice(start, start + ROWS_PER_INSERT)
        const values = batch.map(() => "(?, ?, ?, ?, ?)").join(", ")
        yield* all(
          `INSERT INTO search_nodes (id, node_id, file_id, is_test, text_hash) VALUES ${values}`,
          batch.flatMap((row) => [row.id, row.node.id, file.id, isTest ? 1 : 0, row.hash]),
        )
        yield* all(
          `INSERT INTO search_words (rowid, path, name, signature, code) VALUES ${values}`,
          batch.flatMap((row) => [
            row.id,
            words,
            `${row.node.name} ${splitWords(row.node.name)}`,
            row.node.signature ?? "",
            row.node.code ?? "",
          ]),
        )
      }
    })

  /** Files whose words are missing or out of date. */
  const behind = all<{ count: number }>(
    `SELECT COUNT(*) AS count FROM codegraph_files f LEFT JOIN search_files s ON s.file_id = f.id
     WHERE s.stamp IS NULL OR s.stamp <> f.content_hash || ':' || f.indexed_at`,
  ).pipe(Effect.map((rows) => rows[0]?.count ?? 0))

  /** Batches keep each write short; the changed files are chosen inside the transaction so two processes cannot race. */
  const sync = Effect.gen(function* () {
    const indexedRoot = yield* root
    while (true) {
      const changed = yield* repo.transaction(
        Effect.gen(function* () {
          const gone = yield* all<{ file_id: string }>(
            `SELECT file_id FROM search_files WHERE file_id NOT IN (SELECT id FROM codegraph_files) LIMIT ${FILES_PER_BATCH}`,
          )
          const files = yield* all<{ id: string; path: string; stamp: string }>(
            `SELECT f.id, f.path, f.content_hash || ':' || f.indexed_at AS stamp FROM codegraph_files f
             LEFT JOIN search_files s ON s.file_id = f.id
             WHERE s.stamp IS NULL OR s.stamp <> f.content_hash || ':' || f.indexed_at LIMIT ${FILES_PER_BATCH}`,
          )
          const stale = [...gone.map((row) => row.file_id), ...files.map((file) => file.id)]
          if (stale.length > 0) yield* drop(stale)
          for (const file of files) yield* addFile({ ...file, path: relativePath(file.path, indexedRoot) })
          return stale.length
        }),
      )
      if (changed === 0) return
      // Lets the host answer other requests between batches.
      yield* Effect.promise(() => new Promise<void>((resolve) => setImmediate(resolve)))
    }
  })

  const bestPerFile = (hits: readonly Hit[], limit: number): Hit[] => {
    const seen = new Set<string>()
    return hits
      .filter((hit) => {
        if (seen.has(hit.path)) return false
        seen.add(hit.path)
        return true
      })
      .slice(0, limit)
  }

  const wantsTests = (words: readonly string[]) => words.some((word) => /^(tests?|specs?|e2e|fixtures?)$/.test(word))

  const keywords = (query: string, limit: number) =>
    Effect.gen(function* () {
      const words = queryWords(query)
      if (words.length === 0) return []
      const rows = yield* all<NodeRow>(
        `SELECT n.id, n.file_id, n.kind, n.name, n.signature, n.start_line, n.end_line, f.path
         FROM (SELECT rowid AS id, bm25(search_words, 6.0, 10.0, 3.0, 1.0) AS rank FROM search_words
               WHERE search_words MATCH ? ORDER BY rank LIMIT 1000) m
         JOIN search_nodes s ON s.id = m.id
         JOIN codegraph_nodes n ON n.id = s.node_id
         JOIN codegraph_files f ON f.id = s.file_id
         ${wantsTests(words) ? "" : "WHERE s.is_test = 0"} ORDER BY m.rank`,
        [words.map((word) => `"${word}"`).join(" OR ")],
      )
      const indexedRoot = yield* root
      return bestPerFile(rows.map((row) => toHit(row, indexedRoot)), limit)
    })

  /** Hits for symbols given best first. */
  const hits = (nodeIDs: readonly string[], limit: number) =>
    Effect.gen(function* () {
      if (nodeIDs.length === 0) return []
      const rows = yield* all<NodeRow>(
        `SELECT n.id, n.file_id, n.kind, n.name, n.signature, n.start_line, n.end_line, f.path
         FROM codegraph_nodes n JOIN codegraph_files f ON f.id = n.file_id WHERE n.id IN (${placeholders(nodeIDs)})`,
        nodeIDs,
      )
      const byID = new Map(rows.map((row) => [row.id, row]))
      const indexedRoot = yield* root
      return bestPerFile(
        nodeIDs.flatMap((id) => {
          const row = byID.get(id)
          return row === undefined ? [] : [toHit(row, indexedRoot)]
        }),
        limit,
      )
    })

  const symbolNames = (fileIDs: readonly string[]) =>
    all<{ file_id: string; name: string }>(
      `SELECT file_id, name FROM codegraph_nodes
       WHERE file_id IN (${placeholders(fileIDs)}) AND kind IN ('function', 'class', 'method', 'type', 'variable')
       ORDER BY file_id, start_line`,
      fileIDs,
    ).pipe(Effect.map((rows) => Map.groupBy(rows, (row) => row.file_id)))

  const pending = (model: string, limit: number) =>
    Effect.gen(function* () {
      const rows = yield* all<{
        text_hash: string
        path: string
        kind: string
        name: string
        signature: string | null
        code: string | null
      }>(
        `SELECT s.text_hash, f.path, n.kind, n.name, n.signature, substr(n.code, 1, ${EMBEDDED_CHARS}) AS code
         FROM (SELECT text_hash, MIN(node_id) AS node_id FROM search_nodes
               WHERE text_hash IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM search_vectors v WHERE v.text_hash = search_nodes.text_hash AND v.model = ?)
               GROUP BY text_hash LIMIT ?) s
         JOIN codegraph_nodes n ON n.id = s.node_id JOIN codegraph_files f ON f.id = n.file_id`,
        [model, limit],
      )
      const indexedRoot = yield* root
      return rows.map((row): PendingText => ({
        hash: row.text_hash,
        text: embeddingText(relativePath(row.path, indexedRoot), row),
      }))
    })

  const progress = (model: string) =>
    all<{ total: number; ready: number }>(
      `SELECT COUNT(*) AS total, COUNT(v.text_hash) AS ready
       FROM (SELECT DISTINCT text_hash FROM search_nodes WHERE text_hash IS NOT NULL) s
       LEFT JOIN search_vectors v ON v.text_hash = s.text_hash AND v.model = ?`,
      [model],
    ).pipe(Effect.map((rows) => rows[0] ?? { total: 0, ready: 0 }))

  const saveVectors = (model: string, rows: ReadonlyArray<{ hash: string; vector: Uint8Array }>) =>
    repo.transaction(
      Effect.forEach(
        rows,
        (row) =>
          all("INSERT OR REPLACE INTO search_vectors (text_hash, model, vector) VALUES (?, ?, ?)", [
            row.hash,
            model,
            row.vector,
          ]),
        { discard: true },
      ),
    )

  const vectors = (model: string) =>
    all<{ node_id: string; vector: Uint8Array }>(
      `SELECT s.node_id, v.vector FROM search_nodes s
       JOIN search_vectors v ON v.text_hash = s.text_hash AND v.model = ?`,
      [model],
    )

  /** Changes whenever the rows behind `vectors` do. */
  const vectorStamp = (model: string) =>
    all<{ stamp: string }>(
      `SELECT (SELECT COALESCE(MAX(id), 0) || ':' || COUNT(*) FROM search_nodes) || ':' ||
              (SELECT COUNT(*) FROM search_vectors WHERE model = ?) AS stamp`,
      [model],
    ).pipe(Effect.map((rows) => rows[0]?.stamp ?? ""))

  const pruneVectors = repo.transaction(
    all(
      "DELETE FROM search_vectors WHERE text_hash NOT IN (SELECT text_hash FROM search_nodes WHERE text_hash IS NOT NULL)",
    ).pipe(Effect.asVoid),
  )

  return { behind, sync, keywords, hits, symbolNames, pending, progress, saveVectors, vectors, vectorStamp, pruneVectors }
}

export type WordIndex = ReturnType<typeof make>
