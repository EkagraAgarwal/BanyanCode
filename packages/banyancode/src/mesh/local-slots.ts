import { Deferred, Duration, Effect, Option, Ref } from "effect"
import type { LocalProviderLimit } from "./limits.js"

/**
 * Per-provider slot queue for local models (Phase 2.6).
 *
 * A llama.cpp server started with `-np 1` handles one request at a time, and
 * its prompt cache only pays off when requests do not interleave. The mesh's
 * breadth limit (`banyancode_max_subagents`) can only deny, so a provider that
 * is listed in `banyancode_local_providers` gets a queue instead: the parent's
 * `subagent` call stays pending in `execute.before` until a slot frees, and
 * only `queue_timeout_s` turns the wait into a denial.
 *
 * The scheduler is process-local, like the subagent slot ledger. Entries are
 * keyed by tool call id and bound to the child session once it exists, so the
 * release path can be driven by `execute.after`, the subagent lifecycle hooks
 * and the host's session events.
 */

/** Who owns the slot: the `subagent` tool or `delegate_local`. */
export type LocalSlotOrigin = "subagent" | "delegate"

export interface ModelRef {
  readonly providerID: string
  readonly id: string
  readonly variant?: string
}

/**
 * `providerID/modelID#variant`, the format core's `Model.Ref.parse` accepts.
 * Lenient here: an invalid call-level model reference falls through to the
 * agent/parent model for queueing, and core reports the real error.
 */
export const parseModelRef = (input: string): ModelRef | undefined => {
  const providerEnd = input.indexOf("/")
  if (providerEnd <= 0) return undefined
  const providerID = input.slice(0, providerEnd)
  const variantStart = input.indexOf("#", providerEnd + 1)
  const id = input.slice(providerEnd + 1, variantStart === -1 ? undefined : variantStart)
  const variant = variantStart === -1 ? undefined : input.slice(variantStart + 1)
  if (!id || providerID.includes("#") || (variant !== undefined && (!variant || variant.includes("#"))))
    return undefined
  return { providerID, id, ...(variant === undefined ? {} : { variant }) }
}

/**
 * The model a `subagent` call will run, with core's precedence
 * (`core/tool/plugin/subagent.ts`): the call's `model`, else the target agent's
 * configured model, else the parent session's model.
 */
export const resolveSubagentModel = (input: {
  readonly callModel?: string
  readonly agentModel?: ModelRef
  readonly parentModel?: ModelRef
}): ModelRef | undefined => {
  const called = input.callModel === undefined ? undefined : parseModelRef(input.callModel)
  return called ?? input.agentModel ?? input.parentModel
}

/** The slot limit only for providers the user listed; everything else is untouched. */
export const localProviderFor = (
  model: ModelRef | undefined,
  providers: ReadonlyMap<string, LocalProviderLimit>,
): LocalProviderLimit | undefined => (model === undefined ? undefined : providers.get(model.providerID))

export interface LocalSlotWaiter {
  readonly toolCallID: string
  readonly providerID: string
  readonly agent: string
  readonly sessionID: string
  readonly label?: string
  /** 1-based place in this provider's queue. */
  readonly position: number
  readonly queuedAt: number
  readonly waitingMs: number
}

export interface LocalProviderStatus {
  readonly providerID: string
  readonly slots: number
  readonly active: number
  readonly queue: readonly LocalSlotWaiter[]
}

export type LocalSlotAcquisition =
  | { readonly ok: true; readonly queued: boolean; readonly waitedMs: number }
  | { readonly ok: false; readonly timedOut: true; readonly waitedMs: number; readonly position: number }

export interface LocalSlotScheduler {
  readonly acquire: (input: {
    readonly toolCallID: string
    readonly providerID: string
    readonly slots: number
    readonly timeout: Duration.Duration
    readonly sessionID: string
    readonly agent: string
    readonly label?: string
    /** Defaults to `subagent`; delegate calls are not bound by lifecycle events. */
    readonly origin?: LocalSlotOrigin
  }) => Effect.Effect<LocalSlotAcquisition>
  /** Release a slot held by this tool call, or drop it from the queue. Safe when unknown. */
  readonly release: (toolCallID: string) => Effect.Effect<void>
  /** Correlate a held slot with the child session it belongs to. */
  readonly bindChild: (toolCallID: string, childSessionID: string) => Effect.Effect<void>
  /** Bind the oldest held slot of `parentSessionID`, for lifecycle events that carry no tool call id. */
  readonly bindOldestChild: (parentSessionID: string, childSessionID: string) => Effect.Effect<void>
  /** Release the slot bound to a child session (completion, failure, cancel, deletion). */
  readonly releaseChild: (childSessionID: string) => Effect.Effect<void>
  /** Whether a child session already holds a slot (a follow-up steers its running turn). */
  readonly holdsChild: (childSessionID: string) => Effect.Effect<boolean>
  /** Release held slots of a session that never bound a child (spawn aborted before the child existed). */
  readonly releaseUnbound: (sessionID: string) => Effect.Effect<void>
  readonly held: (toolCallID: string) => Effect.Effect<boolean>
  readonly status: () => Effect.Effect<readonly LocalProviderStatus[]>
}

interface Entry {
  readonly toolCallID: string
  readonly providerID: string
  readonly sessionID: string
  readonly agent: string
  readonly label?: string
  readonly origin?: LocalSlotOrigin
  readonly queuedAt: number
  readonly acquiredAt?: number
  readonly childSessionID?: string
  readonly deferred: Deferred.Deferred<void, never>
}

interface ProviderState {
  readonly slots: number
  readonly active: ReadonlySet<string>
  readonly queue: readonly string[]
}

interface SchedulerState {
  readonly providers: ReadonlyMap<string, ProviderState>
  readonly entries: ReadonlyMap<string, Entry>
}

interface Removed {
  readonly state: SchedulerState
  readonly removed: "none" | "queued" | "active"
  readonly promoted: readonly string[]
  readonly position: number
}

/** Promote queued entries while free slots exist. Pure so it can run inside `Ref.modify`. */
const normalize = (current: SchedulerState, now: number): { state: SchedulerState; promoted: readonly string[] } => {
  const promoted: string[] = []
  let providers: Map<string, ProviderState> | undefined
  let entries: Map<string, Entry> | undefined
  for (const [providerID, provider] of current.providers) {
    if (provider.active.size >= provider.slots || provider.queue.length === 0) continue
    const active = new Set(provider.active)
    const queue = [...provider.queue]
    while (active.size < provider.slots && queue.length > 0) {
      const toolCallID = queue.shift()!
      active.add(toolCallID)
      promoted.push(toolCallID)
      const entry = (entries ?? current.entries).get(toolCallID)
      if (entry !== undefined) {
        entries ??= new Map(current.entries)
        entries.set(toolCallID, { ...entry, acquiredAt: now })
      }
    }
    providers ??= new Map(current.providers)
    providers.set(providerID, { ...provider, active, queue })
  }
  if (providers === undefined) return { state: current, promoted }
  return { state: { providers, entries: entries ?? new Map(current.entries) }, promoted }
}

const removeEntry = (current: SchedulerState, toolCallID: string, now: number): Removed => {
  const entry = current.entries.get(toolCallID)
  if (entry === undefined) return { state: current, removed: "none", promoted: [], position: 0 }
  const provider = current.providers.get(entry.providerID)
  const entries = new Map(current.entries)
  entries.delete(toolCallID)
  if (provider === undefined) return { state: { ...current, entries }, removed: "none", promoted: [], position: 0 }
  if (provider.active.has(toolCallID)) {
    const active = new Set(provider.active)
    active.delete(toolCallID)
    const providers = new Map(current.providers)
    providers.set(entry.providerID, { ...provider, active })
    const normalized = normalize({ ...current, providers, entries }, now)
    return { state: normalized.state, removed: "active", promoted: normalized.promoted, position: 0 }
  }
  const position = provider.queue.indexOf(toolCallID) + 1
  if (position === 0) return { state: { ...current, entries }, removed: "none", promoted: [], position: 0 }
  const providers = new Map(current.providers)
  providers.set(entry.providerID, {
    ...provider,
    queue: provider.queue.filter((queued) => queued !== toolCallID),
  })
  return { state: { ...current, providers, entries }, removed: "queued", promoted: [], position }
}

export const makeLocalSlotScheduler = (
  options: { readonly now?: () => number } = {},
): Effect.Effect<LocalSlotScheduler> =>
  Effect.gen(function* () {
    const now = options.now ?? Date.now
    const state = yield* Ref.make<SchedulerState>({ providers: new Map(), entries: new Map() })

    const wake = (current: SchedulerState, toolCallIDs: readonly string[]) =>
      Effect.forEach(
        toolCallIDs,
        (toolCallID) => {
          const entry = current.entries.get(toolCallID)
          if (entry === undefined) return Effect.void
          return Deferred.succeed(entry.deferred, void 0)
        },
        { discard: true },
      )

    const remove = (toolCallID: string) =>
      Effect.gen(function* () {
        const removed = yield* Ref.modify(state, (current) => {
          const result = removeEntry(current, toolCallID, now())
          return [result, result.state]
        })
        if (removed.promoted.length > 0) {
          const current = yield* Ref.get(state)
          yield* wake(current, removed.promoted)
        }
        return removed
      })

    const acquire: LocalSlotScheduler["acquire"] = (input) =>
      Effect.gen(function* () {
        const queuedAt = now()
        const deferred = yield* Deferred.make<void, never>()
        const decision = yield* Ref.modify(state, (current) => {
          const existing = current.entries.get(input.toolCallID)
          if (existing !== undefined) {
            const queue = current.providers.get(existing.providerID)?.queue ?? []
            return [
              {
                kind: existing.acquiredAt === undefined ? ("queued" as const) : ("granted" as const),
                position: queue.indexOf(input.toolCallID) + 1,
                promoted: [] as readonly string[],
                deferred: existing.deferred,
              },
              current,
            ]
          }
          const previous = current.providers.get(input.providerID)
          const entries = new Map(current.entries)
          entries.set(input.toolCallID, {
            toolCallID: input.toolCallID,
            providerID: input.providerID,
            sessionID: input.sessionID,
            agent: input.agent,
            ...(input.label === undefined ? {} : { label: input.label }),
            ...(input.origin === undefined ? {} : { origin: input.origin }),
            queuedAt,
            deferred,
          })
          const providers = new Map(current.providers)
          providers.set(input.providerID, {
            slots: input.slots,
            active: previous?.active ?? new Set(),
            queue: [...(previous?.queue ?? []), input.toolCallID],
          })
          const normalized = normalize({ ...current, providers, entries }, queuedAt)
          const entry = normalized.state.entries.get(input.toolCallID)
          const queue = normalized.state.providers.get(input.providerID)?.queue ?? []
          return [
            {
              kind: entry?.acquiredAt === undefined ? ("queued" as const) : ("granted" as const),
              position: queue.indexOf(input.toolCallID) + 1,
              promoted: normalized.promoted,
              deferred,
            },
            normalized.state,
          ]
        })
        if (decision.promoted.length > 0) {
          const current = yield* Ref.get(state)
          yield* wake(current, decision.promoted)
        }
        if (decision.kind === "granted") return { ok: true as const, queued: false, waitedMs: 0 }
        const waited = yield* Deferred.await(decision.deferred).pipe(Effect.timeoutOption(input.timeout))
        if (Option.isSome(waited)) {
          return { ok: true as const, queued: true, waitedMs: Math.max(0, now() - queuedAt) }
        }
        const removed = yield* remove(input.toolCallID)
        return {
          ok: false as const,
          timedOut: true as const,
          waitedMs: Math.max(0, now() - queuedAt),
          position: removed.position > 0 ? removed.position : decision.position,
        }
      }).pipe(Effect.onInterrupt(() => remove(input.toolCallID).pipe(Effect.asVoid)))

    const release: LocalSlotScheduler["release"] = (toolCallID) => remove(toolCallID).pipe(Effect.asVoid)

    const bindChild: LocalSlotScheduler["bindChild"] = (toolCallID, childSessionID) =>
      Ref.update(state, (current) => {
        const entry = current.entries.get(toolCallID)
        if (entry === undefined || entry.childSessionID !== undefined) return current
        const entries = new Map(current.entries)
        entries.set(toolCallID, { ...entry, childSessionID })
        return { ...current, entries }
      })

    const bindOldestChild: LocalSlotScheduler["bindOldestChild"] = (parentSessionID, childSessionID) =>
      Ref.update(state, (current) => {
        const candidate = [...current.entries.values()]
          .filter(
            (entry) =>
              entry.sessionID === parentSessionID &&
              entry.childSessionID === undefined &&
              entry.acquiredAt !== undefined &&
              // Delegate entries are released by their own tool run. A sibling
              // subagent's start event must not bind and later release them.
              (entry.origin ?? "subagent") === "subagent",
          )
          .sort((left, right) => (left.acquiredAt ?? 0) - (right.acquiredAt ?? 0))[0]
        if (candidate === undefined) return current
        const entries = new Map(current.entries)
        entries.set(candidate.toolCallID, { ...candidate, childSessionID })
        return { ...current, entries }
      })

    const releaseMatching = (predicate: (entry: Entry) => boolean) =>
      Effect.gen(function* () {
        const toolCallIDs = [...(yield* Ref.get(state)).entries.values()]
          .filter(predicate)
          .map((entry) => entry.toolCallID)
        yield* Effect.forEach(toolCallIDs, (toolCallID) => release(toolCallID), { discard: true })
      })

    const releaseChild: LocalSlotScheduler["releaseChild"] = (childSessionID) =>
      releaseMatching((entry) => entry.childSessionID === childSessionID)

    const holdsChild: LocalSlotScheduler["holdsChild"] = (childSessionID) =>
      Ref.get(state).pipe(
        Effect.map((current) =>
          [...current.entries.values()].some(
            (entry) => entry.childSessionID === childSessionID && entry.acquiredAt !== undefined,
          ),
        ),
      )

    const releaseUnbound: LocalSlotScheduler["releaseUnbound"] = (sessionID) =>
      releaseMatching((entry) => entry.sessionID === sessionID && entry.childSessionID === undefined)

    const held: LocalSlotScheduler["held"] = (toolCallID) =>
      Ref.get(state).pipe(Effect.map((current) => current.entries.get(toolCallID)?.acquiredAt !== undefined))

    const status: LocalSlotScheduler["status"] = () =>
      Ref.get(state).pipe(
        Effect.map((current) => {
          const at = now()
          return [...current.providers.entries()]
            .filter(([, provider]) => provider.active.size > 0 || provider.queue.length > 0)
            .sort(([left], [right]) => left.localeCompare(right))
            .map(([providerID, provider]) => ({
              providerID,
              slots: provider.slots,
              active: provider.active.size,
              queue: provider.queue.flatMap((toolCallID, index): readonly LocalSlotWaiter[] => {
                const entry = current.entries.get(toolCallID)
                if (entry === undefined) return []
                return [
                  {
                    toolCallID,
                    providerID,
                    agent: entry.agent,
                    sessionID: entry.sessionID,
                    ...(entry.label === undefined ? {} : { label: entry.label }),
                    position: index + 1,
                    queuedAt: entry.queuedAt,
                    waitingMs: Math.max(0, at - entry.queuedAt),
                  },
                ]
              }),
            }))
        }),
      )

    return { acquire, release, bindChild, bindOldestChild, releaseChild, holdsChild, releaseUnbound, held, status }
  })
