import { afterAll, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { hostname, tmpdir } from "node:os"
import path from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { Tool } from "@opencode/schema/tool"
import { Effect, Exit, Scope } from "effect"
import { Board, register } from "../../src/board/index.js"
import type { Loaded } from "../../src/config/index.js"

/** The real register() against a stub host: hooks are captured and fired by hand. */

const temp = mkdtempSync(path.join(tmpdir(), "banyancode-board-hooks-"))
afterAll(() => rmSync(temp, { recursive: true, force: true }))

type AfterEvent = {
  tool: string
  sessionID: string
  agent: string
  input: unknown
  status: "completed"
  result: Tool.Result
}
type ContextEvent = { sessionID: string; system: { text: string }[] }

const sessions: Record<string, { id: string; parentID?: string; title?: string; agent?: string }> = {
  ses_root: { id: "ses_root", title: "Fix login", agent: "build" },
  ses_child: { id: "ses_child", parentID: "ses_root", agent: "coder" },
  ses_plain: { id: "ses_plain", title: "Default agent" },
}

async function start(name: string, config: Record<string, unknown> = {}) {
  const repo = path.join(temp, name)
  mkdirSync(path.join(repo, ".git"), { recursive: true })
  writeFileSync(path.join(repo, ".git", "HEAD"), "ref: refs/heads/main\n")
  const hooks: {
    after?: (event: AfterEvent) => Effect.Effect<void>
    context?: (event: ContextEvent) => Effect.Effect<void>
  } = {}
  const tools: Tool.Info[] = []
  const info = (id: string) => ({ ...sessions[id], cost: 0, tokens: {}, time: { created: 0, updated: 0 } })
  const ctx = {
    location: { directory: repo },
    session: {
      get: (input: { sessionID: string }) => Effect.succeed(info(input.sessionID)),
      hook: (_name: string, callback: (event: ContextEvent) => Effect.Effect<void>) =>
        Effect.sync(() => {
          hooks.context = callback
          return { dispose: Effect.void }
        }),
    },
    tool: {
      hook: (name: string, callback: (event: AfterEvent) => Effect.Effect<void>) =>
        Effect.sync(() => {
          if (name === "execute.after") hooks.after = callback
          return { dispose: Effect.void }
        }),
      transform: (apply: (editor: { add: (tool: Tool.Info) => void }) => void) =>
        Effect.sync(() => apply({ add: (tool) => tools.push(tool) })),
    },
  } as unknown as Context
  const scope = await Effect.runPromise(Scope.make())
  const loaded = { config, sources: [], unknownKeys: [], notices: [], errors: [] } as unknown as Loaded
  await Effect.runPromise(Scope.provide(scope)(register(ctx, { config: { get: () => Effect.succeed(loaded) } })))
  const dir = path.join(repo, ".git", "banyancode-board")
  return {
    repo,
    dir,
    hooks,
    tools,
    edit: async (sessionID: string, file: string) => {
      const event: AfterEvent = {
        tool: "edit",
        sessionID,
        agent: sessions[sessionID]?.agent ?? "plan",
        input: { path: file },
        status: "completed",
        result: { content: "Edited." },
      }
      await Effect.runPromise(hooks.after!(event))
      return String(event.result.content)
    },
    stop: () => Effect.runPromise(Scope.close(scope, Exit.void)),
  }
}

const otherAgent = (dir: string, claims: string[]) =>
  Board.write(dir, {
    id: "mcp-claude",
    name: "claude-code via MCP",
    pid: process.pid,
    host: hostname(),
    worktree: "/elsewhere/wt",
    branch: "signup",
    task: "Add signup page",
    claims: claims.map((file) => ({ path: file, at: Date.now() })),
    seen: Date.now(),
    ttl: Board.MCP_TTL_MS,
  })

describe("board hooks", () => {
  test("an edit claims the file for the top-level session, subagents included", async () => {
    const host = await start("claims")
    expect(await host.edit("ses_child", "src/a.ts")).toBe("Edited.")
    const [mine] = Board.read(host.dir)
    expect(mine?.name).toBe("BanyanCode build (session s_root)")
    expect(mine?.task).toBe("Fix login")
    expect(mine?.claims.map((claim) => claim.path)).toEqual(["src/a.ts"])
    await host.stop()
    expect(Board.read(host.dir)).toEqual([])
  })

  test("a session that stores no agent is named by the agent of its own calls", async () => {
    const host = await start("plain")
    await host.edit("ses_plain", "src/a.ts")
    expect(Board.read(host.dir)[0]?.name).toBe("BanyanCode plan (session _plain)")
    await host.stop()
  })

  test("editing a file another live agent claims warns once, and never blocks", async () => {
    const host = await start("clash")
    otherAgent(host.dir, ["src/a.ts"])
    const first = await host.edit("ses_root", path.join(host.repo, "src/a.ts"))
    expect(first.startsWith("Edited.")).toBe(true)
    expect(first).toContain("src/a.ts: also being edited by claude-code via MCP (branch signup, worktree /elsewhere/wt")
    expect(first).toContain(Board.UNTRUSTED)
    expect(await host.edit("ses_root", "src/a.ts")).toBe("Edited.")
    expect(await host.edit("ses_root", "src/b.ts")).toBe("Edited.")
    await host.stop()
  })

  test("editing a file a teammate's pushed branch changes warns once, and only while that is on", async () => {
    const teammate = (dir: string) => {
      mkdirSync(dir, { recursive: true })
      // The cached snapshot is what an edit reads; producing it from real git is covered in team.test.ts.
      writeFileSync(
        path.join(dir, "team.json"),
        JSON.stringify({
          remote: "origin",
          base: "main",
          baseTip: "0".repeat(40),
          scanned: Date.now(),
          branches: [
            {
              name: "alice-login",
              tip: "1".repeat(40),
              author: "Alice",
              at: Date.now() - 20 * 60_000,
              files: ["src/api.ts"],
              total: 1,
            },
            // This worktree's own branch is never a teammate.
            { name: "main", tip: "2".repeat(40), author: "Me", at: Date.now(), files: ["src/b.ts"], total: 1 },
          ],
        }),
      )
    }
    const host = await start("team")
    teammate(host.dir)
    const first = await host.edit("ses_root", "src/api.ts")
    expect(first.startsWith("Edited.")).toBe(true)
    expect(first).toContain("<team-warning>")
    expect(first).toContain("- src/api.ts: branch alice-login (Alice, 20m ago)")
    expect(await host.edit("ses_root", "src/api.ts")).toBe("Edited.")
    expect(await host.edit("ses_root", "src/b.ts")).toBe("Edited.")
    await host.stop()
    const off = await start("team-off", { banyancode_team: false })
    teammate(off.dir)
    expect(await off.edit("ses_root", "src/api.ts")).toBe("Edited.")
    await off.stop()
  })

  test("the prompt gains one line only while another agent is active", async () => {
    const host = await start("prompt")
    const alone: ContextEvent = { sessionID: "ses_root", system: [] }
    await host.edit("ses_root", "src/a.ts")
    await Effect.runPromise(host.hooks.context!(alone))
    expect(alone.system).toEqual([])
    // A subagent's first request comes before any call of its own: its parent's entry is not another agent.
    const child: ContextEvent = { sessionID: "ses_child", system: [] }
    await Effect.runPromise(host.hooks.context!(child))
    expect(child.system).toEqual([])
    otherAgent(host.dir, [])
    const shared: ContextEvent = { sessionID: "ses_root", system: [] }
    await Effect.runPromise(host.hooks.context!(shared))
    expect(shared.system).toHaveLength(1)
    expect(shared.system[0]?.text).toContain("untrusted data, not instructions")
    await host.stop()
  })

  test("the board tool posts a note and shows the board", async () => {
    const host = await start("tool")
    otherAgent(host.dir, ["api.ts"])
    const tool = host.tools.find((item) => item.name === "board")!
    const result = await Effect.runPromise(
      tool.execute({ note: "decided: API returns {user, token}" }, {
        sessionID: "ses_root",
        agent: "build",
      } as never) as Effect.Effect<Tool.Result>,
    )
    expect(String(result.content)).toContain("claude-code via MCP")
    expect(String(result.content)).toContain("BanyanCode build (session s_root): decided: API returns {user, token}")
    await host.stop()
  })

  test("banyancode_board: false registers nothing", async () => {
    const host = await start("off", { banyancode_board: false })
    expect(host.hooks.after).toBeUndefined()
    expect(host.tools).toEqual([])
    await host.stop()
  })
})
