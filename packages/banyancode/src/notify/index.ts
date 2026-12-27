import type { Context } from "@opencode/plugin/effect/plugin"
import { Clock, Effect, FiberMap, Stream } from "effect"
import path from "node:path"
import type { Loaded } from "../config/index.js"
import { send } from "./push.js"

const DEFAULT_MIN_SECONDS = 120
// Whoever is at the keyboard answers sooner than this and needs no message.
const UNANSWERED_AFTER = "30 seconds"
const MAX_ERROR_CHARS = 300

/**
 * Sends a message to `banyancode_notify` when a long run ends or a question stays unanswered, for
 * whoever left the computer. The setting is read each time, so it applies without a restart.
 */
export const register = Effect.fn("BanyanNotify.register")(function* (
  ctx: Context,
  deps: { readonly config: { readonly get: () => Effect.Effect<Loaded> } },
) {
  const questions = yield* FiberMap.make<string>()
  // When the work of a top-level session began. Waiting for its subagents does not end it.
  const started = new Map<string, number>()
  // Sessions at work, with the top-level session they work for.
  const working = new Map<string, string>()

  const setting = deps.config.get().pipe(Effect.map((loaded) => loaded.config.banyancode_notify))

  // The session the user sees. None for another agent's delegated task and for guard's verifier:
  // the agent that started them reads the result and answers their questions.
  const visibleRoot = (sessionID: string) =>
    Effect.gen(function* () {
      const read = (id: string) => ctx.session.get({ sessionID: id as Parameters<typeof ctx.session.get>[0]["sessionID"] })
      let session = yield* read(sessionID)
      while (session.parentID) session = yield* read(session.parentID)
      if (session.metadata?.origin === "banyan-mcp" || session.metadata?.banyancode_guard) return
      if (session.location.directory === ctx.location.directory) return session
    }).pipe(Effect.orElseSucceed(() => undefined))

  const notify = Effect.fn("BanyanNotify.notify")(function* (what: string, title: string | undefined, detail?: string) {
    const target = yield* setting
    if (target === undefined) return
    const project = path.basename(ctx.location.directory)
    const failure = yield* Effect.promise(() =>
      send(target, { title: `${what}: ${title ?? "Untitled session"}`, body: detail ? `${project}\n${detail}` : project }),
    )
    if (failure) yield* Effect.logWarning("banyancode_notify: message not sent", { reason: failure })
  })

  const ask = (sessionID: string, id: string, what: string) =>
    Effect.gen(function* () {
      yield* Effect.sleep(UNANSWERED_AFTER)
      const root = yield* visibleRoot(sessionID)
      if (root) yield* notify(what, root.title)
    }).pipe(FiberMap.run(questions, `${sessionID}/${id}`))

  const begin = Effect.fnUntraced(function* (sessionID: string) {
    const root = yield* visibleRoot(sessionID)
    if (!root) return
    working.set(sessionID, root.id)
    if (sessionID === root.id && !started.has(sessionID)) started.set(sessionID, yield* Clock.currentTimeMillis)
  })

  const end = Effect.fnUntraced(function* (sessionID: string, what?: string, error?: string) {
    working.delete(sessionID)
    // An interrupted request gets no reply, and nobody needs to answer it any more.
    for (const [question] of questions)
      if (question.startsWith(`${sessionID}/`)) yield* FiberMap.remove(questions, question)
    const since = started.get(sessionID)
    if (since === undefined) return
    // Its subagents still work in the background, and their results will wake it up again.
    if (what === "Finished" && [...working.values()].includes(sessionID)) return
    started.delete(sessionID)
    if (!what) return
    const target = yield* setting
    const minimum = (typeof target === "object" ? target.min_seconds : undefined) ?? DEFAULT_MIN_SECONDS
    const seconds = Math.round(((yield* Clock.currentTimeMillis) - since) / 1_000)
    if (seconds < minimum) return
    const root = yield* visibleRoot(sessionID)
    const detail = error ? error.slice(0, MAX_ERROR_CHARS) : `after ${duration(seconds)}`
    if (root) yield* notify(what, root.title, detail).pipe(Effect.forkScoped)
  })

  yield* ctx.event
    .subscribe({
      types: [
        "session.execution.started",
        "session.execution.succeeded",
        "session.execution.failed",
        "session.execution.interrupted",
        "permission.asked",
        "permission.replied",
        "form.created",
        "form.replied",
        "form.cancelled",
      ],
    })
    .pipe(
      Stream.runForEach((event) => {
        switch (event.type) {
          case "session.execution.started":
            return begin(event.data.sessionID)
          case "session.execution.succeeded":
            return end(event.data.sessionID, "Finished")
          case "session.execution.failed":
            return end(event.data.sessionID, "Failed", event.data.error.message)
          case "session.execution.interrupted":
            // The user stopped it, or it goes on: a restart and a newer prompt both resume the work.
            if (event.data.reason === "user") return end(event.data.sessionID)
            return event.data.reason === "inactivity" ? end(event.data.sessionID, "Stopped") : Effect.void
          case "permission.asked":
            return ask(event.data.sessionID, event.data.id, "Needs permission")
          case "form.created":
            return ask(event.data.form.sessionID, event.data.form.id, "Has a question")
          case "permission.replied":
            return FiberMap.remove(questions, `${event.data.sessionID}/${event.data.requestID}`)
          case "form.replied":
          case "form.cancelled":
            return FiberMap.remove(questions, `${event.data.sessionID}/${event.data.id}`)
        }
      }),
      Effect.catchCause((cause) => Effect.logWarning("banyancode_notify stopped listening", cause)),
      Effect.forkScoped({ startImmediately: true }),
    )
})

function duration(seconds: number) {
  const minutes = Math.round(seconds / 60)
  if (minutes < 1) return `${seconds} s`
  if (minutes < 60) return `${minutes} min`
  return `${Math.floor(minutes / 60)} h ${minutes % 60} min`
}
