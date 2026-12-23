import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, type Scope } from "effect"
import { LookTool } from "./tool.js"

/**
 * The `look` tool: a screenshot of a built page plus measured layout facts.
 * Nothing runs until a call, and each call starts and removes its own browser.
 */
export const register = (ctx: Context, deps: LookTool.Options = {}): Effect.Effect<void, never, Scope.Scope> =>
  ctx.tool
    .transform((editor) => {
      editor.add(LookTool.make(ctx, deps))
    })
    .pipe(Effect.asVoid, Effect.orDie)

export { LookTool }
