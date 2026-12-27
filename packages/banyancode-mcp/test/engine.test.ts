import { describe, expect, test } from "bun:test"
import path from "node:path"
import { mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { admitsFailure, REPORT_REQUEST } from "../src/receipt"
import { TaskEngine, SharedWriteConflictError, UnknownModelError, UnknownTaskError } from "../src/engine"
import { resolveConfig, type ResolvedConfig } from "../src/config"
import { decodeCursor } from "../src/digest"
import { createFakePort, type FakePort, event, form, permission } from "./fake-port"

const cwd = mkdtempSync(path.join(tmpdir(), "banyancode-mcp-engine-"))

const baseConfig = (): ResolvedConfig =>
  resolveConfig({ cwd, configPath: path.join(cwd, "missing.json"), env: {} })

const config = (overrides: Partial<ResolvedConfig> = {}): ResolvedConfig => {
  const base = baseConfig()
  return { ...base, ...overrides, autonomy: { ...base.autonomy, ...(overrides.autonomy ?? {}) } }
}

type Harness = { engine: TaskEngine; port: FakePort; clock: () => number; advance: (ms: number) => void; close: () => void }

const harness = (options: { config?: Partial<ResolvedConfig>; port?: FakePort } = {}): Harness => {
  let now = 1_000_000
  const port = options.port ?? createFakePort({ projects: [{ id: "prj_1", canonical: cwd }] })
  const engine = new TaskEngine({
    port,
    config: config(options.config),
    root: cwd,
    now: () => now,
    sweepIntervalMs: 60_000,
    needsInputTimeoutMs: 600_000,
  })
  return {
    engine,
    port,
    clock: () => now,
    advance: (ms: number) => {
      now += ms
    },
    close: () => engine.close(),
  }
}

const waitUntil = async (predicate: () => boolean, timeoutMs = 1_000): Promise<void> => {
  const deadline = Date.now() + timeoutMs
  while (!predicate()) {
    if (Date.now() > deadline) throw new Error("timed out waiting for condition")
    await Bun.sleep(5)
  }
}

test("a task outlives a restart of the background service", async () => {
  const h = harness()
  const record = await h.engine.start({ prompt: "fix the bug" })
  const getSession = h.port.getSession
  h.port.getSession = () => Promise.reject(new Error("Transport: Unable to connect"))
  expect((await h.engine.status(record.handle)).status).toBe("running")

  h.port.getSession = getSession
  h.port.sessions.delete(record.sessionID)
  expect(await h.engine.status(record.handle)).toMatchObject({ status: "failed", errorCode: "SESSION_MISSING" })
  h.close()
})

describe("TaskEngine start", () => {
  test("creates a tagged session at the project root and prompts it", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "fix the bug\nwith context", mcpClient: "claude-code" })
    expect(record.status).toBe("running")
    expect(record.phase).toBe("executing")
    expect(record.sessionID.startsWith("ses_")).toBe(true)
    const session = h.port.sessions.get(record.sessionID)!
    expect(session.metadata.origin).toBe("banyan-mcp")
    expect(session.metadata.banyan_task).toBe(record.handle)
    expect(session.metadata.mcp_client).toBe("claude-code")
    expect(session.location).toBe(cwd)
    expect(session.title).toBe("[banyan] fix the bug")
    expect(h.port.calls.prompt).toHaveLength(1)
    expect(h.port.calls.prompt[0]?.text).toBe(`fix the bug\nwith context\n\n${REPORT_REQUEST}`)
    h.close()
  })

  test("agent/model/autonomy/budget land on the session and the record", async () => {
    const h = harness()
    const record = await h.engine.start({
      prompt: "x",
      agent: "coder",
      model: "anthropic/claude",
      autonomy: "trusted",
      budget: { max_steps: 7, max_cost: 0.5, timeout_s: 60 },
    })
    expect(record.agent).toBe("coder")
    expect(record.model).toBe("anthropic/claude")
    expect(record.autonomy).toBe("trusted")
    expect(record.budget).toEqual({ maxSteps: 7, maxCost: 0.5, timeoutMs: 60_000 })
    const session = h.port.sessions.get(record.sessionID)!
    expect(session.agent).toBe("coder")
    expect(session.model).toBe("anthropic/claude")
    h.close()
  })

  test("unknown autonomy profiles and disallowed agents are rejected", async () => {
    const h = harness({ config: { allowedAgents: ["coder"] } })
    await expect(h.engine.start({ prompt: "x", autonomy: "nope" })).rejects.toThrow(/unknown autonomy profile/)
    await expect(h.engine.start({ prompt: "x", agent: "reviewer" })).rejects.toThrow(/allowed_agents/)
    h.close()
  })

  test("queues past max_concurrent_tasks and starts the next on cancel", async () => {
    const h = harness({ config: { maxConcurrentTasks: 1 } })
    const first = await h.engine.start({ prompt: "first" })
    const second = await h.engine.start({ prompt: "second" })
    expect(first.status).toBe("running")
    expect(second.status).toBe("queued")
    expect(h.port.calls.prompt).toHaveLength(1)
    await h.engine.cancel(first.handle)
    await waitUntil(() => h.port.calls.prompt.length === 2)
    expect(h.engine.get(second.handle).status).toBe("running")
    h.close()
  })

  test("an unlimited max_concurrent_tasks never queues", async () => {
    const h = harness({ config: { maxConcurrentTasks: Number.POSITIVE_INFINITY } })
    const tasks = await Promise.all(Array.from({ length: 10 }, (_, index) => h.engine.start({ prompt: `task ${index}` })))
    expect(tasks.map((task) => task.status)).toEqual(Array(10).fill("running"))
    expect(h.port.calls.prompt).toHaveLength(10)
    await Promise.all(tasks.map((task) => h.engine.cancel(task.handle)))
    h.close()
  })

  test("a second write-capable shared task is refused", async () => {
    const h = harness({ config: { permission: "edits", maxConcurrentTasks: 4 } })
    const first = await h.engine.start({ prompt: "one", autonomy: "trusted" })
    await expect(h.engine.start({ prompt: "two", autonomy: "trusted" })).rejects.toBeInstanceOf(
      SharedWriteConflictError,
    )
    await h.engine.cancel(first.handle)
    h.close()
  })

  test("a supervised task that only asks for edits does not take the writer slot", async () => {
    const h = harness({ config: { permission: "edits", maxConcurrentTasks: 4 } })
    const first = await h.engine.start({ prompt: "one" })
    const second = await h.engine.start({ prompt: "two" })
    expect(second.status).toBe("running")
    await h.engine.cancel(first.handle)
    await h.engine.cancel(second.handle)
    h.close()
  })

  test("worktree: new allocates a checkout, roots the session there, and removes it when nothing changed", async () => {
    const h = harness({ config: { worktree: "new" } })
    const record = await h.engine.start({ prompt: "isolated" })
    expect(h.port.calls.createWorktree).toHaveLength(1)
    expect(h.port.sessions.get(record.sessionID)?.location).toBe(h.port.worktreeDirectory)
    expect(record.isolation).toBe("worktree")
    await h.engine.cancel(record.handle)
    expect(h.port.calls.removeWorktree).toEqual([
      { projectID: "prj_1", directory: h.port.worktreeDirectory, force: false },
    ])
    expect(h.engine.get(record.handle).worktree).toBeUndefined()
    h.close()
  })

  test("a new worktree with changes outlives the task and is reported", async () => {
    const h = harness({ config: { worktree: "new" } })
    h.port.diff = async () => [{ file: "a.ts", status: "modified", additions: 2, deletions: 1, patch: "" }]
    const finished = await h.engine.start({ prompt: "isolated edit" })
    h.port.sessions.get(finished.sessionID)!.outcome = "succeeded"
    await h.engine.checkup({ cursorState: {} })
    const result = await h.engine.result(finished.handle, "summary")
    expect(result.status).toBe("done")
    expect(result.summary.worktree).toBe(h.port.worktreeDirectory)

    const cancelled = await h.engine.start({ prompt: "stopped half way" })
    await h.engine.cancel(cancelled.handle)
    expect(h.engine.get(cancelled.handle).worktree?.directory).toBe(h.port.worktreeDirectory)
    expect(h.port.calls.removeWorktree).toHaveLength(0)
    h.close()
  })

  test("a worktree whose diff cannot be read, or that git refuses to remove, is kept", async () => {
    const h = harness({ config: { worktree: "new" } })
    h.port.removeWorktree = async () => {
      throw new Error("contains modified or untracked files")
    }
    const refused = await h.engine.start({ prompt: "untracked output" })
    await h.engine.cancel(refused.handle)
    expect(h.engine.get(refused.handle).worktree?.directory).toBe(h.port.worktreeDirectory)

    h.port.diff = async () => {
      throw new Error("no diff")
    }
    const unread = await h.engine.start({ prompt: "unknown diff" })
    await h.engine.cancel(unread.handle)
    expect(h.engine.get(unread.handle).worktree?.directory).toBe(h.port.worktreeDirectory)
    h.close()
  })

  test("worktree as a path runs there without creating or removing a checkout", async () => {
    const h = harness()
    const directory = path.join(cwd, "nested", "dir")
    const record = await h.engine.start({ prompt: "pinned dir", worktree: "nested/dir" })
    expect(h.port.calls.createWorktree).toHaveLength(0)
    expect(h.port.sessions.get(record.sessionID)?.location).toBe(directory)
    await h.engine.cancel(record.handle)
    expect(h.port.calls.removeWorktree).toHaveLength(0)
    h.close()
  })
})

describe("TaskEngine status and replies", () => {
  test("a pending permission surfaces as needs_input and approve grants once", async () => {
    const h = harness({ config: { permission: "edits" } })
    const record = await h.engine.start({ prompt: "edit" })
    h.port.addPermission(record.sessionID, permission("per_1", "edit", ["src/a.ts"]))
    const status = await h.engine.status(record.handle)
    expect(status.status).toBe("needs_input")
    expect(status.pending).toHaveLength(1)
    expect(status.pending[0]?.title).toBe("edit src/a.ts")
    await h.engine.reply(record.handle, { decision: "approve" })
    expect(h.port.calls.replyPermission.at(-1)).toEqual({
      sessionID: record.sessionID,
      requestID: "per_1",
      decision: "once",
    })
    expect(h.engine.get(record.handle).pending).toHaveLength(0)
    h.close()
  })

  test("approve never widens beyond a reject-everything policy", async () => {
    const h = harness({ config: { permission: "reject" } })
    const record = await h.engine.start({ prompt: "edit" })
    h.port.addPermission(record.sessionID, permission("per_1", "edit", ["src/a.ts"]))
    await expect(h.engine.reply(record.handle, { decision: "approve" })).rejects.toThrow(/--permission edits/)
    expect(h.port.calls.replyPermission.at(-1)?.decision).toBe("reject")
    expect(h.engine.get(record.handle).pending).toHaveLength(0)
    h.close()
  })

  test("a question form is answered from free text", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "ask" })
    h.port.addForm(form("form_1", record.sessionID, ["q0"]))
    const status = await h.engine.status(record.handle)
    expect(status.status).toBe("needs_input")
    expect(status.pending[0]?.kind).toBe("question")
    await h.engine.reply(record.handle, { decision: "approve", message: "postgres" })
    expect(h.port.calls.replyForm.at(-1)).toEqual({
      sessionID: record.sessionID,
      formID: "form_1",
      answer: { q0: "postgres" },
    })
    h.close()
  })

  test("rejecting a question cancels the form", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "ask" })
    h.port.addForm(form("form_1", record.sessionID))
    await h.engine.status(record.handle)
    await h.engine.reply(record.handle, { decision: "reject" })
    expect(h.port.calls.cancelForm.at(-1)).toMatchObject({ formID: "form_1" })
    h.close()
  })

  test("a free-text reply with nothing pending steers the task", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "work" })
    await h.engine.reply(record.handle, { message: "focus on tests", delivery: "steer" })
    expect(h.port.calls.prompt.at(-1)).toEqual({
      sessionID: record.sessionID,
      text: "focus on tests",
      delivery: "steer",
    })
    h.close()
  })

  test("a permission.asked event for an allowing profile is auto-answered", async () => {
    const h = harness({
      config: {
        autonomy: {
          default: "supervised",
          auto_answer_after_seconds: 0,
          profiles: {
            trusted: { rules: [{ action: "edit", resource: "*", effect: "allow" }] },
          },
        },
      },
    })
    const record = await h.engine.start({ prompt: "auto", autonomy: "trusted" })
    h.port.emit({
      type: "permission.asked",
      sessionID: record.sessionID,
      ask: { id: "per_9", action: "edit", resources: ["src/a.ts"], title: "edit src/a.ts" },
    })
    await waitUntil(() => h.port.calls.replyPermission.length === 1)
    expect(h.port.calls.replyPermission[0]).toMatchObject({ requestID: "per_9", decision: "once" })
    h.close()
  })

  test("form.created and form.closed events move the task in and out of needs_input", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "ask" })
    h.port.emit({
      type: "form.created",
      sessionID: record.sessionID,
      form: { id: "form_2", title: "Pick one" },
    })
    await waitUntil(() => h.engine.get(record.handle).status === "needs_input")
    expect(h.engine.get(record.handle).pending[0]?.title).toBe("Pick one")
    h.port.emit({ type: "form.closed", sessionID: record.sessionID, formID: "form_2" })
    await waitUntil(() => h.engine.get(record.handle).status === "running")
    h.close()
  })
})

describe("TaskEngine budget", () => {
  test("a cost overrun fails the task with BUDGET_COST and interrupts the session", async () => {
    const h = harness({ config: { taskBudgetUsd: 1 } })
    const record = await h.engine.start({ prompt: "spend" })
    h.port.sessions.get(record.sessionID)!.cost = 2.5
    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.status).toBe("failed")
    expect(h.port.calls.interrupt).toContain(record.sessionID)
    expect(h.engine.get(record.handle).errorCode).toBe("BUDGET_COST")
    expect(report.terminal.map((item) => item.task_id)).toContain(record.handle)
    h.close()
  })

  test("a per-start step cap trips from the digest", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "steps", budget: { max_steps: 2 } })
    const session = h.port.sessions.get(record.sessionID)!
    session.log = [event(1, "session.step.started"), event(2, "session.step.started"), event(3, "session.step.started")]
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(record.handle).status).toBe("failed")
    expect(h.engine.get(record.handle).errorCode).toBe("BUDGET_STEPS")
    h.close()
  })

  test("a timeout cap trips on wall clock", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "slow", budget: { timeout_s: 10 } })
    h.advance(11_000)
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(record.handle).errorCode).toBe("BUDGET_TIMEOUT")
    h.close()
  })
})

describe("TaskEngine checkup", () => {
  test("digest advances only with new events, and the cursor round-trips", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "work" })
    const session = h.port.sessions.get(record.sessionID)!
    session.log = [
      event(1, "session.step.started"),
      event(2, "session.tool.called", { name: "edit", input: { filePath: "src/a.ts" } }),
      event(3, "session.text.ended", { text: "wip" }),
    ]
    const first = await h.engine.checkup({ cursorState: {} })
    const task = first.report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.progress.steps).toBe(1)
    expect(task.progress.tool_calls).toBe(1)
    expect(task.progress.files).toEqual(["src/a.ts"])
    expect(task.progress.last_text).toBe("wip")
    expect(decodeCursor(first.report.cursor)[record.handle]).toBe(3)

    session.log.push(event(4, "session.step.started"))
    const second = await h.engine.checkup({ cursorState: decodeCursor(first.report.cursor) })
    const next = second.report.tasks.find((item) => item.task_id === record.handle)!
    expect(next.progress.steps).toBe(1)
    expect(decodeCursor(second.report.cursor)[record.handle]).toBe(4)

    const third = await h.engine.checkup({ cursorState: decodeCursor(second.report.cursor) })
    const empty = third.report.tasks.find((item) => item.task_id === record.handle)!
    expect(empty.progress.steps).toBe(0)
    expect(empty.progress.tool_calls).toBe(0)
    h.close()
  })

  test("a default checkup lists a finished task once, then only active ones", async () => {
    const h = harness()
    const running = await h.engine.start({ prompt: "keeps going" })
    const finished = await h.engine.start({ prompt: "done" })
    await h.engine.cancel(finished.handle)

    const first = await h.engine.checkup({ cursorState: {} })
    expect(first.report.tasks.map((item) => item.task_id).sort()).toEqual([running.handle, finished.handle].sort())
    const second = await h.engine.checkup({ cursorState: decodeCursor(first.report.cursor) })
    expect(second.report.tasks.map((item) => item.task_id)).toEqual([running.handle])
    // Asking for a handle by name still reports it.
    const named = await h.engine.checkup({ cursorState: {}, taskIDs: [finished.handle] })
    expect(named.report.tasks.map((item) => item.task_id)).toEqual([finished.handle])
    await h.engine.cancel(running.handle)
    h.close()
  })

  test("a default checkup skips tasks that finished over an hour ago", async () => {
    const h = harness()
    const old = await h.engine.start({ prompt: "long ago" })
    await h.engine.cancel(old.handle)
    h.advance(2 * 60 * 60 * 1000)
    const report = await h.engine.checkup({ cursorState: {} })
    expect(report.report.tasks).toHaveLength(0)
    expect(report.report.terminal).toHaveLength(0)
    h.close()
  })

  test("a default checkup skips rehydrated sessions that finished over an hour ago", async () => {
    const h = harness()
    const created = await h.port.createSession({
      title: "[banyan] old",
      metadata: { origin: "banyan-mcp", banyan_task: "btask_old" },
      directory: cwd,
    })
    const session = h.port.sessions.get(created.id)!
    session.created = h.clock()
    session.updated = h.clock()
    session.outcome = "succeeded"
    h.advance(2 * 60 * 60 * 1000)
    const second = new TaskEngine({ port: h.port, config: config(), root: cwd, now: h.clock, sweepIntervalMs: 60_000 })
    await second.rehydrateAll()
    const report = await second.checkup({ cursorState: {} })
    expect(report.report.tasks).toHaveLength(0)
    const named = await second.checkup({ cursorState: {}, taskIDs: ["btask_old"] })
    expect(named.report.tasks.map((item) => item.status)).toEqual(["done"])
    second.close()
    h.close()
  })

  test("tool names come from session.tool.input.started, also across checkups", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "edits" })
    const session = h.port.sessions.get(record.sessionID)!
    session.log = [
      event(1, "session.step.started"),
      event(2, "session.tool.input.started", { id: "call_1", name: "edit" }),
      event(3, "session.tool.called", { id: "call_1", input: { filePath: "src/a.ts" } }),
      event(4, "session.tool.input.started", { id: "call_2", name: "read" }),
    ]
    const first = await h.engine.checkup({ cursorState: {} })
    const task = first.report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.progress.tools).toEqual([{ name: "edit", count: 1 }])
    expect(task.progress.files).toEqual(["src/a.ts"])

    session.log.push(event(5, "session.tool.called", { id: "call_2", input: { path: "README.md" } }))
    const second = await h.engine.checkup({ cursorState: decodeCursor(first.report.cursor) })
    const next = second.report.tasks.find((item) => item.task_id === record.handle)!
    expect(next.progress.tools).toEqual([{ name: "read", count: 1 }])
    await h.engine.cancel(record.handle)
    h.close()
  })

  test("terminal tasks are reported once", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "done" })
    await h.engine.cancel(record.handle)
    const first = await h.engine.checkup({ cursorState: {} })
    expect(first.report.terminal.map((item) => item.task_id)).toContain(record.handle)
    const second = await h.engine.checkup({ cursorState: {} })
    expect(second.report.terminal).toHaveLength(0)
    h.close()
  })

  test("no durable progress for minutes is reported as stuck", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "hang" })
    const session = h.port.sessions.get(record.sessionID)!
    session.active = true
    session.log = [event(1, "session.step.started", {}, h.clock())]
    h.advance(6 * 60_000)
    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.stuck?.kind).toBe("no_progress")
    expect(task.next_checkup_in_s).toBe(60)
    h.close()
  })

  test("three identical tool calls in a row are reported as a loop", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "loop" })
    const session = h.port.sessions.get(record.sessionID)!
    session.active = true
    const input = { filePath: "src/a.ts", old: "x", new: "y" }
    session.log = [1, 2, 3].map((seq) => event(seq, "session.tool.called", { name: "edit", input }, h.clock()))
    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.stuck?.kind).toBe("loop")
    h.close()
  })

  test("a needs_input task gets the fast checkup interval and its asks", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "ask" })
    h.port.addPermission(record.sessionID, permission("per_1", "edit", ["a.ts"]))
    await h.engine.status(record.handle)
    h.advance(1_000)
    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.status).toBe("needs_input")
    expect(task.pending[0]?.id).toBe("per_1")
    expect(task.pending[0]?.age_s).toBeGreaterThanOrEqual(1)
    expect(task.next_checkup_in_s).toBe(30)
    h.close()
  })
})

describe("TaskEngine result", () => {
  test("result stands alone by rebuilding counters from the transcript", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "result" })
    const session = h.port.sessions.get(record.sessionID)!
    session.messages = [
      { id: "m1", type: "user", role: "user", text: "go", created: 1 },
      {
        id: "m2",
        type: "assistant",
        role: "assistant",
        text: "finished the change",
        created: 2,
        cost: 0.03,
        tokens: { input: 9, output: 3, reasoning: 0, cacheRead: 0, cacheWrite: 0 },
        tools: [{ name: "edit", input: { filePath: "src/result.ts" } }],
      },
    ]
    h.port.diff = async () => [
      { file: "src/result.ts", status: "modified", additions: 1, deletions: 0, patch: "+x" },
    ]
    const result = await h.engine.result(record.handle, "summary")
    expect(result.summary.steps).toBe(1)
    expect(result.summary.tool_calls).toBe(1)
    expect(result.summary.files_changed).toBe(1)
    expect(result.summary.last_text).toBe("finished the change")
    h.close()
  })

  test("diff detail summarizes and caps patches", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "diff" })
    h.port.diff = async () => [
      { file: "a.ts", patch: "x".repeat(10_000), additions: 2, deletions: 1, status: "modified" },
    ]
    const result = await h.engine.result(record.handle, "diff")
    expect(result.summary.additions).toBe(2)
    expect(result.summary.deletions).toBe(1)
    expect(result.diff?.[0]?.file).toBe("a.ts")
    expect((result.diff?.[0]?.patch?.length ?? 0)).toBeLessThan(10_000)
    h.close()
  })

  test("transcript detail pages messages", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "transcript" })
    const session = h.port.sessions.get(record.sessionID)!
    session.messages = Array.from({ length: 60 }, (_, index) => ({
      id: `m${index}`,
      type: index % 2 === 0 ? "user" : "assistant",
      role: index % 2 === 0 ? "user" : "assistant",
      text: `message ${index}`,
      created: index,
    }))
    const page = await h.engine.result(record.handle, "transcript")
    expect(page.transcript?.messages.length).toBeGreaterThan(0)
    expect(page.transcript?.cursor).toBeDefined()
    const next = await h.engine.result(record.handle, "transcript", page.transcript?.cursor)
    expect(next.transcript?.messages[0]?.text).not.toBe(page.transcript?.messages[0]?.text)
    h.close()
  })
})

describe("TaskEngine subagent asks", () => {
  test("an ask from a v2 subagent session resolves to the parent task and replies on that session", async () => {
    const h = harness({ config: { permission: "edits" } })
    const parent = await h.engine.start({ prompt: "parent" })
    const child = await h.port.createSession({ parentID: parent.sessionID, metadata: {}, directory: cwd })
    h.port.addPermission(child.id, permission("per_2", "edit", ["src/child.ts"]))
    h.port.emit({
      type: "permission.asked",
      sessionID: child.id,
      ask: { id: "per_2", action: "edit", resources: ["src/child.ts"], title: "edit src/child.ts" },
    })
    await waitUntil(() => h.engine.get(parent.handle).pending.length === 1)
    const ask = h.engine.get(parent.handle).pending[0]!
    expect(ask.sessionID).toBe(child.id)
    await h.engine.reply(parent.handle, { decision: "approve" })
    expect(h.port.calls.replyPermission.at(-1)).toMatchObject({ sessionID: child.id, requestID: "per_2" })
    h.close()
  })

  test("a child task keeps its own handle", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent" })
    const [child] = await h.engine.spawn(parent.handle, [{ prompt: "child" }])
    h.port.addPermission(child!.sessionID, permission("per_3", "edit", ["a.ts"]))
    h.port.emit({
      type: "permission.asked",
      sessionID: child!.sessionID,
      ask: { id: "per_3", action: "edit", resources: ["a.ts"], title: "edit a.ts" },
    })
    await waitUntil(() => h.engine.get(child!.handle).pending.length === 1)
    expect(h.engine.get(parent.handle).pending).toHaveLength(0)
    h.close()
  })
})

describe("TaskEngine digest sources", () => {
  test("live durable events feed the digest when the durable log is empty", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "live" })
    const durable = (seq: number, type: string, data: Record<string, unknown> = {}) => ({
      type: "durable" as const,
      sessionID: record.sessionID,
      event: event(seq, type, data, h.clock()),
    })
    h.port.emit(durable(1, "session.step.started"))
    h.port.emit(durable(2, "session.tool.called", { name: "edit", input: { filePath: "src/live.ts" } }))
    h.port.emit(durable(3, "session.text.ended", { text: "live text" }))
    await waitUntil(() => h.engine.get(record.handle).live.length === 3)

    const first = await h.engine.checkup({ cursorState: {} })
    const task = first.report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.progress.steps).toBe(1)
    expect(task.progress.files).toEqual(["src/live.ts"])
    expect(task.progress.last_text).toBe("live text")
    expect(decodeCursor(first.report.cursor)[record.handle]).toBe(3)
    // The live buffer is drained by the fold.
    expect(h.engine.get(record.handle).live).toHaveLength(0)

    const second = await h.engine.checkup({ cursorState: decodeCursor(first.report.cursor) })
    const next = second.report.tasks.find((item) => item.task_id === record.handle)!
    expect(next.progress.steps).toBe(0)
  })

  test("restart history falls back to the transcript with a negative cursor", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "history" })
    const session = h.port.sessions.get(record.sessionID)!
    session.messages = [
      { id: "m1", type: "user", role: "user", text: "do it", created: 1 },
      {
        id: "m2",
        type: "assistant",
        role: "assistant",
        text: "first pass",
        created: 2,
        cost: 0.01,
        tokens: { input: 5, output: 2, reasoning: 0, cacheRead: 0, cacheWrite: 0 },
        tools: [{ name: "edit", input: { filePath: "src/a.ts" } }],
      },
    ]
    const first = await h.engine.checkup({ cursorState: {} })
    const task = first.report.tasks.find((item) => item.task_id === record.handle)!
    expect(task.progress.steps).toBe(1)
    expect(task.progress.tool_calls).toBe(1)
    expect(task.progress.last_text).toBe("first pass")
    const cursor = decodeCursor(first.report.cursor)[record.handle]!
    expect(cursor).toBeLessThan(0)

    session.messages.push({
      id: "m3",
      type: "assistant",
      role: "assistant",
      text: "second pass",
      created: 3,
      cost: 0.01,
      tokens: { input: 5, output: 2, reasoning: 0, cacheRead: 0, cacheWrite: 0 },
    })
    const second = await h.engine.checkup({ cursorState: decodeCursor(first.report.cursor) })
    const next = second.report.tasks.find((item) => item.task_id === record.handle)!
    expect(next.progress.steps).toBe(1)
    expect(next.progress.last_text).toBe("second pass")

    const third = await h.engine.checkup({ cursorState: decodeCursor(second.report.cursor) })
    const empty = third.report.tasks.find((item) => item.task_id === record.handle)!
    expect(empty.progress.steps).toBe(0)
  })

  test("the durable log wins when the host persists events", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "persisted" })
    const session = h.port.sessions.get(record.sessionID)!
    session.log = [event(1, "session.step.started"), event(2, "session.step.started")]
    session.messages = [
      {
        id: "m1",
        type: "assistant",
        role: "assistant",
        text: "from transcript",
        created: 1,
        tokens: { input: 1, output: 1, reasoning: 0, cacheRead: 0, cacheWrite: 0 },
      },
    ]
    const { report } = await h.engine.checkup({ cursorState: {} })
    const task = report.tasks.find((item) => item.task_id === record.handle)!
    // Two step.started from the log, zero from the transcript fallback.
    expect(task.progress.steps).toBe(2)
    expect(task.progress.last_text).toBeUndefined()
    expect(decodeCursor(report.cursor)[record.handle]).toBe(2)
  })
})

describe("TaskEngine spawn and tree", () => {
  test("subtasks are child sessions and appear under the parent", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent" })
    const children = await h.engine.spawn(parent.handle, [{ prompt: "one" }, { prompt: "two" }])
    expect(children).toHaveLength(2)
    for (const child of children) {
      expect(h.port.sessions.get(child.sessionID)?.parentID).toBe(parent.sessionID)
      expect(child.parentHandle).toBe(parent.handle)
    }
    const tree = h.engine.tree()
    expect(tree.tasks).toHaveLength(1)
    expect(tree.total).toBe(1)
    expect(tree.omitted).toBe(0)
    expect(tree.tasks[0]?.task_id).toBe(parent.handle)
    expect(tree.tasks[0]?.children?.map((node) => node.task_id).sort()).toEqual(
      children.map((child) => child.handle).sort(),
    )
    h.close()
  })

  test("max_subagents caps a fan-out", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent", maxSubagents: 1 })
    await expect(h.engine.spawn(parent.handle, [{ prompt: "one" }, { prompt: "two" }])).rejects.toThrow(/max_subagents/)
    h.close()
  })

  test("a terminal parent refuses new subtasks", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent" })
    await h.engine.cancel(parent.handle)
    await expect(h.engine.spawn(parent.handle, [{ prompt: "late" }])).rejects.toThrow(/cannot spawn/)
    h.close()
  })
})

describe("TaskEngine rehydrate", () => {
  test("rebuilds handles from session metadata in a fresh engine", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "survive" })
    h.engine.close()

    const second = new TaskEngine({
      port: h.port,
      config: config(),
      root: cwd,
      now: h.clock,
      sweepIntervalMs: 60_000,
    })
    const restored = await second.rehydrateAll()
    expect(restored.map((item) => item.handle)).toContain(record.handle)
    const status = await second.status(record.handle)
    expect(status.sessionID).toBe(record.sessionID)
    expect(status.status).toBe("running")
    await expect(second.status("btask_" + "0".repeat(64))).rejects.toBeInstanceOf(UnknownTaskError)
    second.close()
  })

  test("cancel then rehydrate keeps the terminal state", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "cancel me" })
    await h.engine.cancel(record.handle)
    h.engine.close()
    const second = new TaskEngine({ port: h.port, config: config(), root: cwd, now: h.clock, sweepIntervalMs: 60_000 })
    const restored = await second.rehydrateAll()
    expect(restored.find((item) => item.handle === record.handle)?.status).toBe("cancelled")
    second.close()
  })
})

describe("TaskEngine honesty after a refused task", () => {
  test("a refused approval keeps done honest: no files, counted failure, refused signal", async () => {
    const h = harness({ config: { permission: "reject" } })
    const record = await h.engine.start({ prompt: "create reply-probe.txt" })
    h.port.addPermission(record.sessionID, permission("per_1", "edit", ["reply-probe.txt"]))
    await expect(h.engine.reply(record.handle, { decision: "approve" })).rejects.toThrow(/--permission edits/)

    const session = h.port.sessions.get(record.sessionID)!
    session.active = false
    session.outcome = "succeeded"
    session.messages = [
      { id: "m1", type: "user", role: "user", text: "create reply-probe.txt", created: 1 },
      {
        id: "m2",
        type: "assistant",
        role: "assistant",
        created: 2,
        tools: [
          {
            name: "edit",
            input: { filePath: "reply-probe.txt" },
            status: "error",
            error: "permission denied by the server policy",
          },
        ],
      },
    ]

    const result = await h.engine.result(record.handle, "summary")
    expect(result.status).toBe("done")
    expect(result.summary.files_changed).toBe(0)
    expect(result.summary.tool_calls).toBe(1)
    expect(result.summary.tool_failures).toBe(1)
    expect(result.summary.done_with_failures).toBe(true)

    const diff = await h.engine.result(record.handle, "diff")
    expect(diff.diff).toEqual([])

    const transcript = await h.engine.result(record.handle, "transcript")
    const assistant = transcript.transcript?.messages.find((message) => message.role === "assistant")
    expect(assistant?.text).toContain("permission denied")
    expect(assistant?.tool_calls?.[0]).toEqual({
      name: "edit",
      target: "reply-probe.txt",
      status: "error",
      error: "permission denied by the server policy",
    })
    h.close()
  })

  test("an empty diff wins over a digest edit hint", async () => {
    const h = harness()
    const record = await h.engine.start({ prompt: "stale hint" })
    h.port.emit({
      type: "durable",
      sessionID: record.sessionID,
      event: event(1, "session.tool.called", { name: "edit", input: { filePath: "a.ts" } }),
    })
    await waitUntil(() => h.engine.get(record.handle).live.length === 1)
    await h.engine.checkup({ cursorState: {} })
    expect(h.engine.get(record.handle).digest.files).toEqual(["a.ts"])

    h.port.sessions.get(record.sessionID)!.outcome = "succeeded"
    const result = await h.engine.result(record.handle, "summary")
    expect(result.summary.files_changed).toBe(0)
    h.close()
  })
})

describe("TaskEngine lost-service recovery", () => {
  test("a rehydrated task whose service died fails with SERVICE_LOST", async () => {
    const h = harness()
    const created = await h.port.createSession({
      title: "[banyan] crashed",
      metadata: { origin: "banyan-mcp", banyan_task: "btask_crashed", banyan_state: "running" },
      directory: cwd,
    })
    const session = h.port.sessions.get(created.id)!
    session.created = h.clock() - 120_000
    session.updated = h.clock() - 60_000
    session.active = false

    const second = new TaskEngine({
      port: h.port,
      config: config(),
      root: cwd,
      now: h.clock,
      sweepIntervalMs: 60_000,
    })
    const restored = await second.rehydrateAll()
    const record = restored.find((item) => item.sessionID === created.id)!
    expect(record.status).toBe("failed")
    expect(record.phase).toBe("finished")
    expect(record.errorCode).toBe("SERVICE_LOST")
    expect(record.error).toContain("service stopped")
    second.close()
  })

  test("restart recovery in progress keeps a recent task running", async () => {
    const h = harness()
    const created = await h.port.createSession({
      title: "[banyan] starting",
      metadata: { origin: "banyan-mcp", banyan_task: "btask_starting", banyan_state: "running" },
      directory: cwd,
    })
    const session = h.port.sessions.get(created.id)!
    session.created = h.clock() - 2_000
    session.updated = h.clock() - 1_000
    session.active = false

    const second = new TaskEngine({
      port: h.port,
      config: config(),
      root: cwd,
      now: h.clock,
      sweepIntervalMs: 60_000,
    })
    const restored = await second.rehydrateAll()
    expect(restored.find((item) => item.sessionID === created.id)?.status).toBe("running")
    second.close()
  })

  test("terminal task state is not rehydrated as executing", async () => {
    const h = harness()
    const states = ["failed", "cancelled", "done"] as const
    const ids: string[] = []
    for (const state of states) {
      const created = await h.port.createSession({
        title: `[banyan] ${state}`,
        metadata: { origin: "banyan-mcp", banyan_task: `btask_${state}`, banyan_state: state },
        directory: cwd,
      })
      const session = h.port.sessions.get(created.id)!
      session.created = h.clock() - 5_000
      session.updated = h.clock() - 1_000
      session.active = false
      ids.push(created.id)
    }

    const second = new TaskEngine({
      port: h.port,
      config: config(),
      root: cwd,
      now: h.clock,
      sweepIntervalMs: 60_000,
    })
    const restored = await second.rehydrateAll()
    for (const id of ids) {
      const record = restored.find((item) => item.sessionID === id)!
      expect(record.phase).toBe("finished")
    }
    expect(restored.find((item) => item.sessionID === ids[0])?.status).toBe("failed")
    expect(restored.find((item) => item.sessionID === ids[1])?.status).toBe("cancelled")
    expect(restored.find((item) => item.sessionID === ids[2])?.status).toBe("done")
    second.close()
  })
})

describe("TaskEngine consistency and startup latency", () => {
  test("checkup totals match the result summary after a rehydrate", async () => {
    const h = harness()
    const created = await h.port.createSession({
      title: "[banyan] history",
      metadata: { origin: "banyan-mcp", banyan_task: "btask_history" },
      directory: cwd,
    })
    const session = h.port.sessions.get(created.id)!
    session.created = h.clock() - 5_000
    session.updated = h.clock() - 1_000
    session.outcome = "succeeded"
    session.messages = [
      { id: "m1", type: "user", role: "user", text: "do it", created: 1 },
      {
        id: "m2",
        type: "assistant",
        role: "assistant",
        text: "attempted the edit",
        created: 2,
        tools: [{ name: "edit", input: { filePath: "a.ts" }, status: "error", error: "denied" }],
      },
    ]

    const second = new TaskEngine({
      port: h.port,
      config: config(),
      root: cwd,
      now: h.clock,
      sweepIntervalMs: 60_000,
    })
    const restored = await second.rehydrateAll()
    const handle = restored.find((item) => item.sessionID === created.id)!.handle
    const first = await second.checkup({ cursorState: {} })
    const task = first.report.tasks.find((item) => item.task_id === handle)!
    expect(task.progress.total_steps).toBe(1)
    expect(task.progress.total_tool_calls).toBe(1)
    expect(task.progress.total_tool_failures).toBe(1)

    const result = await second.result(handle, "summary")
    expect(result.summary.steps).toBe(task.progress.total_steps)
    expect(result.summary.tool_calls).toBe(task.progress.total_tool_calls)
    expect(result.summary.tool_failures).toBe(task.progress.total_tool_failures)

    // A finished task drops out of default checkups once reported, so ask for it by handle.
    const secondCheckup = await second.checkup({ cursorState: decodeCursor(first.report.cursor), taskIDs: [handle] })
    const next = secondCheckup.report.tasks.find((item) => item.task_id === handle)!
    expect(next.progress.steps).toBe(0)
    expect(next.progress.total_steps).toBe(1)
    expect(next.progress.total_tool_failures).toBe(1)
    second.close()
  })

  test("a stalled prompt launch returns running promptly", async () => {
    const h = harness()
    h.port.prompt = () => new Promise<void>(() => {})
    const startedAt = Date.now()
    const record = await h.engine.start({ prompt: "cold provider" })
    expect(Date.now() - startedAt).toBeLessThan(10_000)
    expect(record.status).toBe("running")
    expect(record.phase).toBe("executing")
    h.close()
  })
})

describe("TaskEngine tree bounds", () => {
  test("status filters: active excludes finished, recent keeps the last 24 h, all keeps everything", async () => {
    const h = harness()
    const old = await h.engine.start({ prompt: "old task" })
    await h.engine.cancel(old.handle)
    const live = await h.engine.start({ prompt: "live task" })
    expect(h.engine.tree({ status: "active" }).tasks.map((node) => node.task_id)).toEqual([live.handle])
    expect(h.engine.tree({ status: "recent" }).total).toBe(2)
    h.advance(25 * 60 * 60 * 1000)
    expect(h.engine.tree({ status: "recent" }).tasks.map((node) => node.task_id)).toEqual([live.handle])
    expect(h.engine.tree({ status: "all" }).total).toBe(2)
    expect(h.engine.tree().tasks.map((node) => node.task_id)).toEqual([live.handle])
    h.close()
  })

  test("a root is included when only a descendant matches the status filter", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent" })
    const children = await h.engine.spawn(parent.handle, [{ prompt: "child work" }])
    await h.engine.cancel(parent.handle)
    h.advance(25 * 60 * 60 * 1000)
    const active = h.engine.tree({ status: "active" })
    expect(active.tasks.map((node) => node.task_id)).toEqual([parent.handle])
    expect(active.tasks[0]?.children?.map((node) => node.task_id)).toEqual([children[0]!.handle])
    h.close()
  })

  test("limit caps roots newest-first and reports total/omitted; nodes carry title/updated_at and drop empties", async () => {
    const h = harness()
    const a = await h.engine.start({ prompt: "first line\nsecond line" })
    h.advance(1000)
    const b = await h.engine.start({ prompt: `b${"x".repeat(100)}` })
    h.advance(1000)
    const c = await h.engine.start({ prompt: "third" })
    const bounded = h.engine.tree({ status: "all", limit: 2 })
    expect(bounded.total).toBe(3)
    expect(bounded.omitted).toBe(1)
    expect(bounded.tasks.map((node) => node.task_id)).toEqual([c.handle, b.handle])
    const full = h.engine.tree({ status: "all" })
    const nodeA = full.tasks.find((node) => node.task_id === a.handle)!
    expect(nodeA.title).toBe("first line")
    expect(nodeA.updated_at).toBe(new Date(1_000_000).toISOString())
    expect(nodeA.pending).toBeUndefined()
    expect(nodeA.children).toBeUndefined()
    const nodeB = full.tasks.find((node) => node.task_id === b.handle)!
    expect(nodeB.title.length).toBeLessThanOrEqual(80)
    h.close()
  })

  test("taskId returns only that subtree, and an unknown id throws UnknownTaskError", async () => {
    const h = harness()
    const parent = await h.engine.start({ prompt: "parent" })
    const other = await h.engine.start({ prompt: "other" })
    const children = await h.engine.spawn(parent.handle, [{ prompt: "kid" }])
    const scoped = h.engine.tree({ taskId: parent.handle })
    expect(scoped.tasks.map((node) => node.task_id)).toEqual([parent.handle])
    expect(scoped.total).toBe(1)
    expect(scoped.omitted).toBe(0)
    expect(scoped.tasks[0]?.children?.map((node) => node.task_id)).toEqual([children[0]!.handle])
    expect(h.engine.tree({ taskId: other.handle }).tasks.map((node) => node.task_id)).toEqual([other.handle])
    expect(() => h.engine.tree({ taskId: "missing" })).toThrow(UnknownTaskError)
    h.close()
  })
})

describe("TaskEngine model checks", () => {
  const seedModels = (h: Harness): void => {
    h.port.models = [
      { model: "anthropic/claude-sonnet-4-5", name: "Claude Sonnet 4.5", context: 200_000, cost: { input: 3, output: 15, cache_read: 0.3 } },
      { model: "openai/gpt-5", name: "GPT-5", context: 400_000 },
      { model: "vendor/disabled", name: "Disabled", context: 128_000, enabled: false },
    ]
  }

  test("start rejects an unknown model before creating a session, with closest ids", async () => {
    const h = harness()
    seedModels(h)
    const error = await h.engine.start({ prompt: "x", model: "anthropic/claude-sonet-4-5" }).then(
      () => null,
      (caught: unknown) => caught,
    )
    expect(error).toBeInstanceOf(UnknownModelError)
    expect((error as UnknownModelError).message).toContain("anthropic/claude-sonnet-4-5")
    expect(h.port.calls.createSession).toHaveLength(0)
    expect(h.port.calls.createWorktree).toHaveLength(0)
    h.close()
  })

  test("start accepts a known model with a #variant suffix and rejects disabled models", async () => {
    const h = harness()
    seedModels(h)
    const record = await h.engine.start({ prompt: "x", model: "anthropic/claude-sonnet-4-5#high" })
    expect(record.model).toBe("anthropic/claude-sonnet-4-5#high")
    await expect(h.engine.start({ prompt: "y", model: "vendor/disabled" })).rejects.toBeInstanceOf(UnknownModelError)
    h.close()
  })

  test("an unreadable model list never blocks start", async () => {
    const h = harness()
    h.port.modelsError = new Error("server down")
    const record = await h.engine.start({ prompt: "x", model: "anything/at-all" })
    expect(record.model).toBe("anything/at-all")
    h.close()
  })

  test("spawn fetches the model list once and rejects before creating any child", async () => {
    const h = harness()
    seedModels(h)
    const parent = await h.engine.start({ prompt: "parent" })
    const sessionsBefore = h.port.calls.createSession.length
    await expect(
      h.engine.spawn(parent.handle, [
        { prompt: "ok", model: "openai/gpt-5" },
        { prompt: "bad", model: "openai/gpt-6" },
      ]),
    ).rejects.toBeInstanceOf(UnknownModelError)
    expect(h.port.calls.createSession).toHaveLength(sessionsBefore)
    expect(h.port.calls.listModels).toHaveLength(1)
    const children = await h.engine.spawn(parent.handle, [
      { prompt: "one", model: "openai/gpt-5" },
      { prompt: "two", model: "anthropic/claude-sonnet-4-5#low" },
    ])
    expect(children).toHaveLength(2)
    expect(h.port.calls.listModels).toHaveLength(2)
    h.close()
  })

  test("searchModels waits for a server that is still loading its models", async () => {
    const h = harness()
    const pending = h.engine.searchModels({ query: "sonnet" })
    seedModels(h)
    expect((await pending).total).toBe(1)
    expect(h.port.calls.listModels.length).toBeGreaterThan(1)
    h.close()
  })

  test("searchModels matches query words in any order, case-insensitively, and bounds the result", async () => {
    const h = harness()
    seedModels(h)
    const byWords = await h.engine.searchModels({ query: "Sonnet ANTHROPIC" })
    expect(byWords.models.map((model) => model.model)).toEqual(["anthropic/claude-sonnet-4-5"])
    expect(byWords.models[0]?.cost).toEqual({ input: 3, output: 15, cache_read: 0.3 })
    const bounded = await h.engine.searchModels({ limit: 1 })
    expect(bounded.total).toBe(2)
    expect(bounded.omitted).toBe(1)
    expect(bounded.models).toHaveLength(1)
    const disabled = await h.engine.searchModels({ query: "disabled" })
    expect(disabled.total).toBe(0)
    h.close()
  })
})

describe("admitsFailure", () => {
  test("flags only nonzero check failures in the current state", () => {
    const cases: Array<[string, boolean]> = [
      ["3 fail", true],
      ["2 failed", true],
      ["1 failing", true],
      ["4 tests failed", true],
      ["exit code 1", true],
      ["exit=1", true],
      ["exited with 2", true],
      ["Found 5 errors", true],
      ["3 type errors", true],
      ["summary looks fine\nFound 5 errors in types", true],
      ["before the fix: 3 fail\n2 tests failed", true],
      ["**2** fail", true],
      ["`bun test` exited with code 1", true],
      ["0 fail", false],
      ["checked 10 files without errors", false],
      ["ran 12 tests no failures", false],
      ["0 failed", false],
      ["0 errors", false],
      ["exit 0", false],
      ["10 pass, 0 fail", false],
      ["before the fix: 3 fail", false],
      ["previously 2 failed", false],
      ["10 pass", false],
      ["all checks passed", false],
    ]
    const mismatches = cases
      .filter(([message, expected]) => admitsFailure(message) !== expected)
      .map(([message, expected]) => ({ message, expected, actual: admitsFailure(message) }))
    expect(mismatches).toEqual([])
  })
})
