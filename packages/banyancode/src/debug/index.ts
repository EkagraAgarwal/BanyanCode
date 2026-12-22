import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, type Scope } from "effect"
import { make } from "./tool.js"

/** One-shot debugger: run a program once and report the values at chosen lines. */
export const register = (ctx: Context): Effect.Effect<void, never, Scope.Scope> =>
  ctx.tool.transform((editor) => editor.add(make(ctx))).pipe(Effect.orDie)

export { NAME_DEBUG } from "./tool.js"
