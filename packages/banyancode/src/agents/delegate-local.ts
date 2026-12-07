import type { Context } from "@opencode/plugin/effect/plugin"
import type { Agent } from "@opencode/schema/agent"
import { SubagentMetadata } from "@opencode/schema/session-metadata"
import type { SessionMessage } from "@opencode/schema/session-message"
import { Tool } from "@opencode/schema/tool"
import { Duration, Effect, Option, Schema, type Scope } from "effect"
import type { Loaded } from "../config/index.js"
import type { CodegraphPort } from "../intel/codegraph-port.js"
import type { ExcerptInput, ExcerptOutput } from "../intel/types.js"
import { make } from "../intel/service.js"
import { readLocalProviders, type LocalProviderLimit } from "../mesh/limits.js"
import {
  localProviderFor,
  parseModelRef,
  resolveSubagentModel,
  type LocalSlotScheduler,
  type ModelRef,
} from "../mesh/local-slots.js"

/**
 * `delegate_local`: the orchestrator's handoff to `worker-local`, the lean
 * subagent for slow local models (Phase 2.5).
 *
 * The orchestrator does the graph work and this tool does the packing: the
 * `repo op=excerpt` service runs in-process, the excerpts go into a fixed
 * packet, and the packet becomes the prompt of a foreground child session
 * with `agent: "worker-local"`, `max_steps` and a structured result schema.
 * The worker therefore starts from exact code instead of searching.
 *
 * The child is a normal v2 subagent session, created the same way the mesh
 * spawns reviewers (`ctx.session.create(parentID)`, prompt, wait). The runner
 * already honors `opencode.subagent.max_steps` and
 * `opencode.subagent.result_schema` for any session with a `parentID`, and
 * writes the validated `opencode.subagent.structured` answer back onto that
 * session, so the result needs no text parsing.
 */

export const DELEGATE_LOCAL_TOOL = "delegate_local"
export const WORKER_AGENT = "worker-local"
export const DEFAULT_BUDGET_TOKENS = 1500
export const DEFAULT_MAX_STEPS = 12

const SUMMARY_LIMIT = 400
const CHECK_TAIL_LIMIT = 800
const DESCRIPTION_LIMIT = 60
const MAX_STEPS = Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 500 }))

/** The worker's answer; also the JSON Schema handed to the structured-result step. */
export const WorkerResult = Schema.Struct({
  status: Schema.Literals(["done", "partial", "failed"]),
  files_changed: Schema.Array(Schema.String),
  summary: Schema.String,
  check_tail: Schema.String,
})
export type WorkerResult = typeof WorkerResult.Type

/** The `result` schema stored on the child session for its structured-result step. */
export const RESULT_SCHEMA: Agent.ResultSchema = {
  type: "object",
  properties: {
    status: { type: "string", enum: ["done", "partial", "failed"] },
    files_changed: { type: "array", items: { type: "string" } },
    summary: { type: "string", maxLength: SUMMARY_LIMIT },
    check_tail: { type: "string", maxLength: CHECK_TAIL_LIMIT },
  },
  required: ["status", "files_changed", "summary", "check_tail"],
  additionalProperties: false,
}

export const Input = Schema.Struct({
  goal: Schema.String.annotate({ description: "What the worker must achieve, in one or two sentences." }),
  targets: Schema.Array(Schema.String).annotate({
    description:
      "Excerpt targets, same syntax as repo op=excerpt: symbol, qualified name, path, or path:start-end.",
  }),
  check: Schema.optional(Schema.String).annotate({
    description: "Shell command the worker should run when done. Omit for none.",
  }),
  budget_tokens: Schema.optional(Schema.Number).annotate({
    description: `Excerpt budget in tokens (chars/4). Defaults to ${DEFAULT_BUDGET_TOKENS}.`,
  }),
  max_steps: Schema.optional(MAX_STEPS).annotate({
    description: `Worker step cap, including its final answer. Defaults to ${DEFAULT_MAX_STEPS}.`,
  }),
  model: Schema.optional(Schema.String).annotate({
    description:
      'Optional provider/model#variant for this worker run. Defaults to worker-local\'s configured model.',
  }),
})
export type Input = typeof Input.Type

export const Output = Schema.Struct({
  status: Schema.Literals(["done", "partial", "failed"]),
  files_changed: Schema.Array(Schema.String),
  summary: Schema.String,
  check_tail: Schema.String,
  /** chars/4 estimate of the packet prompt the worker read. */
  packet_tokens: Schema.Number,
  sessionID: Schema.optional(Schema.String),
})
export type Output = typeof Output.Type

export interface PacketInput {
  readonly goal: string
  readonly code: string
  readonly check?: string
}

/** The fixed packet: goal, exact code, optional check, and the shape to return. */
export const buildPacket = (input: PacketInput): string =>
  [
    "## Goal",
    input.goal.trim(),
    "",
    "## Code",
    input.code.trim(),
    "",
    "## Check",
    input.check?.trim() || "none",
    "",
    "## Return",
    "status, files changed, summary, check tail",
  ].join("\n")

/** Same chars/4 convention the excerpt budget uses. */
export const estimateTokens = (text: string): number => Math.ceil(text.length / 4)

const truncate = (text: string, limit: number): string =>
  text.length <= limit ? text : `${text.slice(0, limit - 1)}\u2026`

const descriptionOf = (goal: string): string => {
  const firstLine = goal.trim().split(/\r?\n/, 1)[0] ?? goal
  return truncate(firstLine, DESCRIPTION_LIMIT)
}

export type ExcerptRunner = (input: ExcerptInput) => Effect.Effect<{ readonly content: string; readonly output: ExcerptOutput }>

export interface SubagentRequest {
  readonly prompt: string
  readonly maxSteps: number
  readonly result: Agent.ResultSchema
  readonly description: string
  readonly model?: string
}

export interface SubagentResponse {
  readonly sessionID: string
  readonly output: string
  readonly structured?: unknown
}

/** The seam tests fake: one foreground child-session run. */
export type SubagentRunner = (
  input: SubagentRequest,
  parentSessionID: string,
) => Effect.Effect<SubagentResponse, Tool.Error>

const textOf = (messages: readonly SessionMessage.Info[]): string => {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index]
    if (message?.type !== "assistant") continue
    const text = message.content
      .flatMap((part) => (part.type === "text" ? [part.text] : []))
      .join("\n")
      .trim()
    if (text.length > 0) return text
  }
  return ""
}

/**
 * The production runner: create a child session, prompt it, and wait for it
 * to go idle. `background` does not exist here by design: delegation is
 * foreground so the orchestrator can check the diff before continuing.
 */
export const sessionSubagent = (ctx: Context): SubagentRunner => (input, parentSessionID) =>
  Effect.gen(function* () {
    const model = input.model === undefined ? undefined : parseModelRef(input.model)
    if (input.model !== undefined && model === undefined)
      return yield* new Tool.Error({
        message: `Invalid model "${input.model}". Use "providerID/modelID" or "providerID/modelID#variant".`,
      })
    const child = yield* ctx.session.create({
      parentID: parentSessionID as never,
      title: input.description,
      agent: WORKER_AGENT as never,
      ...(model === undefined
        ? {}
        : {
            model: {
              providerID: model.providerID as never,
              id: model.id as never,
              ...(model.variant === undefined ? {} : { variant: model.variant as never }),
            },
          }),
      metadata: {
        [SubagentMetadata.maxSteps]: input.maxSteps,
        [SubagentMetadata.resultSchema]: input.result,
      },
    })
    yield* ctx.session.prompt({ sessionID: child.id, text: input.prompt })
    yield* ctx.session.wait({ sessionID: child.id })
    const state = yield* ctx.session.get({ sessionID: child.id })
    const structured = state.metadata?.[SubagentMetadata.structured]
    const output = structured === undefined ? textOf(yield* ctx.session.context({ sessionID: child.id })) : ""
    return { sessionID: child.id, output, ...(structured === undefined ? {} : { structured }) }
  }).pipe(
    Effect.mapError(
      (error) =>
        new Tool.Error({
          message: `Failed to run ${WORKER_AGENT}: ${error instanceof Error ? error.message : String(error)}`,
          error,
        }),
    ),
  )

const decodeWorkerResult = Schema.decodeUnknownOption(WorkerResult)

/**
 * The model the worker will run, with the same precedence the mesh uses for
 * `subagent` (`resolveSubagentModel`): the call's model, else worker-local's
 * configured model, else the parent session's model.
 */
const resolveWorkerModel = (
  ctx: Context,
  callModel: string | undefined,
  parentSessionID: string,
): Effect.Effect<ModelRef | undefined> =>
  Effect.gen(function* () {
    const called = callModel === undefined ? undefined : parseModelRef(callModel)
    if (called !== undefined) return called
    const agent = yield* ctx.agent.get({ agentID: WORKER_AGENT as never }).pipe(Effect.option)
    const parent = yield* ctx.session.get({ sessionID: parentSessionID as never }).pipe(Effect.option)
    const agentModel = Option.isNone(agent) ? undefined : agent.value.data.model
    const parentModel = Option.isNone(parent) ? undefined : parent.value.model
    return resolveSubagentModel({
      ...(callModel === undefined ? {} : { callModel }),
      ...(agentModel === undefined ? {} : { agentModel }),
      ...(parentModel === undefined ? {} : { parentModel }),
    })
  })

export interface ToolDeps {
  readonly ctx: Context
  readonly excerpt: ExcerptRunner
  /** Replaces the child-session run in tests. */
  readonly runSubagent?: SubagentRunner
  /** The process-wide local provider queue shared with the mesh `subagent` path. */
  readonly localSlots?: LocalSlotScheduler
  /** Reads `banyancode_local_providers` fresh per call; only used when queueing. */
  readonly localProviders?: () => Effect.Effect<ReadonlyMap<string, LocalProviderLimit>>
}

export const makeDelegateLocalTool = (deps: ToolDeps): Tool.Info<typeof Input, typeof Output> => {
  const runSubagent = deps.runSubagent ?? sessionSubagent(deps.ctx)
  return {
    name: DELEGATE_LOCAL_TOOL,
    description:
      "Hand one small, mechanical, checkable piece of work to the lean local worker. Use when: the task is a narrow edit with known files and a check command, and a slow local model can do it from exact excerpts. Packs excerpts from `targets` (same syntax as repo op=excerpt) into a fixed packet, runs worker-local in the foreground with max_steps and a structured result schema. Foreground only; the orchestrator must verify the worker's diff.\nReturns: { status: done|partial|failed, files_changed, summary, check_tail, packet_tokens, sessionID? }.",
    input: Input,
    output: Output,
    options: { permission: DELEGATE_LOCAL_TOOL },
    execute: (input, context) =>
      Effect.gen(function* () {
        yield* deps.ctx.permission.assert({
          action: DELEGATE_LOCAL_TOOL,
          resources: [WORKER_AGENT],
          save: [WORKER_AGENT],
          metadata: { goal: input.goal, targets: input.targets },
          sessionID: context.sessionID,
          agent: context.agent,
          source: { type: "tool", messageID: context.messageID, id: context.id },
        })
        if (input.targets.length === 0)
          return yield* new Tool.Error({ message: `${DELEGATE_LOCAL_TOOL} needs at least one target` })

        const excerpt = yield* deps.excerpt({
          targets: input.targets,
          budget_tokens: input.budget_tokens ?? DEFAULT_BUDGET_TOKENS,
        })
        const packet = buildPacket({
          goal: input.goal,
          code: excerpt.content,
          ...(input.check === undefined ? {} : { check: input.check }),
        })
        // The child is created by `ctx.session.create`, outside the mesh's
        // `subagent` gate, so this tool takes the shared local slot itself.
        const queue = deps.localSlots
        const queueKey = `delegate:${context.id}`
        const model =
          queue === undefined ? undefined : yield* resolveWorkerModel(deps.ctx, input.model, context.sessionID)
        const providers =
          queue === undefined || deps.localProviders === undefined
            ? new Map<string, LocalProviderLimit>()
            : yield* deps.localProviders()
        const local = localProviderFor(model, providers)
        if (queue !== undefined && local !== undefined && model !== undefined) {
          const acquired = yield* queue.acquire({
            toolCallID: queueKey,
            providerID: model.providerID,
            slots: local.slots,
            timeout: Duration.seconds(local.queueTimeoutS),
            sessionID: context.sessionID,
            agent: WORKER_AGENT,
            label: descriptionOf(input.goal),
            origin: "delegate",
          })
          if (!acquired.ok) {
            return yield* new Tool.Error({
              message: `No free slot on local provider "${model.providerID}" after ${Math.round(acquired.waitedMs / 1000)}s (position ${acquired.position}, ${local.slots} slot${local.slots === 1 ? "" : "s"}). The ${WORKER_AGENT} was not started. Wait for a local worker to finish or raise banyancode_local_providers["${model.providerID}"].queue_timeout_s.`,
            })
          }
        }
        const run = runSubagent(
          {
            prompt: packet,
            maxSteps: input.max_steps ?? DEFAULT_MAX_STEPS,
            result: RESULT_SCHEMA,
            description: descriptionOf(input.goal),
            ...(input.model === undefined ? {} : { model: input.model }),
          },
          context.sessionID,
        )
        const answer =
          queue !== undefined && local !== undefined && model !== undefined
            ? yield* run.pipe(Effect.ensuring(queue.release(queueKey)))
            : yield* run
        const worker = Option.getOrUndefined(decodeWorkerResult(answer.structured))
        const packetTokens = estimateTokens(packet)
        const output: Output = worker
          ? { ...worker, packet_tokens: packetTokens, sessionID: answer.sessionID }
          : {
              status: "failed",
              files_changed: [],
              summary: truncate(answer.output.trim() || `${WORKER_AGENT} returned no structured result`, SUMMARY_LIMIT),
              check_tail: "",
              packet_tokens: packetTokens,
              sessionID: answer.sessionID,
            }
        return { output, content: JSON.stringify(output, null, 2) }
      }),
  }
}

export const register = (
  ctx: Context,
  deps: {
    readonly codegraph: CodegraphPort
    readonly config?: { readonly get: () => Effect.Effect<Loaded> }
    readonly localSlots?: LocalSlotScheduler
  },
): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    const projectRoot = ctx.location.project.canonical || ctx.location.project.directory
    const intel = make(deps.codegraph, { cwd: projectRoot })
    const config = deps.config
    const localProviders =
      config === undefined
        ? undefined
        : () => config.get().pipe(Effect.map((loaded) => readLocalProviders(loaded.config)))
    const tool = makeDelegateLocalTool({
      ctx,
      excerpt: (input) => intel.excerpt(input),
      ...(deps.localSlots === undefined ? {} : { localSlots: deps.localSlots }),
      ...(localProviders === undefined ? {} : { localProviders }),
    })
    yield* ctx.tool.transform((editor) => editor.add(tool)).pipe(Effect.orDie)
  })
