import type { Context } from "@opencode/plugin/effect/plugin"
import type { RpcRegistration } from "@opencode/plugin/effect/rpc"
import { Tool } from "@opencode/schema/tool"
import { Cause, Duration, Effect, Option, Ref, Stream, type Scope } from "effect"
import type { Interface as ConfigInterface } from "../config/service.js"
import { update as updateConfig } from "../config/writer.js"
import type { Interface as StorageInterface } from "../storage/service.js"
import { makeKeyCoalescer } from "./coalesce.js"
import { checkGoalCommand, registerCommands } from "./commands.js"
import {
  applySubagentPermissionDecision,
  backgroundSubagentDenial,
  makeSubagentSlotLedger,
  subagentToolGuard,
  type NestedBudgetEntry,
  type SubagentLimitDecision,
} from "./limits.js"
import {
  makeLocalSlotScheduler,
  localProviderFor,
  resolveSubagentModel,
  type LocalSlotScheduler,
} from "./local-slots.js"
import { applyResultBudget } from "./result-budget.js"
import { makeMesh, type MeshService } from "./service.js"
import type { SessionPort } from "./session-port.js"
import { pluginSessionPort } from "./session-port.js"
import { makeSharedMemoryTool } from "./shared-memory.js"
import { buildMeshTools } from "./tools.js"
import { Definition, handlers } from "./rpc.js"
import {
  runningDescendantIDs,
  removeSnapshot,
  rootOf,
  stateOf,
  treeFor,
  upsertSnapshot,
  withoutKilled,
  type LiveState,
} from "./status.js"
import type { MeshSessionSnapshot } from "./types.js"

export { Definition as MeshRpcDefinition, handlers as meshRpcHandlers } from "./rpc.js"
export { makeMesh } from "./service.js"
export type { MeshService, PublishInput, ReviewSpec } from "./service.js"
export { makeMessagesRepo } from "./messages-repo.js"
export { makePlansRepo } from "./plans-repo.js"
export { makeReviewsRepo } from "./review-repo.js"
export { MESH_TOOL_NAMES, buildMeshTools } from "./tools.js"
export { parseSwarmCommand, SWARM_COMMAND, MAX_SUBAGENTS_COMMAND } from "./commands.js"
export {
  DEFAULT_MAX_SUBAGENTS,
  MAX_SUBAGENTS_LIMIT,
  MAX_NESTED_EXPLORE_PER_CODER,
  MAX_NESTED_EXPLORE_LIFETIME_PER_CODER,
  SUBAGENT_SLOT_WAIT_MS,
  SUBAGENT_SLOT_POLL_MS,
  backgroundSubagentDenial,
  readLocalProviders,
  subagentLimitDecision,
  subagentToolGuard,
  validateMaxSubagents,
} from "./limits.js"
export type { LocalProviderLimit } from "./limits.js"
export { makeLocalSlotScheduler, localProviderFor, parseModelRef, resolveSubagentModel } from "./local-slots.js"
export type {
  LocalProviderStatus,
  LocalSlotAcquisition,
  LocalSlotOrigin,
  LocalSlotScheduler,
  LocalSlotWaiter,
  ModelRef,
} from "./local-slots.js"
export { buildForest, buildStatus, countRunningDescendants, stateOf, treeFor } from "./status.js"
export type {
  MeshNode,
  MeshSessionSnapshot,
  MeshStatus,
  SubagentMessage,
  SubagentPlan,
  SubagentReviewRequest,
} from "./types.js"
export { AGENT } from "./types.js"

export interface MeshDeps {
  readonly storage: StorageInterface
  readonly config: ConfigInterface
  /** One queue per process, shared with `delegate_local`; created here when omitted. */
  readonly localSlots?: LocalSlotScheduler
}

const SUBAGENT_TOOL = "subagent"
const DEBUG_MESH = process.env.BANYANCODE_DEBUG === "mesh"

/**
 * `status.updated` coalescing window. A turn emits several session events per
 * token, and each one used to rebuild and push a whole tree; batching to 250 ms
 * caps the pushes at 4 Hz while the trailing edge carries the final state.
 */
const STATUS_COALESCE = "250 millis"

const SESSION_EVENT_TYPES = [
  "session.created",
  "session.deleted",
  "session.status",
  "session.execution.started",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.renamed",
  "session.agent.selected",
  "session.model.selected",
  "session.step.ended",
] as const

/** Reads a tool-hook input record without trusting its shape. */
const inputRecord = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined

/**
 * Register the mesh/orchestrator on v2's plugin API.
 *
 * Everything is owned by the plugin scope: tool transforms, the permission and
 * tool hooks, the RPC registration, the session-event subscription and the
 * command transforms all dispose when the host deactivates the plugin.
 */
export const register = (ctx: Context, deps: MeshDeps): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    const sessions: SessionPort = pluginSessionPort(ctx.session)
    const modelForAgent = (agentID: string) =>
      ctx.agent.get({ agentID: agentID as never }).pipe(
        Effect.option,
        Effect.map((result) =>
          Option.isNone(result) || result.value.data.model === undefined
            ? undefined
            : {
                providerID: result.value.data.model.providerID,
                id: result.value.data.model.id,
                ...(result.value.data.model.variant === undefined ? {} : { variant: result.value.data.model.variant }),
              },
        ),
      )
    const slots = yield* makeSubagentSlotLedger()
    // A raised limit reaches waiting spawns through this callback; a limit from
    // the config file alone is also picked up by the waiters' periodic recheck.
    const mesh = yield* makeMesh({
      storage: deps.storage,
      config: deps.config,
      sessions,
      modelForAgent,
      onMaxSubagentsChange: () => slots.wake(),
    })
    const localSlots = deps.localSlots ?? (yield* makeLocalSlotScheduler())

    // ── local provider lifecycle: bind and release around the child ────────
    // `execute.after` covers foreground completion and spawn errors. Background
    // children finish after their tool call returned, so the stop hook (which
    // waits on the job) and the host's session events below are what free their
    // slot. A start event has no tool call id, so it binds the oldest held slot
    // of the parent; the pairing only has to keep the count right.
    yield* ctx.session.hook("experimental.subagent.start", (event) =>
      localSlots.bindOldestChild(event.parentSessionID, event.childSessionID),
    )
    yield* ctx.session.hook("experimental.subagent.stop", (event) => localSlots.releaseChild(event.childSessionID))

    // ── tools ──────────────────────────────────────────────────────────────
    const tools = [
      ...buildMeshTools({ ctx, mesh, sessions, localSlots }),
      makeSharedMemoryTool({ ctx, sessions, projectID: ctx.location.project.id }),
    ]
    yield* ctx.tool
      .transform((editor) => {
        editor.namespace({
          name: "banyan",
          description: "BanyanCode repository intelligence, verification and orchestration tools.",
        })
        for (const tool of tools) editor.add(tool)
      })
      .pipe(Effect.orDie)

    // ── limit enforcement: permission gate (max subagents) ─────────────────
    // The v2 subagent tool asserts `subagent` permission for follow-ups too,
    // and the permission event carries no sessionID/input. `execute.before`
    // therefore marks fresh-spawn call ids; the permission hook enforces the
    // breadth cap only for those, so continuing a child is never blocked.
    const freshSpawnCalls = yield* Ref.make<ReadonlyMap<string, number>>(new Map())
    yield* ctx.permission.hook("evaluate", (event) =>
      Effect.gen(function* () {
        if (event.action !== SUBAGENT_TOOL || event.effect === "deny") return
        const source = event.source
        if (source?.type !== "tool") return
        const marked = (yield* Ref.get(freshSpawnCalls)).get(source.id)
        if (marked === undefined) return
        yield* Ref.update(freshSpawnCalls, (current) => {
          const next = new Map(current)
          next.delete(source.id)
          return next
        })
        const map = yield* mesh.snapshotMap()
        const live = yield* Ref.get(mesh.live)
        const limits = yield* mesh.limits()
        // A call that waited for and took a slot holds a reservation, so the
        // running count here must not deny it again.
        const hasReservation = yield* slots.hasReservation(source.id)
        applySubagentPermissionDecision(event, {
          sessions: map,
          live,
          maxSubagents: limits.maxSubagents,
          hasReservation,
        })
      }).pipe(Effect.catchCause(() => Effect.void)),
    )

    // ── limit enforcement: tool gate (background + nested budget + max) ────
    const nestedBudget = yield* Ref.make<ReadonlyMap<string, NestedBudgetEntry>>(new Map())
    yield* ctx.tool.hook("execute.after", (event) =>
      Effect.gen(function* () {
        if (event.tool !== SUBAGENT_TOOL) return
        if (event.status === "error") {
          yield* slots.release(event.id)
          yield* localSlots.release(event.id)
          return
        }
        const output = inputRecord(event.result.output)
        const childSessionID = typeof output?.sessionID === "string" ? output.sessionID : undefined
        if (childSessionID === undefined) {
          yield* slots.release(event.id)
          yield* localSlots.release(event.id)
          return
        }
        // Condense an over-budget child answer before it reaches the parent's context.
        event.result = yield* applyResultBudget({
          storage: ctx.storage,
          projectID: ctx.location.project.id,
          sessions,
          childSessionID,
          result: event.result,
        })
        if (output?.status === "completed") {
          yield* slots.release(event.id)
          yield* localSlots.release(event.id)
          return
        }
        yield* slots.bind(event.id, childSessionID)
        yield* localSlots.bindChild(event.id, childSessionID)
        if ((yield* Ref.get(mesh.live)).get(childSessionID) === "idle") {
          yield* slots.releaseChild(childSessionID)
          yield* localSlots.releaseChild(childSessionID)
        }
      }).pipe(Effect.catchCause(() => Effect.void)),
    )
    yield* ctx.tool.hook("execute.before", (event) =>
      Effect.gen(function* () {
        if (event.tool !== SUBAGENT_TOOL) return
        const input = inputRecord(event.input)
        if (input === undefined) return
        const targetAgent = typeof input.agent === "string" ? input.agent : undefined
        if (targetAgent === undefined) return
        const map = yield* mesh.snapshotMap()
        const live = yield* Ref.get(mesh.live)
        const limits = yield* mesh.limits()
        const nested = (yield* Ref.get(nestedBudget)).get(event.sessionID)
        const followUp = typeof input.sessionID === "string" && input.sessionID.length > 0 ? input.sessionID : undefined
        const background = input.background === true
        // Cheap gates run before the local provider queue: a spawn that is
        // denied outright must not wait an hour for a slot it cannot use.
        // Follow-ups bypass both gates in the guard, so they bypass this one too.
        const backgroundDenial =
          followUp === undefined ? backgroundSubagentDenial(background, limits.backgroundSubagents) : undefined
        if (backgroundDenial !== undefined) {
          return yield* Effect.fail(new Tool.Error({ message: backgroundDenial }))
        }
        const targetModel = yield* modelForAgent(targetAgent)
        const parent = yield* sessions.get(event.sessionID)
        const model = resolveSubagentModel({
          ...(typeof input.model === "string" && input.model.length > 0 ? { callModel: input.model } : {}),
          ...(targetModel === undefined ? {} : { agentModel: targetModel }),
          ...(parent?.model === undefined ? {} : { parentModel: parent.model }),
        })
        const local = localProviderFor(model, limits.localProviders)
        const root = rootOf(map, event.sessionID) ?? event.sessionID
        // Only the root session waits for a slot. A subagent that holds a slot
        // itself and spawns another is refused at once: if every slot holder
        // waited for a slot nobody would ever finish.
        const waitsForSlot =
          followUp === undefined && root === event.sessionID && (parent === undefined || parent.parentID === undefined)
        const endedSessionIDs = (
          sessionsMap: ReadonlyMap<string, MeshSessionSnapshot>,
          liveMap: ReadonlyMap<string, LiveState>,
        ) =>
          new Set(
            [...sessionsMap.values()]
              .filter((snapshot) => stateOf(snapshot, liveMap.get(snapshot.sessionID)) !== "running")
              .map((snapshot) => snapshot.sessionID),
          )
        const peekGuard = (
          sessionsMap: ReadonlyMap<string, MeshSessionSnapshot>,
          liveMap: ReadonlyMap<string, LiveState>,
          freshLimits: typeof limits,
          nestedEntry: NestedBudgetEntry | undefined,
        ) =>
          subagentToolGuard({
            tool: event.tool,
            callerSessionID: event.sessionID,
            callerAgent: event.agent,
            targetAgent,
            followUpSessionID: followUp,
            background,
            backgroundEnabled: freshLimits.backgroundSubagents,
            sessions: sessionsMap,
            live: liveMap,
            maxSubagents: freshLimits.maxSubagents,
            nestedEntry,
            now: Date.now(),
            skipLimit: true,
          })
        const freshPeek = () =>
          Effect.gen(function* () {
            const freshMap = yield* mesh.snapshotMap()
            const freshLive = yield* Ref.get(mesh.live)
            const freshLimits = yield* mesh.limits()
            const freshNested = (yield* Ref.get(nestedBudget)).get(event.sessionID)
            return {
              decision: peekGuard(freshMap, freshLive, freshLimits, freshNested),
              map: freshMap,
              live: freshLive,
              limits: freshLimits,
            }
          })
        // Every gate that waiting cannot fix runs before any wait, so a call
        // refused anyway never queues.
        if (followUp === undefined) {
          const initial = peekGuard(map, live, limits, nested)
          if (DEBUG_MESH) {
            yield* Effect.logDebug("mesh.subagent.guard", {
              sessionID: event.sessionID,
              callerAgent: event.agent,
              targetAgent,
              provider: model?.providerID,
              nested: nested?.lifetimeCount ?? 0,
              deny: initial.deny,
            })
          }
          if (initial.deny) {
            return yield* Effect.fail(new Tool.Error({ message: initial.message ?? "Subagent spawn denied" }))
          }
        }
        if (followUp === undefined) {
          if (waitsForSlot) {
            const waited = yield* slots.waitForSlot({
              toolCallID: event.id,
              rootSessionID: root,
              sessionID: event.sessionID,
              agent: targetAgent,
              ...(typeof input.description === "string" ? { description: input.description } : {}),
              attempt: () =>
                Effect.gen(function* () {
                  const fresh = yield* freshPeek()
                  if (fresh.decision.deny) {
                    return {
                      deny: true,
                      message: fresh.decision.message,
                      running: 0,
                      max: fresh.limits.maxSubagents,
                      terminal: true,
                    } satisfies SubagentLimitDecision
                  }
                  return yield* slots.reserve({
                    toolCallID: event.id,
                    rootSessionID: root,
                    sessionID: event.sessionID,
                    runningSessionIDs: runningDescendantIDs(fresh.map, root, fresh.live),
                    maxSubagents: fresh.limits.maxSubagents,
                    now: Date.now(),
                    endedSessionIDs: endedSessionIDs(fresh.map, fresh.live),
                  })
                }),
            })
            if (!waited.ok) {
              return yield* Effect.fail(new Tool.Error({ message: waited.message }))
            }
          } else {
            const reservation = yield* slots.reserve({
              toolCallID: event.id,
              rootSessionID: root,
              sessionID: event.sessionID,
              runningSessionIDs: runningDescendantIDs(map, root, live),
              maxSubagents: limits.maxSubagents,
              now: Date.now(),
              endedSessionIDs: endedSessionIDs(map, live),
            })
            if (reservation.deny) {
              return yield* Effect.fail(new Tool.Error({ message: reservation.message ?? "Subagent spawn denied" }))
            }
          }
          // The slot is held now, so commit the nested budget from a fresh
          // peek without rechecking the breadth limit it already passed.
          const commit = yield* freshPeek()
          if (commit.decision.deny) {
            yield* slots.release(event.id)
            return yield* Effect.fail(new Tool.Error({ message: commit.decision.message ?? "Subagent spawn denied" }))
          }
          if (commit.decision.nested !== undefined) {
            yield* Ref.update(nestedBudget, (current) => {
              const next = new Map(current)
              next.set(event.sessionID, commit.decision.nested!)
              return next
            })
          }
        }
        // General slot first, local provider slot second. A call waiting for a
        // general slot holds no scarce local slot, and holders of a general
        // slot waiting locally cannot deadlock: the running children ahead of
        // them already passed both gates and finish on their own.
        const withLocal = Effect.gen(function* () {
          if (local === undefined || model === undefined) return
          // A follow-up to a child that is still running is a steer: the child
          // already holds its provider slot for that turn, so waiting for one
          // would deadlock the queue. Every other call, including a follow-up
          // to an idle child that starts a new turn, needs its own slot.
          const alreadyHeld = followUp !== undefined && (yield* localSlots.holdsChild(followUp))
          if (alreadyHeld) return
          const acquired = yield* localSlots.acquire({
            toolCallID: event.id,
            providerID: model.providerID,
            slots: local.slots,
            timeout: Duration.seconds(local.queueTimeoutS),
            sessionID: event.sessionID,
            agent: targetAgent,
            ...(typeof input.description === "string" ? { label: input.description } : {}),
          })
          if (!acquired.ok) {
            if (followUp === undefined) yield* slots.release(event.id)
            return yield* Effect.fail(
              new Tool.Error({
                message: `No free slot on local provider "${model.providerID}" after ${Math.round(acquired.waitedMs / 1000)}s (position ${acquired.position}, ${local.slots} slot${local.slots === 1 ? "" : "s"}). The subagent was not started. Wait for a local worker to finish or raise banyancode_local_providers["${model.providerID}"].queue_timeout_s.`,
              }),
            )
          }
          // A follow-up reuses an existing child session, so bind now; the
          // child's terminal event releases the slot for a background turn.
          if (followUp !== undefined) yield* localSlots.bindChild(event.id, followUp)
        })
        yield* followUp === undefined ? withLocal.pipe(Effect.onInterrupt(() => slots.release(event.id))) : withLocal
        if (followUp === undefined) {
          yield* Ref.update(freshSpawnCalls, (current) => {
            const now = Date.now()
            const next = new Map([...current].filter(([, at]) => now - at < 60_000))
            next.set(event.id, now)
            return next
          })
        }
      }),
    )

    // ── RPC + status events ────────────────────────────────────────────────
    const emitter = yield* Ref.make<((sessionID: string) => Effect.Effect<void>) | undefined>(undefined)
    const rpc = yield* ctx.rpc
      .register(
        Definition,
        handlers({
          mesh,
          // v1 `banyancode.mesh.background` is the host's session.background route in v2.
          background: (sessionID) =>
            ctx.session.background({ sessionID: sessionID as never }).pipe(Effect.orDie, Effect.asVoid),
          // v1 persisted both limits in `banyancode.json`; the TUI palette and
          // `/swarm` both go through this RPC.
          persist: (patch) =>
            Effect.promise(() =>
              updateConfig(
                {
                  directory: ctx.location.directory,
                  projectRoot: ctx.location.project.canonical || ctx.location.project.directory,
                },
                patch,
              ),
            ).pipe(Effect.asVoid),
          changed: (sessionID) =>
            Effect.gen(function* () {
              const killed = yield* Ref.get(mesh.killed)
              yield* Effect.forEach(killed, slots.releaseChild, { discard: true })
              yield* Effect.forEach(killed, localSlots.releaseChild, { discard: true })
              const emit = yield* Ref.get(emitter)
              if (emit !== undefined) yield* emit(sessionID)
            }),
          queue: (sessionID) =>
            Effect.gen(function* () {
              const map = yield* mesh.snapshotMap()
              const root = rootOf(map, sessionID) ?? sessionID
              const waiting = yield* slots.waitingFor(root)
              return {
                waiting: waiting.map((waiter) => ({
                  callID: waiter.toolCallID,
                  sessionID: waiter.sessionID,
                  agent: waiter.agent,
                  ...(waiter.description === undefined ? {} : { description: waiter.description }),
                  since: waiter.since,
                })),
              }
            }),
        }),
      )
      .pipe(Effect.orDie)
    yield* Ref.set(emitter, emitStatusFor(mesh, rpc))
    const cache = yield* Ref.make<ReadonlyMap<string, MeshSessionSnapshot>>(new Map())

    // `status.updated` carries a whole tree, so a burst of session events must not
    // fan out into a burst of tree rebuilds and pushes. Dirty sessions are
    // collected by the coalescer and flushed at most once per window; the flush
    // always reads the latest snapshot, so the last state of a burst is the one
    // that ships (trailing edge).
    const statuses = yield* makeKeyCoalescer({
      window: STATUS_COALESCE,
      flush: (pending) =>
        Effect.gen(function* () {
          const roots = new Map<string, string>()
          for (const sessionID of pending) {
            const snapshot = yield* sessions.get(sessionID)
            if (snapshot !== undefined) yield* Ref.update(cache, (current) => upsertSnapshot(current, snapshot))
            const map = yield* Ref.get(cache)
            const root = rootOf(map, sessionID) ?? sessionID
            roots.set(root, root)
          }
          for (const root of roots.values()) {
            yield* emitStatus(rpc, yield* Ref.get(cache), root, yield* Ref.get(mesh.live), yield* Ref.get(mesh.killed))
          }
        }),
    })

    yield* ctx.event.subscribe({ types: [...SESSION_EVENT_TYPES] }).pipe(
      Stream.runForEach((event) => {
        const type = event.type
        if (!type.startsWith("session.")) return Effect.void
        const sessionID = (event.data as { sessionID?: unknown }).sessionID
        if (typeof sessionID !== "string") return Effect.void
        const handler = Effect.gen(function* () {
          if (type === "session.deleted") {
            const current = yield* Ref.get(cache)
            const root = rootOf(current, sessionID) ?? sessionID
            const next = removeSnapshot(current, sessionID)
            yield* Ref.set(cache, next)
            yield* slots.releaseChild(sessionID)
            yield* localSlots.releaseChild(sessionID)
            yield* slots.releaseUnbound(sessionID)
            yield* localSlots.releaseUnbound(sessionID)
            // A deletion can never be undone, and the surviving tree is small:
            // send it now instead of waiting for the coalescing window.
            yield* emitStatus(rpc, next, root, yield* Ref.get(mesh.live), yield* Ref.get(mesh.killed))
            return
          }
          if (type === "session.status") {
            const status = (event.data as { status?: { type?: unknown } }).status?.type
            if (status === "busy" || status === "idle" || status === "retry") {
              yield* Ref.update(mesh.live, (live) => {
                const next = new Map(live)
                next.set(sessionID, status)
                return next
              })
            }
          } else if (type === "session.execution.started") {
            yield* Ref.update(mesh.live, (live) => {
              const next = new Map(live)
              next.set(sessionID, "busy")
              return next
            })
          } else if (
            type === "session.execution.succeeded" ||
            type === "session.execution.failed" ||
            type === "session.execution.interrupted"
          ) {
            yield* Ref.update(mesh.live, (live) => {
              const next = new Map(live)
              next.set(sessionID, "idle")
              return next
            })
            yield* slots.releaseChild(sessionID)
            yield* localSlots.releaseChild(sessionID)
            // A tool call interrupted before its child existed never reaches
            // `execute.after`; the session's terminal event releases it.
            yield* slots.releaseUnbound(sessionID)
            yield* localSlots.releaseUnbound(sessionID)
          }
          yield* statuses.mark(sessionID)
        })
        return handler.pipe(
          Effect.catchCause((cause) =>
            Cause.hasInterruptsOnly(cause)
              ? Effect.interrupt
              : Effect.logWarning("mesh: status event handling failed", {
                  type,
                  sessionID,
                  cause: Cause.pretty(cause),
                }),
          ),
        )
      }),
      Effect.forkScoped({ startImmediately: true }),
    )

    // Seed the cache so the first event can resolve a root without a fresh list.
    yield* Effect.gen(function* () {
      const existing = yield* Ref.get(cache)
      if (existing.size > 0) return
      const listed = yield* sessions.list(200)
      const seeded = new Map(existing)
      for (const session of listed) seeded.set(session.sessionID, session)
      yield* Ref.set(cache, seeded)
    }).pipe(Effect.catchCause(() => Effect.void))

    // ── commands (/swarm, /max-subagents; /goal stays with v2 GoalPlugin) ──
    yield* registerCommands(ctx, { mesh, sessions })
    yield* checkGoalCommand(ctx)

    // ── crash recovery for queued review requests ──────────────────────────
    yield* Effect.forkDetach(mesh.recoverReviews())
  })

const emitStatus = (
  rpc: RpcRegistration<typeof Definition>,
  cache: ReadonlyMap<string, MeshSessionSnapshot>,
  rootSessionID: string,
  live: ReadonlyMap<string, LiveState>,
  killed: ReadonlySet<string>,
) =>
  Effect.gen(function* () {
    const tree = treeFor(withoutKilled(cache, killed), rootSessionID, live)
    if (tree === undefined) return
    yield* rpc.events.emit("status.updated", { rootSessionID, tree, killed: [...killed] })
  }).pipe(Effect.catchCause(() => Effect.void))

const emitStatusFor = (mesh: MeshService, rpc: RpcRegistration<typeof Definition>) => (sessionID: string) =>
  Effect.gen(function* () {
    const killed = yield* Ref.get(mesh.killed)
    const map = withoutKilled(yield* mesh.snapshotMap(), killed)
    const root = rootOf(map, sessionID) ?? sessionID
    const tree = treeFor(map, root, yield* Ref.get(mesh.live))
    if (tree === undefined) return
    yield* rpc.events.emit("status.updated", { rootSessionID: root, tree, killed: [...killed] })
  }).pipe(Effect.catchCause(() => Effect.void))
