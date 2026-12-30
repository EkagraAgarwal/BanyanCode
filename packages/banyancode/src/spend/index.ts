import type { Context } from "@opencode/plugin/effect/plugin"
import { Session } from "@opencode/schema/session"
import { Cause, Deferred, Effect, Option } from "effect"
import type { Interface as ConfigInterface } from "../config/service.js"
import {
  configLimit,
  decideAnswer,
  formatMoney,
  parseAmount,
  parseOverride,
  questionTitle,
  raisedLimit,
  resolveLimit,
  spentOf,
  validateLimit,
  type Override,
  type SessionCost,
} from "./limit.js"
import { registerSpendRpc, type SetResult, type State } from "./rpc.js"

export const SPENDING_LIMIT_COMMAND = "spending-limit"

const PREFIX = "spend:"
// More direct subagents than one session ever has.
const CHILDREN = 10_000

interface Entry {
  readonly rootID: string
  readonly gate: Deferred.Deferred<void>
  readonly waiters: Set<string>
  ownerID: string
  phase: "asking" | "done" | "stopping"
  step: number
}

// One registry for the whole process: each directory has its own plugin instance, but a session tree has one
// pending question, so the waiting roots live here rather than in a single register call.
const entries = new Map<string, Entry>()
// The raise step for a tree with no configured limit: the limit first in force, kept so raises step by the same
// amount instead of doubling. An explicit limit set by the user replaces it.
const firstSteps = new Map<string, number>()

const key = (rootID: string) => PREFIX + rootID

export const register = (ctx: Context, deps: { readonly config: ConfigInterface }) =>
  Effect.gen(function* () {
    // Walks down from the root by parent: a plain list holds only the newest sessions, so it would miss older agents.
    const sessionsFresh = Effect.fn("banyancode.spend.sessions")(function* (rootID: string) {
      const found = new Map<string, SessionCost>()
      const root = yield* ctx.session.get({ sessionID: rootID as Session.ID }).pipe(Effect.option)
      if (Option.isSome(root)) found.set(rootID, { id: rootID, cost: Number(root.value.cost ?? 0) })
      const queue = [rootID]
      for (const parentID of queue) {
        const children = (yield* ctx.session.list({ parentID: parentID as Session.ID, limit: CHILDREN })).data
        for (const child of children) {
          const id = String(child.id)
          if (found.has(id)) continue
          found.set(id, { id, parentID, cost: Number(child.cost ?? 0) })
          queue.push(id)
        }
      }
      return [...found.values()]
    })

    const rootFor = Effect.fn("banyancode.spend.root")(function* (sessionID: string) {
      let current = sessionID
      const seen = new Set<string>([current])
      while (true) {
        const info = yield* ctx.session.get({ sessionID: current as Session.ID }).pipe(Effect.option)
        if (Option.isNone(info)) return current
        const parent = info.value.parentID === undefined ? undefined : String(info.value.parentID)
        if (parent === undefined || seen.has(parent)) return current
        seen.add(parent)
        current = parent
      }
    })

    const resolvedFor = Effect.fn("banyancode.spend.resolved")(function* (rootID: string) {
      const loaded = yield* deps.config.get()
      const configured = loaded.config.banyancode_spending_limit
      const override = parseOverride(yield* ctx.storage.get(key(rootID)))
      return { ...resolveLimit(configured, override), config: configLimit(configured) }
    })

    const stateFor = Effect.fn("banyancode.spend.state")(function* (rootID: string) {
      const resolved = yield* resolvedFor(rootID)
      const spent = spentOf(yield* sessionsFresh(rootID), rootID)
      const entry = entries.get(rootID)
      return {
        rootSessionID: rootID as Session.ID,
        spent,
        limit: resolved.limit,
        source: resolved.source,
        waiting: entry === undefined ? [] : [...entry.waiters].map((id) => id as Session.ID),
      }
    })

    let emit: ((state: State) => Effect.Effect<void, unknown>) | undefined
    const publish = Effect.fn("banyancode.spend.publish")(function* (rootID: string) {
      if (emit === undefined) return
      const state = yield* stateFor(rootID).pipe(
        Effect.catchCause((cause) =>
          Cause.hasInterruptsOnly(cause)
            ? Effect.interrupt
            : Effect.logWarning("banyancode.spend: state failed", { cause }).pipe(Effect.as(undefined)),
        ),
      )
      if (state === undefined) return
      yield* emit(state).pipe(
        Effect.catchCause((cause) =>
          Cause.hasInterruptsOnly(cause)
            ? Effect.interrupt
            : Effect.logWarning("banyancode.spend: publish failed", { cause }),
        ),
      )
    })

    const release = Effect.fn("banyancode.spend.release")(function* (entry: Entry) {
      if (entry.phase !== "asking") return
      entry.phase = "done"
      if (entries.get(entry.rootID) === entry) entries.delete(entry.rootID)
      yield* Deferred.succeed(entry.gate, undefined)
    })

    // Stores an override (undefined clears it), releases waiters when the tree is back under the limit, and publishes.
    const apply = Effect.fn("banyancode.spend.apply")(function* (
      rootID: string,
      value: number | null | undefined,
      keepStep = false,
    ) {
      if (value === undefined) yield* ctx.storage.remove(key(rootID))
      else yield* ctx.storage.set(key(rootID), { limit: value } satisfies Override)
      if (value === undefined || value === null) firstSteps.delete(rootID)
      else if (!keepStep) firstSteps.set(rootID, value)
      const entry = entries.get(rootID)
      if (entry !== undefined && entry.phase === "asking") {
        const resolved = yield* resolvedFor(rootID)
        if (resolved.limit === null || spentOf(yield* sessionsFresh(rootID), rootID) < resolved.limit)
          yield* release(entry)
      }
      yield* publish(rootID)
      return yield* stateFor(rootID)
    })

    const stopAll = Effect.fn("banyancode.spend.stop")(function* (entry: Entry) {
      entry.phase = "stopping"
      const targets = [...entry.waiters]
      // Detached: interrupting this session interrupts its own hook, so these must not run inside it.
      yield* Effect.forkDetach(
        Effect.forEach(
          targets,
          (id) => ctx.session.interrupt({ sessionID: id as Session.ID }).pipe(Effect.catchCause(() => Effect.void)),
          { discard: true, concurrency: "unbounded" },
        ),
      )
    })
    const askLoop = Effect.fn("banyancode.spend.ask")(function* (entry: Entry, rootID: string) {
      let reason: string | undefined
      while (true) {
        const resolved = yield* resolvedFor(rootID)
        if (resolved.limit === null) {
          yield* release(entry)
          return
        }
        const limit = resolved.limit
        const spent = spentOf(yield* sessionsFresh(rootID), rootID)
        if (spent < limit) {
          yield* release(entry)
          return
        }
        const raised = raisedLimit(limit, entry.step, spent)
        const raced = yield* Effect.raceFirst(
          ctx.session
            .ask({
              sessionID: rootID as Session.ID,
              title: "Spending limit reached",
              metadata: { kind: "spending-limit", limit, spent },
              fields: [
                {
                  key: "next",
                  type: "string",
                  required: true,
                  title: questionTitle(limit, spent, reason),
                  custom: true,
                  options: [
                    {
                      value: "raise",
                      label: `Raise to ${formatMoney(raised)}`,
                      description: "Agents go on from where they stopped.",
                    },
                    { value: "none", label: "No limit for this session" },
                    { value: "stop", label: "Stop the agents" },
                  ],
                },
              ],
            })
            .pipe(Effect.map((result) => ({ tag: "answer" as const, result }))),
          Deferred.await(entry.gate).pipe(Effect.as({ tag: "released" as const })),
        )
        if (raced.tag === "released") return
        if (raced.result.status === "cancelled") {
          yield* stopAll(entry)
          return yield* Effect.never
        }
        const decision = decideAnswer(raced.result.answer.next, { limit, spent, step: entry.step })
        if (decision.type === "retry") {
          reason = decision.reason
          continue
        }
        if (decision.type === "stop") {
          yield* stopAll(entry)
          return yield* Effect.never
        }
        if (decision.type === "none") yield* apply(rootID, null)
        else yield* apply(rootID, decision.limit, true)
        return
      }
    })

    const ownerCleanup = Effect.fn("banyancode.spend.ownerCleanup")(function* (entry: Entry, sessionID: string) {
      entry.waiters.delete(sessionID)
      // An interrupted or failed owner hands the question to the waiters: waking the gate lets the next one ask.
      if (entry.ownerID === sessionID && entry.phase === "asking") yield* release(entry)
      if (entry.waiters.size === 0 && entries.get(entry.rootID) === entry) entries.delete(entry.rootID)
      yield* publish(entry.rootID)
    })

    const wait = Effect.fn("banyancode.spend.wait")(function* (sessionID: string) {
      while (true) {
        const rootID = yield* rootFor(sessionID)
        const resolved = yield* resolvedFor(rootID)
        if (resolved.limit === null) return
        if (spentOf(yield* sessionsFresh(rootID), rootID) < resolved.limit) return
        // Made before the lookup, so nothing can run between finding no entry and setting one.
        const gate = yield* Deferred.make<void>()
        const current = entries.get(rootID)
        if (current !== undefined && current.phase === "asking") {
          current.waiters.add(sessionID)
          yield* publish(rootID)
          yield* Deferred.await(current.gate).pipe(
            Effect.ensuring(
              Effect.gen(function* () {
                current.waiters.delete(sessionID)
                if (current.waiters.size === 0 && entries.get(rootID) === current) entries.delete(rootID)
                yield* publish(rootID).pipe(Effect.catchCause(() => Effect.void))
              }),
            ),
          )
          continue
        }
        const step = resolved.config ?? firstSteps.get(rootID) ?? resolved.limit
        firstSteps.set(rootID, firstSteps.get(rootID) ?? step)
        const entry: Entry = {
          rootID,
          gate,
          waiters: new Set([sessionID]),
          ownerID: sessionID,
          phase: "asking",
          step,
        }
        entries.set(rootID, entry)
        yield* Effect.gen(function* () {
          yield* publish(rootID)
          yield* askLoop(entry, rootID)
        }).pipe(Effect.ensuring(ownerCleanup(entry, sessionID)))
      }
    })
    const handlers = {
      get: (input: { readonly sessionID: Session.ID }) =>
        Effect.gen(function* () {
          return yield* stateFor(yield* rootFor(String(input.sessionID)))
        }),
      set: (input: {
        readonly sessionID: Session.ID
        readonly limit?: number | null
        readonly useDefault?: boolean
      }): Effect.Effect<SetResult, unknown> =>
        Effect.gen(function* () {
          const rootID = yield* rootFor(String(input.sessionID))
          const validation = validateLimit(input.limit, input.useDefault)
          if (!validation.ok) return { ok: false as const, error: validation.error, state: yield* stateFor(rootID) }
          return { ok: true as const, state: yield* apply(rootID, validation.value) }
        }),
    }

    const rpc = yield* registerSpendRpc(ctx, handlers).pipe(Effect.orDie)
    emit = (state) => rpc.events.emit("updated", { state })

    yield* ctx.session
      .hook("context", (event) =>
        wait(String(event.sessionID)).pipe(
          Effect.catchCause((cause) =>
            Cause.hasInterruptsOnly(cause)
              ? Effect.interrupt
              : Effect.logWarning("banyancode.spend: waiting failed", { cause }),
          ),
        ),
      )
      .pipe(Effect.orDie)

    const notify = (sessionID: Session.ID, text: string) =>
      ctx.session.synthetic({ sessionID, text, description: "Spending limit" }).pipe(
        Effect.asVoid,
        Effect.catchCause(() => Effect.void),
      )

    yield* ctx.command
      .transform((editor) => {
        editor.add({
          name: SPENDING_LIMIT_COMMAND,
          description: "show or set the spending limit for this session tree; off removes the limit for this session",
          execute: (input) =>
            Effect.gen(function* () {
              const text = input.prompt.text.trim()
              const rootID = yield* rootFor(String(input.sessionID))
              if (text.length === 0) {
                const state = yield* stateFor(rootID)
                yield* notify(
                  input.sessionID,
                  state.limit === null
                    ? `This session has spent ${formatMoney(state.spent)}. There is no spending limit for this session.`
                    : `This session has spent ${formatMoney(state.spent)} of its ${formatMoney(state.limit)} limit.`,
                )
                return
              }
              if (text.toLowerCase() === "off") {
                yield* apply(rootID, null)
                yield* notify(input.sessionID, "Spending limit removed for this session.")
                return
              }
              const amount = parseAmount(text)
              const validation = validateLimit(amount)
              if (amount === null || !validation.ok) {
                yield* notify(
                  input.sessionID,
                  `That is not a valid limit. Usage: /${SPENDING_LIMIT_COMMAND} <amount|off>`,
                )
                return
              }
              yield* apply(rootID, amount)
              yield* notify(input.sessionID, `Spending limit set to ${formatMoney(amount)} for this session.`)
            }).pipe(Effect.asVoid),
        })
      })
      .pipe(Effect.orDie)
  })
