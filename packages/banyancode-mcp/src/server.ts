// MCP server bootstrap: instructions, capability declaration, task tool
// registration, resources, and the transition→resource-push wiring.

import { McpServer } from "@modelcontextprotocol/server"
import type { ClientCapabilities } from "@modelcontextprotocol/server"
import type { ResolvedConfig } from "./config"
import type { PendingAsk, TaskEngine } from "./engine"
import { registerTaskTools, TaskToolNames } from "./tools-task"
import { registerCodeTools } from "./tools-code"
import { registerVerifyTool } from "./tools-verify"
import { registerBoardTools } from "./tools-board"
import type { RpcCaller } from "./rpc"
import { registerResources } from "./resources"

export const SERVER_NAME = "banyancode"

// The CLI build replaces OPENCODE_VERSION with the real release version. The
// env var keeps source runs and tests able to report one too.
declare const OPENCODE_VERSION: string
const buildVersion = typeof OPENCODE_VERSION === "string" ? OPENCODE_VERSION : undefined

export const resolveServerVersion = (
  env: NodeJS.ProcessEnv = process.env,
  embedded: string | undefined = buildVersion,
): string => {
  const fromEnv = env["BANYANCODE_VERSION"]
  if (fromEnv !== undefined && fromEnv !== "") return fromEnv
  return embedded ?? "0.0.0"
}

export const SERVER_VERSION = resolveServerVersion()

// Taught at initialize. Keep it about WHEN to reach for each tool; the tool
// descriptions carry the details.
export const SERVER_INSTRUCTIONS = [
  "BanyanCode runs coding agents on this machine, usually on models much cheaper than yours. You plan, brief, review and integrate; they search and implement. Tasks survive disconnects and server restarts.",
  "Delegate pieces that stand on their own: a change with its own files and a command that proves it, a broad search, a mechanical sweep. Do small or judgement-heavy work yourself.",
  "Start with banyan_task_start (agent coder, explore, scout, researcher or reviewer; banyan_models lists model ids and prices). The worker sees only your prompt, so give it the goal and why, the files it may change and where to start, decisions already made, what is out of scope, the check command, and what to report.",
  "For edits pass worktree \"new\", or the path of a checkout you prepared if the worker must run builds or tests. A new worktree with changes is kept after the task finishes; banyan_task_result gives its path.",
  "Supervise with banyan_checkup: pass back the cursor, get only what is new for every task, and wait about next_checkup_in_s between calls. Do not loop banyan_task_status. Answer permission asks and questions, or steer a running task, with banyan_task_reply.",
  "A worker's \"done\" is a claim. banyan_task_result returns a short receipt: summary, changed files, worktree. Run the check (banyan_verify, with directory set to that worktree), and open detail=report, diff or transcript only for risky changes or when something does not add up. done_with_failures true means a tool failure was never resolved or an approval was refused.",
  "For a question about the code, use a code tool instead of a task: banyan_code_find for definitions and callers, banyan_repo for how parts connect, tests and excerpts, banyan_change_check for what an edit affects. They read an index: an empty caller list is a hint, not proof, so grep before deleting.",
  "banyan_task_cancel stops one task, banyan_kill stops all.",
  "When several agents share the repo, read banyan_board at the start, banyan_claim files before editing them, and post decisions with its note. banyan_team shows what teammates on other machines change on their pushed branches.",
].join("\n")

export type BootstrapDeps = {
  engine: TaskEngine
  config: ResolvedConfig
  root: string
  /** `client.rpc` for the `banyancode.*` namespaces the code tools call. */
  rpc: RpcCaller
  toolGroups?: string[]
  /**
   * Push `resources/updated` on task transitions. Off for stateless HTTP,
   * where every request gets its own short-lived server and there is no
   * connection to push to (and a listener per request would leak).
   */
  watchTransitions?: boolean
}

export type McpBootstrap = {
  mcp: McpServer
  close: () => Promise<void>
}

const isToolGroupEnabled = (groups: string[] | undefined, group: string): boolean =>
  groups === undefined || groups.includes(group)

export function createMcpServer(deps: BootstrapDeps): McpBootstrap {
  const mcp = new McpServer(
    { name: SERVER_NAME, version: SERVER_VERSION },
    {
      instructions: SERVER_INSTRUCTIONS,
      capabilities: {
        tools: {},
        resources: { subscribe: true, listChanged: true },
      },
    },
  )

  const clientCapabilities = (): ClientCapabilities | undefined => {
    try {
      return mcp.server.getClientCapabilities()
    } catch {
      return undefined
    }
  }

  const supportsSubscribe = (): boolean => {
    const capabilities = clientCapabilities() as unknown as Record<string, unknown> | undefined
    if (capabilities === undefined) return false
    const resources = capabilities["resources"]
    if (resources === null || typeof resources !== "object") return true
    const subscribe = (resources as Record<string, unknown>)["subscribe"]
    return subscribe !== false
  }

  const supportsElicitation = (): boolean => {
    const capabilities = clientCapabilities() as unknown as Record<string, unknown> | undefined
    return capabilities?.["elicitation"] !== undefined
  }

  const clientName = (): string => {
    try {
      return mcp.server.getClientVersion()?.name ?? "unknown"
    } catch {
      return "unknown"
    }
  }

  const elicitPermission = supportsElicitation()
    ? async (ask: PendingAsk): Promise<"allow" | "deny" | "skip"> => {
        if (ask.kind !== "permission") return "skip"
        try {
          const result = await mcp.server.elicitInput({
            message: `BanyanCode asks: ${ask.title}. Approve this once?`,
            requestedSchema: {
              type: "object",
              properties: {
                approve: { type: "boolean", title: "Approve once", default: false },
              },
              required: ["approve"],
            },
          })
          if (result.action !== "accept") return "skip"
          const approve = result.content?.["approve"]
          return approve === true ? "allow" : "deny"
        } catch {
          // A client that advertises elicitation but fails the request must
          // not break the checkup; the ask stays pending.
          return "skip"
        }
      }
    : async () => "skip" as const

  if (isToolGroupEnabled(deps.toolGroups, "task")) {
    registerTaskTools(mcp, {
      engine: deps.engine,
      config: deps.config,
      root: deps.root,
      clientName,
      elicitPermission,
    })
  }

  if (isToolGroupEnabled(deps.toolGroups, "code")) {
    registerCodeTools(mcp, {
      rpc: deps.rpc,
      cwd: deps.root,
      outputChars: deps.config.outputMaxChars,
    })
    registerVerifyTool(mcp, {
      rpc: deps.rpc,
      cwd: deps.root,
      outputChars: deps.config.outputMaxChars,
    })
  }

  const board = isToolGroupEnabled(deps.toolGroups, "board")
    ? registerBoardTools(mcp, { root: deps.root, clientName })
    : undefined

  const resources = registerResources(mcp, { engine: deps.engine, root: deps.root }, supportsSubscribe)
  let taskCount = deps.engine.list().length
  const unsubscribe =
    deps.watchTransitions === false
      ? () => {}
      : deps.engine.onTransition((record) => {
          resources.push(record)
          const next = deps.engine.list().length
          if (next !== taskCount) {
            taskCount = next
            resources.listChanged()
          }
        })

  return {
    mcp,
    close: async () => {
      unsubscribe()
      // Stateless HTTP closes a server per request; its claims must outlive the request (TTL or process exit ends them).
      if (deps.watchTransitions !== false) board?.close()
      await mcp.close().catch(() => undefined)
    },
  }
}

export { TaskToolNames }
export { CodeToolNames } from "./tools-code"
export { VerifyToolName } from "./tools-verify"
export { BoardToolNames } from "./tools-board"

export * as McpServerBootstrap from "./server"
