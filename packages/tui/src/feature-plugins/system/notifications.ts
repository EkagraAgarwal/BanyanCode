import { Plugin } from "@opencode/plugin/tui"
import type { AttentionSoundName } from "@opencode/plugin/tui/context"
import { rateLimitMessage } from "../../util/rate-limit"

// A run this long probably lost the user's attention even if the terminal still has focus (or can't report it).
const LONG_RUN_MS = 30_000

function notify(
  context: Plugin.Context,
  input: {
    sessionID: string | undefined
    message: string
    detail?: string
    sound: AttentionSoundName
    long: boolean
    // Questions and permissions block the whole task, so they reach the user even when a subagent asks.
    ask?: boolean
  },
) {
  const session = input.sessionID ? context.data.session.get(input.sessionID) : undefined
  const isSubagent = session?.parentID !== undefined
  void context.attention.notify({
    message: [input.message, session?.title].filter(Boolean).join(" — ") + (input.detail ? `: ${input.detail}` : ""),
    notification: isSubagent && !input.ask ? false : { when: input.long ? "always" : "blurred" },
    sound: { name: input.sound, when: "always" },
  })
}

// Only direct children: a grandchild reports to its own parent, so waiting on it could mean no sound at all. Running
// shells don't count, or a session with a dev server running would never play one.
function hasRunningChild(context: Plugin.Context, sessionID: string) {
  return context.data.session
    .family(sessionID)
    .some(
      (child) =>
        child !== sessionID &&
        context.data.session.get(child)?.parentID === sessionID &&
        context.data.session.status(child) === "running",
    )
}

function rootOf(context: Plugin.Context, sessionID: string): string {
  const parentID = context.data.session.get(sessionID)?.parentID
  if (!parentID || parentID === sessionID) return sessionID
  return rootOf(context, parentID)
}

export default Plugin.define({
  id: "opencode.notifications",
  setup(context) {
    const errored = new Set<string>()
    const terminal = new Set<string>()
    const forms = new Set<string>()
    const permissions = new Set<string>()
    // When each session's current run began, kept across the wakeups a subagent report causes.
    const runStart = new Map<string, number>()

    const long = (sessionID: string | undefined, now: number) => {
      const start = sessionID ? runStart.get(rootOf(context, sessionID)) : undefined
      return start !== undefined && start > 0 && now - start >= LONG_RUN_MS
    }
    const started = (sessionID: string, created: number) => {
      errored.delete(sessionID)
      terminal.delete(sessionID)
      if (!runStart.has(sessionID)) runStart.set(sessionID, created)
    }
    // A user's own interrupt means they are at the keyboard, so only the blurred rule applies to it.
    const ended = (
      sessionID: string,
      created: number,
      interrupt?: "user" | "shutdown" | "superseded" | "inactivity",
    ) => {
      if (terminal.has(sessionID)) return
      terminal.add(sessionID)
      const wasLong = interrupt !== "user" && long(sessionID, created)
      runStart.delete(sessionID)
      if (errored.has(sessionID)) {
        errored.delete(sessionID)
        return
      }
      const session = context.data.session.get(sessionID)
      notify(context, {
        sessionID,
        message: interrupt ? "Stopped" : "Finished",
        sound: session?.parentID ? "subagent_done" : "done",
        long: wasLong,
      })
    }

    const dispose = [
      context.data.on("form.created", (event) => {
        if (forms.has(event.data.form.id)) return
        forms.add(event.data.form.id)
        notify(context, {
          sessionID: event.data.form.sessionID,
          message: "Needs your answer",
          detail: event.data.form.title,
          sound: "question",
          long: long(event.data.form.sessionID, event.created),
          ask: true,
        })
      }),
      context.data.on("form.replied", (event) => forms.delete(event.data.id)),
      context.data.on("form.cancelled", (event) => forms.delete(event.data.id)),
      context.data.on("permission.asked", (event) => {
        if (permissions.has(event.data.id)) return
        permissions.add(event.data.id)
        notify(context, {
          sessionID: event.data.sessionID,
          message: "Needs permission",
          sound: "permission",
          long: long(event.data.sessionID, event.created),
          ask: true,
        })
      }),
      context.data.on("permission.replied", (event) => permissions.delete(event.data.requestID)),
      context.data.on("session.execution.started", (event) => started(event.data.sessionID, event.created)),
      context.data.on("session.execution.succeeded", (event) => {
        // A running subagent's report wakes the session again, so it isn't done yet. Subagent sounds stay as they were.
        const session = context.data.session.get(event.data.sessionID)
        if (!session?.parentID && hasRunningChild(context, event.data.sessionID)) return
        ended(event.data.sessionID, event.created)
      }),
      context.data.on("session.execution.interrupted", (event) =>
        ended(event.data.sessionID, event.created, event.data.reason),
      ),
      context.data.on("session.execution.failed", (event) => {
        const sessionID = event.data.sessionID
        if (terminal.has(sessionID)) return
        if (errored.has(sessionID)) {
          ended(sessionID, event.created)
          return
        }
        errored.add(sessionID)
        if (event.data.error.type !== "provider.free-limit" && event.data.error.type !== "provider.go-limit") {
          const session = context.data.session.get(sessionID)
          const message =
            (session?.model &&
              rateLimitMessage({
                error: event.data.error,
                model: session.model,
                models: context.data.location.model.list(session.location) ?? [],
                command: "/models",
              })) ||
            event.data.error.message
          notify(context, {
            sessionID,
            message: "Failed",
            detail: message,
            sound: "error",
            long: long(sessionID, event.created),
          })
          context.ui.toast.show({
            sessionID,
            title: "Session failed",
            message,
            variant: "error",
          })
        }
        ended(sessionID, event.created)
      }),
    ]

    return () => dispose.reverse().forEach((cleanup) => cleanup())
  },
})
