export * as SessionRunnerLLM from "./llm.js"

import { LLMRequest, Message, ToolChoice } from "@opencode/ai/effect"
import { and, desc, eq, inArray, sql } from "drizzle-orm"
import { Cause, Effect, Exit, FiberMap, Layer, Option } from "effect"
import { Database } from "../../database/database.js"
import { Bus } from "../../bus.js"
import { LocationLifecycle } from "../../location-lifecycle.js"
import { InstructionState } from "../instruction-state.js"
import { SessionCompaction } from "../compaction.js"
import { SessionContext } from "../context.js"
import { SessionEvent } from "../event.js"
import { SessionInbox } from "../inbox.js"
import { SessionBackground } from "../background.js"
import { Job } from "../../job.js"
import { SessionHistory } from "../history.js"
import { SessionModelRequest } from "../model-request.js"
import { SessionModelTransport } from "../model-transport.js"
import { SessionMessage } from "../message.js"
import { SessionSchema } from "../schema.js"
import { SessionStore } from "../store.js"
import { SessionMessageTable } from "../sql.js"
import { SessionTitle } from "../title.js"
import { toSessionError } from "../to-session-error.js"
import { DrainResult, Service, type Interface } from "./index.js"
import { Snapshot } from "../../snapshot.js"
import { makeLocationNode } from "@opencode/util/effect/app-node"
import { llmClient } from "../../effect/app-node-platform.js"
import { StepFailedError } from "../error.js"
import { SessionRunnerRepeat } from "./repeat.js"
import { SessionRunnerRetry } from "./retry.js"
import { SessionStep } from "./step.js"
import { ToolOutput } from "../../tool-output.js"
import { Plugin } from "../../plugin.js"
import { PluginHooks } from "../../plugin/hooks.js"
import { Tool } from "../../tool.js"
import { MAX_STEPS_PROMPT, maxStepsKey, partialStepKey, decodeMaxSteps } from "./max-steps.js"
import { prepareResult, decodeObject, resultSchemaKey, structuredKey } from "../subagent-result.js"

const CONTINUE_AFTER_INCOMPLETE_STREAM =
  "The previous response was interrupted. Continue from where you left off without repeating completed content."

const CONTINUE_AFTER_OUTPUT_LIMIT =
  "Your last response hit the output token limit (stop reason: length). Do not apologize, recap, or repeat yourself. Break the remaining work into smaller pieces."

const CONTINUE_AFTER_EMPTY_STOP =
  "Your previous response had no visible output. Continue and produce a visible response."

/** One logical Step's continuation decision. `retry` loops inside the same Step. */
type StepOutcome = "continue" | "finalize" | "done" | "retry"

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    const lifecycle = yield* LocationLifecycle.Service
    const store = yield* SessionStore.Service
    const context = yield* SessionContext.Service
    const modelTransport = yield* SessionModelTransport.Service
    const db = (yield* Database.Service).db
    const compaction = yield* SessionCompaction.Service
    const plugins = yield* Plugin.Service
    const hooks = yield* PluginHooks.Service
    const jobs = yield* Job.Service
    const title = yield* SessionTitle.Service
    const steps = yield* SessionStep.make
    // Title generation starts once input is visible and must not delay model execution.
    const titles = yield* FiberMap.make<SessionSchema.ID, void, never>()

    const drain = Effect.fn("SessionRunner.drain")(function* (input: Parameters<Interface["drain"]>[0]) {
      const sessionID = input.sessionID
      let force: boolean = input.force
      let continuing: boolean = input.continuation !== undefined
      let step: number = input.continuation?.step ?? 1
      let entering: boolean = true
      let stepped: boolean = input.stepped ?? false
      let finalizing: boolean = false
      const promotable = input.promotable ?? "input"
      if (!force && !continuing && !stepped) {
        const pending = yield* SessionInbox.nextPromotable(db, sessionID, "input")
        if (!pending) return DrainResult.Complete()
        const control = pending.type === "compaction" || pending.type === "move"
        if (promotable === "steer" && pending.delivery === "queue" && !control) return DrainResult.Complete()
      }
      yield* plugins.awaitActivation
      yield* settleStaleCompactions(sessionID)
      yield* settleStaleToolCalls(sessionID)

      const advanceToStep = Effect.fn("SessionRunner.advanceToStep")(() =>
        Effect.uninterruptibleMask((restore) =>
          Effect.gen(function* () {
            while (true) {
              if (lifecycle.isClosed()) {
                yield* restore(modelTransport.close(sessionID))
                return DrainResult.Reloaded({
                  force,
                  continuation: continuing ? { step } : undefined,
                  stepped: !continuing && stepped ? true : undefined,
                })
              }
              // Location entry and idle boundaries allow queued controls, not necessarily queued prompts.
              const pending = yield* SessionInbox.serialized(
                sessionID,
                Effect.gen(function* () {
                  const next = yield* SessionInbox.nextPromotable(
                    db,
                    sessionID,
                    entering || !continuing ? "input" : "steer",
                  )
                  if (next?.type === "compaction")
                    yield* bus.publishAll([
                      [SessionEvent.InboxDelivered, { sessionID, inboxID: next.id }],
                      [SessionEvent.Compaction.Started, { sessionID, reason: "manual", inputID: next.id }],
                    ])
                  if (next?.type === "move")
                    yield* restore(
                      Effect.gen(function* () {
                        yield* modelTransport.close(sessionID)
                        yield* bus.publishAll([
                          [SessionEvent.InboxDelivered, { sessionID, inboxID: next.id }],
                          [SessionEvent.Moved, { sessionID, ...next.payload }],
                        ])
                      }),
                    )
                  return next
                }),
              )
              if (!continuing && pending?.delivery !== "steer") {
                entering = true
                step = 1
              }
              if (pending?.type === "move")
                return DrainResult.Moved({
                  continuation: continuing ? { step } : undefined,
                  stepped: !continuing && stepped ? true : undefined,
                })
              if (pending?.type === "compaction") {
                const compacted = yield* restore(
                  Effect.gen(function* () {
                    yield* plugins.awaitActivation
                    const selected = yield* context.select(sessionID)
                    const model = yield* context.resolveModel(selected.session)
                    // Preview updates without admitting them after the already-delivered compaction marker.
                    const history = yield* SessionHistory.preview(db, sessionID, selected.instructions, model.ref)
                    return yield* compaction.compact({
                      reason: "manual",
                      inputID: pending.id,
                      context: {
                        session: selected.session,
                        agent: selected.agent,
                        tools: selected.tools,
                        model,
                        initial: history.initial,
                        messages: history.messages,
                      },
                    })
                  }).pipe(
                    Effect.catch((error) =>
                      bus.publish(SessionEvent.Compaction.Failed, {
                        sessionID,
                        reason: "manual",
                        inputID: pending.id,
                        error: toSessionError(error),
                      }),
                    ),
                  ),
                ).pipe(Effect.exit)
                if (Exit.isFailure(compacted)) {
                  yield* bus.publish(SessionEvent.Compaction.Failed, {
                    sessionID,
                    reason: "manual",
                    error: Cause.hasInterruptsOnly(compacted.cause)
                      ? { type: "aborted", message: "Compaction cancelled" }
                      : { type: "compaction.failed", message: Cause.pretty(compacted.cause) },
                    inputID: pending.id,
                  })
                  return yield* Effect.failCause(compacted.cause)
                }
                force = false
                continue
              }
              if (!force && !continuing && (!pending || (pending.delivery === "queue" && promotable === "steer"))) {
                // Control-only drains such as a manual compaction never ran the model, so they skip the hook.
                if (pending || !stepped) return DrainResult.Complete()
                // The Session would go idle; a plugin may admit input to keep this execution working.
                yield* restore(
                  SessionBackground.outstanding(jobs, store, sessionID).pipe(
                    Effect.flatMap((background) =>
                      hooks.trigger("session", "experimental.idle", { sessionID, background }),
                    ),
                  ),
                )
                if (!(yield* SessionInbox.has(db, sessionID, "input"))) return DrainResult.Complete()
                continue
              }
              const ready = yield* restore(
                Effect.gen(function* () {
                  const selected = yield* prepareContext(sessionID)
                  const promoted = yield* SessionInbox.promote(
                    db,
                    bus,
                    sessionID,
                    entering && !continuing ? promotable : "steer",
                  )
                  // A control admitted during context preparation owns this boundary.
                  if (promoted === undefined) return undefined
                  if (promoted > 0 && !selected.session.parentID && SessionTitle.isUntitled(selected.session))
                    yield* FiberMap.run(titles, sessionID, title.generate(sessionID), {
                      onlyIfMissing: true,
                    })
                  if (promoted > 0) {
                    step = 1
                    finalizing = false
                  }
                  return { _tag: "Ready" as const, context: yield* context.load(selected) }
                }),
              )
              if (ready) return ready
            }
          }),
        ),
      )

      while (true) {
        const next = yield* advanceToStep()
        if (next._tag !== "Ready") return next
        const outcome: StepOutcome = yield* runStep(next.context, step, finalizing)
        continuing = outcome !== "done"
        finalizing = outcome === "finalize"
        stepped = true
        step++
        force = false
        entering = false
      }
    })

    const prepareContext = Effect.fn("SessionRunner.prepareContext")(function* (sessionID: SessionSchema.ID) {
      // Plugins can reload mid-turn; each step and retry must read the settled agents, models and skills.
      yield* plugins.awaitActivation
      const selected = yield* context.select(sessionID)
      // A blocked initial instruction baseline must leave admitted input pending.
      yield* InstructionState.prepare(db, bus, selected.instructions, sessionID)
      return selected
    })

    /** Owns logical Step policy; each attempt owns its streaming, tools, and durable settlement. */
    const runStep = Effect.fn("SessionRunner.runStep")(function* (
      first: SessionContext.Loaded,
      step: number,
      finalizing: boolean,
    ) {
      const sessionID = first.session.id
      let assistantMessageID = SessionMessage.ID.create()
      const retry = yield* SessionRunnerRetry.make(bus, sessionID)
      let initial: SessionContext.Loaded | undefined = first
      let recoverOverflow = true
      let recoverContinuation = true
      let validationFailures = 0
      let feedback: string | undefined
      while (true) {
        // Reuse boundary preparation once; retries refresh context without delivering more input.
        const loaded = initial ?? (yield* prepareContext(sessionID).pipe(Effect.flatMap(context.load)))
        initial = undefined
        const estimate = SessionCompaction.estimatePrompt(loaded)
        const compacted = yield* compaction.compact({ reason: "auto", context: loaded, estimate })
        if (compacted.status === "failed") {
          // A retry hook can move the Session off a model that ran out of quota; the step then starts over there.
          const model = (yield* store.get(sessionID))?.model
          if (model && (model.providerID !== loaded.model.ref.providerID || model.id !== loaded.model.ref.id)) continue
          return yield* new StepFailedError({ error: compacted.error })
        }
        if (compacted.status === "completed") {
          assistantMessageID = SessionMessage.ID.create()
          continue
        }
        yield* compaction.precompute(Effect.succeed(loaded), estimate)
        const callLimit = loaded.session.parentID
          ? Option.getOrUndefined(decodeMaxSteps(loaded.session.metadata?.[maxStepsKey]))
          : undefined
        const stepLimitReached = step >= Math.min(loaded.agent.info.steps ?? Infinity, callLimit ?? Infinity)
        const resultSchema = loaded.session.parentID
          ? (Option.getOrUndefined(decodeObject(loaded.session.metadata?.[resultSchemaKey])) ??
            loaded.agent.info.experimental?.result)
          : undefined
        // Advertise the synthetic result tool on every Step of a Session with a schema. Provider
        // chat templates render the tool list before the messages and cache that prefix, so a tool
        // that first appears on the final Step makes that Step re-read the whole conversation.
        // Request hooks must not see it: the lean profile drops every tool outside its allowlist,
        // and a hook-renamed result tool would no longer match the call this Step validates.
        const structured = resultSchema ? yield* prepareResult(resultSchema) : undefined
        // The forced Steps steer with toolChoice instead of swapping the advertised tool list.
        const forcing = structured !== undefined && (stepLimitReached || finalizing)
        const toolChoice = forcing
          ? ToolChoice.named(structured.definition.name)
          : stepLimitReached
            ? ("none" as const)
            : undefined
        const partial = stepLimitReached && !finalizing
        let decoded: ReturnType<NonNullable<typeof structured>["decode"]> | undefined
        const transcript = SessionModelRequest.baseTranscript({
          agent: loaded.agent.info,
          model: loaded.model,
          tools: loaded.tools,
          initial: loaded.initial,
          messages: loaded.messages,
        })
        const prepared = yield* context.request
          .primary({
            session: loaded.session,
            agent: loaded.agent.id,
            model: loaded.model,
            tools: loaded.tools,
            system: transcript.system,
            messages: forcing
              ? [
                  ...transcript.messages,
                  Message.user(
                    [
                      partial
                        ? "The step limit has been reached. Report work completed and any remaining work."
                        : undefined,
                      feedback ? `The last structured result was invalid: ${feedback}. Correct it now.` : undefined,
                      `Return the final result with the ${structured.definition.name} tool. Do not call other tools.`,
                    ]
                      .filter(Boolean)
                      .join("\n"),
                  ),
                ]
              : stepLimitReached
                ? [...transcript.messages, Message.assistant(MAX_STEPS_PROMPT)]
                : transcript.messages,
            // Every tool definition stays advertised on the final Step, and `toolChoice` is the only
            // steering signal, so the provider's cached prompt prefix survives the cap. A capped
            // Session without a result schema still sends "none" to disable tool calls; protocols
            // keep the definitions in the body for that value (openai-chat and anthropic-messages
            // gate only tool_choice), and step.ts rejects whatever the model calls anyway.
            toolChoice,
            webSocket: "session",
            inputTokens: estimate,
          })
          .pipe(
            // The hook event holds every message from before images are bounded, screenshots included, and is a separate
            // copy once a plugin hook has rewritten it. The step and its tool callbacks live as long as the slowest tool,
            // so they keep only what they use.
            Effect.map((prepared) => ({
              request: prepared.request,
              options: prepared.options,
              retry: prepared.retry,
              executeTool: prepared.executeTool,
            })),
          )
        const outcome = yield* steps.attempt({
          isLocationClosed: lifecycle.isClosed,
          sessionID,
          assistantMessageID,
          agent: loaded.agent.id,
          model: loaded.model,
          repeat: SessionRunnerRepeat.streak(loaded.messages),
          prepared: {
            ...prepared,
            // Like generateObject, the synthetic result tool is a normal tool: it is advertised from
            // the first Step and `toolChoice` names it on a forced Step. Appending it here (after
            // preparation) keeps the rest of the list byte-identical across Steps.
            request: structured
              ? LLMRequest.update(prepared.request, {
                  tools: [...prepared.request.tools, structured.definition],
                })
              : prepared.request,
            // A tool call can arrive during a reload; its permission check reads the session's agent.
            executeTool: (input) => {
              if (structured === undefined)
                return plugins.awaitActivation.pipe(Effect.andThen(prepared.executeTool(input)))
              if (input.call.name !== structured.definition.name) {
                // The cap disables every other tool even though they stay advertised for the cache.
                if (forcing) return new Tool.Error({ message: `Expected one call to ${structured.definition.name}` })
                return plugins.awaitActivation.pipe(Effect.andThen(prepared.executeTool(input)))
              }
              if (decoded !== undefined)
                return new Tool.Error({ message: `Expected one call to ${structured.definition.name}` })
              decoded = structured.decode(input.call.input)
              if (typeof decoded === "string") return new Tool.Error({ message: decoded })
              return Effect.succeed({ content: [{ type: "text", text: "Structured result accepted." }] as const })
            },
          },
          retry: (cause, error, proposed) =>
            retry.decide({
              cause,
              error,
              agent: loaded.agent.id,
              model: loaded.model.ref,
              kind: "primary",
              hook: prepared.retry,
              retry: proposed,
            }),
          recoverContinuation,
          recoverOverflow: Effect.suspend(() =>
            recoverOverflow
              ? compaction
                  .compact({ reason: "overflow", context: loaded, estimate })
                  .pipe(Effect.map((result) => result.status === "completed"))
              : Effect.succeed(false),
          ),
        })
        const completed: StepOutcome = yield* SessionStep.Outcome.$match(outcome, {
          Completed: Effect.fnUntraced(function* (outcome) {
            const valid = decoded === undefined || typeof decoded === "string" ? undefined : decoded
            if (forcing && valid === undefined) {
              feedback = typeof decoded === "string" ? decoded : `The model did not call ${structured.definition.name}`
              if (++validationFailures >= 3)
                return yield* new StepFailedError({
                  error: {
                    type: "subagent.structured-output-retries-exhausted",
                    message: `Subagent structured result invalid after 3 attempts: ${feedback}`,
                  },
                })
              assistantMessageID = SessionMessage.ID.create()
              return "retry" as const
            }
            // A valid result ends the run from any Step: a model that calls the tool early has
            // answered, exactly as a forced call does. An invalid early call is only a tool error,
            // so the model keeps its remaining Steps and the three-attempt cap applies to forced
            // Steps alone.
            if (!forcing && valid === undefined) {
              if (outcome.needsContinuation) return "continue" as const
              if (structured) return "finalize" as const
            }
            if (outcome.emptyStop) {
              // The current response is included. User input or any step with visible output breaks the streak.
              const recent = (yield* store.context(sessionID))
                .filter((message) => message.type === "user" || message.type === "assistant")
                .slice(-3)
              if (recent.length === 3 && recent.every(isEmptyStop))
                return yield* new StepFailedError({
                  error: {
                    type: "empty-response",
                    message:
                      "The model stopped three times in a row without any text or tool call. Try again or switch models.",
                  },
                })
              yield* bus.publish(SessionEvent.Synthetic, { sessionID, text: CONTINUE_AFTER_EMPTY_STOP })
              assistantMessageID = SessionMessage.ID.create()
              return "retry" as const
            }
            if (loaded.session.parentID && (partial || valid !== undefined)) {
              const session = yield* store.get(sessionID)
              yield* bus.publish(SessionEvent.MetadataUpdated, {
                sessionID,
                metadata: {
                  ...session?.metadata,
                  ...(partial ? { [partialStepKey]: assistantMessageID } : {}),
                  ...(valid === undefined ? {} : { [structuredKey]: valid }),
                },
              })
            }
            // The Session is about to go idle, which leaves the background summary time to finish.
            yield* compaction.precompute(
              store.context(sessionID).pipe(Effect.map((messages) => ({ ...loaded, messages }))),
            )
            return "done" as const
          }),
          Retry: (outcome) =>
            retry
              .wait({
                decision: outcome.decision,
                error: outcome.error,
                assistantMessageID,
              })
              .pipe(Effect.as("retry" as const)),
          Continue: Effect.fnUntraced(function* (outcome) {
            yield* retry.wait({
              decision: outcome.decision,
              error: outcome.error,
              assistantMessageID,
            })
            yield* bus.publish(SessionEvent.Synthetic, { sessionID, text: CONTINUE_AFTER_INCOMPLETE_STREAM })
            assistantMessageID = SessionMessage.ID.create()
            return "retry" as const
          }),
          OutputLimit: Effect.fn("SessionRunner.continueOutputLimit")(function* (outcome) {
            // The current response is included. User input or any other finish breaks the streak.
            const recent = yield* db
              .select({
                type: SessionMessageTable.type,
                finish: sql<string | null>`json_extract(${SessionMessageTable.data}, '$.finish')`,
              })
              .from(SessionMessageTable)
              .where(
                and(
                  eq(SessionMessageTable.session_id, sessionID),
                  inArray(SessionMessageTable.type, ["user", "assistant"]),
                ),
              )
              .orderBy(desc(SessionMessageTable.seq))
              .limit(3)
              .all()
              .pipe(Effect.orDie)
            const exhausted =
              recent.length === 3 && recent.every((row) => row.type === "assistant" && row.finish === "length")
            if (exhausted)
              return yield* new StepFailedError({
                error: {
                  type: "output-limit",
                  message: "Response still truncated after two output token limit continuations",
                },
              })
            if (outcome.needsContinuation && !stepLimitReached && !forcing) return "continue" as const
            yield* bus.publish(SessionEvent.Synthetic, { sessionID, text: CONTINUE_AFTER_OUTPUT_LIMIT })
            assistantMessageID = SessionMessage.ID.create()
            return "retry" as const
          }),
          Compacted: Effect.fnUntraced(function* () {
            recoverOverflow = false
            assistantMessageID = SessionMessage.ID.create()
            return "retry" as const
          }),
          RecoverFull: Effect.fnUntraced(function* () {
            recoverContinuation = false
            return "retry" as const
          }),
        })
        if (completed !== "retry") return completed
      }
    })

    const settleStaleCompactions = Effect.fn("SessionRunner.settleStaleCompactions")(function* (
      sessionID: SessionSchema.ID,
    ) {
      // A process death skips compaction finalizers. Include orphans behind a
      // completed checkpoint, and settle newest first to match event projection.
      const rows = yield* db
        .select()
        .from(SessionMessageTable)
        .where(
          and(
            eq(SessionMessageTable.session_id, sessionID),
            eq(SessionMessageTable.type, "compaction"),
            sql`json_extract(${SessionMessageTable.data}, '$.status') = 'running'`,
          ),
        )
        .orderBy(desc(SessionMessageTable.seq))
        .all()
        .pipe(Effect.orDie)
      for (const row of rows) {
        const message = yield* SessionHistory.decodeMessageRow(row)
        if (message.type !== "compaction") continue
        yield* bus.publish(SessionEvent.Compaction.Failed, {
          sessionID,
          reason: message.reason,
          inputID: message.id,
          error: { type: "compaction.interrupted", message: "Compaction was interrupted" },
        })
      }
    })

    const settleStaleToolCalls = Effect.fn("SessionRunner.settleStaleToolCalls")(function* (
      sessionID: SessionSchema.ID,
    ) {
      for (const message of yield* store.context(sessionID)) {
        if (message.type !== "assistant") continue
        for (const tool of message.content) {
          if (tool.type !== "tool" || (tool.state.status !== "streaming" && tool.state.status !== "running")) continue
          const metadata = tool.state.status === "running" ? tool.state.metadata : undefined
          const childID =
            tool.name === "subagent" && typeof metadata?.sessionID === "string" ? metadata.sessionID : undefined
          yield* bus.publish(SessionEvent.Tool.Failed, {
            sessionID,
            assistantMessageID: message.id,
            id: tool.id,
            error: {
              type: "aborted",
              message: `Tool execution interrupted: ${tool.name}${childID ? ` (sessionID: ${childID})` : ""}`,
            },
            ...(metadata && Object.keys(metadata).length > 0 ? { metadata } : {}),
            executed: tool.executed === true,
          })
        }
      }
    })

    return Service.of({ drain })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [
    Bus.node,
    LocationLifecycle.node,
    llmClient,
    SessionContext.node,
    SessionModelTransport.node,
    SessionStore.node,
    SessionCompaction.node,
    Plugin.node,
    PluginHooks.node,
    Job.node,
    SessionTitle.node,
    Snapshot.node,
    ToolOutput.node,
    Database.node,
  ],
})

function isEmptyStop(message: SessionMessage.Info) {
  return (
    message.type === "assistant" &&
    message.finish === "stop" &&
    !message.content.some((part) => part.type === "tool" || (part.type === "text" && part.text.trim() !== ""))
  )
}
