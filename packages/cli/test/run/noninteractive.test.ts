import { afterEach, describe, expect, mock, spyOn, test } from "bun:test"
import {
  OpenCode,
  type EventSubscribeOutput,
  type SessionMessageAssistantTool,
  type SessionMessageInfo,
} from "@opencode/client/promise"
import { runNonInteractivePrompt } from "../../src/run/noninteractive"

type V2Event = EventSubscribeOutput
type FormInfo = Extract<V2Event, { type: "form.created" }>["data"]["form"]
const location = { directory: "/work tree", workspaceID: "wrk_1" }

function ok<T>(data: T) {
  return Promise.resolve(data)
}

function form(id: string, sessionID: string): FormInfo {
  return {
    id,
    sessionID,
    title: "Input requested",
    fields: [{ key: "authorization", type: "external", url: "https://example.com/form" }],
  }
}

function formCreated(info: FormInfo, eventLocation = location): V2Event {
  return { id: `evt_${info.id}`, created: 0, type: "form.created", location: eventLocation, data: { form: info } }
}

function prompted(inboxID: string): V2Event {
  return {
    id: "evt_prompted",
    created: 0,
    type: "session.inbox.delivered",
    durable: { aggregateID: "ses_1", seq: 0, version: 1 },
    data: { sessionID: "ses_1", inboxID },
  }
}

function settled(outcome: "success" | "interrupted" = "success"): V2Event {
  if (outcome === "interrupted")
    return {
      id: "evt_interrupted",
      created: 0,
      type: "session.execution.interrupted",
      durable: { aggregateID: "ses_1", seq: 1, version: 1 },
      data: { sessionID: "ses_1", reason: "user" },
    }
  return {
    id: "evt_succeeded",
    created: 0,
    type: "session.execution.succeeded",
    durable: { aggregateID: "ses_1", seq: 1, version: 1 },
    data: { sessionID: "ses_1" },
  }
}

function stepStarted(input: { id?: string; seq?: number; assistantMessageID?: string } = {}): V2Event {
  return {
    id: input.id ?? "evt_step_started",
    created: 1,
    type: "session.step.started",
    durable: { aggregateID: "ses_1", seq: input.seq ?? 1, version: 1 },
    data: {
      started: 1,
      sessionID: "ses_1",
      assistantMessageID: input.assistantMessageID ?? "msg_assistant",
      agent: "build",
      model: { providerID: "test", id: "test-model" },
    },
  }
}

function stepFailed(message: string): V2Event {
  return {
    id: "evt_step_failed",
    created: 2,
    type: "session.step.failed",
    durable: { aggregateID: "ses_1", seq: 2, version: 1 },
    data: {
      sessionID: "ses_1",
      assistantMessageID: "msg_assistant",
      error: { type: "provider.transport", message },
    },
  }
}

function retryScheduled(error: string): V2Event {
  return {
    id: "evt_retry_scheduled",
    created: 2,
    type: "session.retry.scheduled",
    durable: { aggregateID: "ses_1", seq: 3, version: 1 },
    data: {
      sessionID: "ses_1",
      assistantMessageID: "msg_assistant",
      attempt: 2,
      at: 2_002,
      error: { type: "provider.transport", message: error },
    },
  }
}

function executionFailed(message: string, type = "provider.transport"): V2Event {
  return {
    id: "evt_execution_failed",
    created: 3,
    type: "session.execution.failed",
    durable: { aggregateID: "ses_1", seq: 3, version: 1 },
    data: {
      sessionID: "ses_1",
      error: { type, message },
    },
  }
}

function failedTool(inboxID: string): V2Event[] {
  return [
    prompted(inboxID),
    {
      id: "evt_failed_tool_input",
      created: 1,
      type: "session.tool.input.started",
      durable: { aggregateID: "ses_1", seq: 1, version: 1 },
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_failed_tool",
        id: "call_failed_tool",
        name: "shell",
      },
    },
    {
      id: "evt_failed_tool_called",
      created: 2,
      type: "session.tool.called",
      durable: { aggregateID: "ses_1", seq: 2, version: 1 },
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_failed_tool",
        id: "call_failed_tool",
        input: { command: "printf partial && false" },
        executed: true,
      },
    },
    {
      id: "evt_failed_tool_progress",
      created: 3,
      type: "session.tool.progress",
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_failed_tool",
        id: "call_failed_tool",
        metadata: { checkpoint: 1 },
      },
    },
    {
      id: "evt_failed_tool_terminal",
      created: 4,
      type: "session.tool.failed",
      durable: { aggregateID: "ses_1", seq: 4, version: 2 },
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_failed_tool",
        id: "call_failed_tool",
        error: { type: "unknown", message: "tool failed" },
        metadata: { checkpoint: 1 },
        content: [{ type: "text", text: "partial output" }],
        executed: true,
      },
    },
    settled(),
  ]
}

function successfulGrep(inboxID: string): V2Event[] {
  const text = "Found 2 matches\n/src/a.ts:\n  Line 1: needle\n/src/b.ts:\n  Line 2: needle"
  return [
    prompted(inboxID),
    {
      id: "evt_grep_input",
      created: 1,
      type: "session.tool.input.started",
      durable: { aggregateID: "ses_1", seq: 1, version: 1 },
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_grep",
        id: "call_grep",
        name: "grep",
      },
    },
    {
      id: "evt_grep_called",
      created: 2,
      type: "session.tool.called",
      durable: { aggregateID: "ses_1", seq: 2, version: 1 },
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_grep",
        id: "call_grep",
        input: { pattern: "needle" },
        executed: true,
      },
    },
    {
      id: "evt_grep_success",
      created: 3,
      type: "session.tool.success",
      durable: { aggregateID: "ses_1", seq: 3, version: 2 },
      data: {
        sessionID: "ses_1",
        assistantMessageID: "msg_grep",
        id: "call_grep",
        metadata: { matches: 2 },
        content: [{ type: "text", text }],
        executed: false,
      },
    },
    settled(),
  ]
}

// Runs one non-interactive prompt against a mocked SDK. `turn` produces the
// live events the prompt admission triggers, keyed by the generated message ID.
async function run(input: {
  turn: (inboxID: string) => V2Event[]
  pendingForms?: FormInfo[]
  attached?: boolean
  format?: "default" | "json"
  compatibility?: "v1"
  cancel?: (input: { sessionID: string; formID: string }) => Promise<void>
  renderTool?: (part: SessionMessageAssistantTool) => Promise<void>
  renderToolError?: (part: SessionMessageAssistantTool) => Promise<void>
  messages?: (inboxID: string, seen: V2Event[]) => SessionMessageInfo[]
  subagents?: { id: string; parentID: string; updated: number; messages: SessionMessageInfo[] }[]
  wait?: () => Promise<void>
  terminalDelay?: number
  maxCost?: number
  active?: () => string[]
  interrupted?: (sessionID: string) => void
}) {
  const sdk = OpenCode.make({ baseUrl: "https://opencode.test" })
  const values: V2Event[] = [{ id: "evt_connected", type: "server.connected", data: {} }]
  const seen: V2Event[] = []
  let wake: (() => void) | undefined
  const wait = Promise.withResolvers<void>()
  const stream = (async function* (): AsyncGenerator<V2Event, void, unknown> {
    while (true) {
      const value = values.shift()
      if (!value) {
        await new Promise<void>((resolve) => {
          wake = resolve
        })
        continue
      }
      if (value.type.startsWith("session.execution.")) {
        if (input.terminalDelay) await Bun.sleep(input.terminalDelay)
        setTimeout(wait.resolve, 0)
      }
      seen.push(value)
      yield value
    }
  })()
  spyOn(sdk.event, "subscribe").mockImplementation((() => stream) as typeof sdk.event.subscribe)
  spyOn(sdk.model, "list").mockImplementation(() => ok({ location, data: [] }) as never)
  spyOn(sdk.permission, "list").mockImplementation(() => ok([]) as never)
  spyOn(sdk.session.form, "list").mockImplementation(
    (request) => ok(input.pendingForms?.filter((item) => item.sessionID === request.sessionID) ?? []) as never,
  )
  spyOn(sdk.form, "list").mockImplementation(
    () =>
      ok({
        location: { ...location, project: { id: "proj_1", directory: location.directory } },
        data: input.pendingForms?.filter((item) => item.sessionID === "global") ?? [],
      }) as never,
  )
  spyOn(sdk.session.form, "cancel").mockImplementation((request) => (input.cancel?.(request) ?? ok(undefined)) as never)
  let promptID = "msg_prompt"
  spyOn(sdk.experimental.session, "wait").mockImplementation(() => input.wait?.() ?? wait.promise)
  spyOn(sdk.message, "list").mockImplementation((request) =>
    ok({
      data:
        request.sessionID === "ses_1"
          ? (input.messages?.(promptID, seen) ?? [{ id: promptID, type: "user", text: "hello", time: { created: 1 } }])
          : (input.subagents?.find((session) => session.id === request.sessionID)?.messages ?? []),
      cursor: {},
    }),
  )
  spyOn(sdk.session, "list").mockImplementation(
    (request) =>
      ok({
        data: (input.subagents ?? [])
          .filter((session) => session.parentID === request?.parentID)
          .map((session) => ({
            id: session.id,
            parentID: session.parentID,
            time: { created: 0, updated: session.updated },
          })),
        cursor: {},
      }) as never,
  )
  spyOn(sdk.session, "get").mockImplementation(
    (request) =>
      ok({
        id: request.sessionID,
        parentID: input.subagents?.find((session) => session.id === request.sessionID)?.parentID,
      }) as never,
  )
  // The server drops the rest of the turn and settles the execution as interrupted.
  spyOn(sdk.session, "active").mockImplementation(
    () => ok(Object.fromEntries((input.active?.() ?? []).map((id) => [id, { type: "running" }]))) as never,
  )
  spyOn(sdk.session, "interrupt").mockImplementation((request) => {
    input.interrupted?.(request.sessionID)
    values.splice(0, values.length, settled("interrupted"))
    wake?.()
    return ok(undefined) as never
  })
  spyOn(sdk.session, "prompt").mockImplementation((request) => {
    const messageID = request.id ?? "msg_prompt"
    promptID = messageID
    values.push(...input.turn(messageID))
    wake?.()
    wake = undefined
    return ok({ id: messageID, sessionID: "ses_1", time: { created: 1 } }) as never
  })
  await runNonInteractivePrompt({
    client: sdk,
    sessionID: "ses_1",
    location,
    message: "hello",
    files: [],
    thinking: false,
    format: input.format ?? "default",
    auto: false,
    maxCost: input.maxCost,
    attached: input.attached ?? false,
    compatibility: input.compatibility,
    renderTool: input.renderTool ?? (() => Promise.resolve()),
    renderToolError: input.renderToolError ?? (() => Promise.resolve()),
  })
  return sdk
}

async function capture(input: Parameters<typeof run>[0]) {
  const stdout: string[] = []
  const stderr: string[] = []
  const exitCode = process.exitCode
  const stdoutWrite = spyOn(process.stdout, "write").mockImplementation((chunk) => {
    stdout.push(String(chunk))
    return true
  })
  const stderrWrite = spyOn(process.stderr, "write").mockImplementation((chunk) => {
    stderr.push(String(chunk))
    return true
  })
  try {
    await run(input)
    return { stdout: stdout.join(""), stderr: stderr.join(""), exitCode: process.exitCode }
  } finally {
    process.exitCode = exitCode ?? 0
    stdoutWrite.mockRestore()
    stderrWrite.mockRestore()
  }
}

afterEach(() => {
  mock.restore()
  process.exitCode = 0
})

describe("runNonInteractivePrompt", () => {
  test("keeps formatted tool output and compact tool metadata in JSON", async () => {
    const output = await capture({ format: "json", turn: successfulGrep })
    const events = output.stdout
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line))

    expect(events).toHaveLength(1)
    expect(events[0]).toMatchObject({
      type: "tool_use",
      part: {
        tool: "grep",
        state: {
          status: "completed",
          output: expect.stringContaining("Found 2 matches"),
          metadata: {
            metadata: { matches: 2 },
            content: [{ type: "text", text: expect.stringContaining("/src/a.ts") }],
          },
        },
      },
    })
    expect(events[0].part.state.metadata.metadata).toEqual({ matches: 2 })
    expect(events[0].part.state.metadata.result).toBeUndefined()
  })

  test("uses session.wait then reconciles projected output without a terminal event", async () => {
    const idle = Promise.withResolvers<void>()
    let done = false
    const task = capture({
      format: "json",
      turn: (messageID) => [prompted(messageID)],
      wait: () => idle.promise,
      messages: (messageID) => [
        {
          id: "msg_assistant",
          type: "assistant",
          agent: "build",
          model: { providerID: "test", id: "test-model" },
          content: [{ type: "text", text: "projected answer" }],
          finish: "stop",
          time: { created: 2, completed: 3 },
        },
        { id: messageID, type: "user", text: "hello", time: { created: 1 } },
      ],
    }).then((output) => {
      done = true
      return output
    })

    await Bun.sleep(0)
    await Bun.sleep(0)
    expect(done).toBe(false)
    idle.resolve()
    const output = await task
    expect(
      output.stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line)),
    ).toEqual([
      expect.objectContaining({ type: "step_start", part: expect.objectContaining({ messageID: "msg_assistant" }) }),
      expect.objectContaining({ type: "text", part: expect.objectContaining({ text: "projected answer" }) }),
    ])
  })

  test("reports usage for a step that ends after the Session goes idle", async () => {
    const tokens = { input: 3, output: 5, reasoning: 7, cache: { read: 11, write: 13 } }
    const assistant = (messageID: string): SessionMessageInfo[] => [
      {
        id: "msg_assistant",
        type: "assistant",
        agent: "build",
        model: { providerID: "test", id: "test-model" },
        content: [{ type: "text", text: "done" }],
        finish: "stop",
        cost: 0.25,
        tokens,
        time: { created: 2, completed: 3 },
      },
      { id: messageID, type: "user", text: "hello", time: { created: 1 } },
    ]
    const lines = async (turn: (messageID: string) => V2Event[]) =>
      (await capture({ format: "json", turn, messages: assistant, wait: () => Promise.resolve() })).stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line))

    const missed = await lines((messageID) => [prompted(messageID), stepStarted()])
    expect(missed.map((event) => event.type)).toEqual(["step_start", "text", "step_finish"])
    expect(missed[2].part).toMatchObject({ messageID: "msg_assistant", reason: "stop", cost: 0.25, tokens })

    const seen = await lines((messageID) => [
      prompted(messageID),
      stepStarted(),
      {
        id: "evt_step_ended",
        created: 2,
        type: "session.step.ended",
        durable: { aggregateID: "ses_1", seq: 2, version: 1 },
        data: { sessionID: "ses_1", assistantMessageID: "msg_assistant", finish: "stop", cost: 0.25, tokens },
      },
      settled(),
    ])
    expect(seen.filter((event) => event.type === "step_finish")).toHaveLength(1)
  })

  test("summarizes the run's tokens, cache hits and cost on stderr", async () => {
    const step = (
      id: string,
      cost: number,
      input: number,
      output: number,
      reasoning: number,
      read: number,
      write: number,
    ) =>
      ({
        id,
        type: "assistant",
        agent: "build",
        model: { providerID: "test", id: "test-model" },
        content: [{ type: "text", text: id }],
        finish: "stop",
        cost,
        tokens: { input, output, reasoning, cache: { read, write } },
        time: { created: 2, completed: 3 },
      }) satisfies SessionMessageInfo
    // Newest first, as the message list returns them; the step before this run's prompt is not counted.
    const output = (format: "default" | "json", cost: number) =>
      capture({
        format,
        turn: (messageID) => [prompted(messageID)],
        wait: () => Promise.resolve(),
        messages: (messageID) => [
          step("msg_2", cost, 50, 30, 0, 950, 0),
          step("msg_1", cost, 100, 20, 5, 800, 100),
          { id: messageID, type: "user", text: "hello", time: { created: 1 } },
          step("msg_0", 9, 9_000, 9, 0, 0, 0),
        ],
      })

    const paid = await output("default", 0.0025)
    expect(paid.stderr).toContain("Usage: 2,000 in, 55 out · cache 1,750 read, 100 write (88% hit) · $0.005\u001b")
    expect(paid.stdout).not.toContain("Usage")
    expect((await output("default", 0)).stderr).toContain("(88% hit) · $0.00\u001b")
    expect((await output("json", 0.0025)).stderr).not.toContain("Usage")
  })

  describe("--max-cost", () => {
    const tokens = { input: 100, output: 10, reasoning: 0, cache: { read: 0, write: 0 } }
    const ended = (sessionID: string, assistantMessageID: string, cost: number): V2Event => ({
      id: `evt_${assistantMessageID}_ended`,
      created: 2,
      type: "session.step.ended",
      durable: { aggregateID: sessionID, seq: 2, version: 1 },
      data: { sessionID, assistantMessageID, finish: "tool-calls", cost, tokens },
    })
    // A step that called a tool, which the runner continues after. The call stays running so the output shows no
    // tool line; a final answer has no tool call.
    const step = (id: string, cost: number, answer = false) =>
      ({
        id,
        type: "assistant",
        agent: "build",
        model: { providerID: "test", id: "test-model" },
        content: answer
          ? []
          : [
              {
                type: "tool",
                id: `call_${id}`,
                name: "read",
                state: { status: "running", input: {}, metadata: {} },
                time: { created: 2 },
              },
            ],
        finish: answer ? "stop" : "tool-calls",
        cost,
        tokens,
        time: { created: 2, completed: 2 },
      }) satisfies SessionMessageInfo
    // Three parent steps of $0.30 each; the session lists a step only once its end event has been read.
    const capped = (input: {
      maxCost?: number
      format?: "default" | "json"
      cost?: number
      child?: boolean
      final?: boolean
      answer?: boolean
      active?: () => string[]
      interrupted?: (sessionID: string) => void
    }) => {
      const cost = input.cost ?? 0.3
      return capture({
        format: input.format,
        maxCost: input.maxCost,
        active: input.active,
        interrupted: input.interrupted,
        turn: (messageID) => [
          prompted(messageID),
          ...(input.child ? [ended("ses_child", "msg_child", cost)] : []),
          ended("ses_1", "msg_a", cost),
          ended("ses_1", "msg_b", cost),
          ended("ses_1", "msg_c", cost),
          settled(),
        ],
        messages: (messageID, seen) => [
          // The final answer step whose end the live stream never read.
          ...(input.final && seen.some((event) => event.type === "session.execution.succeeded")
            ? [step("msg_final", cost, true)]
            : []),
          // The step the stop cut short ends with an interrupted-step error.
          ...seen.flatMap((event) =>
            event.type === "session.execution.interrupted"
              ? [{ ...step("msg_cut", 0), error: { type: "aborted", message: "Step interrupted" } }]
              : [],
          ),
          ...seen.flatMap((event) =>
            event.type === "session.step.ended" && event.data.sessionID === "ses_1"
              ? [step(event.data.assistantMessageID, cost, input.answer && event.data.assistantMessageID === "msg_c")]
              : [],
          ),
          { id: messageID, type: "user", text: "hello", time: { created: 1 } },
        ],
        subagents: input.child
          ? [{ id: "ses_child", parentID: "ses_1", updated: 2, messages: [step("msg_child", cost)] }]
          : undefined,
      })
    }

    test("interrupts the run once its spend reaches the cap and exits non-zero", async () => {
      const output = await capped({ maxCost: 0.5 })
      expect(output.stderr).toContain("Stopped: \u001b[0mspending cap of $0.50 reached ($0.60 spent)")
      expect(output.stderr).toContain("· $0.60\u001b")
      expect(output.stderr.indexOf("Stopped:")).toBeLessThan(output.stderr.indexOf("Usage:"))
      expect(output.stderr).not.toContain("Step interrupted")
      expect(output.exitCode).toBe(1)
    })

    test("leaves a run under the cap unchanged", async () => {
      const plain = await capped({})
      const output = await capped({ maxCost: 5 })
      expect(output).toEqual(plain)
      expect(output.stderr).toContain("· $0.90\u001b")
      expect(output.exitCode).toBe(0)
    })

    test("counts this run's subagent steps toward the cap", async () => {
      const output = await capped({ maxCost: 0.5, cost: 0.2, child: true })
      // Child $0.20 plus two parent steps; without the child the cap would wait for the third step.
      expect(output.stderr).toContain("spending cap of $0.50 reached ($0.60 spent)")
      expect(output.stderr).toContain("(incl. 1 subagent)")
    })

    test("reports the stop as a JSON error event", async () => {
      const output = await capped({ maxCost: 0.5, format: "json" })
      const errors = output.stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line))
        .filter((event) => event.type === "error")
      expect(errors).toEqual([
        expect.objectContaining({
          error: { type: "spending_cap", message: "Stopped: spending cap of $0.50 reached ($0.60 spent)" },
        }),
      ])
      expect(output.stderr).not.toContain("Stopped")
      expect(output.exitCode).toBe(1)
    })

    test("only warns when the run finished and its last step crossed the cap", async () => {
      const output = await capped({ maxCost: 1, final: true })
      expect(output.stderr).toContain("Spent $1.20, over the $1.00 spending cap")
      expect(output.stderr).not.toContain("Stopped")
      expect(output.stderr.indexOf("Spent")).toBeLessThan(output.stderr.indexOf("Usage:"))
      expect(output.exitCode).toBe(0)
      const json = await capped({ maxCost: 1, final: true, format: "json" })
      expect(json.stdout).not.toContain('"error"')
      expect(json.stderr).toBe("")
      expect(json.exitCode).toBe(0)
    })

    test("does not interrupt after the final answer step even when its end arrives live", async () => {
      // The third step is the answer, so the run is already over when it crosses the cap.
      const output = await capped({ maxCost: 0.8, answer: true })
      expect(output.stderr).toContain("Spent $0.90, over the $0.80 spending cap")
      expect(output.stderr).not.toContain("Stopped")
      expect(output.exitCode).toBe(0)
      const json = await capped({ maxCost: 0.8, answer: true, format: "json" })
      expect(json.stdout).not.toContain('"error"')
      expect(json.exitCode).toBe(0)
    })

    test("stops background subagents, and the parent their stop wakes, before returning", async () => {
      const working = new Set(["ses_child", "ses_elsewhere"])
      const stops: string[] = []
      const background = (maxCost?: number) =>
        capped({
          maxCost,
          cost: 0.2,
          child: true,
          active: () => [...working],
          interrupted: (sessionID) => {
            stops.push(sessionID)
            // The server tells the parent its subagent was stopped, which wakes it.
            if (sessionID === "ses_child" && working.has(sessionID)) working.add("ses_1")
            if (sessionID === "ses_1" && !working.has("ses_1")) return
            working.delete(sessionID)
          },
        })
      const output = await background(0.5)
      expect(output.stderr).toContain("spending cap of $0.50 reached")
      expect(output.stderr).not.toContain("still running")
      expect([...working]).toEqual(["ses_elsewhere"])
      expect(stops).toEqual(["ses_1", "ses_child", "ses_1"])

      // Under the cap the run succeeds, but nothing would enforce the cap on what it leaves behind.
      working.add("ses_child")
      const under = await background(5)
      expect(under.stderr).toContain("Stopped 1 background subagent still running")
      expect(under.exitCode).toBe(0)
      expect([...working]).toEqual(["ses_elsewhere"])

      // Without a cap, background work is left alone.
      working.add("ses_child")
      stops.length = 0
      await background()
      expect(stops).toEqual([])
    })

    test("warns once when the model reports no price", async () => {
      const output = await capped({ maxCost: 0.5, cost: 0 })
      expect(output.stderr.split("--max-cost cannot be enforced")).toHaveLength(2)
      expect(output.exitCode).toBe(0)
    })
  })

  test("adds this run's subagent sessions, children of children too, to the usage summary", async () => {
    const step = (id: string, created: number, cost: number, input: number, read: number) =>
      ({
        id,
        type: "assistant",
        agent: "build",
        model: { providerID: "test", id: "test-model" },
        content: [{ type: "text", text: id }],
        finish: "stop",
        cost,
        tokens: { input, output: 10, reasoning: 0, cache: { read, write: 0 } },
        time: { created, completed: created },
      }) satisfies SessionMessageInfo
    const output = (format: "default" | "json") =>
      capture({
        format,
        turn: (messageID) => [prompted(messageID)],
        wait: () => Promise.resolve(),
        messages: (messageID) => [
          step("msg_parent", 2, 0.001, 100, 900),
          { id: messageID, type: "user", text: "hello", time: { created: 1 } },
        ],
        // Newest first. The resumed subagent's step from an earlier run and the untouched old subagent are not counted.
        subagents: [
          {
            id: "ses_child",
            parentID: "ses_1",
            updated: 5,
            messages: [step("msg_c2", 4, 0.002, 200, 0), step("msg_c1", 0, 9, 9_000, 0)],
          },
          { id: "ses_grandchild", parentID: "ses_child", updated: 4, messages: [step("msg_g1", 3, 0.0005, 700, 0)] },
          { id: "ses_old", parentID: "ses_1", updated: 0, messages: [step("msg_o1", 0, 9, 9_000, 0)] },
        ],
      })

    const result = await output("default")
    expect(result.stderr).toContain(
      "Usage: 1,900 in, 30 out · cache 900 read, 0 write (47% hit) · $0.0035 (incl. 2 subagents)\u001b",
    )
    expect(result.stdout).not.toContain("Usage")
    expect((await output("json")).stderr).not.toContain("Usage")
  })

  test("prints no usage summary when the run used no tokens", async () => {
    const output = await capture({
      turn: (messageID) => [prompted(messageID)],
      wait: () => Promise.resolve(),
      messages: (messageID) => [
        {
          id: "msg_assistant",
          type: "assistant",
          agent: "build",
          model: { providerID: "test", id: "test-model" },
          content: [{ type: "text", text: "done" }],
          finish: "stop",
          time: { created: 2, completed: 3 },
        },
        { id: messageID, type: "user", text: "hello", time: { created: 1 } },
      ],
    })
    expect(output.stdout).toContain("done")
    expect(output.stderr).not.toContain("Usage")
  })

  test("reports an observed execution failure before prompt promotion", async () => {
    const output = await capture({
      format: "json",
      turn: () => [executionFailed("instructions unavailable")],
      messages: () => [],
    })

    expect(
      output.stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line)),
    ).toEqual([
      expect.objectContaining({
        type: "error",
        error: { type: "provider.transport", message: "instructions unavailable" },
      }),
    ])
    expect(output.exitCode).toBe(1)
  })

  test("waits for a terminal failure when idle wins before projection", async () => {
    for (const promotedBeforeFailure of [true, false]) {
      const output = await capture({
        format: "json",
        turn: (messageID) => [
          ...(promotedBeforeFailure ? [prompted(messageID)] : []),
          executionFailed("selection unavailable"),
        ],
        messages: (messageID) =>
          promotedBeforeFailure ? [{ id: messageID, type: "user", text: "hello", time: { created: 1 } }] : [],
        wait: () => Promise.resolve(),
        terminalDelay: 10,
      })

      expect(output.exitCode).toBe(1)
      expect(output.stdout).toContain("selection unavailable")
    }
  })

  test("cancels session and global form blockers and exits on pre-promotion interrupt", async () => {
    const sdk = await run({
      pendingForms: [form("frm_pending", "ses_1"), form("frm_pending_global", "global")],
      // No prompted event: the execution settles interrupted before promotion,
      // which must not leave the consume loop waiting forever.
      turn: () => [formCreated(form("frm_live", "global")), settled("interrupted")],
    })
    const globalOptions = {
      headers: {
        "x-opencode-directory": "%2Fwork%20tree",
      },
    }
    expect(sdk.session.form.cancel).toHaveBeenCalledWith({ sessionID: "global", formID: "frm_live" }, globalOptions)
    expect(sdk.session.form.cancel).toHaveBeenCalledWith({ sessionID: "ses_1", formID: "frm_pending" })
    expect(sdk.session.form.cancel).toHaveBeenCalledWith(
      { sessionID: "global", formID: "frm_pending_global" },
      globalOptions,
    )
    expect(sdk.form.list).toHaveBeenCalledWith({
      location: { directory: "/work tree" },
    })
    expect(process.exitCode).toBe(1)
  })

  test("attach mode cancels only session-owned forms", async () => {
    const sdk = await run({
      attached: true,
      pendingForms: [form("frm_pending", "ses_1"), form("frm_pending_global", "global")],
      turn: (messageID) => [formCreated(form("frm_live", "global")), prompted(messageID), settled()],
    })
    expect(sdk.session.form.cancel).toHaveBeenCalledWith({ sessionID: "ses_1", formID: "frm_pending" })
    expect(sdk.form.list).not.toHaveBeenCalled()
    expect(sdk.session.form.cancel).not.toHaveBeenCalledWith(
      { sessionID: "global", formID: "frm_live" },
      expect.anything(),
    )
    expect(sdk.session.form.cancel).not.toHaveBeenCalledWith(
      { sessionID: "global", formID: "frm_pending_global" },
      expect.anything(),
    )
    expect(process.exitCode).toBe(1)
  })

  test("a step failure that is retried does not decide the outcome", async () => {
    const output = await capture({
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        stepFailed("Connection lost"),
        retryScheduled("Connection lost"),
        settled(),
      ],
      messages: (messageID) => [
        {
          id: "msg_assistant",
          type: "assistant",
          agent: "build",
          model: { providerID: "test", id: "test-model" },
          content: [{ type: "text", text: "partial" }],
          error: { type: "provider.transport", message: "Connection lost" },
          time: { created: 2, completed: 3 },
        },
        { id: messageID, type: "user", text: "hello", time: { created: 1 } },
      ],
    })

    expect(output.stderr).toContain("Error: \u001b[0mConnection lost")
    expect(output.stderr).toContain("Retrying\u001b[0m in 2s (attempt 2)\n")
    expect(output.stderr.match(/Connection lost/g)).toHaveLength(1)
    expect(output.exitCode).toBe(0)
  })

  test("a model fallback says which model took over and why, instead of a retry", async () => {
    const output = await capture({
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        {
          id: "evt_model_selected",
          created: 2,
          type: "session.model.selected",
          durable: { aggregateID: "ses_1", seq: 2, version: 1 },
          metadata: { reason: "test/test-model is out of quota" },
          data: {
            sessionID: "ses_1",
            model: { providerID: "other", id: "backup" },
            previous: { providerID: "test", id: "test-model" },
          },
        },
        retryScheduled("Insufficient balance"),
        settled(),
      ],
      messages: (messageID) => [{ id: messageID, type: "user", text: "hello", time: { created: 1 } }],
    })

    expect(output.stderr).toContain("Switched model\u001b[0m to other/backup: test/test-model is out of quota")
    expect(output.stderr).not.toContain("Retrying")
    expect(output.exitCode).toBe(0)
  })

  test("a retried step prints its header once", async () => {
    const output = await capture({
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        stepFailed("Rate limited"),
        retryScheduled("Rate limited"),
        stepStarted({ id: "evt_step_retried", seq: 4 }),
        stepStarted({ id: "evt_step_next", seq: 5, assistantMessageID: "msg_next" }),
        settled(),
      ],
      messages: (messageID) => [{ id: messageID, type: "user", text: "hello", time: { created: 1 } }],
    })

    expect(output.stderr).toContain("Retrying\u001b[0m in 2s (attempt 2)\n")
    // Once for the retried step, once for the next one.
    expect(output.stderr.match(/> build · test-model/g)).toHaveLength(2)
  })

  test("reports the failure after the last retry", async () => {
    const output = await capture({
      format: "json",
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        retryScheduled("Timed out waiting for response headers"),
        executionFailed("Connection lost"),
      ],
    })

    expect(
      output.stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line))
        .filter((line) => line.type !== "step_start"),
    ).toEqual([
      expect.objectContaining({
        type: "retry",
        attempt: 2,
        at: 2_002,
        error: { type: "provider.transport", message: "Timed out waiting for response headers" },
      }),
      expect.objectContaining({ type: "error", error: { type: "provider.transport", message: "Connection lost" } }),
    ])
    expect(output.exitCode).toBe(1)
  })

  test("V1 JSON output flushes step_start before an unrelated step failure", async () => {
    const output = await capture({
      compatibility: "v1",
      format: "json",
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        stepFailed("Provider request failed"),
        executionFailed("Provider request failed"),
      ],
    })

    expect(
      output.stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line)),
    ).toEqual([
      expect.objectContaining({ type: "step_start", part: expect.objectContaining({ type: "step-start" }) }),
      expect.objectContaining({
        type: "error",
        error: { type: "provider.transport", message: "Provider request failed" },
      }),
    ])
    expect(output.stderr).toBe("")
    const sdk = await run({ compatibility: "v1", turn: (messageID) => [prompted(messageID), settled()] })
    expect(sdk.experimental.session.wait).not.toHaveBeenCalled()
    expect(sdk.message.list).not.toHaveBeenCalled()
  })

  test("names the rate limited model and how to switch it", async () => {
    const output = await capture({
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        executionFailed("Rate limit reached for requests", "provider.rate-limit"),
      ],
    })

    expect(output.stderr).toContain(
      "Error: \u001b[0mtest/test-model is rate limited. Wait a minute and retry, or rerun with --model <provider/model>.",
    )
    expect(output.exitCode).toBe(1)
  })

  test("V1 default output flushes step_start before an unrelated execution failure", async () => {
    const output = await capture({
      compatibility: "v1",
      turn: (messageID) => [prompted(messageID), stepStarted(), executionFailed("Execution failed")],
    })

    expect(output.stdout).toBe("")
    expect(output.stderr).toContain("> build · test-model")
    expect(output.stderr).toContain("Error: \u001b[0mExecution failed")
    expect(output.stderr.indexOf("> build · test-model")).toBeLessThan(output.stderr.indexOf("Execution failed"))
  })

  test("V1 preserves terminal-finish failure suppression before content", async () => {
    const output = await capture({
      compatibility: "v1",
      format: "json",
      turn: (messageID) => [
        prompted(messageID),
        stepStarted(),
        stepFailed("The provider response ended unexpectedly."),
        executionFailed("The provider response ended unexpectedly."),
      ],
    })

    expect(output).toEqual({ stdout: "", stderr: "", exitCode: 0 })
  })

  test("renders a native terminal failure snapshot when live progress was missed", async () => {
    const rendered: SessionMessageAssistantTool[] = []
    const failed: SessionMessageAssistantTool[] = []
    await capture({
      turn: (inboxID) => failedTool(inboxID).filter((event) => event.type !== "session.tool.progress"),
      renderTool: (part) => {
        rendered.push(part)
        return Promise.resolve()
      },
      renderToolError: (part) => {
        failed.push(part)
        return Promise.resolve()
      },
    })

    expect(rendered).toMatchObject([
      {
        id: "call_failed_tool",
        state: {
          status: "completed",
          metadata: { checkpoint: 1 },
          content: [{ type: "text", text: "partial output" }],
        },
      },
    ])
    expect(failed).toMatchObject([
      {
        id: "call_failed_tool",
        state: {
          status: "error",
          metadata: { checkpoint: 1 },
          content: [{ type: "text", text: "partial output" }],
          error: { message: "tool failed" },
        },
      },
    ])
  })

  test("keeps failed tool partial output out of the explicit V1 JSON bridge shape", async () => {
    const output = await capture({ compatibility: "v1", format: "json", turn: failedTool })
    const events = output.stdout
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line))

    expect(events).toHaveLength(1)
    expect(events[0]).toMatchObject({
      type: "tool_use",
      part: {
        type: "tool",
        id: "call_failed_tool",
        tool: "shell",
        state: {
          status: "error",
          input: { command: "printf partial && false" },
          error: "tool failed",
        },
      },
    })
    expect(events[0].part.state.output).toBeUndefined()
    expect(events[0].part.state.metadata.metadata).toBeUndefined()
    expect(events[0].part.state.metadata.content).toBeUndefined()
    expect(output.stderr).toBe("")
  })
})
