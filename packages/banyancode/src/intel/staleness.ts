import { Effect } from "effect"
import type { CodegraphPort } from "./codegraph-port.js"
import type { GraphMeta } from "./types.js"

/**
 * Meta-level staleness: a never-built graph or coverage below 0.5. Build age
 * alone is not staleness because the watcher and startup reconcile keep the
 * graph current incrementally; per-file drift is checked separately by
 * `countStaleFilesFor`.
 */

export interface StaleResult {
  readonly stale: boolean
  readonly severity?: "med" | "high"
  readonly reason?: string
}

const STALENESS_COVERAGE_HIGH = 0.5

export const isStale = (meta: Pick<GraphMeta, "graphCoverage"> | undefined): StaleResult => {
  if (meta === undefined) return { stale: true, severity: "high", reason: "graph has not been built" }
  if (meta.graphCoverage < STALENESS_COVERAGE_HIGH) {
    return {
      stale: true,
      severity: "high",
      reason: `graph coverage is ${(meta.graphCoverage * 100).toFixed(0)}%; large parts of the codebase are unindexed`,
    }
  }
  return { stale: false }
}

/**
 * Per-file drift: files whose `mtimeMs` is newer than their `indexedAt`
 * changed on disk after the snapshot the graph was built from.
 */
export const countStaleFilesFor = (
  port: CodegraphPort,
  fileIDs: ReadonlyArray<string>,
): Effect.Effect<{ stale: boolean; staleFiles: number }> =>
  Effect.gen(function* () {
    if (fileIDs.length === 0) return { stale: false, staleFiles: 0 }
    const files = yield* port.listFiles()
    const wanted = new Set(fileIDs)
    let staleFiles = 0
    for (const file of files) {
      if (!wanted.has(file.id)) continue
      if ((file.mtimeMs ?? 0) > file.indexedAt) staleFiles++
    }
    return { stale: staleFiles > 0, staleFiles }
  })
