import { afterEach, describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { rm } from "node:fs/promises"
import { Effect } from "effect"
import { make as makeRepositoryIntelligence } from "../../src/intel/service.js"
import { buildTools } from "../../src/intel/tools.js"
import { buildProject } from "./graph-fixture.js"

/**
 * Phase 0.3: `repo` text used to print the graph file UUID (`file-repo`)
 * because the formatter only had `node.fileID`. The tool now resolves the
 * file table and prints the repo-relative path an edit will see.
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
  const content = async (input: Record<string, unknown>) => {
    const result = await Effect.runPromise(repo.execute(input, {} as never))
    return result.content
  }
  return { project, content }
}

describe("repo text paths", () => {
  test("query prints repo-relative paths instead of file UUIDs", async () => {
    const { content } = await setup()
    const text = await content({ op: "query", query: "MemoryRepo", limit: 10 })
    expect(text).toContain("packages/core/src/memory-repo.ts:1-5")
    expect(text).toContain("packages/core/src/memory-repo.ts:2-4")
    expect(text).not.toContain("file-repo")
  })

  test("explain prints repo-relative paths instead of file UUIDs", async () => {
    const { content } = await setup()
    const text = await content({ op: "explain", symbol: "MemoryRepo.update" })
    expect(text).toContain("packages/core/src/memory-repo.ts:2-4")
    expect(text).not.toContain("file-repo")
  })

  test("trace prints repo-relative paths instead of file UUIDs", async () => {
    const { content } = await setup()
    const text = await content({ op: "trace", symbol: "MemoryRepo.update", depth: 3 })
    expect(text).toContain("packages/core/src/session.ts:2-2")
    expect(text).not.toContain("file-session")
  })

  test("tests prints repo-relative paths instead of file UUIDs", async () => {
    const { content } = await setup()
    const text = await content({ op: "tests", symbol: "MemoryRepo.update" })
    expect(text).toContain("packages/core/src/memory-repo.test.ts:3-5")
    expect(text).not.toContain("file-test")
  })
})
