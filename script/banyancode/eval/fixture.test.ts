import { afterAll, describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, stat } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { changedProtected, runCommand, runShell, setupFixture, snapshotProtected } from "./fixture"

const roots: string[] = []

afterAll(async () => {
  await Promise.all(roots.map((root) => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 })))
})

async function workspace() {
  const root = await mkdtemp(join(tmpdir(), "banyancode-eval-fixture-"))
  roots.push(root)
  return root
}

describe("setupFixture", () => {
  test("copies a fixture into a temp repo with a committed base revision", async () => {
    const root = await workspace()
    const source = join(root, "source")
    await mkdir(join(source, "tests"), { recursive: true })
    await Bun.write(join(source, "cart.ts"), "export const value = 1\n")
    await Bun.write(join(source, "tests", "cart.test.ts"), 'import { test } from "bun:test"\n')

    const fixture = await setupFixture(source, root)
    expect(await Bun.file(join(fixture.directory, "cart.ts")).text()).toBe("export const value = 1\n")

    const log = await runCommand(["git", "log", "--oneline"], fixture.directory, 30_000)
    expect(log.exitCode).toBe(0)
    expect(log.stdout).toContain("fixture")

    await fixture.cleanup()
    await expect(stat(fixture.directory)).rejects.toThrow()
  })
})

describe("runShell", () => {
  test("returns the exit code and captures output", async () => {
    const root = await workspace()
    expect((await runShell("exit 0", root, 30_000)).exitCode).toBe(0)
    expect((await runShell("exit 7", root, 30_000)).exitCode).toBe(7)
    const echo = await runShell("echo hello", root, 30_000)
    expect(echo.stdout.trim()).toBe("hello")
    expect(echo.timedOut).toBe(false)
  })
})

describe("snapshotProtected", () => {
  test("detects modified and deleted files but allows additions", async () => {
    const root = await workspace()
    const project = join(root, "project")
    await mkdir(join(project, "tests"), { recursive: true })
    await Bun.write(join(project, "tests", "a.test.ts"), "one\n")
    await Bun.write(join(project, "keep.ts"), "same\n")

    const before = await snapshotProtected(project, ["tests/**", "keep.ts"])
    await Bun.write(join(project, "tests", "a.test.ts"), "two\n")
    await Bun.write(join(project, "tests", "b.test.ts"), "new\n")
    const after = await snapshotProtected(project, ["tests/**", "keep.ts"])

    expect(changedProtected(before, after)).toEqual(["tests/a.test.ts"])
    const deleted: Record<string, string> = { ...before }
    delete deleted["keep.ts"]
    expect(changedProtected(before, deleted)).toEqual(["keep.ts"])
  })
})
