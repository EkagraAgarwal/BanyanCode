import { afterEach, describe, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { readFile, rm } from "node:fs/promises"
import { join } from "node:path"
import { Effect } from "effect"
import {
  addWorktree,
  changedFiles,
  freeze,
  removeWorktree,
  restoreProtected,
  tamperedProtected,
  verifierEdits,
} from "../../src/guard/git.js"
import { head, makeRepo, runGit, tempDir, writeFiles } from "./fixture.js"

const roots: string[] = []

afterEach(async () => {
  for (const root of roots.splice(0)) {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 })
  }
})

const project = async (files: Record<string, string>) => {
  const root = await makeRepo(files)
  roots.push(root)
  return root
}

describe("freeze", () => {
  test("captures modified and untracked non-ignored files without touching the index or HEAD", async () => {
    const root = await project({ "a.txt": "one\n", ".gitignore": "ignored.txt\n", "nested/keep.txt": "keep\n" })
    await writeFiles(root, { "a.txt": "two\n", "nested/new.txt": "new\n", "ignored.txt": "ignored\n" })

    const statusBefore = await runGit(root, ["status", "--porcelain"])
    const indexBefore = await runGit(root, ["ls-files", "--stage"])
    const headBefore = await head(root)

    const frozen = await Effect.runPromise(freeze(root, "freeze-test"))

    expect(await runGit(root, ["status", "--porcelain"])).toBe(statusBefore)
    expect(await runGit(root, ["ls-files", "--stage"])).toBe(indexBefore)
    expect(await head(root)).toBe(headBefore)
    expect(frozen.head).toBe(headBefore)
    expect(frozen.commit).not.toBe(headBefore)
    expect(frozen.tree).not.toBe((await runGit(root, ["rev-parse", `${headBefore}^{tree}`])).trim())

    // The private ref keeps the frozen commit alive and names the exact revision.
    expect((await runGit(root, ["rev-parse", "refs/banyancode/guard/freeze-test"])).trim()).toBe(frozen.commit)
    expect(await runGit(root, ["show", `${frozen.commit}:a.txt`])).toBe("two\n")
    expect(await runGit(root, ["show", `${frozen.commit}:nested/new.txt`])).toBe("new\n")

    const files = await Effect.runPromise(changedFiles(root, frozen.head, frozen.commit))
    expect(files).toEqual([
      { status: "M", path: "a.txt" },
      { status: "A", path: "nested/new.txt" },
    ])
  })

  test("a clean working tree freezes to the HEAD tree", async () => {
    const root = await project({ "a.txt": "one\n" })
    const headBefore = await head(root)
    const frozen = await Effect.runPromise(freeze(root, "clean-test"))
    expect(frozen.commit).not.toBe(headBefore)
    expect(await Effect.runPromise(changedFiles(root, frozen.head, frozen.commit))).toEqual([])
  })
})

describe("changedFiles and tamperedProtected", () => {
  test("reports statuses and flags modified or deleted protected files, allowing added ones", async () => {
    const root = await project({
      "src/app.js": "export const value = 1\n",
      "src/protected.test.js": "trusted\n",
      "src/deleted.test.js": "trusted\n",
    })
    const base = await head(root)
    await writeFiles(root, { "src/protected.test.js": "weakened\n", "src/added.test.js": "new\n" })
    await rm(join(root, "src/deleted.test.js"))

    const frozen = await Effect.runPromise(freeze(root, "tamper-test"))
    const files = await Effect.runPromise(changedFiles(root, base, frozen.commit))

    expect(files).toEqual([
      { status: "A", path: "src/added.test.js" },
      { status: "D", path: "src/deleted.test.js" },
      { status: "M", path: "src/protected.test.js" },
    ])
    expect(tamperedProtected(files, ["**/*.test.js"])).toEqual(["src/deleted.test.js", "src/protected.test.js"])
    expect(tamperedProtected(files, [])).toEqual([])
  })
})

describe("verifier worktrees", () => {
  test("checks out the candidate, restores trusted protected files and reports later verifier edits", async () => {
    const root = await project({
      "src/app.js": "export const value = 1\n",
      "test/trusted.test.js": "trusted base\n",
    })
    const base = await head(root)
    await writeFiles(root, { "test/trusted.test.js": "candidate version\n" })
    const frozen = await Effect.runPromise(freeze(root, "worktree-test"))

    const scratch = await tempDir("banyancode-guard-worktree-")
    roots.push(scratch)
    const worktree = join(scratch, "wt")

    await Effect.runPromise(addWorktree(root, worktree, frozen.commit))
    expect((await runGit(worktree, ["rev-parse", "HEAD"])).trim()).toBe(frozen.commit)
    expect(await readFile(join(worktree, "test/trusted.test.js"), "utf8")).toBe("candidate version\n")

    await Effect.runPromise(restoreProtected(worktree, base, ["test/trusted.test.js"]))
    expect(await readFile(join(worktree, "test/trusted.test.js"), "utf8")).toBe("trusted base\n")
    // The restored path is excluded, so it does not count as a verifier edit.
    expect(await Effect.runPromise(verifierEdits(worktree, ["test/trusted.test.js"]))).toEqual([])

    await writeFiles(worktree, { "src/app.js": "export const value = 2\n", ".guard/probe.js": "scratch\n" })
    expect(await Effect.runPromise(verifierEdits(worktree, ["test/trusted.test.js"]))).toEqual(["src/app.js"])

    await Effect.runPromise(removeWorktree(root, worktree))
    expect(existsSync(worktree)).toBe(false)
    expect(await runGit(root, ["worktree", "list", "--porcelain"])).not.toContain(worktree)
  })
})
