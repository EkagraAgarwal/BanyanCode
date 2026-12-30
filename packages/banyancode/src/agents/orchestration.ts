import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, type Scope } from "effect"
import type { Loaded } from "../config/index.js"
import { DEFAULT_MAX_SUBAGENTS, MAX_SUBAGENTS_LIMIT } from "../config/schema.js"
import { profileOf } from "./apply.js"
import { applyLeanContext } from "./lean.js"

/**
 * Delegation guidance for agents that can start subagents.
 *
 * Kept to what the model cannot see elsewhere. Core's `subagent` tool already
 * lists the available agents and says that results arrive on their own, and each
 * leaf agent's prompt says how to report, so neither is repeated here.
 */
export function orchestrationText(maxSubagents: number): string {
  return [
    "## Working with subagents",
    "",
    "A subagent works in its own context and only its final message comes back to you. Delegate a piece of work when it stands on its own and would otherwise fill your context: wide exploration, web research, or an implementation slice with its own files and a check that proves it. Do small or tightly coupled work yourself; a handoff has a cost too.",
    "",
    "- A subagent does not see this conversation. Give it the goal, the files and lines to start from, decisions already made, what is out of scope, the command that proves the work, and what to report.",
    `- Up to ${maxSubagents} can run at once with \`background: true\`. At the limit your call waits for a free slot instead of failing. Agents that edit in parallel must own different files.`,
    "- You own the result. Read the diff and run the check before you report success; a subagent saying it is done is not evidence.",
    "- Type checks and full test suites use a lot of memory. Let parallel agents run targeted tests, and run the heavy checks once after their work is in.",
    "- `shared_memory` holds notes that every agent in this session can read. Use it for long findings that several agents need.",
    "",
    "### Local workers (worker-local)",
    "",
    "`worker-local` runs on a slow local model. Use it for small, mechanical edits you can specify exactly: known lines, one file, a check to run. `delegate_local` packs the excerpts for you; or build a packet with `repo op=excerpt` and pass it to `worker-local`. Verify its diff.",
  ].join("\n")
}

/** The orchestrator's own prompt already covers delegation in more depth. */
const SELF_CONTAINED = "orchestrator"

export const clampMaxSubagents = (value: number | undefined): number => {
  if (value === undefined || !Number.isFinite(value)) return DEFAULT_MAX_SUBAGENTS
  return Math.min(MAX_SUBAGENTS_LIMIT, Math.max(1, Math.floor(value)))
}

/**
 * Appended only for agents that hold the `subagent` tool: guidance about tools
 * an agent does not have costs tokens and invites failed calls. The tool set and
 * the cap are fixed for a session, so the block is byte-stable across turns.
 * No manual cache hint: the auto cache policy already breakpoints the last
 * system part, and spending the breakpoint budget here would displace the
 * conversation-tail breakpoint.
 */
export const register = (
  ctx: Context,
  deps: { readonly config: { readonly get: () => Effect.Effect<Loaded> } },
): Effect.Effect<void, never, Scope.Scope> =>
  ctx.session
    .hook("context", (event) =>
      Effect.gen(function* () {
        const loaded = yield* deps.config.get()
        // Lean agents get the single worker policy instead of this block; the
        // codegraph hook pushes the same policy once, so check before pushing.
        if (profileOf(loaded.config, event.agent) === "lean") {
          applyLeanContext(event)
          return
        }
        if (event.agent === SELF_CONTAINED || !("subagent" in event.tools)) return
        event.system.push({
          type: "text",
          text: orchestrationText(clampMaxSubagents(loaded.config.banyancode_max_subagents)),
          metadata: { banyancode: { source: "orchestration" } },
        })
      }).pipe(Effect.catchCause(() => Effect.void)),
    )
    .pipe(Effect.orDie)
