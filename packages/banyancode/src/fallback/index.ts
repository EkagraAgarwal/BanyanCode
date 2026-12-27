import type { Context } from "@opencode/plugin/effect/plugin"
import type { SessionRetry } from "@opencode/plugin/effect/session"
import { ConfigModel } from "@opencode/schema/config/model"
import type { Model } from "@opencode/schema/model"
import { Clock, Effect, Option, Schema, type Scope } from "effect"
import type { Loaded } from "../config/index.js"

/** Failed attempts in a row before a rate limit or a provider outage counts as lasting (about 14s of retries). */
const LASTING_FAILURES = 4
/** A provider that asks to wait longer than this is not worth waiting for. */
const MAX_WAIT_MS = 60_000
const DEFAULT_BLOCK_MS = 10 * 60_000
const MAX_BLOCK_MS = 6 * 60 * 60_000

// Waiting or retrying does not help with these; the plan, balance or budget has to change first.
const LIMITS: Readonly<Record<string, string>> = {
  "provider.chatgpt-limit": "reached its ChatGPT usage limit",
  "provider.go-limit": "reached its OpenCode Go usage limit",
  "provider.free-limit": "reached its free usage limit",
  "provider.budget-limit": "reached the workspace budget",
  "provider.model-budget-limit": "reached its budget",
  "provider.quota": "is out of quota",
}

/** Why a session should leave its model, or undefined when the normal retries should go on. */
export const leaveReason = (event: Pick<SessionRetry, "error" | "attempt" | "decision">) => {
  const limit = LIMITS[event.error.type]
  if (limit !== undefined) return limit
  if (event.error.type === "provider.invalid-request" && /\bto use free models\b/i.test(event.error.message))
    return "refused this version for free use"
  // `attempt` numbers the attempt that would come next, so the first failure reports 2.
  const lasting = event.attempt > LASTING_FAILURES
  if (event.error.type === "provider.rate-limit")
    return lasting || (event.decision.retry && event.decision.delay > MAX_WAIT_MS) ? "is rate limited" : undefined
  if (event.error.type === "provider.internal") return lasting ? "keeps failing" : undefined
  return undefined
}

const keyOf = (model: { readonly providerID: string; readonly id: string }) => `${model.providerID}/${model.id}`

/**
 * Moves a session to the next model of `banyancode_fallback_models` when its own model runs into a usage limit,
 * an empty balance or a lasting outage, and repeats the failed step there. Works the same for subagents and
 * delegated tasks, which nobody watches. Off unless models are listed: another model changes cost and where the
 * code is sent, so BanyanCode never picks one by itself.
 */
export const register = (
  ctx: Context,
  deps: { readonly config: { readonly get: () => Effect.Effect<Loaded> } },
): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    // Models that failed, until when. Shared by this project's sessions, so a second one skips a used-up fallback.
    const blocked = new Map<string, number>()

    yield* ctx.session
      .hook("retry", (event) =>
        Effect.gen(function* () {
          const loaded = yield* deps.config.get()
          const listed = loaded.config.banyancode_fallback_models ?? []
          if (listed.length === 0) return
          const reason = leaveReason(event)
          if (reason === undefined) return
          const now = yield* Clock.currentTimeMillis
          blocked.set(
            keyOf(event.model),
            now + Math.min(Math.max(event.error.retryAfterMs ?? DEFAULT_BLOCK_MS, MAX_WAIT_MS), MAX_BLOCK_MS),
          )
          const current = (yield* ctx.session.get({ sessionID: event.sessionID })).model
          if (current && keyOf(current) !== keyOf(event.model)) {
            // Already moved, by the user or by a request that failed at the same time.
            if (event.kind !== "compaction") event.decision = { retry: true, delay: 0 }
            return
          }
          const available = new Set((yield* ctx.model.list()).data.map(keyOf))
          const next = listed
            .flatMap((entry): Model.Ref[] => {
              const selection = Schema.decodeUnknownOption(ConfigModel.Selection)(entry)
              if (Option.isNone(selection)) return []
              return [
                {
                  providerID: selection.value.providerID,
                  id: selection.value.model,
                  ...(selection.value.variant === undefined ? {} : { variant: selection.value.variant }),
                },
              ]
            })
            .find((model) => available.has(keyOf(model)) && (blocked.get(keyOf(model)) ?? 0) <= now)
          if (next === undefined) return
          yield* ctx.session.switchModel({
            sessionID: event.sessionID,
            model: next,
            reason: `${keyOf(event.model)} ${reason}`,
          })
          // A compaction request is already built for the old model. The runner starts the step over instead.
          event.decision = event.kind === "compaction" ? { retry: false } : { retry: true, delay: 0 }
        }).pipe(Effect.catchCause((cause) => Effect.logWarning("banyancode: model fallback failed", { cause }))),
      )
      .pipe(Effect.orDie)
  })
