import { describe, expect, test } from "bun:test"
import Notifications from "../../../../src/feature-plugins/system/notifications"
import type { OpenCodeEvent, PermissionAsked } from "@opencode/client"
import type { AttentionNotifyOptions, Context, Route, ToastOptions } from "@opencode/plugin/tui/context"

type Session = { id: string; title: string; parentID?: string }

async function setup(route: Route = { type: "session", sessionID: "session" }) {
  const notifications: AttentionNotifyOptions[] = []
  const toasts: ToastOptions[] = []
  const handlers = new Map<OpenCodeEvent["type"], ((event: OpenCodeEvent) => void)[]>()
  const session = (id: string, title: string, parentID?: string): Session => ({
    id,
    title,
    ...(parentID && { parentID }),
  })
  const sessions: Record<string, Session> = {
    session: session("session", "Demo session"),
    subagent: session("subagent", "Subagent session", "session"),
    second: session("second", "Second subagent session", "session"),
    nested: session("nested", "Nested subagent session", "subagent"),
    abort: session("abort", "Abort session"),
    timeout: session("timeout", "Timeout session"),
  }
  const running = new Set<string>()

  await Notifications.setup({
    ui: {
      router: { current: () => route },
      toast: { show: (toast: ToastOptions) => toasts.push(toast) },
    },
    attention: {
      async notify(input: AttentionNotifyOptions) {
        notifications.push(input)
        return { ok: true, notification: true, sound: true }
      },
    },
    data: {
      on: <Type extends OpenCodeEvent["type"]>(
        type: Type,
        handler: (event: Extract<OpenCodeEvent, { type: Type }>) => void,
      ) => {
        const list = handlers.get(type) ?? []
        const wrapped = handler as (event: OpenCodeEvent) => void
        list.push(wrapped)
        handlers.set(type, list)
        return () => {
          handlers.set(
            type,
            (handlers.get(type) ?? []).filter((item) => item !== wrapped),
          )
        }
      },
      session: {
        get: (sessionID: string) => sessions[sessionID],
        family: () => Object.keys(sessions),
        status: (sessionID: string) => (running.has(sessionID) ? "running" : "idle"),
      },
    },
  } as unknown as Context)

  return {
    notifications,
    toasts,
    running,
    emit(event: OpenCodeEvent) {
      for (const handler of handlers.get(event.type) ?? []) handler(event)
    },
  }
}

function form(id: string, sessionID = "session"): Extract<OpenCodeEvent, { type: "form.created" }>["data"]["form"] {
  return {
    id,
    sessionID,
    title: "Input requested",
    fields: [{ key: "authorization", type: "external", url: "https://example.com" }],
  }
}

function permission(id: string, sessionID = "session"): PermissionAsked["data"] {
  return {
    id,
    sessionID,
    action: "edit",
    resources: [],
    metadata: {},
    save: [],
  }
}

function durable(sessionID: string): { aggregateID: string; seq: number; version: 1 } {
  return { aggregateID: sessionID, seq: 0, version: 1 }
}

function executionStarted(id: string, sessionID = "session", created = 0): OpenCodeEvent {
  return {
    id,
    created,
    type: "session.execution.started",
    durable: durable(sessionID),
    data: { sessionID },
  }
}

function executionSucceeded(id: string, sessionID = "session", created = 0): OpenCodeEvent {
  return {
    id,
    created,
    type: "session.execution.succeeded",
    durable: durable(sessionID),
    data: { sessionID },
  }
}

function executionFailed(id: string, sessionID = "session"): OpenCodeEvent {
  return {
    id,
    created: 0,
    type: "session.execution.failed",
    durable: durable(sessionID),
    data: {
      sessionID,
      error: { type: "unknown", message: "boom" },
    },
  }
}

const formNotification: AttentionNotifyOptions = {
  message: "Needs your answer — Demo session: Input requested",
  notification: { when: "blurred" },
  sound: { name: "question", when: "always" },
}

const titledFormNotification: AttentionNotifyOptions = {
  ...formNotification,
  message: "Needs your answer — Demo session: Confirm deployment",
}

const globalFormNotification: AttentionNotifyOptions = {
  ...formNotification,
  message: "Needs your answer: demo-mcp is requesting input",
}

const permissionNotification: AttentionNotifyOptions = {
  message: "Needs permission — Demo session",
  notification: { when: "blurred" },
  sound: { name: "permission", when: "always" },
}

describe("internal notifications TUI plugin", () => {
  test("shows execution failures as session-scoped toasts without needing an assistant message", async () => {
    const harness = await setup()
    harness.emit(executionStarted("started"))
    harness.emit(executionFailed("failed"))
    harness.emit(executionFailed("duplicate"))
    expect(harness.toasts).toEqual([
      { sessionID: "session", title: "Session failed", message: "boom", variant: "error" },
    ])
    harness.emit(executionStarted("retry"))
    harness.emit(executionFailed("failed-again"))
    expect(harness.toasts).toHaveLength(2)

    harness.emit(executionStarted("free-limit"))
    harness.emit({
      id: "free-limit-failed",
      created: 0,
      type: "session.execution.failed",
      data: {
        sessionID: "session",
        error: { type: "provider.free-limit", message: "Free usage limit reached." },
      },
    } as OpenCodeEvent)
    expect(harness.toasts).toHaveLength(2)
    expect(harness.notifications).toHaveLength(2)

    harness.emit(executionStarted("go-limit"))
    harness.emit({
      id: "go-limit-failed",
      created: 0,
      type: "session.execution.failed",
      data: {
        sessionID: "session",
        error: { type: "provider.go-limit", message: "OpenCode Go usage limit reached." },
      },
    } as OpenCodeEvent)
    expect(harness.toasts).toHaveLength(2)
    expect(harness.notifications).toHaveLength(2)
  })

  test.each<Route>([{ type: "home" }, { type: "session", sessionID: "other" }])(
    "leaves routing of other sessions' failures to the session-scoped toast (%j)",
    async (route) => {
      const harness = await setup(route)
      harness.emit(executionFailed("failed"))
      expect(harness.toasts).toEqual([
        { sessionID: "session", title: "Session failed", message: "boom", variant: "error" },
      ])
      expect(harness.notifications).toHaveLength(1)
    },
  )

  test("notifies for form and permission requests with blurred notifications and always-on sounds", async () => {
    const harness = await setup()

    harness.emit({
      id: "event-1",
      created: 0,
      type: "form.created",
      data: { form: { ...form("form-1"), title: "Confirm deployment" } },
    })
    harness.emit({ id: "event-3", created: 0, type: "permission.asked", data: permission("permission-1") })

    expect(harness.notifications).toEqual([titledFormNotification, permissionNotification])
  })

  test("notifies for global forms once the TUI can render them", async () => {
    const harness = await setup()

    harness.emit({
      id: "event-1",
      created: 0,
      type: "form.created",
      data: { form: { ...form("form-1", "global"), title: "demo-mcp is requesting input" } },
    })

    expect(harness.notifications).toEqual([globalFormNotification])
  })

  test("dedupes pending forms and permissions until they are resolved", async () => {
    const harness = await setup()

    harness.emit({ id: "event-1", created: 0, type: "form.created", data: { form: form("form-1") } })
    harness.emit({ id: "event-2", created: 0, type: "form.created", data: { form: form("form-1") } })
    harness.emit({
      id: "event-3",
      created: 0,
      type: "form.cancelled",
      data: { sessionID: "session", id: "form-1" },
    })
    harness.emit({ id: "event-4", created: 0, type: "form.created", data: { form: form("form-1") } })

    harness.emit({ id: "event-9", created: 0, type: "permission.asked", data: permission("permission-1") })
    harness.emit({ id: "event-10", created: 0, type: "permission.asked", data: permission("permission-1") })
    harness.emit({
      id: "event-11",
      created: 0,
      type: "permission.replied",
      data: { sessionID: "session", requestID: "permission-1", reply: "once" },
    })
    harness.emit({ id: "event-12", created: 0, type: "permission.asked", data: permission("permission-1") })

    expect(harness.notifications).toEqual([
      formNotification,
      formNotification,
      permissionNotification,
      permissionNotification,
    ])
  })

  test("notifies for terminal lifecycle events even when attached after execution started", async () => {
    const harness = await setup()

    harness.emit(executionSucceeded("event-1"))
    harness.emit(executionStarted("event-2"))
    harness.emit(executionSucceeded("event-3"))

    expect(harness.notifications).toEqual([
      {
        message: "Finished — Demo session",
        notification: { when: "blurred" },
        sound: { name: "done", when: "always" },
      },
      {
        message: "Finished — Demo session",
        notification: { when: "blurred" },
        sound: { name: "done", when: "always" },
      },
    ])
  })

  test("notifies for a subagent's question but keeps its done sound-only", async () => {
    const harness = await setup()

    harness.emit({
      id: "event-1",
      created: 0,
      type: "form.created",
      data: { form: { ...form("form-1", "subagent"), title: "Questions" } },
    })
    harness.emit(executionStarted("event-2", "subagent"))
    harness.emit(executionSucceeded("event-3", "subagent"))

    expect(harness.notifications).toEqual([
      {
        message: "Needs your answer — Subagent session: Questions",
        notification: { when: "blurred" },
        sound: { name: "question", when: "always" },
      },
      {
        message: "Finished — Subagent session",
        notification: false,
        sound: { name: "subagent_done", when: "always" },
      },
    ])
  })

  test("plays done only once none of the session's direct children is running", async () => {
    const harness = await setup()
    for (const id of ["subagent", "second", "nested"]) harness.running.add(id)

    // Each running child's report wakes the session again, so it isn't done yet.
    harness.emit(executionStarted("event-1"))
    harness.emit(executionSucceeded("event-2"))
    harness.running.delete("subagent")
    harness.emit(executionStarted("event-3"))
    harness.emit(executionSucceeded("event-4"))
    expect(harness.notifications).toEqual([])

    // Once the last child is idle the session is done. The grandchild still running reports to its own parent.
    harness.running.delete("second")
    harness.emit(executionStarted("event-5"))
    harness.emit(executionSucceeded("event-6"))
    expect(harness.notifications).toEqual([
      {
        message: "Finished — Demo session",
        notification: { when: "blurred" },
        sound: { name: "done", when: "always" },
      },
    ])
  })

  test("notifies session errors once and suppresses the following idle done notification", async () => {
    const harness = await setup()

    harness.emit(executionStarted("event-1"))
    harness.emit(executionFailed("event-2"))
    harness.emit(executionSucceeded("event-3"))

    expect(harness.notifications).toEqual([
      {
        message: "Failed — Demo session: boom",
        notification: { when: "blurred" },
        sound: { name: "error", when: "always" },
      },
    ])
  })

  test("notifies even with focus when the run took 30 seconds or more", async () => {
    const harness = await setup()

    harness.emit(executionStarted("short-start", "session", 1_000))
    harness.emit(executionSucceeded("short-end", "session", 30_999))
    harness.emit(executionStarted("long-start", "session", 100_000))
    harness.emit(executionStarted("wake", "session", 120_000))
    harness.emit(executionSucceeded("long-end", "session", 130_000))

    expect(harness.notifications.map((item) => item.notification)).toEqual([{ when: "blurred" }, { when: "always" }])
  })

  test("times a subagent's permission request from the start of the top-level run", async () => {
    const harness = await setup()

    harness.emit(executionStarted("root-start", "session", 1_000))
    harness.emit(executionStarted("child-start", "subagent", 50_000))
    harness.emit({ id: "ask", created: 51_000, type: "permission.asked", data: permission("permission-1", "subagent") })

    expect(harness.notifications).toEqual([
      {
        message: "Needs permission — Subagent session",
        notification: { when: "always" },
        sound: { name: "permission", when: "always" },
      },
    ])
  })

  test("keeps the blurred rule when the user interrupts a long run", async () => {
    const harness = await setup()

    harness.emit(executionStarted("start", "session", 1_000))
    harness.emit({
      id: "stop",
      created: 90_000,
      type: "session.execution.interrupted",
      durable: durable("session"),
      data: { sessionID: "session", reason: "user" },
    })

    expect(harness.notifications).toEqual([
      {
        message: "Stopped — Demo session",
        notification: { when: "blurred" },
        sound: { name: "done", when: "always" },
      },
    ])
  })
})
