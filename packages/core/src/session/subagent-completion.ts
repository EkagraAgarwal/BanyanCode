export * as SubagentCompletion from "./subagent-completion.js"

import { Effect, Option, type Schema } from "effect"
import type { Job } from "../job.js"
import type { Session } from "../session.js"
import type { SessionMessage } from "./message.js"
import type { SessionSchema } from "./schema.js"
import { partialStepKey } from "./runner/max-steps.js"
import { decodeObject, structuredKey } from "./subagent-result.js"

export const NO_TEXT = "Subagent completed without a text response."

/** Reads the child's final state. `partial` only survives while the capped Step is still the last one. */
export const read = Effect.fnUntraced(function* (
  sessions: Pick<Session.Interface, "get" | "messages">,
  sessionID: SessionSchema.ID,
) {
  const session = yield* sessions.get(sessionID).pipe(Effect.orElseSucceed(() => undefined))
  const structured = Option.getOrUndefined(decodeObject(session?.metadata?.[structuredKey]))
  const partialStep = session?.metadata?.[partialStepKey]
  if (partialStep === undefined) return { partial: false, structured }
  const messages = yield* sessions
    .messages({ sessionID, order: "desc", limit: 20 })
    .pipe(Effect.orElseSucceed(() => []))
  const assistant = messages.find((message) => message.type === "assistant")
  return { partial: assistant?.id === partialStep, structured }
})

export function render(input: {
  readonly sessionID: SessionSchema.ID
  readonly status: string
  readonly output: string
  readonly description?: string
  readonly partial?: boolean
  readonly structured?: Schema.Json
}) {
  const partial = input.partial ? ' partial="true"' : ""
  const description = input.description === undefined ? "" : ` description="${input.description}"`
  const output = input.structured === undefined ? input.output : JSON.stringify(input.structured)
  return `<subagent sessionID="${input.sessionID}" state="${input.status}"${description}${partial}>\n${output}\n</subagent>`
}

export function text(message: SessionMessage.Info | undefined) {
  if (message?.type !== "assistant") return NO_TEXT
  return (
    message.content
      .filter((part) => part.type === "text")
      .map((part) => part.text)
      .filter((text) => text.length > 0)
      .join("\n\n") || NO_TEXT
  )
}

export const deliver = Effect.fnUntraced(function* (
  sessions: Pick<Session.Interface, "synthetic" | "get" | "messages">,
  jobs: Pick<Job.Interface, "completeBackground">,
  input: Pick<Job.Info, "status" | "output" | "error" | "notificationID"> & {
    recovery: Extract<Job.Recovery, { kind: "subagent" }>
    resume?: boolean
  },
) {
  if (input.status === "running") return
  const recovery = input.recovery
  const text =
    input.status === "completed"
      ? (input.output ?? NO_TEXT)
      : input.status === "error"
        ? (input.error ?? "Subagent failed")
        : "Subagent cancelled"
  const completion = input.status === "completed" ? yield* read(sessions, recovery.childSessionID) : undefined
  yield* sessions.synthetic({
    ...(input.notificationID ? { id: input.notificationID } : {}),
    sessionID: recovery.parentSessionID,
    ...(input.resume === false ? { resume: false } : {}),
    description: recovery.description,
    text: render({
      sessionID: recovery.childSessionID,
      status: input.status,
      description: recovery.description,
      output: text,
      ...completion,
    }),
    metadata: {
      source: "subagent",
      childID: recovery.childSessionID,
      agent: recovery.agent,
      state: input.status,
      ...(completion?.partial ? { partial: true } : {}),
      ...(completion?.structured ? { structured: completion.structured } : {}),
    },
  })
  if (input.notificationID) yield* jobs.completeBackground(input.notificationID)
})
