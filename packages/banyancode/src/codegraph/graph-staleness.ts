/**
 * Coverage threshold shared with codegraph-readiness.ts. Build age is not a
 * staleness signal: the watcher and startup reconcile keep the graph current
 * incrementally.
 */
import { Effect } from "effect"
import { statSync, readFileSync, existsSync } from "node:fs"
import { createHash } from "node:crypto"
import { threadOverBudget, yieldThread } from "./codegraph-indexer.js"
import type { Interface as CodegraphRepoInterface } from "./codegraph-repo.js"

export const STALENESS_COVERAGE_HIGH = 0.5

/**
 * Per-result staleness (Phase 1): given a set of file IDs, batch-fetch the
 * file rows and count how many have an `mtimeMs` newer than their
 * `indexedAt` — i.e. the file changed on disk after (or during) the snapshot
 * the graph was built from. Returns `{ stale, staleFiles }` so tools can
 * surface both the boolean flag (for a `stale-graph` diagnostic) and the
 * count (for a `staleFiles` output field).
 */
export const countStaleFilesFor = (
  repo: CodegraphRepoInterface,
  fileIDs: ReadonlyArray<string>,
): Effect.Effect<{ stale: boolean; staleFiles: number }, never, never> =>
  Effect.gen(function* () {
    if (fileIDs.length === 0) return { stale: false, staleFiles: 0 }
    const files = yield* repo.filesByIDs([...new Set(fileIDs)])
    let staleFiles = 0
    for (const f of files) {
      if ((f.mtimeMs ?? 0) > f.indexedAt) staleFiles++
    }
    return { stale: staleFiles > 0, staleFiles }
  })

export interface DriftProbe {
  readonly discovered: number
  readonly changed: number
  readonly removed: number
  readonly cached: number
  readonly changedPaths: ReadonlyArray<string>
  readonly removedPaths: ReadonlyArray<string>
}

// Size+mtime probe with hash-only-on-diff: a row whose size and mtime both
// match the file on disk is a cache hit with no read; a row whose size
// differs is changed with no read; only size-same/mtime-different rows pay
// for a content read + hash compare, so timestamp-only touches stay cheap.
// Missing files are reported as removed (deleted-file detection). New files
// on disk are NOT discovered here — the watcher plus the once-per-process
// startup discovery walk own discovery; this probe reconciles indexed rows only.
export const probeFileDrift = (
  repo: CodegraphRepoInterface,
): Effect.Effect<DriftProbe, never, never> =>
  Effect.gen(function* () {
    const files = yield* repo.listAllFiles().pipe(Effect.orElseSucceed(() => []))
    const changedPaths: string[] = []
    const removedPaths: string[] = []
    let changed = 0
    let removed = 0
    let cached = 0
    for (const f of files) {
      if (threadOverBudget()) yield* yieldThread
      let stat: { size: number; mtimeMs: number } | undefined
      try {
        if (!existsSync(f.path)) {
          removed++
          removedPaths.push(f.path)
          continue
        }
        const s = statSync(f.path)
        stat = { size: s.size, mtimeMs: s.mtimeMs }
      } catch {
        removed++
        removedPaths.push(f.path)
        continue
      }
      if (f.sizeBytes !== undefined && stat.size !== f.sizeBytes) {
        changed++
        changedPaths.push(f.path)
        continue
      }
      // Stored mtimes are floored at index time (Math.floor in the indexer,
      // as_millis truncation in the native walker) while statSync reports
      // sub-millisecond precision on NTFS/ext4 — floor both sides or every
      // row misses the cache and pays a read + hash.
      if (f.mtimeMs !== undefined && Math.floor(stat.mtimeMs) === Math.floor(f.mtimeMs)) {
        cached++
        continue
      }
      let content: string | undefined
      try {
        content = readFileSync(f.path, "utf8")
      } catch {
        removed++
        removedPaths.push(f.path)
        continue
      }
      const hash = createHash("sha256").update(content).digest("hex")
      if (hash === f.contentHash) cached++
      else {
        changed++
        changedPaths.push(f.path)
      }
    }
    return { discovered: 0, changed, removed, cached, changedPaths, removedPaths }
  })
