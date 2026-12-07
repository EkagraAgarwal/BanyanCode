import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Effect, Schema } from "effect"
import { descendantsOf, flattenTree, rootOf } from "./status.js"
import type { LocalSlotScheduler } from "./local-slots.js"
import type { MeshService, ReviewSpec } from "./service.js"
import type { SessionPort } from "./session-port.js"
import { idempotencyKeyFor } from "./payload.js"
import { MESSAGE_KINDS, type PlanDefinition, type PlanStepStatus, type SubagentMessage } from "./types.js"

/**
 * LLM-facing mesh tools. IDs, parameters and descriptions are copied from v1
 * (`packages/core/src/tool/mesh-*.ts`, `subagent-message.ts`) so agents see the
 * same surface after the re-platform.
 */

const permission = (
  ctx: Context,
  input: {
    readonly action: string
    readonly resources: readonly string[]
    readonly metadata: Record<string, unknown>
    readonly context: Tool.Context
  },
) =>
  ctx.permission.assert({
    action: input.action,
    resources: [...input.resources],
    save: ["*"],
    metadata: input.metadata,
    sessionID: input.context.sessionID,
    agent: input.context.agent,
    source: { type: "tool", messageID: input.context.messageID, id: input.context.id },
  })

const fail = (message: string) => new Tool.Error({ message })

// ── subagent_message ────────────────────────────────────────────────────────

export const SubagentMessageInput = Schema.Struct({
  to: Schema.optional(Schema.String).annotate({
    description: "Target agent; omit for the root mailbox.",
  }),
  kind: Schema.Literals(["request", "inform", "answer", "poll", "steer", "checkpoint", "plan", "kill"]).annotate({
    description: "request, inform, answer, poll, steer, checkpoint, plan or kill.",
  }),
  payload: Schema.Json.annotate({
    description: "Kind-specific body; see the tool description.",
  }),
  idempotencyKey: Schema.optional(Schema.String).annotate({
    description: "Stable retry key; derived when omitted.",
  }),
  createdAt: Schema.optional(Schema.Number).annotate({
    description: "Epoch ms; echo it on a retry.",
  }),
})

export const SubagentMessageOutput = Schema.Struct({
  delivered: Schema.Boolean,
  pending: Schema.Number,
  idempotencyKey: Schema.String,
  createdAt: Schema.Number,
})

const planFromPayload = (payload: unknown): PlanDefinition | undefined => {
  if (typeof payload !== "object" || payload === null) return undefined
  const value = payload as Record<string, unknown>
  if (typeof value.title !== "string" || !Array.isArray(value.steps) || typeof value.exitCriteria !== "string") {
    return undefined
  }
  const steps = value.steps.flatMap((step) => {
    if (typeof step !== "object" || step === null) return []
    const item = step as Record<string, unknown>
    if (typeof item.content !== "string") return []
    const status = item.status
    if (status !== "pending" && status !== "in_progress" && status !== "completed" && status !== "cancelled") return []
    return [{ content: item.content, status: status as PlanStepStatus }]
  })
  return { title: value.title, steps, exitCriteria: value.exitCriteria }
}

const targetSession = (mesh: MeshService, root: string, agent: string) =>
  mesh.snapshotMap().pipe(
    Effect.map((map) => descendantsOf(map, root).filter((session) => session.agent === agent)),
  )

const makeSubagentMessageTool = (deps: {
  readonly ctx: Context
  readonly mesh: MeshService
  readonly sessions: SessionPort
}): Tool.Info<typeof SubagentMessageInput, typeof SubagentMessageOutput> => ({
  name: "subagent_message",
  description:
    "Send a message to a peer subagent or the orchestrator. Use when: you must hand over a plan, steer or kill a child, ask a peer for work, return an answer, report a checkpoint, or leave a note another agent will read; use mesh_status or mesh_subscribe to observe instead.\nKinds: request {action, ...args}; inform {...}; answer {result}; poll {}; steer {instruction, priority?}; checkpoint {summary, todos, blockers?}; plan {title, steps, exitCriteria}; kill {reason}.\nReturns: { delivered, pending, idempotencyKey, createdAt }. Retries deduplicate by idempotencyKey (derived from session, kind, to and payload when omitted); echo idempotencyKey and createdAt from the first response.",
  input: SubagentMessageInput,
  output: SubagentMessageOutput,
  options: { permission: "subagent_message" },
  execute: (input, context) =>
    Effect.gen(function* () {
      yield* permission(deps.ctx, {
        action: "subagent_message",
        resources: [input.kind],
        metadata: input,
        context,
      })

      const idempotencyKey =
        input.idempotencyKey ??
        idempotencyKeyFor({
          sessionID: context.sessionID,
          kind: input.kind,
          to: input.to,
          payload: input.payload,
        })
      const createdAt = input.createdAt ?? Date.now()
      const result = yield* deps.mesh.publish({
        id: idempotencyKey,
        sessionID: context.sessionID,
        ...(input.to === undefined ? {} : { toAgent: input.to }),
        kind: input.kind,
        payload: input.payload,
        createdAt,
        idempotent: true,
      })
      const root = yield* deps.mesh.resolveRoot(context.sessionID)

      // Kinds that represent work rather than mailbox traffic are executed
      // here and marked delivered; the mailbox keeps only peer notes.
      if (input.kind === "plan") {
        const plan = planFromPayload(input.payload)
        if (plan !== undefined) {
          const target = input.to === undefined ? [] : yield* targetSession(deps.mesh, root, input.to)
          const planID =
            typeof (input.payload as { planID?: unknown })?.planID === "string"
              ? ((input.payload as { planID: string }).planID)
              : result.id
          const now = Date.now()
          yield* deps.mesh.plans.put({
            id: planID,
            parentSessionID: root,
            agent: input.to ?? context.agent,
            sessionID: target[0]?.sessionID ?? context.sessionID,
            title: plan.title,
            steps: plan.steps,
            exitCriteria: plan.exitCriteria,
            status: "active",
            createdAt: now,
            updatedAt: now,
          })
        }
        yield* deps.mesh.messages.markDelivered(result.id, Date.now())
      }

      if (input.kind === "steer" && input.to !== undefined) {
        const payload = input.payload as { instruction?: unknown; priority?: unknown } | null
        if (typeof payload?.instruction !== "string") {
          return yield* Effect.fail(fail("steer payload requires instruction"))
        }
        const targets = (yield* targetSession(deps.mesh, root, input.to)).filter(
          (target) => target.sessionID !== context.sessionID,
        )
        yield* Effect.forEach(
          targets,
          (target) =>
            deps.sessions
              .prompt({
                sessionID: target.sessionID,
                text: `[mesh steer]\n${payload.instruction as string}`,
                delivery: "steer",
              })
              .pipe(Effect.catchCause(() => Effect.void)),
          { discard: true },
        )
      }

      if (input.kind === "kill" && input.to !== undefined) {
        const targets = (yield* targetSession(deps.mesh, root, input.to)).filter(
          (target) => target.sessionID !== context.sessionID,
        )
        yield* Effect.forEach(
          targets,
          (target) => deps.sessions.interrupt(target.sessionID).pipe(Effect.catchCause(() => Effect.void)),
          { discard: true },
        )
      }

      // Steer/kill are executed above (directly or as an unaddressed mailbox
      // note); either way they are not peer traffic and must not stay pending.
      if (input.kind === "steer" || input.kind === "kill") {
        yield* deps.mesh.messages.markDelivered(result.id, Date.now())
      }

      const pending = yield* deps.mesh.messages.countPending(root)
      const output = { delivered: true, pending, idempotencyKey: result.id, createdAt: result.createdAt }
      return {
        output,
        content: `delivered=${output.delivered}, pending=${output.pending}, idempotencyKey=${output.idempotencyKey}`,
      }
    }).pipe(
      Effect.mapError((error) => (error instanceof Tool.Error ? error : fail("subagent_message failed"))),
    ),
})

// ── mesh_control ────────────────────────────────────────────────────────────

export const MeshControlInput = Schema.Struct({
  action: Schema.Literals(["checkin", "steer", "kill", "plan_for", "review"]).annotate({
    description: "checkin, steer, kill, plan_for or review.",
  }),
  targetAgent: Schema.optional(Schema.String).annotate({
    description: "Agent to address (steer, kill, plan_for, review).",
  }),
  /** Steers or kills exactly this session; wins over `targetAgent` when both are present. */
  targetSessionID: Schema.optional(Schema.String).annotate({
    description: "Exact child session; wins over targetAgent.",
  }),
  instruction: Schema.optional(Schema.String).annotate({
    description: "Instruction for the target's plan (steer).",
  }),
  priority: Schema.optional(Schema.Literals(["low", "normal", "high"])).annotate({
    description: "Steering priority. Default normal.",
  }),
  reason: Schema.optional(Schema.String).annotate({
    description: "Kill reason, or why review is requested.",
  }),
  plan: Schema.optional(
    Schema.Struct({
      title: Schema.String.annotate({ description: "Short plan title." }),
      steps: Schema.Array(
        Schema.Struct({
          content: Schema.String.annotate({ description: "One step." }),
          status: Schema.Literals(["pending", "in_progress", "completed", "cancelled"]).annotate({
            description: "pending, in_progress, completed or cancelled.",
          }),
        }),
      ).annotate({ description: "Ordered steps." }),
      exitCriteria: Schema.String.annotate({
        description: "Condition proving the plan is done.",
      }),
    }),
  ).annotate({ description: "Initial plan (plan_for)." }),
  reviewSpec: Schema.optional(
    Schema.Struct({
      targetAgent: Schema.Literals(["reviewer"]).annotate({ description: "Only 'reviewer'." }),
      diff: Schema.optional(Schema.String).annotate({ description: "Diff to review; defaults to working tree." }),
      description: Schema.optional(Schema.String).annotate({ description: "What to review and why." }),
      paths: Schema.optional(Schema.Array(Schema.String)).annotate({ description: "Limit the review to these paths." }),
      priority: Schema.optional(Schema.Literals(["low", "normal", "high"])).annotate({
        description: "Review priority. Default normal.",
      }),
      reason: Schema.optional(Schema.String).annotate({ description: "Why review is requested." }),
    }),
  ).annotate({ description: "Review request." }),
})

export const MeshControlOutput = Schema.Struct({
  result: Schema.Unknown,
})

const makeMeshControlTool = (deps: {
  readonly ctx: Context
  readonly mesh: MeshService
}): Tool.Info<typeof MeshControlInput, typeof MeshControlOutput> => ({
  name: "mesh_control",
  description:
    "Control subagents in the orchestrator's mesh. Use when: you need subagent status (checkin), must redirect (steer) or stop (kill) a child, hand it its initial plan (plan_for), or dispatch the reviewer (review). steer and kill take targetAgent, targetSessionID (exactly that child; wins over targetAgent), or both.\nReturns: { result } — checkin: the mesh snapshot; steer, kill and plan_for: a confirmation string; review: the review record ({ reviewID, ... }) as JSON.",
  input: MeshControlInput,
  output: MeshControlOutput,
  options: { permission: "mesh_control" },
  execute: (input, context) =>
    Effect.gen(function* () {
      yield* permission(deps.ctx, { action: "mesh_control", resources: ["*"], metadata: input, context })

      switch (input.action) {
        case "checkin": {
          return { output: { result: yield* deps.mesh.checkin(context.sessionID) }, content: "mesh checkin" }
        }
        case "steer": {
          if (input.targetAgent === undefined && input.targetSessionID === undefined)
            return yield* Effect.fail(fail("targetAgent or targetSessionID is required for steer"))
          if (input.instruction === undefined) return yield* Effect.fail(fail("instruction is required for steer"))
          const target = input.targetSessionID ?? input.targetAgent
          const steered = yield* deps.mesh.steer({
            parentSessionID: context.sessionID,
            ...(input.targetAgent === undefined ? {} : { targetAgent: input.targetAgent }),
            ...(input.targetSessionID === undefined ? {} : { targetSessionID: input.targetSessionID }),
            instruction: input.instruction,
            ...(input.priority === undefined ? {} : { priority: input.priority }),
          })
          // A session-ID steer is precise: no descendant, or a killed child, means
          // the instruction was refused rather than broadcast to a sibling.
          if (input.targetSessionID !== undefined && steered.delivered === 0)
            return yield* Effect.fail(fail(`session ${input.targetSessionID} is not a steerable descendant`))
          return { output: { result: `steered ${target}` }, content: `steered ${target}` }
        }
        case "kill": {
          if (input.targetAgent === undefined && input.targetSessionID === undefined)
            return yield* Effect.fail(fail("targetAgent or targetSessionID is required for kill"))
          if (input.reason === undefined) return yield* Effect.fail(fail("reason is required for kill"))
          const target = input.targetSessionID ?? input.targetAgent
          yield* deps.mesh.kill({
            parentSessionID: context.sessionID,
            ...(input.targetAgent === undefined ? {} : { targetAgent: input.targetAgent }),
            ...(input.targetSessionID === undefined ? {} : { targetSessionID: input.targetSessionID }),
            reason: input.reason,
          })
          return { output: { result: `killed ${target}` }, content: `killed ${target}` }
        }
        case "plan_for": {
          if (input.targetAgent === undefined) return yield* Effect.fail(fail("targetAgent is required for plan_for"))
          if (input.plan === undefined) return yield* Effect.fail(fail("plan is required for plan_for"))
          yield* deps.mesh.planFor({
            parentSessionID: context.sessionID,
            targetAgent: input.targetAgent,
            plan: {
              title: input.plan.title,
              steps: input.plan.steps.map((step) => ({ content: step.content, status: step.status })),
              exitCriteria: input.plan.exitCriteria,
            },
          })
          return {
            output: { result: `planned for ${input.targetAgent}` },
            content: `planned for ${input.targetAgent}`,
          }
        }
        case "review": {
          if (input.reviewSpec === undefined) return yield* Effect.fail(fail("reviewSpec is required for review"))
          // The reviewer runs in a normal v2 subagent session, so it passes
          // through the same `subagent` permission action every child spawn does.
          yield* permission(deps.ctx, {
            action: "subagent",
            resources: [input.reviewSpec.targetAgent],
            metadata: input.reviewSpec,
            context,
          })
          const review = yield* deps.mesh
            .queueReview({
              parentSessionID: context.sessionID,
              reviewSpec: input.reviewSpec as ReviewSpec,
            })
            .pipe(
              Effect.mapError((error) =>
                error instanceof Tool.Error ? error : fail(error instanceof Error ? error.message : String(error)),
              ),
            )
          const request = yield* deps.mesh.reviews.getByID(review.reviewID)
          if (request !== undefined) yield* Effect.forkDetach(deps.mesh.dispatchReview(request))
          return { output: { result: review }, content: JSON.stringify(review) }
        }
      }
    }).pipe(Effect.mapError((error) => (error instanceof Tool.Error ? error : fail("mesh_control failed")))),
})

// ── mesh_subscribe ──────────────────────────────────────────────────────────

const SubagentMessageSchema = Schema.Struct({
  id: Schema.String,
  parentSessionID: Schema.String,
  fromSession: Schema.String,
  fromAgent: Schema.String,
  toSession: Schema.optional(Schema.String),
  toAgent: Schema.optional(Schema.String),
  kind: Schema.Literals(MESSAGE_KINDS),
  planID: Schema.optional(Schema.String),
  reviewID: Schema.optional(Schema.String),
  payload: Schema.Unknown,
  deliveredAt: Schema.optional(Schema.Number),
  createdAt: Schema.Number,
})

export const MeshSubscribeInput = Schema.Struct({
  parentSessionID: Schema.String.annotate({ description: "Parent session to watch." }),
  agentName: Schema.optional(Schema.String).annotate({ description: "Filter to this agent's traffic." }),
  maxMessages: Schema.optional(Schema.Number).annotate({ description: "Batch size. Default 10." }),
  timeoutMs: Schema.optional(Schema.Number).annotate({ description: "Wait limit in ms. Default 30000." }),
})

export const MeshSubscribeOutput = Schema.Struct({
  messages: Schema.Array(SubagentMessageSchema),
  streamActive: Schema.Boolean,
  timedOut: Schema.optional(Schema.Boolean),
})

const DEFAULT_TIMEOUT_MS = 30_000

const makeMeshSubscribeTool = (deps: {
  readonly ctx: Context
  readonly mesh: MeshService
  readonly sessions: SessionPort
}): Tool.Info<typeof MeshSubscribeInput, typeof MeshSubscribeOutput> => ({
  name: "mesh_subscribe",
  description:
    "Subscribe to peer subagent activity for this parent session. Use when: waiting for a subagent's result, answer or checkpoint instead of polling mesh_control. Returns the first N pending messages as an initial batch after at most timeoutMs; streamActive=false with timedOut=true means nothing arrived, and the remaining messages stay pending for the next call. Fails fast if the parent session does not exist.",
  input: MeshSubscribeInput,
  output: MeshSubscribeOutput,
  options: { permission: "mesh_subscribe" },
  execute: (input, context) =>
    Effect.gen(function* () {
      yield* permission(deps.ctx, {
        action: "mesh_subscribe",
        resources: [input.parentSessionID],
        metadata: input,
        context,
      })
      const parent = yield* deps.sessions.get(input.parentSessionID)
      if (parent === undefined) {
        return yield* Effect.fail(fail(`mesh_subscribe: parent session ${input.parentSessionID} not found`))
      }
      const root = yield* deps.mesh.resolveRoot(input.parentSessionID)
      const maxMessages = Math.max(1, Math.trunc(input.maxMessages ?? 10))
      const timeoutMs = Math.max(0, input.timeoutMs ?? DEFAULT_TIMEOUT_MS)
      const started = Date.now()
      const filter = (message: SubagentMessage) => {
        if (message.fromSession === context.sessionID) return false
        if (input.agentName === undefined) return true
        return message.fromAgent === input.agentName || message.toAgent === input.agentName
      }
      const take = Effect.gen(function* () {
        while (true) {
          const pending = (yield* deps.mesh.messages.listPending(root)).filter(filter)
          if (pending.length > 0) return { messages: pending.slice(0, maxMessages), timedOut: false }
          if (Date.now() - started >= timeoutMs) return { messages: [] as readonly SubagentMessage[], timedOut: true }
          yield* Effect.sleep(100)
        }
      })
      const result = yield* take
      yield* Effect.forEach(
        result.messages,
        (message) => deps.mesh.messages.markDelivered(message.id, Date.now()),
        { discard: true },
      )
      return {
        output: { messages: [...result.messages], streamActive: !result.timedOut, timedOut: result.timedOut },
        content: `messages=${result.messages.length} streamActive=${!result.timedOut}`,
      }
    }).pipe(
      Effect.mapError((error) =>
        error instanceof Tool.Error ? error : fail("mesh_subscribe failed"),
      ),
    ),
})

// ── mesh_status ─────────────────────────────────────────────────────────────

export const MeshStatusInput = Schema.Record(Schema.String, Schema.Unknown).annotate({
  description:
    "Report the subagent mesh state for the current orchestration tree: " +
    "peer agents and their statuses, plus recent peer activity. Read-only " +
    "diagnostic; returns an empty shape when no mesh coordinator is active.",
})

export const MeshStatusOutput = Schema.Struct({
  agents: Schema.Array(
    Schema.Struct({
      agent: Schema.String,
      status: Schema.String,
    }),
  ),
  /** Subagents waiting for a local provider slot, oldest first. */
  queued: Schema.Array(
    Schema.Struct({
      agent: Schema.String,
      provider: Schema.String,
      position: Schema.Number,
      waiting_s: Schema.Number,
    }),
  ),
  recentActivity: Schema.Array(
    Schema.Struct({
      at: Schema.Number,
      from: Schema.String,
    }),
  ),
})

const EMPTY_STATUS = { agents: [], queued: [], recentActivity: [] }

const makeMeshStatusTool = (deps: {
  readonly ctx: Context
  readonly mesh: MeshService
  readonly localSlots: LocalSlotScheduler
}): Tool.Info<typeof MeshStatusInput, typeof MeshStatusOutput> => ({
  name: "mesh_status",
  description:
    "Use when:\n" +
    "  you need a snapshot of the subagent mesh: which peer agents are " +
    "  active/idle/disconnected for the current orchestration tree, which " +
    "  children are queued for a local model provider, and what recent peer " +
    "  activity looks like.\n" +
    "Examples\n" +
    '  - "What\'s the state of the mesh?"\n' +
    '  - "Are any subagents still running?"\n' +
    '  - "Is a local worker queued?"\n' +
    "Returns\n" +
    "  { agents: [{ agent, status }], queued: [{ agent, provider, position, waiting_s }], recentActivity: [{ at, from }] }\n" +
    "Avoid when\n" +
    "  you need to control subagents — use mesh_control.\n" +
    "Note\n" +
    "  Read-only diagnostic. Never fails: returns an empty shape when no " +
    "  coordinator is active or the status read hiccups.",
  input: MeshStatusInput,
  output: MeshStatusOutput,
  options: { permission: "mesh_status" },
  execute: (_input, context) =>
    Effect.gen(function* () {
      yield* permission(deps.ctx, { action: "mesh_status", resources: ["*"], metadata: {}, context })
      const status = yield* deps.mesh.status({ sessionID: context.sessionID })
      const roots = status.roots.flatMap((node) => flattenTree(node))
      const peers = roots.filter((node) => node.sessionID !== context.sessionID)
      const root = yield* deps.mesh.resolveRoot(context.sessionID)
      const recent = yield* deps.mesh.messages.listByParent(root)
      const cutoff = Date.now() - 5 * 60 * 1000
      const map = yield* deps.mesh.snapshotMap()
      const queued = (yield* deps.localSlots.status())
        .flatMap((provider) =>
          provider.queue.map((waiter) => ({
            ...waiter,
            provider: provider.providerID,
          })),
        )
        .filter((waiter) => (rootOf(map, waiter.sessionID) ?? waiter.sessionID) === root)
        .sort((left, right) => left.queuedAt - right.queuedAt)
        .map((waiter) => ({
          agent: waiter.agent,
          provider: waiter.provider,
          position: waiter.position,
          waiting_s: Math.round(waiter.waitingMs / 1000),
        }))
      return {
        output: {
          agents: peers.map((node) => ({
            agent: node.agent ?? "subagent",
            status:
              node.state === "running" || node.state === "retry"
                ? "active"
                : node.state === "failed" || node.state === "interrupted"
                  ? "failed"
                  : "idle",
          })),
          queued,
          recentActivity: recent
            .filter((message) => message.createdAt >= cutoff)
            .map((message) => ({ at: message.createdAt, from: message.fromAgent })),
        },
        content: queued.length === 0 ? `agents=${peers.length}` : `agents=${peers.length}, queued=${queued.length}`,
      }
    }).pipe(
      // Diagnostic tool: never fail (v1 behaviour), including a permission
      // denial — the model gets an empty shape instead of a hard error.
      Effect.catchCause(() => Effect.succeed({ output: EMPTY_STATUS, content: "agents=0" })),
    ),
})

export const buildMeshTools = (deps: {
  readonly ctx: Context
  readonly mesh: MeshService
  readonly sessions: SessionPort
  readonly localSlots: LocalSlotScheduler
}): readonly Tool.Info[] => [
  makeSubagentMessageTool(deps),
  makeMeshControlTool(deps),
  makeMeshSubscribeTool(deps),
  makeMeshStatusTool(deps),
]

export const MESH_TOOL_NAMES = ["subagent_message", "mesh_control", "mesh_subscribe", "mesh_status"] as const
