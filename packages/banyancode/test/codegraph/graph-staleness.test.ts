/**
 * probeFileDrift mtime handling. Stored mtimes are floored at index time
 * while statSync reports sub-millisecond precision on NTFS/ext4, so an
 * exact `===` compare missed every row and forced a read + hash per file.
 */
import { describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { mkdirSync, mkdtempSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { Effect } from "effect"
import { Storage } from "../../src/storage/index.js"
import { make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import { probeFileDrift } from "../../src/codegraph/graph-staleness.js"

const withTemp = async (fn: (directory: string) => Promise<void>) => {
  const directory = mkdtempSync(join(tmpdir(), "banyancode-graph-staleness-"))
  try {
    await fn(directory)
  } finally {
    rmSync(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })
  }
}

const writeAt = (directory: string, name: string, content: string, mtimeSeconds: number): string => {
  const file = join(directory, name)
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, content, "utf8")
  utimesSync(file, mtimeSeconds, mtimeSeconds)
  return file
}

describe("probeFileDrift", () => {
  test("fractional mtime matching the floored stored row is cached without reading content", async () => {
    await withTemp(async (directory) => {
      // 1700000000.1234s carries a sub-millisecond fraction (.4ms).
      const file = writeAt(directory, "src/a.ts", "export function alpha() { return 1 }\n", 1700000000.1234)
      const stat = statSync(file)
      // Precondition: this filesystem preserved the sub-millisecond part, so
      // the unfloored stat mtime differs from the stored floored value.
      expect(stat.mtimeMs).not.toBe(Math.floor(stat.mtimeMs))

      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const storage = yield* Storage.open({ projectRoot: directory, env: {} })
            const repo = makeRepo(storage)
            yield* repo.putFile({
              id: "file-a",
              path: file,
              // Wrong on purpose: if the probe reads and hashes the content
              // this mismatches and the file reports `changed`. A `cached`
              // result therefore proves the content was never read.
              contentHash: "wrong-hash",
              language: "typescript",
              indexedAt: Date.now(),
              sizeBytes: stat.size,
              mtimeMs: Math.floor(stat.mtimeMs),
            })
            const probe = yield* probeFileDrift(repo)
            expect(probe.cached).toBe(1)
            expect(probe.changed).toBe(0)
            expect(probe.removed).toBe(0)
            expect(probe.changedPaths).toEqual([])
            expect(probe.removedPaths).toEqual([])
          }),
        ),
      )
    })
  })

  test("same-size content change with a new mtime is reported as changed", async () => {
    await withTemp(async (directory) => {
      const original = "export function alpha() { return 1 }\n"
      const file = writeAt(directory, "src/a.ts", original, 1700000000.1234)
      const stat = statSync(file)
      const contentHash = createHash("sha256").update(original).digest("hex")

      const changed = original.replace("alpha", "omega")
      expect(changed).not.toBe(original)
      expect(Buffer.byteLength(changed)).toBe(Buffer.byteLength(original))
      writeAt(directory, "src/a.ts", changed, 1700000010.5678)
      expect(statSync(file).size).toBe(stat.size)

      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const storage = yield* Storage.open({ projectRoot: directory, env: {} })
            const repo = makeRepo(storage)
            yield* repo.putFile({
              id: "file-a",
              path: file,
              contentHash,
              language: "typescript",
              indexedAt: Date.now(),
              sizeBytes: stat.size,
              mtimeMs: Math.floor(stat.mtimeMs),
            })
            const probe = yield* probeFileDrift(repo)
            expect(probe.cached).toBe(0)
            expect(probe.changed).toBe(1)
            expect(probe.removed).toBe(0)
            expect(probe.changedPaths).toEqual([file])
          }),
        ),
      )
    })
  })
})
