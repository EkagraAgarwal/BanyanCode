import type { Permission } from "@opencode/schema/permission"
import { Clock, Deferred, Duration, Effect, Ref } from "effect"
import type { Info as BanyanConfigInfo } from "../config/schema.js"
import { AGENT, type MeshSessionSnapshot } from "./types.js"
import { countRunningDescendants, descendantsOf, rootOf, stateOf, type LiveState } from "./status.js"

export const DEFAULT_MAX_SUBAGENTS = 5
export const MAX_SUBAGENTS_LIMIT = 20

/** Local provider defaults: one request at a time (llama.cpp `-np 1`), an hour of waiting. */
export const DEFAULT_LOCAL_SLOTS = 1
export const MAX_LOCAL_SLOTS = 8
export const DEFAULT_LOCAL_QUEUE_TIMEOUT_S = 3600
export const MIN_LOCAL_QUEUE_TIMEOUT_S = 10
export const MAX_LOCAL_QUEUE_TIMEOUT_S = 86400

export interface LocalProviderLimit {
  readonly slots: number
  readonly queueTimeoutS: number
}

/** v1 nested explore budget: one concurrent, five per coder per hour. */
export const MAX_NESTED_EXPLORE_PER_CODER = 1
export const MAX_NESTED_EXPLORE_LIFETIME_PER_CODER = 5
export const NESTED_LIFETIME_WINDOW_MS = 60 * 60 * 1000

export interface LimitsConfigSnapshot {
  readonly maxSubagents: number
  readonly backgroundSubagents: boolean
  readonly swarmMode: boolean
  readonly localProviders: ReadonlyMap<string, LocalProviderLimit>
}

export interface LimitsState {
  maxSubagents?: number
  swarmMode?: boolean
}

const clampInt = (value: number | undefined, minimum: number, maximum: number, fallback: number): number =>
  value !== undefined && Number.isFinite(value) ? Math.min(maximum, Math.max(minimum, Math.trunc(value))) : fallback

/**
 * `banyancode_local_providers` as a map. The schema already bounds the values;
 * clamping here keeps a hand-written config or a future schema change honest.
 */
export const readLocalProviders = (config: BanyanConfigInfo): ReadonlyMap<string, LocalProviderLimit> =>
  new Map(
    Object.entries(config.banyancode_local_providers ?? {}).map(([providerID, value]) => [
      providerID,
      {
        slots: clampInt(value.slots, 1, MAX_LOCAL_SLOTS, DEFAULT_LOCAL_SLOTS),
        queueTimeoutS: clampInt(
          value.queue_timeout_s,
          MIN_LOCAL_QUEUE_TIMEOUT_S,
          MAX_LOCAL_QUEUE_TIMEOUT_S,
          DEFAULT_LOCAL_QUEUE_TIMEOUT_S,
        ),
      },
    ]),
  )

export const readLimits = (config: BanyanConfigInfo, state: LimitsState = {}): LimitsConfigSnapshot => {
  const raw = state.maxSubagents ?? config.banyancode_max_subagents ?? DEFAULT_MAX_SUBAGENTS
  const maxSubagents = Number.isFinite(raw)
    ? Math.min(MAX_SUBAGENTS_LIMIT, Math.max(1, Math.trunc(raw)))
    : DEFAULT_MAX_SUBAGENTS
  return {
    maxSubagents,
    backgroundSubagents: config.banyancode_background_subagents !== false,
    swarmMode: state.swarmMode ?? config.banyancode_swarm_mode === true,
    localProviders: readLocalProviders(config),
  }
}

export type MaxValidation =
  | { readonly ok: true; readonly value: number }
  | { readonly ok: false; readonly error: string }

export const validateMaxSubagents = (value: number): MaxValidation => {
  if (!Number.isInteger(value) || value < 1 || value > MAX_SUBAGENTS_LIMIT) {
    return { ok: false, error: `Max subagents must be between 1 and ${MAX_SUBAGENTS_LIMIT}` }
  }
  return { ok: true, value }
}

export interface SubagentLimitDecision {
  readonly deny: boolean
  readonly message?: string
  readonly running: number
  readonly max: number
  /** A denial that waiting cannot fix (background disabled, nested budget). The wait ends at once. */
  readonly terminal?: boolean
}

/** How long a root session waits for a free subagent slot before the spawn is refused. */
export const SUBAGENT_SLOT_WAIT_MS = 600_000
/** Waiters recheck on this cadence, so a missed wake or a config-only limit change still lands. */
export const SUBAGENT_SLOT_POLL_MS = 5_000
/** Bound reservations older than this are dropped when a fresh reserve sees the child has ended. */
export const STALE_BOUND_RESERVATION_MS = 60_000

export interface SubagentWaiterInfo {
  readonly toolCallID: string
  readonly sessionID: string
  readonly agent: string
  readonly description?: string
  readonly since: number
}

export type SubagentSlotWait =
  | { readonly ok: true; readonly waitedMs: number }
  | {
      readonly ok: false
      readonly timedOut: boolean
      readonly waitedMs: number
      readonly message: string
      readonly running: number
      readonly max: number
    }

/**
 * `permission.evaluate` decision for action `subagent`. v2's built-in subagent
 * tool asserts `{ action: "subagent", resources: [agentID] }` before it creates
 * the child, so denying here blocks the spawn at the same gate. Depth remains
 * v2's `experimental.subagent_depth`; this cap is the BanyanCode breadth limit.
 */
export const subagentLimitDecision = (input: {
  readonly sessions: ReadonlyMap<string, MeshSessionSnapshot>
  readonly live?: ReadonlyMap<string, LiveState>
  readonly sessionID: string
  readonly maxSubagents: number
}): SubagentLimitDecision => {
  const root = rootOf(input.sessions, input.sessionID) ?? input.sessionID
  const running = countRunningDescendants(input.sessions, root, input.live)
  if (running < input.maxSubagents) return { deny: false, running, max: input.maxSubagents }
  return {
    deny: true,
    message: `Max ${input.maxSubagents} subagents reached for this orchestration tree (${running} running). Wait for a subagent to finish, increase banyancode_max_subagents, or use /max-subagents to change the limit.`,
    running,
    max: input.maxSubagents,
  }
}

export interface SubagentSlotReservation {
  readonly rootSessionID: string
  readonly childSessionID?: string
  /** The session that made the call. */
  readonly sessionID?: string
  readonly at?: number
}

interface SubagentWaiter extends SubagentWaiterInfo {
  readonly rootSessionID: string
  readonly deferred: Deferred.Deferred<void, never>
}

interface SlotLedgerState {
  readonly reservations: ReadonlyMap<string, SubagentSlotReservation>
  readonly queue: readonly SubagentWaiter[]
}

/**
 * Atomic spawn reservations. The session list is eventually consistent, so
 * two spawns issued in the same turn both see the same (unchanged) running
 * count. Reserving under one `Ref.modify` makes the second check observe the
 * first slot before either child session exists. The reservation is released
 * when the child session ends.
 */
export interface SubagentSlotLedger {
  readonly reserve: (input: {
    readonly toolCallID: string
    readonly rootSessionID: string
    readonly sessionID?: string
    readonly runningSessionIDs: ReadonlySet<string>
    readonly maxSubagents: number
    readonly now?: number
    /** Sessions known from fresh session data and no longer running. Only bound entries are dropped by age. */
    readonly endedSessionIDs?: ReadonlySet<string>
  }) => Effect.Effect<SubagentLimitDecision>
  /**
   * Wait for a slot in first come, first served order for the tree. `attempt`
   * re-decides from fresh data on every wake and poll and reserves atomically;
   * only a caller whose attempt succeeds leaves the queue with a reservation.
   */
  readonly waitForSlot: (input: {
    readonly toolCallID: string
    readonly rootSessionID: string
    readonly sessionID: string
    readonly agent: string
    readonly description?: string
    readonly timeoutMs?: number
    readonly pollMs?: number
    readonly attempt: () => Effect.Effect<SubagentLimitDecision>
  }) => Effect.Effect<SubagentSlotWait>
  readonly wake: (rootSessionID?: string) => Effect.Effect<void>
  readonly waitingFor: (rootSessionID: string) => Effect.Effect<readonly SubagentWaiterInfo[]>
  readonly hasReservation: (toolCallID: string) => Effect.Effect<boolean>
  readonly bind: (toolCallID: string, childSessionID: string) => Effect.Effect<void>
  readonly release: (toolCallID: string) => Effect.Effect<void>
  readonly releaseChild: (childSessionID: string) => Effect.Effect<void>
  /** Frees what a session reserved for calls that never named a child. For a session that has ended. */
  readonly releaseUnbound: (sessionID: string) => Effect.Effect<void>
  readonly reservedFor: (rootSessionID: string) => Effect.Effect<number>
  readonly entries: Effect.Effect<ReadonlyMap<string, SubagentSlotReservation>>
}

export const makeSubagentSlotLedger = (): Effect.Effect<SubagentSlotLedger> =>
  Effect.gen(function* () {
    const state = yield* Ref.make<SlotLedgerState>({ reservations: new Map(), queue: [] })

    const reservedFor = (rootSessionID: string) =>
      Ref.get(state).pipe(
        Effect.map(
          (current) =>
            [...current.reservations.values()].filter((entry) => entry.rootSessionID === rootSessionID).length,
        ),
      )

    const wake: SubagentSlotLedger["wake"] = (rootSessionID) =>
      Effect.gen(function* () {
        const queue = (yield* Ref.get(state)).queue
        yield* Effect.forEach(
          queue.filter((waiter) => rootSessionID === undefined || waiter.rootSessionID === rootSessionID),
          (waiter) => Deferred.succeed(waiter.deferred, void 0),
          { discard: true },
        )
      })

    // A bound reservation's child is usually already in the running set: count it once. It stays counted when the
    // session list hasn't caught up with it yet.
    const occupied = (
      current: ReadonlyMap<string, SubagentSlotReservation>,
      rootSessionID: string,
      runningSessionIDs: ReadonlySet<string>,
    ) =>
      runningSessionIDs.size +
      [...current.values()].filter(
        (entry) =>
          entry.rootSessionID === rootSessionID &&
          (entry.childSessionID === undefined || !runningSessionIDs.has(entry.childSessionID)),
      ).length

    // A leaked bound entry counts until it is older than the stale window and fresh data says the child ended.
    // Unbound entries are never dropped here: their call may still be starting.
    const pruned = (current: SlotLedgerState, input: Parameters<SubagentSlotLedger["reserve"]>[0]) => {
      if (input.endedSessionIDs === undefined) return current
      const now = input.now ?? Date.now()
      const reservations = new Map(
        [...current.reservations].filter(([, entry]) => {
          if (entry.rootSessionID !== input.rootSessionID) return true
          if (entry.childSessionID === undefined || entry.at === undefined) return true
          if (!input.endedSessionIDs?.has(entry.childSessionID)) return true
          return now - entry.at <= STALE_BOUND_RESERVATION_MS
        }),
      )
      return reservations.size === current.reservations.size ? current : { ...current, reservations }
    }

    const reserve: SubagentSlotLedger["reserve"] = (input) =>
      Ref.modify(state, (current): readonly [SubagentLimitDecision, SlotLedgerState] => {
        const base = pruned(current, input)
        const reservations = base.reservations
        if (reservations.has(input.toolCallID)) {
          const running = occupied(reservations, input.rootSessionID, input.runningSessionIDs)
          return [{ deny: false, running, max: input.maxSubagents }, base]
        }
        const running = occupied(reservations, input.rootSessionID, input.runningSessionIDs)
        // First come, first served per tree: while anyone waits, only the head waiter may take a freed slot.
        const head = base.queue.find((waiter) => waiter.rootSessionID === input.rootSessionID)
        if ((head !== undefined && head.toolCallID !== input.toolCallID) || running >= input.maxSubagents) {
          return [
            {
              deny: true,
              message: `Max ${input.maxSubagents} subagents reached for this orchestration tree (${running} running). Wait for a subagent to finish, increase banyancode_max_subagents, or use /max-subagents to change the limit.`,
              running,
              max: input.maxSubagents,
            },
            base,
          ]
        }
        const next = new Map(reservations)
        next.set(input.toolCallID, {
          rootSessionID: input.rootSessionID,
          sessionID: input.sessionID,
          at: input.now ?? Date.now(),
        })
        return [
          { deny: false, running, max: input.maxSubagents },
          {
            reservations: next,
            queue: base.queue.filter((waiter) => waiter.toolCallID !== input.toolCallID),
          },
        ]
      })

    const dequeue = (toolCallID: string) =>
      Ref.update(state, (current) => ({
        ...current,
        queue: current.queue.filter((waiter) => waiter.toolCallID !== toolCallID),
      }))

    const releaseInternal = (toolCallID: string) =>
      Ref.update(state, (current) => {
        if (!current.reservations.has(toolCallID)) return current
        const next = new Map(current.reservations)
        next.delete(toolCallID)
        return { ...current, reservations: next }
      })

    const waitForSlot: SubagentSlotLedger["waitForSlot"] = (input) =>
      Effect.gen(function* () {
        const timeoutMs = input.timeoutMs ?? SUBAGENT_SLOT_WAIT_MS
        const pollMs = input.pollMs ?? SUBAGENT_SLOT_POLL_MS
        const startedAt = yield* Clock.currentTimeMillis
        const first = yield* Deferred.make<void, never>()
        yield* Ref.update(state, (current) =>
          current.queue.some((waiter) => waiter.toolCallID === input.toolCallID)
            ? current
            : {
                ...current,
                queue: [
                  ...current.queue,
                  {
                    toolCallID: input.toolCallID,
                    rootSessionID: input.rootSessionID,
                    sessionID: input.sessionID,
                    agent: input.agent,
                    description: input.description,
                    since: startedAt,
                    deferred: first,
                  },
                ],
              },
        )
        // Interruption leaves no queue entry and no reservation behind, even if the slot was just taken.
        const cleanup = Effect.gen(function* () {
          yield* dequeue(input.toolCallID)
          yield* releaseInternal(input.toolCallID)
        })
        const loop = (): Effect.Effect<SubagentSlotWait> =>
          Effect.gen(function* () {
            // Install the wake signal before the attempt, so a wake during the attempt is not missed.
            const deferred = yield* Deferred.make<void, never>()
            yield* Ref.update(state, (current) => ({
              ...current,
              queue: current.queue.map((waiter) =>
                waiter.toolCallID === input.toolCallID ? { ...waiter, deferred } : waiter,
              ),
            }))
            const decision = yield* input.attempt()
            const waitedMs = Math.max(0, (yield* Clock.currentTimeMillis) - startedAt)
            if (!decision.deny) return { ok: true, waitedMs } satisfies SubagentSlotWait
            if (decision.terminal === true) {
              yield* dequeue(input.toolCallID)
              return {
                ok: false,
                timedOut: false,
                waitedMs,
                message: decision.message ?? "Subagent spawn denied.",
                running: decision.running,
                max: decision.max,
              } satisfies SubagentSlotWait
            }
            if (waitedMs >= timeoutMs) {
              yield* dequeue(input.toolCallID)
              return {
                ok: false,
                timedOut: true,
                waitedMs,
                message: `${decision.message ?? `Max ${decision.max} subagents reached.`} Waited ${Math.round(waitedMs / 1000)}s for a free slot.`,
                running: decision.running,
                max: decision.max,
              } satisfies SubagentSlotWait
            }
            const remaining = timeoutMs - waitedMs
            yield* Deferred.await(deferred).pipe(Effect.timeoutOption(Duration.millis(Math.min(pollMs, remaining))))
            return yield* loop()
          })
        return yield* loop().pipe(Effect.onInterrupt(() => cleanup))
      })

    const release: SubagentSlotLedger["release"] = (toolCallID) =>
      Effect.gen(function* () {
        const rootSessionID = (yield* Ref.get(state)).reservations.get(toolCallID)?.rootSessionID
        yield* releaseInternal(toolCallID)
        if (rootSessionID !== undefined) yield* wake(rootSessionID)
      })

    const releaseWhere = (matches: (entry: SubagentSlotReservation) => boolean) =>
      Effect.gen(function* () {
        const roots = yield* Ref.modify(state, (current) => {
          const freed = [...current.reservations.values()].filter(matches)
          if (freed.length === 0) return [new Set<string>(), current] as const
          const reservations = new Map([...current.reservations].filter(([, entry]) => !matches(entry)))
          return [new Set(freed.map((entry) => entry.rootSessionID)), { ...current, reservations }] as const
        })
        yield* Effect.forEach(roots, (rootSessionID) => wake(rootSessionID), { discard: true })
      })

    const releaseChild: SubagentSlotLedger["releaseChild"] = (childSessionID) =>
      releaseWhere((entry) => entry.childSessionID === childSessionID)

    const releaseUnbound: SubagentSlotLedger["releaseUnbound"] = (sessionID) =>
      releaseWhere((entry) => entry.childSessionID === undefined && entry.sessionID === sessionID)

    const bind: SubagentSlotLedger["bind"] = (toolCallID, childSessionID) =>
      Ref.update(state, (current) => {
        const entry = current.reservations.get(toolCallID)
        if (entry === undefined) return current
        const next = new Map(current.reservations)
        next.set(toolCallID, { ...entry, childSessionID })
        return { ...current, reservations: next }
      })

    const waitingFor: SubagentSlotLedger["waitingFor"] = (rootSessionID) =>
      Ref.get(state).pipe(
        Effect.map((current) =>
          current.queue
            .filter((waiter) => waiter.rootSessionID === rootSessionID)
            .map((waiter) => ({
              toolCallID: waiter.toolCallID,
              sessionID: waiter.sessionID,
              agent: waiter.agent,
              ...(waiter.description === undefined ? {} : { description: waiter.description }),
              since: waiter.since,
            })),
        ),
      )

    const hasReservation: SubagentSlotLedger["hasReservation"] = (toolCallID) =>
      Ref.get(state).pipe(Effect.map((current) => current.reservations.has(toolCallID)))

    return {
      reserve,
      waitForSlot,
      wake,
      waitingFor,
      hasReservation,
      bind,
      release,
      releaseChild,
      releaseUnbound,
      reservedFor,
      entries: Ref.get(state).pipe(Effect.map((current) => current.reservations)),
    }
  })

/** Mutates a `permission.evaluate` event; returns the same object for easy testing. */
export const applySubagentPermissionDecision = (
  event: {
    readonly action: string
    readonly sessionID: string
    effect: Permission.Effect
    message?: string
  },
  input: {
    readonly sessions: ReadonlyMap<string, MeshSessionSnapshot>
    readonly live?: ReadonlyMap<string, LiveState>
    readonly maxSubagents: number
    /** The call already holds a slot reservation, so the running count must not deny it again. */
    readonly hasReservation?: boolean
  },
): typeof event => {
  if (event.action !== "subagent" || event.effect === "deny") return event
  if (input.hasReservation === true) return event
  const decision = subagentLimitDecision({
    sessions: input.sessions,
    live: input.live,
    sessionID: event.sessionID,
    maxSubagents: input.maxSubagents,
  })
  if (!decision.deny) return event
  event.effect = "deny"
  event.message = decision.message
  return event
}

export interface NestedBudgetEntry {
  readonly lifetimeCount: number
  readonly windowStart: number
}

export type NestedDecision =
  | { readonly ok: true; readonly entry: NestedBudgetEntry }
  | { readonly ok: false; readonly error: "concurrent" | "lifetime"; readonly entry: NestedBudgetEntry }

const freshWindow = (now: number): NestedBudgetEntry => ({ lifetimeCount: 0, windowStart: now })

const windowed = (entry: NestedBudgetEntry | undefined, now: number): NestedBudgetEntry => {
  if (entry === undefined) return freshWindow(now)
  if (now - entry.windowStart > NESTED_LIFETIME_WINDOW_MS) return freshWindow(now)
  return entry
}

/** Running explore children of a coder session (the v1 concurrent budget). */
export const nestedExploreRunning = (
  sessions: ReadonlyMap<string, MeshSessionSnapshot>,
  coderSessionID: string,
  live?: ReadonlyMap<string, LiveState>,
): number =>
  Array.from(sessions.values()).filter(
    (snapshot) =>
      snapshot.parentID === coderSessionID &&
      snapshot.agent === AGENT.explore &&
      stateOf(snapshot, live?.get(snapshot.sessionID)) === "running",
  ).length

/**
 * Nested spawn budget for a coder spawning a fresh explore. v1 counted a
 * concurrent cap and a 1-hour lifetime cap; the concurrent half is derived from
 * live session state here, so it survives a plugin restart better than the v1
 * in-memory fiber registry did.
 */
export const checkNestedSpawn = (input: {
  readonly sessions: ReadonlyMap<string, MeshSessionSnapshot>
  readonly live?: ReadonlyMap<string, LiveState>
  readonly coderSessionID: string
  readonly entry?: NestedBudgetEntry
  readonly now: number
}): NestedDecision => {
  const current = windowed(input.entry, input.now)
  if (nestedExploreRunning(input.sessions, input.coderSessionID, input.live) >= MAX_NESTED_EXPLORE_PER_CODER) {
    return { ok: false, error: "concurrent", entry: current }
  }
  if (current.lifetimeCount >= MAX_NESTED_EXPLORE_LIFETIME_PER_CODER) {
    return { ok: false, error: "lifetime", entry: current }
  }
  return {
    ok: true,
    entry: { lifetimeCount: current.lifetimeCount + 1, windowStart: current.windowStart },
  }
}

export interface ToolGuardDecision {
  readonly deny: boolean
  readonly message?: string
  readonly nested?: NestedBudgetEntry
}

/**
 * Background gate for the `subagent` tool, shared by the guard and the local
 * provider queue so a disabled background spawn is denied before it waits.
 */
export const backgroundSubagentDenial = (background: boolean, backgroundEnabled: boolean): string | undefined =>
  background && !backgroundEnabled
    ? "Background subagents are disabled by banyancode_background_subagents=false. Spawn this subagent in the foreground (background omitted or false)."
    : undefined

/**
 * `tool` hook `execute.before` decision for the v2 `subagent` tool. The
 * permission hook cannot see `background` or nested-spawn intent (v2 passes
 * only resources/source), so the background gate and the coder→explore budget
 * live here. `experimental.subagent_depth` is still enforced by v2 itself.
 */
export const subagentToolGuard = (input: {
  readonly tool: string
  readonly callerSessionID: string
  readonly callerAgent: string
  readonly targetAgent: string
  readonly followUpSessionID?: string
  readonly background: boolean
  readonly backgroundEnabled: boolean
  readonly sessions: ReadonlyMap<string, MeshSessionSnapshot>
  readonly live?: ReadonlyMap<string, LiveState>
  readonly maxSubagents: number
  readonly nestedEntry?: NestedBudgetEntry
  readonly now: number
  /** Skip the breadth limit: the slot ledger decides it, and a root caller waits for it. */
  readonly skipLimit?: boolean
}): ToolGuardDecision => {
  if (input.tool !== "subagent") return { deny: false }
  // Follow-ups continue an existing child; they consume no new slot and carry
  // no background intent, so neither limit applies.
  if (input.followUpSessionID !== undefined) return { deny: false }
  const backgroundDenial = backgroundSubagentDenial(input.background, input.backgroundEnabled)
  if (backgroundDenial !== undefined) return { deny: true, message: backgroundDenial }
  const limit =
    input.skipLimit === true
      ? undefined
      : subagentLimitDecision({
          sessions: input.sessions,
          live: input.live,
          sessionID: input.callerSessionID,
          maxSubagents: input.maxSubagents,
        })
  if (limit?.deny === true) return { deny: true, message: limit.message }
  if (
    input.callerAgent === AGENT.coder &&
    input.targetAgent === AGENT.explore &&
    input.followUpSessionID === undefined
  ) {
    const nested = checkNestedSpawn({
      sessions: input.sessions,
      live: input.live,
      coderSessionID: input.callerSessionID,
      entry: input.nestedEntry,
      now: input.now,
    })
    if (!nested.ok) {
      return {
        deny: true,
        message:
          nested.error === "concurrent"
            ? `Nested explore budget reached: a coder may run ${MAX_NESTED_EXPLORE_PER_CODER} explore subagent at a time.`
            : `Nested explore budget reached: a coder may spawn ${MAX_NESTED_EXPLORE_LIFETIME_PER_CODER} explore subagents per hour.`,
        nested: nested.entry,
      }
    }
    return { deny: false, nested: nested.entry }
  }
  return { deny: false }
}

/** `--agents N` clamp for /swarm and the wave primitive. */
export const resolveWaveSize = (requested: number | undefined, running: number, max: number): number => {
  const available = Math.max(0, max - running)
  if (requested === undefined) return available
  return Math.min(Math.max(1, Math.trunc(requested)), available)
}

export const runningForRoot = (
  sessions: ReadonlyMap<string, MeshSessionSnapshot>,
  sessionID: string,
  live?: ReadonlyMap<string, LiveState>,
): number => {
  const root = rootOf(sessions, sessionID) ?? sessionID
  return countRunningDescendants(sessions, root, live)
}

export { descendantsOf, stateOf }
