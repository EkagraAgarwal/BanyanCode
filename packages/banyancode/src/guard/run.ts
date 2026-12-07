import { Effect } from "effect"
import { mkdir } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import type { Guard } from "../config/schema.js"
import { lastAssistantText } from "../mesh/review.js"
import type { SessionPort } from "../mesh/session-port.js"
import {
  addWorktree,
  changedFiles,
  diffText,
  freeze,
  git,
  protectedGlobs,
  removeWorktree,
  restoreProtected,
  tamperedProtected,
  verifierEdits,
} from "./git.js"
import { changeLedger } from "./ledger.js"
import { verifierPrompt } from "./prompt.js"
import { decide, parseVerifierResult, renderMarkdown, type CheckRun, type Report } from "./report.js"

export const DEFAULT_VERIFIER_AGENT = "verifier"
const DIFF_MAX_CHARS = 60_000
const OUTPUT_TAIL_CHARS = 4_000
const DEFAULT_CHECK_TIMEOUT_S = 900

export interface VerifyInput {
  readonly sessions: SessionPort
  readonly root: string
  readonly reportDir: string
  readonly config: Guard
  readonly sessionID: string
  readonly base: string
  readonly claims: readonly { readonly claim: string; readonly required: boolean }[]
  /** Skip when the frozen tree equals this one: that exact revision was already judged. */
  readonly lastTree?: string
  /** Called once the verifier Session exists, so callers can exclude it from guarding itself. */
  readonly onVerifierSession?: (sessionID: string) => Effect.Effect<void>
}

/**
 * One guard pass: freeze the candidate, check it out cleanly with trusted
 * protected files, run the mandatory checks, let the selected verifier judge
 * the claims in its own Session, and bind the decision to the frozen tree.
 * Returns undefined when there is nothing new to verify.
 */
export const verifyCandidate = (input: VerifyInput) =>
  Effect.gen(function* () {
    const id = `g${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`
    const startedAt = Date.now()
    const frozen = yield* freeze(input.root, id)
    const changed = frozen.tree === input.lastTree ? [] : yield* changedFiles(input.root, input.base, frozen.commit)
    if (changed.length === 0) {
      yield* git(input.root, ["update-ref", "-d", `refs/banyancode/guard/${id}`]).pipe(Effect.ignore)
      return undefined
    }
    const globs = protectedGlobs(input.config.protected)
    const tampered = tamperedProtected(changed, globs)
    const worktree = path.join(os.tmpdir(), "banyancode-guard", id)

    return yield* Effect.acquireUseRelease(
      addWorktree(input.root, worktree, frozen.commit),
      () =>
        Effect.gen(function* () {
          yield* restoreProtected(worktree, input.base, tampered)
          const setup = input.config.setup === undefined ? [] : [yield* runCheck(worktree, input.config.setup)]
          const checks = [
            ...setup,
            ...(setup.some((run) => run.exitCode !== 0)
              ? []
              : yield* Effect.forEach(input.config.checks ?? [], (check) => runCheck(worktree, check))),
          ]
          const context = yield* input.sessions.context(input.sessionID)
          const agent = input.config.verifier_agent ?? DEFAULT_VERIFIER_AGENT
          const model = parseModel(input.config.verifier_model)
          const diff = yield* diffText(input.root, input.base, frozen.commit, DIFF_MAX_CHARS)
          const ledger = changeLedger({ changedFiles: changed, diff })
          const child = yield* input.sessions.create({
            directory: worktree,
            title: `Guard ${id}`,
            agent,
            metadata: { banyancode_guard: id, banyancode_guard_parent: input.sessionID },
            ...(model === undefined ? {} : { model }),
          })
          yield* input.onVerifierSession?.(child.id) ?? Effect.void
          yield* input.sessions.prompt({
            sessionID: child.id,
            text: verifierPrompt({
              guardID: id,
              base: input.base,
              candidate: frozen.commit,
              requirements: context.flatMap((message) => (message.type === "user" ? [message.text] : [])),
              claims: input.claims,
              coderReport: lastAssistantText(context),
              checks,
              changedFiles: changed.map((file) => `${file.status} ${file.path}`),
              tamperedProtected: tampered,
              protectedGlobs: globs,
              ledger,
              diff,
            }),
          })
          yield* input.sessions.wait(child.id)
          const result = parseVerifierResult(lastAssistantText(yield* input.sessions.context(child.id)))
          const edits = yield* verifierEdits(worktree, tampered)
          const verdict = decide({ checks, tamperedProtected: tampered, verifierEdits: edits, result })
          const report: Report = {
            id,
            sessionID: input.sessionID,
            verifierSessionID: child.id,
            verifier: { agent, ...(input.config.verifier_model === undefined ? {} : { model: input.config.verifier_model }) },
            base: input.base,
            candidate: { commit: frozen.commit, tree: frozen.tree },
            changedFiles: changed.map((file) => file.path),
            protected_tampered: tampered,
            verifierEdits: edits,
            checks,
            ...(result === undefined ? {} : { result }),
            decision: verdict.decision,
            reasons: verdict.reasons,
            startedAt,
            finishedAt: Date.now(),
          }
          const reportPath = yield* writeReport(input.reportDir, report)
          return { report, reportPath }
        }),
      () => removeWorktree(input.root, worktree),
    )
  })

const writeReport = (dir: string, report: Report) =>
  Effect.promise(async () => {
    await mkdir(dir, { recursive: true })
    const file = path.join(dir, `${report.id}.md`)
    await Bun.write(path.join(dir, `${report.id}.json`), JSON.stringify(report, null, 2))
    await Bun.write(file, renderMarkdown(report))
    return file
  })

/** `provider/model#variant` → a Session model ref. */
export const parseModel = (value: string | undefined) => {
  if (value === undefined) return undefined
  const [ref, variant] = value.split("#", 2)
  const slash = ref!.indexOf("/")
  if (slash <= 0 || slash === ref!.length - 1) return undefined
  return {
    providerID: ref!.slice(0, slash),
    id: ref!.slice(slash + 1),
    ...(variant === undefined || variant.length === 0 ? {} : { variant }),
  }
}

const runCheck = (worktree: string, check: NonNullable<Guard["checks"]>[number]) =>
  Effect.promise(async (): Promise<CheckRun> => {
    const cwd = path.resolve(worktree, check.cwd ?? ".")
    const started = Date.now()
    // cmd strips one pair of outer quotes under /s, so the command passes verbatim inside them,
    // which keeps quoted executable paths intact (the same approach Node uses for shell: true).
    const windows = process.platform === "win32"
    const shell = windows ? ["cmd", "/d", "/s", "/c", `"${check.command}"`] : ["sh", "-c", check.command]
    // The shell runs the check as a child, so the check needs its own process group:
    // killing only the shell leaves the check alive, holding the output pipes open
    // and running past its timeout.
    const proc = Bun.spawn(shell, {
      cwd,
      stdout: "pipe",
      stderr: "pipe",
      env: process.env,
      detached: !windows,
      windowsVerbatimArguments: windows,
    })
    let timedOut = false
    const timeout = setTimeout(() => {
      if (proc.exitCode !== null) return
      timedOut = true
      if (process.platform === "win32") {
        Bun.spawnSync(["taskkill", "/pid", String(proc.pid), "/t", "/f"], { stdout: "ignore", stderr: "ignore" })
        proc.kill("SIGKILL")
        return
      }
      try {
        process.kill(-proc.pid, "SIGKILL")
      } catch {
        proc.kill("SIGKILL")
      }
    }, (check.timeout_s ?? DEFAULT_CHECK_TIMEOUT_S) * 1000)
    const [stdout, stderr, exitCode] = await Promise.all([
      new Response(proc.stdout).text(),
      new Response(proc.stderr).text(),
      proc.exited,
    ])
    clearTimeout(timeout)
    const output = `${stdout}${stderr.length > 0 ? `\n${stderr}` : ""}`
    return {
      id: check.id,
      command: check.command,
      cwd: path.relative(worktree, cwd) || ".",
      exitCode,
      timedOut,
      durationMs: Date.now() - started,
      outputTail: output.slice(-OUTPUT_TAIL_CHARS),
    }
  })
