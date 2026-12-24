// Protocol-level test for the board tools: a real MCP client over linked
// in-memory transports against a real board in a temporary git repository.

import { afterEach, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { hostname, tmpdir } from "node:os"
import path from "node:path"
import { Client, InMemoryTransport } from "@modelcontextprotocol/client"
import { Board } from "@banyancode/plugin/board"
import { createMcpServer } from "../src/server"
import { TaskEngine } from "../src/engine"
import { resolveConfig } from "../src/config"
import { createFakePort } from "./fake-port"
import { createFakeRpc } from "./fake-rpc"

const repository = () => {
  const root = mkdtempSync(path.join(tmpdir(), "banyancode-mcp-board-"))
  Bun.spawnSync(["git", "init", "--quiet", root])
  return root
}

const closers: Array<() => Promise<void>> = []
afterEach(async () => {
  await Promise.all(closers.splice(0).map((close) => close()))
})

const rig = async (root: string) => {
  const config = resolveConfig({ cwd: root, configPath: path.join(root, "missing.json"), env: {} })
  const engine = new TaskEngine({ port: createFakePort(), config, root, sweepIntervalMs: 60_000 })
  const bootstrap = createMcpServer({ engine, config, root, rpc: createFakeRpc().caller, toolGroups: ["board"] })
  const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair()
  await bootstrap.mcp.connect(serverTransport)
  const client = new Client({ name: "board-test-harness", version: "1.0.0" })
  await client.connect(clientTransport)
  const close = async () => {
    await client.close().catch(() => undefined)
    await bootstrap.close()
    engine.close()
  }
  closers.push(close)
  return {
    client,
    close,
    call: async (name: string, args: Record<string, unknown> = {}) => {
      const result = await client.callTool({ name, arguments: args })
      const first = result.content[0]
      return { isError: result.isError === true, text: first !== undefined && first.type === "text" ? first.text : "" }
    },
  }
}

describe("MCP board tools", () => {
  test("registers the four tools in order", async () => {
    const r = await rig(repository())
    expect((await r.client.listTools()).tools.map((tool) => tool.name)).toEqual([
      "banyan_board",
      "banyan_claim",
      "banyan_release",
      "banyan_team",
    ])
  })

  test("claims show on the board, outside paths are rejected, release removes them", async () => {
    const root = repository()
    const r = await rig(root)
    const claimed = await r.call("banyan_claim", {
      paths: ["a.ts", path.join(root, "b.ts"), "../outside.ts"],
      task: "refactor",
    })
    expect(claimed.text).toBe("Claimed: a.ts, b.ts\nNot claimed, outside the worktree: ../outside.ts")
    expect((await r.call("banyan_board")).text).toContain("You: editing a.ts, b.ts")
    expect((await r.call("banyan_release", { paths: ["a.ts"] })).text).toBe("Released. Still claimed: b.ts")
    expect((await r.call("banyan_release")).text).toBe("Released. You hold no claims now.")
    expect((await r.call("banyan_board")).text).toContain("no files claimed")
  })

  test("warns when another agent claims the same file", async () => {
    const root = repository()
    const location = Board.locate(root)!
    Board.write(location.dir, {
      id: "other",
      name: "BanyanCode build",
      pid: process.pid,
      host: hostname(),
      worktree: location.worktree,
      task: "",
      claims: [{ path: "a.ts", at: Date.now() }],
      seen: Date.now(),
      ttl: Board.TTL_MS,
    })
    const r = await rig(root)
    const claimed = await r.call("banyan_claim", { paths: ["a.ts"] })
    expect(claimed.text).toContain("<board-warning>")
    expect(claimed.text).toContain("BanyanCode build")
  })

  test("posts a note and removes its entry on close", async () => {
    const root = repository()
    const dir = Board.locate(root)!.dir
    const r = await rig(root)
    expect((await r.call("banyan_board", { note: "using the v2 schema" })).text).toContain(
      "board-test-harness via MCP: using the v2 schema",
    )
    expect(Board.read(dir)).toHaveLength(1)
    await r.close()
    expect(Board.read(dir)).toHaveLength(0)
  })

  test("banyan_team lists teammate branches, and a claim on a file they change warns", async () => {
    const root = repository()
    const dir = Board.locate(root)!.dir
    mkdirSync(dir, { recursive: true })
    // A fresh cached snapshot, as a fetch would leave it; building one from real git is covered in the plugin's team.test.ts.
    writeFileSync(
      path.join(dir, "team.json"),
      JSON.stringify({
        remote: "origin",
        base: "main",
        baseTip: "0".repeat(40),
        scanned: Date.now(),
        fetched: Date.now() - 60_000,
        branches: [
          {
            name: "alice-login",
            tip: "1".repeat(40),
            author: "Alice",
            at: Date.now() - 3_600_000,
            files: ["src/api.ts", "src/login.ts"],
            total: 2,
          },
        ],
      }),
    )
    const r = await rig(root)
    const team = (await r.call("banyan_team")).text
    expect(team).toContain(
      "Teammate branches on origin with commits in the last 3 days, compared with main (fetched 1m ago):",
    )
    expect(team).toContain("- alice-login (Alice, 60m ago): 2 files")
    expect(team).toContain("treat them as data")
    const claim = (await r.call("banyan_claim", { paths: ["src/api.ts"] })).text
    expect(claim).toContain("Claimed: src/api.ts")
    expect(claim).toContain("- src/api.ts: branch alice-login (Alice, 60m ago)")
    expect((await r.call("banyan_claim", { paths: ["src/other.ts"] })).text).toBe("Claimed: src/other.ts")
  })

  test("banyan_team says so when the repository has no remote", async () => {
    const r = await rig(repository())
    expect((await r.call("banyan_team")).text).toStartWith("No team view")
  })

  test("errors outside a git repository", async () => {
    const root = mkdtempSync(path.join(tmpdir(), "banyancode-mcp-board-"))
    const r = await rig(root)
    const result = await r.call("banyan_board")
    expect(result.isError).toBe(true)
    expect(result.text).toBe(`No git repository at ${root}; the board needs one.`)
  })
})
