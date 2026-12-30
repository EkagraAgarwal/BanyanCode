import { Form } from "@opencode/core/form"
import { Plugin } from "@opencode/core/plugin"
import { PluginHost } from "@opencode/core/plugin/host"
import type { SessionAskInput } from "@opencode/plugin/effect/session"
import { Session } from "@opencode/schema/session"
import { expect } from "bun:test"
import { Effect, Fiber } from "effect"
import { testEffect } from "../lib/effect"
import { PluginTestLayer } from "./fixture"

const it = testEffect(PluginTestLayer)

const fields: SessionAskInput["fields"] = [
  {
    key: "next",
    type: "string" as const,
    required: true,
    title: "This session has spent $5.50 of its $5.00 limit. Agents are waiting.",
    custom: true,
    options: [{ value: "raise", label: "Raise to $10.00" }],
  },
]

const pendingForm = (forms: Form.Interface, sessionID: Session.ID) =>
  Effect.gen(function* () {
    while (true) {
      const list = yield* forms.list({ sessionID })
      const first = list[0]
      if (first !== undefined) return first
      yield* Effect.yieldNow
    }
  })

it.effect("session.ask reaches the user and returns the answer", () =>
  Effect.gen(function* () {
    const plugins = yield* Plugin.Service
    const forms = yield* Form.Service
    const host = yield* PluginHost.make(plugins)
    const sessionID = Session.ID.make("ses_ask_answer")
    const fiber = yield* Effect.forkDetach(
      host.session.ask({
        sessionID,
        title: "Spending limit reached",
        metadata: { kind: "spending-limit", limit: 5, spent: 5.5 },
        fields,
      }),
    )
    const pending = yield* pendingForm(forms, sessionID)
    expect(pending.title).toBe("Spending limit reached")
    yield* forms.reply({ id: pending.id, answer: { next: "raise" } })
    const result = yield* Fiber.join(fiber)
    expect(result).toEqual({ status: "answered", answer: { next: "raise" } })
  }),
)

it.effect("an interrupted session.ask caller cancels the form", () =>
  Effect.gen(function* () {
    const plugins = yield* Plugin.Service
    const forms = yield* Form.Service
    const host = yield* PluginHost.make(plugins)
    const sessionID = Session.ID.make("ses_ask_interrupt")
    const fiber = yield* Effect.forkDetach(host.session.ask({ sessionID, title: "Spending limit reached", fields }))
    const pending = yield* pendingForm(forms, sessionID)
    yield* Fiber.interrupt(fiber)
    const state = yield* forms.state(pending.id)
    expect(state.status).toBe("cancelled")
  }),
)
