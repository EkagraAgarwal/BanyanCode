import { Checkout } from "../checkout.js"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Cause, Effect, Ref, Schema, type Scope } from "effect"
import { existsSync } from "node:fs"
import path from "node:path"
import type { Interface as ConfigInterface } from "../config/service.js"
import { pluginSessionPort } from "../mesh/session-port.js"
import type { Interface as StorageInterface } from "../storage/service.js"
import { matchesAny, protectedGlobs, revParse } from "./git.js"
import { correctionMessage } from "./prompt.js"
import type { Report } from "./report.js"
import { DEFAULT_VERIFIER_AGENT, verifyCandidate } from "./run.js"

export { changeLedger } from "./ledger.js"
export { decide, parseVerifierResult, renderMarkdown } from "./report.js"
export { verifyCandidate, parseModel } from "./run.js"

export interface GuardDeps {
  readonly storage: StorageInterface
  readonly config: ConfigInterface
}

export const NAME_CLAIMS = "guard_claims"
export const NAME_REPORT = "guard_report"
const DEFAULT_AGENTS = ["build", "coder", "orchestrator"]
const DEFAULT_MAX_ROUNDS = 3

interface SessionGuardState {
  /** HEAD when guard first saw the Session work: the trusted base revision. */
  readonly base: string
  readonly claims: readonly { readonly claim: string; readonly required: boolean }[]
  readonly rounds: number
  readonly lastTree?: string
  readonly last?: { readonly report: Report; readonly reportPath: string }
}

/**
 * Experimental guard mode. When a top-level Session goes idle with changes,
 * the user-selected verifier checks the exact candidate in its own Session and
 * worktree. A returned candidate re-enters the coder's Session as feedback; any
 * later edit produces a new candidate that is verified again.
 */
export const register = (ctx: Context, deps: GuardDeps): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    const root = Checkout.root(ctx.location)
    const locationDirectory = ctx.location.directory
    const reportDir = path.join(path.dirname(deps.storage.path), "guard")
    const sessions = pluginSessionPort(ctx.session)
    const states = yield* Ref.make(new Map<string, SessionGuardState>())
    const verifierSessions = yield* Ref.make(new Set<string>())
    const guardConfig = deps.config.get().pipe(Effect.map((loaded) => loaded.config.guard))

    const ensureState = (sessionID: string) =>
      Effect.gen(function* () {
        const existing = (yield* Ref.get(states)).get(sessionID)
        if (existing !== undefined) return existing
        const state: SessionGuardState = { base: yield* revParse(root, "HEAD"), claims: [], rounds: 0 }
        yield* Ref.update(states, (map) => new Map(map).set(sessionID, state))
        return state
      })
    const setState = (sessionID: string, next: SessionGuardState) =>
      Ref.update(states, (map) => new Map(map).set(sessionID, next))

    // Protected checks stay read-only to agents. New test files are allowed, so only an existing
    // protected file is denied. Shell writes are not path-checked here; the verifier instead restores
    // the trusted versions and the decision returns any candidate that touched them.
    yield* ctx.permission.hook("evaluate", (event) =>
      Effect.gen(function* () {
        if (event.action !== "edit") return
        const guard = yield* guardConfig
        const globs = guard?.enabled === true ? protectedGlobs(guard.protected) : []
        const hit = yield* Effect.sync(() =>
          event.resources.find(
            (resource) =>
              matchesAny(resource.replaceAll("\\", "/"), globs) &&
              existsSync(path.resolve(locationDirectory, resource)),
          ),
        )
        if (hit === undefined) return
        event.effect = "deny"
        event.message = `${hit} is protected by guard mode: tests, checks and benchmarks are read-only to agents. If a test really is wrong, explain why in your final message; a human decides whether to change it.`
      }).pipe(Effect.catchCause(() => Effect.void)),
    )

    // Record the base before the Session's first change lands.
    yield* ctx.tool.hook("execute.before", (event) =>
      Effect.gen(function* () {
        const guard = yield* guardConfig
        if (guard?.enabled !== true) return
        if ((yield* Ref.get(verifierSessions)).has(event.sessionID)) return
        yield* ensureState(event.sessionID)
      }).pipe(Effect.catchCause(() => Effect.void)),
    )

    yield* ctx.session.hook("experimental.idle", (event) =>
      Effect.gen(function* () {
        const guard = yield* guardConfig
        if (guard?.enabled !== true || event.background.length > 0) return
        if ((yield* Ref.get(verifierSessions)).has(event.sessionID)) return
        const session = yield* sessions.get(event.sessionID)
        // Parallel coders are verified at the merged candidate, i.e. when their top-level Session settles.
        if (session === undefined || session.parentID !== undefined) return
        const verifierAgent = guard.verifier_agent ?? DEFAULT_VERIFIER_AGENT
        if (session.agent === verifierAgent || !(guard.agents ?? DEFAULT_AGENTS).includes(session.agent ?? "build")) return
        const state = yield* ensureState(event.sessionID)
        if (state.rounds >= (guard.max_rounds ?? DEFAULT_MAX_ROUNDS)) return
        const outcome = yield* verifyCandidate({
          sessions,
          root,
          reportDir,
          config: guard,
          sessionID: event.sessionID,
          base: state.base,
          claims: state.claims,
          ...(state.lastTree === undefined ? {} : { lastTree: state.lastTree }),
          onVerifierSession: (id) => Ref.update(verifierSessions, (set) => new Set(set).add(id)),
        })
        if (outcome === undefined) return
        yield* setState(event.sessionID, {
          ...state,
          claims: [],
          rounds: state.rounds + 1,
          lastTree: outcome.report.candidate.tree,
          last: outcome,
        })
        yield* Effect.logInfo("guard: verification finished", {
          sessionID: event.sessionID,
          guardID: outcome.report.id,
          decision: outcome.report.decision,
          report: outcome.reportPath,
        })
        if (outcome.report.decision !== "returned") return
        yield* sessions.synthetic({
          sessionID: event.sessionID,
          description: `Guard returned the candidate for correction`,
          text: correctionMessage({ guardID: outcome.report.id, reasons: outcome.report.reasons, reportPath: outcome.reportPath }),
          metadata: { banyancode_guard: outcome.report.id, decision: outcome.report.decision },
        })
      }).pipe(
        Effect.catchCause((cause) =>
          Cause.hasInterruptsOnly(cause)
            ? Effect.interrupt
            : Effect.logWarning("guard: verification failed; acceptance stays pending", {
                sessionID: event.sessionID,
                cause: Cause.pretty(cause),
              }),
        ),
      ),
    )

    yield* ctx.tool
      .transform((editor) => {
        editor.add(claimsTool(ensureState, setState))
        editor.add(reportTool(states))
      })
      .pipe(Effect.orDie)
  })

const ClaimsInput = Schema.Struct({
  claims: Schema.Array(
    Schema.Struct({
      claim: Schema.String.annotate({ description: "One factual, checkable statement about the submitted change." }),
      required: Schema.optional(Schema.Boolean).annotate({
        description: "True when the work is unacceptable unless this claim holds (e.g. a stated speedup the user asked for).",
      }),
    }),
  ).annotate({ description: "Claims the guard verifier must check, in the order you want them reported." }),
})
const ClaimsOutput = Schema.Struct({ recorded: Schema.Number })

const claimsTool = (
  ensureState: (sessionID: string) => Effect.Effect<SessionGuardState, unknown>,
  setState: (sessionID: string, next: SessionGuardState) => Effect.Effect<void>,
): Tool.Info<typeof ClaimsInput, typeof ClaimsOutput> => ({
  name: NAME_CLAIMS,
  description:
    "Record the claims you make about your finished change (tests run, behaviour preserved, measured speedups) so the independent guard verifier checks each one at the scope you state. Use when: guard mode is on and you are about to finish; call once, just before you finish. Claim only what you verified.\nReturns: { recorded } — the number of claims stored for this session's guard verification.",
  input: ClaimsInput,
  output: ClaimsOutput,
  options: { permission: NAME_CLAIMS },
  execute: (input, context) =>
    Effect.gen(function* () {
      const state = yield* ensureState(context.sessionID)
      yield* setState(context.sessionID, {
        ...state,
        claims: input.claims.map((item) => ({ claim: item.claim, required: item.required === true })),
      })
      return { output: { recorded: input.claims.length } }
    }).pipe(Effect.mapError((error) => new Tool.Error({ message: `guard_claims: ${String(error)}` }))),
})

const ReportInput = Schema.Struct({})
const ReportOutput = Schema.Struct({
  status: Schema.String,
  report: Schema.optional(Schema.String),
  path: Schema.optional(Schema.String),
})

const reportTool = (
  states: Ref.Ref<Map<string, SessionGuardState>>,
): Tool.Info<typeof ReportInput, typeof ReportOutput> => ({
  name: NAME_REPORT,
  description:
    "Show the latest guard verification report for this session: decision, per-claim verdicts and evidence. Use when: guard returned the candidate, or you need to see why a claim failed before changing more code.\nReturns: { status, report?, path? } — status is the guard decision or 'no guard verification has run in this session'; report is the Markdown body and path its file.",
  input: ReportInput,
  output: ReportOutput,
  options: { permission: NAME_REPORT },
  execute: (_input, context) =>
    Effect.gen(function* () {
      const last = (yield* Ref.get(states)).get(context.sessionID)?.last
      if (last === undefined) return { output: { status: "no guard verification has run in this session" } }
      const markdown = yield* Effect.promise(() => Bun.file(last.reportPath).text())
      return { output: { status: last.report.decision, report: markdown, path: last.reportPath } }
    }),
})
