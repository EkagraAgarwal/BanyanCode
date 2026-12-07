import { afterEach, describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { rm } from "node:fs/promises"
import { Effect } from "effect"
import type { ExcerptOutput } from "../../src/intel/types.js"
import { make as makeRepositoryIntelligence } from "../../src/intel/service.js"
import { buildTools } from "../../src/intel/tools.js"
import { buildProject } from "./graph-fixture.js"

/**
 * `repo op=excerpt`: source + callers sized for a work packet.
 * `graph-fixture` writes real files, so the excerpt code is read from disk and
 * must match the node's line range exactly.
 */

const roots: string[] = []

afterEach(async () => {
  for (const root of roots.splice(0)) {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 })
  }
})

const setup = async () => {
  const project = await buildProject()
  roots.push(project.root)
  const ctx = { permission: { assert: () => Effect.void } } as unknown as Context
  const intel = makeRepositoryIntelligence(project.fixture.port, { cwd: project.root })
  const tools = buildTools({ ctx, port: project.fixture.port, intel })
  const repo = tools.find((tool) => tool.name === "repo")!
  const run = async (input: Record<string, unknown>) => {
    const result = await Effect.runPromise(repo.execute(input, {} as never))
    return { content: result.content, excerpt: (result.output as { excerpt: ExcerptOutput }).excerpt }
  }
  return { project, run }
}

describe("repo op=excerpt", () => {
  test("excerpts a symbol from disk at its graph line range, with callers", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({ op: "excerpt", targets: ["MemoryRepo.update"] })

    expect(content).toContain("packages/core/src/memory-repo.ts:2-4 method update")
    expect(content).toContain("  update(key: string, value: string) {")
    expect(content).toContain("    return { key, value }")
    expect(content).toContain("callers:")
    expect(content).toContain("packages/core/src/effect/rpc-bridge.ts:2 bridgeHook")

    const target = excerpt.targets[0]!
    expect(target).toMatchObject({
      target: "MemoryRepo.update",
      resolved: true,
      path: "packages/core/src/memory-repo.ts",
      startLine: 2,
      endLine: 4,
      kind: "method",
      name: "update",
      source: "disk",
      truncated: false,
    })
    expect(target.code).toBe(
      ["  update(key: string, value: string) {", "    return { key, value }", "  }"].join("\n"),
    )
    expect(target.callers.length).toBeGreaterThan(0)
    expect(target.callers.length).toBeLessThanOrEqual(5)
  })

  test("excerpts an explicit path:start-end range", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({
      op: "excerpt",
      targets: ["packages/core/src/session.ts:2-3"],
    })

    expect(content).toContain("packages/core/src/session.ts:2-3 range session.ts")
    expect(content).toContain("export const resolve = (repo: MemoryRepo) => repo.update('a', 'b')")
    expect(content).toContain("export const boot = (repo: MemoryRepo) => resolve(repo)")

    const target = excerpt.targets[0]!
    expect(target).toMatchObject({
      resolved: true,
      path: "packages/core/src/session.ts",
      startLine: 2,
      endLine: 3,
      kind: "range",
      source: "disk",
    })
    expect(target.code).toBe(
      [
        "export const resolve = (repo: MemoryRepo) => repo.update('a', 'b')",
        "export const boot = (repo: MemoryRepo) => resolve(repo)",
      ].join("\n"),
    )
  })

  test("returns the file outline for a path target without a range", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({ op: "excerpt", targets: ["packages/core/src/memory-repo.ts"] })

    expect(content).toContain("packages/core/src/memory-repo.ts:1-4 outline memory-repo.ts")
    expect(content).toContain("path=packages/core/src/memory-repo.ts")
    expect(content).toContain("class MemoryRepo (1-5)")
    expect(excerpt.targets[0]?.outline?.symbols.map((symbol) => symbol.name)).toEqual(["MemoryRepo", "update"])
  })

  test("truncates the last target to the token budget with a visible marker", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({
      op: "excerpt",
      targets: ["packages/core/src/memory-repo.ts:1-5"],
      budget_tokens: 30,
      callers: false,
    })

    expect(content).toContain("packages/core/src/memory-repo.ts:1-5 range memory-repo.ts")
    expect(content).toContain("\u2026 truncated (")
    expect(content).toContain("more lines)")
    expect((content ?? "").length / 4).toBeLessThanOrEqual(30)

    const target = excerpt.targets[0]!
    expect(target.truncated).toBe(true)
    expect(target.omittedLines).toBeGreaterThan(0)
    expect(excerpt.truncated).toBe(true)
    expect(excerpt.usedTokens).toBeLessThanOrEqual(30)
  })

  test("reports an unresolved target with up to 3 near matches", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({ op: "excerpt", targets: ["packages/core/src/memory.ts:1-2"] })

    expect(content).toContain("unresolved: packages/core/src/memory.ts:1-2")
    const target = excerpt.targets[0]!
    expect(target.resolved).toBe(false)
    expect(target.candidates.length).toBeGreaterThan(0)
    expect(target.candidates.length).toBeLessThanOrEqual(3)
    expect(target.candidates.map((candidate) => candidate.name)).toContain("MemoryRepo")
    expect(content).toContain("MemoryRepo")
  })

  test("reports an unresolved symbol with no near matches", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({ op: "excerpt", targets: ["definitelyMissingSymbol"] })

    expect(content).toContain("unresolved: definitelyMissingSymbol")
    expect(excerpt.targets[0]!.resolved).toBe(false)
    expect(excerpt.targets[0]!.candidates).toEqual([])
  })

  test("defaults the token budget to 1500 and caps it at 8000", async () => {
    const { run } = await setup()
    const dflt = await run({ op: "excerpt", targets: ["MemoryRepo.update"] })
    expect(dflt.excerpt.budgetTokens).toBe(1500)

    const capped = await run({ op: "excerpt", targets: ["MemoryRepo.update"], budget_tokens: 99_999 })
    expect(capped.excerpt.budgetTokens).toBe(8000)
  })

  test("callers default on and can be switched off", async () => {
    const { run } = await setup()
    const on = await run({ op: "excerpt", targets: ["MemoryRepo.update"] })
    expect(on.content).toContain("callers:")
    expect(on.excerpt.targets[0]?.callers.length).toBeGreaterThan(0)

    const off = await run({ op: "excerpt", targets: ["MemoryRepo.update"], callers: false })
    expect(off.content).not.toContain("callers:")
    expect(off.excerpt.targets[0]?.callers).toEqual([])
  })

  test("skips data-file callers but keeps code callers", async () => {
    const { run } = await setup()
    const { content, excerpt } = await run({ op: "excerpt", targets: ["MemoryRepo.update"] })

    const callers = excerpt.targets[0]!.callers
    // `package.json` has a `version` variable node pointing at the target.
    expect(callers.map((caller) => caller.path)).not.toContain("packages/core/package.json")
    expect(callers.map((caller) => caller.signature)).not.toContain("version")
    // Code callers, including `variable` kinds from code files, stay.
    expect(callers.map((caller) => caller.signature)).toContain("bridgeHook")
    expect(callers.some((caller) => caller.path === "packages/core/src/session.ts")).toBe(true)
    expect(content).not.toContain("packages/core/package.json:1 version")
  })
})
