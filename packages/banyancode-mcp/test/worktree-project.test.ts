// A concrete worktree path belongs to the deepest registered project that
// contains it, even when the MCP server started in an unrelated folder.

import { describe, expect, test } from "bun:test"
import path from "node:path"
import { mkdirSync, mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { TaskEngine } from "../src/engine"
import { resolveConfig, type ResolvedConfig } from "../src/config"
import { createFakePort, type FakePort } from "./fake-port"

const scratch = mkdtempSync(path.join(tmpdir(), "banyancode-mcp-worktree-"))
const serverRoot = path.join(scratch, "server-root")
const project = path.join(scratch, "project")
const nested = path.join(project, "nested")
const concrete = path.join(nested, "task-dir")
mkdirSync(serverRoot, { recursive: true })

const config = (): ResolvedConfig => {
  const base = resolveConfig({ cwd: serverRoot, configPath: path.join(serverRoot, "missing.json"), env: {} })
  return { ...base, worktree: "shared", autonomy: { ...base.autonomy } }
}

const harness = (projects: Array<{ id: string; canonical: string }>) => {
  const port: FakePort = createFakePort({ projects })
  const engine = new TaskEngine({ port, config: config(), root: serverRoot, sweepIntervalMs: 60_000 })
  return { engine, port, close: () => engine.close() }
}

describe("concrete worktree paths and registered projects", () => {
  test("a concrete path works when the server root is unregistered", async () => {
    const h = harness([{ id: "prj_project", canonical: project }])
    const record = await h.engine.start({ prompt: "there", worktree: concrete, mcpClient: "claude-code" })
    expect(record.worktree).toEqual({ directory: concrete, projectID: "prj_project", created: false })
    expect(record.isolation).toBe("worktree")
    expect(h.port.sessions.get(record.sessionID)?.location).toBe(concrete)
    expect(h.port.calls.createWorktree).toHaveLength(0)
    h.close()
  })

  test("the deepest containing project wins", async () => {
    const h = harness([
      { id: "prj_parent", canonical: project },
      { id: "prj_nested", canonical: nested },
    ])
    const record = await h.engine.start({ prompt: "deep", worktree: concrete })
    expect(record.worktree?.projectID).toBe("prj_nested")
    expect(record.worktree?.directory).toBe(concrete)
    h.close()
  })

  test("a relative concrete path resolves against the server root", async () => {
    const h = harness([{ id: "prj_root", canonical: serverRoot }])
    const record = await h.engine.start({ prompt: "relative", worktree: "task-dir" })
    expect(record.worktree).toEqual({
      directory: path.join(serverRoot, "task-dir"),
      projectID: "prj_root",
      created: false,
    })
    h.close()
  })

  test("falls back to the server-root project when no project contains the directory", async () => {
    const h = harness([{ id: "prj_root", canonical: serverRoot }])
    const record = await h.engine.start({ prompt: "outside", worktree: concrete })
    expect(record.worktree).toEqual({ directory: concrete, projectID: "prj_root", created: false })
    h.close()
  })

  test("the error names the requested directory, not the server root", async () => {
    const h = harness([])
    const error = await h.engine.start({ prompt: "nowhere", worktree: concrete }).catch((cause: unknown) => cause)
    expect(error).toBeInstanceOf(Error)
    expect((error as Error).message).toContain(concrete)
    expect((error as Error).message).not.toContain(serverRoot)
    expect((error as Error).message).toContain("open that folder once in BanyanCode")
    h.close()
  })

  test("worktree: new still allocates for the server-root project", async () => {
    const h = harness([{ id: "prj_root", canonical: serverRoot }])
    const record = await h.engine.start({ prompt: "fresh", worktree: "new" })
    expect(record.worktree).toEqual({
      directory: h.port.worktreeDirectory,
      projectID: "prj_root",
      created: true,
    })
    expect(h.port.calls.createWorktree).toHaveLength(1)
    expect(h.port.calls.createWorktree[0]?.projectID).toBe("prj_root")
    expect(h.port.sessions.get(record.sessionID)?.location).toBe(h.port.worktreeDirectory)
    h.close()
  })

  test("worktree: shared needs no project and runs at the server root", async () => {
    const h = harness([])
    const record = await h.engine.start({ prompt: "shared", worktree: "shared" })
    expect(record.isolation).toBe("shared")
    expect(record.worktree).toBeUndefined()
    expect(h.port.sessions.get(record.sessionID)?.location).toBe(serverRoot)
    expect(h.port.calls.createWorktree).toHaveLength(0)
    h.close()
  })
})
