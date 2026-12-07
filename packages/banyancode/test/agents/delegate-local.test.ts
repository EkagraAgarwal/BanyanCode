import { afterEach, describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { Permission } from "@opencode/schema/permission"
import { SubagentMetadata } from "@opencode/schema/session-metadata"
import { Tool } from "@opencode/schema/tool"
import { Deferred, Duration, Effect, Exit, Fiber } from "effect"
import { rm } from "node:fs/promises"
import { definitions } from "../../src/agents/definitions.js"
import {
  buildPacket,
  DEFAULT_BUDGET_TOKENS,
  DEFAULT_MAX_STEPS,
  DELEGATE_LOCAL_TOOL,
  estimateTokens,
  makeDelegateLocalTool,
  RESULT_SCHEMA,
  WORKER_AGENT,
  type ExcerptRunner,
  type SubagentRequest,
  type SubagentResponse,
  type SubagentRunner,
} from "../../src/agents/delegate-local.js"
import { LEAN_POLICY } from "../../src/agents/lean.js"
import { orchestrationText, register as registerOrchestration } from "../../src/agents/orchestration.js"
import type { Loaded } from "../../src/config/index.js"
import { computeExcerpt } from "../../src/intel/excerpt.js"
import type { LocalProviderLimit } from "../../src/mesh/limits.js"
import { makeLocalSlotScheduler, type LocalSlotScheduler } from "../../src/mesh/local-slots.js"
import { buildProject } from "../intel/graph-fixture.js"

/**
 * `delegate_local`: packet packing, the excerpt budget, the permission
 * boundary for lean agents, and the foreground subagent call. The subagent
 * call is faked at `SubagentRunner`, the same seam `register` binds to the
 * registered core `subagent` tool.
 */

const roots: string[] = []

afterEach(async () => {
  for (const root of roots.splice(0)) {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 })
  }
})

/** Same matcher as `packages/core/src/util/wildcard.ts` (package cannot import core). */
const wildcard = (input: string, pattern: string) => {
  const normalized = input.replaceAll("\\", "/")
  let escaped = pattern
    .replaceAll("\\", "/")
    .replace(/[.+^${}()|[\]\\]/g, "\\$&")
    .replace(/\*/g, ".*")
    .replace(/\?/g, ".")
  if (escaped.endsWith(" .*")) escaped = escaped.slice(0, -3) + "( .*)?"
  return new RegExp("^" + escaped + "$", "s").test(normalized)
}

/** v2 resolves a rule with `findLast` (`packages/core/src/permission.ts`). */
const lastEffect = (rules: Permission.Ruleset, action: string, resource = "*") =>
  rules.findLast((rule) => wildcard(action, rule.action) && wildcard(resource, rule.resource))?.effect

const spec = (id: string) => {
  const found = definitions(5).find((candidate) => candidate.id === id)
  expect(found, `agent ${id} is not defined`).toBeDefined()
  return found!
}

const toolContext = (id = "call_delegate"): Tool.Context =>
  ({
    sessionID: "ses_parent",
    agent: "build",
    messageID: "msg_parent",
    id,
    progress: () => Effect.void,
  }) as unknown as Tool.Context

const makeContext = () => {
  const asserts: Array<{ action: string; resources: readonly string[] }> = []
  const ctx = {
    permission: {
      assert: (input: { action: string; resources: readonly string[] }) => {
        asserts.push(input)
        return Effect.void
      },
    },
  } as unknown as Context
  return { ctx, asserts }
}

const fixedExcerpt: ExcerptRunner = (input) =>
  Effect.succeed({
    content: "src/a.ts:1-2 function a\n```ts\nconst a = 1\n```",
    output: {
      targets: [],
      budgetTokens: input.budget_tokens ?? DEFAULT_BUDGET_TOKENS,
      usedTokens: 10,
      truncated: false,
    },
  })

const recordingRunner = (requests: SubagentRequest[], response: SubagentResponse): SubagentRunner => {
  const runner = (input: SubagentRequest) =>
    Effect.sync(() => {
      requests.push(input)
      return response
    })
  return runner as unknown as SubagentRunner
}

const QUEUE_KEY = "delegate:call_delegate"

const localLimits = (slots = 1): ReadonlyMap<string, LocalProviderLimit> =>
  new Map([["qwen4-local", { slots, queueTimeoutS: 60 }]])

/** worker-local is configured on the local provider; the parent is a cloud model. */
const queueContext = () =>
  ({
    permission: { assert: () => Effect.void },
    agent: {
      get: () => Effect.succeed({ data: { model: { providerID: "qwen4-local", id: "qwen4-35b-a3b" } } }),
    },
    session: {
      get: () => Effect.succeed({ model: { providerID: "anthropic", id: "parent-model" } }),
    },
  }) as unknown as Context

const queueTool = (scheduler: LocalSlotScheduler, runSubagent: SubagentRunner) =>
  makeDelegateLocalTool({
    ctx: queueContext(),
    excerpt: fixedExcerpt,
    runSubagent,
    localSlots: scheduler,
    localProviders: () => Effect.succeed(localLimits()),
  })

const waitFor = (condition: Effect.Effect<boolean>) =>
  Effect.gen(function* () {
    for (let attempt = 0; attempt < 500; attempt += 1) {
      if (yield* condition) return
      yield* Effect.yieldNow
    }
    return yield* Effect.die("delegate queue did not reach the expected state")
  })

const done = (index = 0): SubagentResponse => ({
  sessionID: `ses_worker_${index}`,
  output: "done",
  structured: { status: "done", files_changed: [], summary: "ok", check_tail: "" },
})

const holdLocalSlot = (scheduler: LocalSlotScheduler, toolCallID: string, agent = "explore") =>
  scheduler.acquire({
    toolCallID,
    providerID: "qwen4-local",
    slots: 1,
    timeout: Duration.seconds(60),
    sessionID: "ses_parent",
    agent,
  })


describe("work packet", () => {
  test("renders the fixed layout", () => {
    expect(
      buildPacket({
        goal: "Fix the off-by-one in clamp.",
        code: "src/clamp.ts:3-4 function clamp\n```ts\nreturn Math.min(a, b)\n```",
        check: "bun test test/clamp.test.ts",
      }),
    ).toBe(
      [
        "## Goal",
        "Fix the off-by-one in clamp.",
        "",
        "## Code",
        "src/clamp.ts:3-4 function clamp",
        "```ts",
        "return Math.min(a, b)",
        "```",
        "",
        "## Check",
        "bun test test/clamp.test.ts",
        "",
        "## Return",
        "status, files changed, summary, check tail",
      ].join("\n"),
    )
  })

  test("prints none when the packet has no check", () => {
    const packet = buildPacket({ goal: "Rename x.", code: "src/a.ts:1-1 range a.ts\n```ts\nconst x = 1\n```" })
    expect(packet).toContain("\n\n## Check\nnone\n\n## Return\n")
  })
})

describe("excerpt budget", () => {
  test("passes the budget to the excerpt service and keeps the code section inside it", async () => {
    const project = await buildProject()
    roots.push(project.root)
    const requests: SubagentRequest[] = []
    const { ctx } = makeContext()
    const tool = makeDelegateLocalTool({
      ctx,
      excerpt: (input) => computeExcerpt(project.fixture.port, input),
      runSubagent: recordingRunner(requests, {
        sessionID: "ses_worker",
        output: "done",
        structured: { status: "done", files_changed: [], summary: "ok", check_tail: "" },
      }),
    })

    const result = await Effect.runPromise(
      tool.execute(
        {
          goal: "Trim the helper.",
          targets: ["packages/core/src/memory-repo.ts:1-5"],
          check: "bun test",
          budget_tokens: 30,
        },
        toolContext(),
      ),
    )

    const packet = requests[0]!.prompt
    const code = packet.split("## Code\n")[1]!.split("\n\n## Check\n")[0]!
    expect(code.length).toBeLessThanOrEqual(30 * 4)
    expect(packet).toContain("\n\n## Check\nbun test\n\n## Return\n")
    expect(result.output).toMatchObject({ status: "done", packet_tokens: estimateTokens(packet) })
  })

  test("uses the default budget and max_steps when omitted", async () => {
    const seen: Array<{ budget?: number }> = []
    const requests: SubagentRequest[] = []
    const { ctx } = makeContext()
    const tool = makeDelegateLocalTool({
      ctx,
      excerpt: (input) => {
        seen.push({ ...(input.budget_tokens === undefined ? {} : { budget: input.budget_tokens }) })
        return fixedExcerpt(input)
      },
      runSubagent: recordingRunner(requests, {
        sessionID: "ses_worker",
        output: "done",
        structured: { status: "done", files_changed: [], summary: "ok", check_tail: "" },
      }),
    })

    await Effect.runPromise(tool.execute({ goal: "Do it.", targets: ["a"] }, toolContext()))

    expect(seen[0]?.budget).toBe(DEFAULT_BUDGET_TOKENS)
    expect(requests[0]?.maxSteps).toBe(DEFAULT_MAX_STEPS)
    expect(requests[0]?.model).toBeUndefined()
  })
})

describe("delegation path", () => {
  test("asks worker-local through the subagent seam and returns the structured result", async () => {
    const requests: SubagentRequest[] = []
    const { ctx, asserts } = makeContext()
    const tool = makeDelegateLocalTool({
      ctx,
      excerpt: fixedExcerpt,
      runSubagent: recordingRunner(requests, {
        sessionID: "ses_worker",
        output: "ignored prose",
        structured: {
          status: "partial",
          files_changed: ["src/a.ts"],
          summary: "Renamed the helper; one caller left.",
          check_tail: "2 pass, 1 fail",
        },
      }),
    })

    const result = await Effect.runPromise(
      tool.execute(
        {
          goal: "Rename a to b in one file.",
          targets: ["a"],
          check: "bun test",
          max_steps: 9,
          model: "qwen4-local/qwen4-35b-a3b#low",
        },
        toolContext(),
      ),
    )

    expect(asserts[0]).toMatchObject({ action: DELEGATE_LOCAL_TOOL, resources: [WORKER_AGENT] })
    const request = requests[0]!
    expect(request.maxSteps).toBe(9)
    expect(request.model).toBe("qwen4-local/qwen4-35b-a3b#low")
    expect(request.result).toEqual(RESULT_SCHEMA)
    expect(request.prompt.startsWith("## Goal\nRename a to b in one file.\n\n## Code\n")).toBe(true)
    expect(result.output).toMatchObject({
      status: "partial",
      files_changed: ["src/a.ts"],
      summary: "Renamed the helper; one caller left.",
      check_tail: "2 pass, 1 fail",
      packet_tokens: estimateTokens(request.prompt),
      sessionID: "ses_worker",
    })
    expect(result.content).toContain('"packet_tokens"')
  })

  test("falls back to a failed result when the worker returns no structured answer", async () => {
    const { ctx } = makeContext()
    const tool = makeDelegateLocalTool({
      ctx,
      excerpt: fixedExcerpt,
      runSubagent: recordingRunner([], { sessionID: "ses_worker", output: "I could not comply.", structured: undefined }),
    })

    const result = await Effect.runPromise(tool.execute({ goal: "Do it.", targets: ["a"] }, toolContext()))

    expect(result.output).toMatchObject({
      status: "failed",
      files_changed: [],
      summary: "I could not comply.",
      check_tail: "",
    })
  })

  test("binds the session API when no runner is injected", async () => {
    const created: Array<Record<string, unknown>> = []
    const prompts: string[] = []
    const { ctx } = makeContext()
    const withSession = {
      ...(ctx as unknown as Record<string, unknown>),
      session: {
        create: (input: Record<string, unknown>) => {
          created.push(input)
          return Effect.succeed({ id: "ses_core_worker" })
        },
        prompt: (input: { text: string }) => {
          prompts.push(input.text)
          return Effect.void
        },
        wait: () => Effect.void,
        get: () =>
          Effect.succeed({
            metadata: {
              [SubagentMetadata.structured]: {
                status: "done",
                files_changed: ["src/a.ts"],
                summary: "ok",
                check_tail: "green",
              },
            },
          }),
        context: () => Effect.succeed([]),
      },
    } as unknown as Context
    const tool = makeDelegateLocalTool({ ctx: withSession, excerpt: fixedExcerpt })

    const result = await Effect.runPromise(
      tool.execute(
        { goal: "Do it.", targets: ["a"], max_steps: 7, model: "qwen4-local/qwen4-35b-a3b#low" },
        toolContext(),
      ),
    )

    expect(created[0]).toMatchObject({
      parentID: "ses_parent",
      agent: WORKER_AGENT,
      metadata: {
        [SubagentMetadata.maxSteps]: 7,
        [SubagentMetadata.resultSchema]: RESULT_SCHEMA,
      },
      model: { providerID: "qwen4-local", id: "qwen4-35b-a3b", variant: "low" },
    })
    expect(prompts[0]!.startsWith("## Goal\nDo it.\n\n## Code\n")).toBe(true)
    expect(result.output).toMatchObject({
      status: "done",
      files_changed: ["src/a.ts"],
      check_tail: "green",
      sessionID: "ses_core_worker",
    })
  })
})

describe("local provider queue", () => {
  test("two delegate_local calls on a one-slot provider run one after the other", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      const started: string[] = []
      const gates: Array<Deferred.Deferred<void>> = []
      const runner: SubagentRunner = (input) =>
        Effect.gen(function* () {
          const index = gates.length
          started.push(input.description)
          const gate = yield* Deferred.make<void>()
          gates.push(gate)
          yield* Deferred.await(gate)
          return done(index)
        })
      const tool = queueTool(scheduler, runner)
      const first = yield* tool
        .execute({ goal: "First task.", targets: ["a"] }, toolContext("call_first"))
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(Effect.sync(() => gates.length === 1))
      const second = yield* tool
        .execute({ goal: "Second task.", targets: ["a"] }, toolContext("call_second"))
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(scheduler.status().pipe(Effect.map((providers) => (providers[0]?.queue.length ?? 0) === 1)))

      const waiting = yield* scheduler.status()
      expect(waiting[0]).toMatchObject({ providerID: "qwen4-local", slots: 1, active: 1 })
      expect(waiting[0]?.queue[0]).toMatchObject({
        toolCallID: "delegate:call_second",
        agent: WORKER_AGENT,
        sessionID: "ses_parent",
        position: 1,
      })

      yield* Deferred.succeed(gates[0]!, void 0)
      expect((yield* Fiber.join(first)).output?.status).toBe("done")
      yield* waitFor(Effect.sync(() => gates.length === 2))
      yield* Deferred.succeed(gates[1]!, void 0)
      expect((yield* Fiber.join(second)).output?.status).toBe("done")
      expect(started).toEqual(["First task.", "Second task."])
      expect(yield* scheduler.status()).toEqual([])
    })
    await Effect.runPromise(program)
  })

  test("delegate_local shares the queue with a subagent call", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      // What the mesh's `subagent` `execute.before` takes for the same provider.
      expect((yield* holdLocalSlot(scheduler, "call_subagent")).ok).toBe(true)

      const requests: SubagentRequest[] = []
      const tool = queueTool(scheduler, recordingRunner(requests, done()))
      const delegate = yield* tool
        .execute({ goal: "Do it.", targets: ["a"], model: "qwen4-local/qwen4-35b-a3b" }, toolContext())
        .pipe(Effect.forkChild({ startImmediately: true }))

      yield* waitFor(scheduler.status().pipe(Effect.map((providers) => (providers[0]?.queue.length ?? 0) === 1)))
      const waiting = yield* scheduler.status()
      expect(waiting[0]).toMatchObject({ active: 1 })
      expect(waiting[0]?.queue[0]).toMatchObject({ agent: WORKER_AGENT, position: 1 })
      expect(requests).toHaveLength(0)

      yield* scheduler.release("call_subagent")
      expect((yield* Fiber.join(delegate)).output?.status).toBe("done")
      expect(requests).toHaveLength(1)
      expect(yield* scheduler.status()).toEqual([])
    })
    await Effect.runPromise(program)
  })

  test("releases the slot when the worker fails", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      const tool = queueTool(scheduler, () => Effect.fail(new Tool.Error({ message: "worker exploded" })))

      const exit = yield* Effect.exit(tool.execute({ goal: "Do it.", targets: ["a"] }, toolContext()))
      expect(Exit.isFailure(exit)).toBe(true)
      expect(yield* scheduler.held(QUEUE_KEY)).toBe(false)
      expect(yield* scheduler.status()).toEqual([])

      // The released slot is available to the next call.
      const retry = queueTool(scheduler, recordingRunner([], done()))
      expect((yield* retry.execute({ goal: "Do it again.", targets: ["a"] }, toolContext())).output?.status).toBe(
        "done",
      )
    })
    await Effect.runPromise(program)
  })

  test("releases the slot when the call is interrupted", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      const tool = queueTool(scheduler, () => Effect.never)

      const fiber = yield* tool
        .execute({ goal: "Do it.", targets: ["a"] }, toolContext())
        .pipe(Effect.forkChild({ startImmediately: true }))
      yield* waitFor(scheduler.held(QUEUE_KEY))
      yield* Fiber.interrupt(fiber)

      expect(yield* scheduler.held(QUEUE_KEY)).toBe(false)
      expect(yield* scheduler.status()).toEqual([])
    })
    await Effect.runPromise(program)
  })

  test("leaves a non-local provider unqueued", async () => {
    const program = Effect.gen(function* () {
      const scheduler = yield* makeLocalSlotScheduler()
      expect((yield* holdLocalSlot(scheduler, "holder", "worker-local")).ok).toBe(true)

      const requests: SubagentRequest[] = []
      const tool = queueTool(scheduler, recordingRunner(requests, done()))
      const result = yield* tool.execute(
        { goal: "Do it.", targets: ["a"], model: "openai/gpt-5" },
        toolContext(),
      )

      expect(result.output?.status).toBe("done")
      expect(requests).toHaveLength(1)
      expect(yield* scheduler.held(QUEUE_KEY)).toBe(false)
      expect((yield* scheduler.status())[0]).toMatchObject({ providerID: "qwen4-local", active: 1 })
      yield* scheduler.release("holder")
    })
    await Effect.runPromise(program)
  })
})

describe("agent boundary", () => {
  test("only build and orchestrator can see delegate_local", () => {
    for (const id of ["build", "orchestrator"]) {
      expect(lastEffect(spec(id).permissions, DELEGATE_LOCAL_TOOL)).toBe("allow")
      expect(lastEffect(spec(id).permissions, "subagent", WORKER_AGENT)).toBe("allow")
    }
    for (const id of [
      "worker-local",
      "plan",
      "coder",
      "explore",
      "scout",
      "researcher",
      "reviewer",
      "verifier",
      "compaction",
      "title",
      "summary",
    ]) {
      expect(lastEffect(spec(id).permissions, DELEGATE_LOCAL_TOOL)).toBe("deny")
    }
  })

  test("lean worker policy leaves no room for delegation", () => {
    expect(LEAN_POLICY).not.toContain("delegate_local")
    expect(LEAN_POLICY).not.toContain("worker-local")
  })
})

const loaded = (values: Record<string, unknown>): Loaded =>
  ({
    config: values,
    sources: [],
    unknownKeys: [],
    errors: [],
  }) as unknown as Loaded

type HookEvent = { agent: string; system: Record<string, unknown>[]; tools: Record<string, unknown> }
type Hook = (event: HookEvent) => Effect.Effect<void>

const orchestrationHook = async (values: Record<string, unknown>) => {
  let hook: Hook | undefined
  const ctx = {
    session: {
      hook: (_name: string, callback: Hook) =>
        Effect.sync(() => {
          hook = callback
          return { dispose: Effect.void }
        }),
    },
  } as unknown as Context
  await Effect.runPromise(
    Effect.scoped(registerOrchestration(ctx, { config: { get: () => Effect.succeed(loaded(values)) } })),
  )
  return hook!
}

describe("orchestrator guidance", () => {
  test("non-lean agents get the worker-local guidance", async () => {
    const hook = await orchestrationHook({})
    const event: HookEvent = { agent: "build", system: [], tools: {} }
    await Effect.runPromise(hook(event))
    const text = event.system.map((part) => part.text as string).join("\n")

    expect(text).toContain("### Local workers (worker-local)")
    expect(text).toContain("`delegate_local`")
    expect(text).toContain('subagent(agent="worker-local"')
    expect(text).toContain("Always verify the worker's diff")
  })

  test("lean agents get only LEAN_POLICY", async () => {
    const hook = await orchestrationHook({})
    const event: HookEvent = { agent: "worker-local", system: [], tools: {} }
    await Effect.runPromise(hook(event))

    expect(event.system).toHaveLength(1)
    expect(event.system[0]!.text).toBe(LEAN_POLICY)
    expect(JSON.stringify(event.system)).not.toContain("Local workers")
  })

  test("the guidance block stays under 700 characters and is byte-stable", () => {
    const blockOf = (value: string) =>
      value.slice(value.indexOf("### Local workers (worker-local)"), value.indexOf("### Mesh discipline")).trimEnd()
    const block = blockOf(orchestrationText(5))
    expect(block.length).toBeLessThanOrEqual(700)
    // No dynamic values: the cap is in the delegation-gate block, not here.
    expect(block).toBe(blockOf(orchestrationText(20)))
  })
})
