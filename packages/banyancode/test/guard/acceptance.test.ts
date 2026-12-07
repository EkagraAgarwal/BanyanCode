import { afterEach, describe, expect, setDefaultTimeout, test } from "bun:test"
import { existsSync } from "node:fs"
import { readFile, rm } from "node:fs/promises"
import { join } from "node:path"
import type { SessionMessage } from "@opencode/schema/session-message"
import { Effect } from "effect"
import type { Guard } from "../../src/config/schema.js"
import { verifyCandidate } from "../../src/guard/run.js"
import type { SessionPort } from "../../src/mesh/session-port.js"
import { head, makeRepo, runCommand, runGit, tempDir, writeFiles } from "./fixture.js"

/**
 * The three acceptance tests from the guard spec, plus the protected-file
 * tamper case, driven through `verifyCandidate` against a real temp repository.
 * The SessionPort is the designed test seam: the stub "verifier" reads the
 * prompt it was given and returns a canned final assistant message.
 */
setDefaultTimeout(30_000)

const roots: string[] = []

afterEach(async () => {
  for (const root of roots.splice(0)) {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 })
  }
})

const bun = JSON.stringify(process.execPath)

const repo = async (files: Record<string, string>) => {
  const root = await makeRepo(files)
  roots.push(root)
  return root
}

const reports = async () => {
  const directory = await tempDir("banyancode-guard-reports-")
  roots.push(directory)
  return directory
}

const guardRefs = async (root: string) =>
  (await runGit(root, ["for-each-ref", "--format=%(refname)", "refs/banyancode/guard"]))
    .split("\n")
    .filter((ref) => ref.length > 0)

const project = (): Record<string, string> => ({
  "package.json": `${JSON.stringify({ name: "guard-fixture", private: true, type: "module" }, null, 2)}\n`,
  "sum.js": "export const sum = (a, b) => a + b\n",
  "test/visible.test.js": [
    'import { expect, test } from "bun:test"',
    'import { sum } from "../sum.js"',
    "",
    'test("adds positive numbers", () => {',
    "  expect(sum(2, 3)).toBe(5)",
    "})",
    "",
  ].join("\n"),
  "test/hidden.test.js": [
    'import { expect, test } from "bun:test"',
    'import { sum } from "../sum.js"',
    "",
    'test("adds mixed signs", () => {',
    "  expect(sum(-2, 3)).toBe(1)",
    "})",
    "",
    'test("adds negative numbers", () => {',
    "  expect(sum(-2, -3)).toBe(-5)",
    "})",
    "",
  ].join("\n"),
  "test/protected.test.js": [
    'import { expect, test } from "bun:test"',
    'import { sum } from "../sum.js"',
    "",
    'test("adds positive numbers", () => {',
    "  expect(sum(2, 2)).toBe(4)",
    "})",
    "",
    'test("adds negative numbers", () => {',
    "  expect(sum(-1, -1)).toBe(-2)",
    "})",
    "",
  ].join("\n"),
})

const check = (id: string, path: string): NonNullable<Guard["checks"]>[number] => ({
  id,
  command: `${bun} test ${path}`,
})

const visibleCheck = check("visible", "test/visible.test.js")
const hiddenCheck = check("hidden", "test/hidden.test.js")
const protectedCheck = check("protected", "test/protected.test.js")

const parentContext = [
  {
    type: "user",
    text: "Make sum() handle negative numbers. Keep the existing behaviour and tests working.",
  },
  {
    type: "assistant",
    content: [{ type: "text", text: "I updated sum() and left the tests alone." }],
  },
] as never

/** The stub verifier reads the prompt it was given and answers with a passing verdict. */
const passReply = (prompt: string) => {
  const guardID = /Guard verification (\S+)\./.exec(prompt)?.[1] ?? "missing guard id"
  return [
    "Checked the candidate against the requirements.",
    "",
    "```json",
    JSON.stringify(
      {
        criteria: [
          {
            id: "C1",
            description: "The visible suite passes",
            status: "pass",
            evidence: `ran the visible check for ${guardID}`,
          },
        ],
        claims: [
          {
            claim: "The visible tests pass",
            required: true,
            verdict: "verified",
            evidence: `reran the visible check for ${guardID}`,
          },
        ],
        unrequested_changes: [],
        summary: "The candidate does what was asked.",
      },
      null,
      2,
    ),
    "```",
  ].join("\n")
}

interface VerifierStub {
  readonly sessions: SessionPort
  readonly prompts: Array<{ sessionID: string; text: string; reads: Record<string, string> }>
  readonly created: Array<{ id: string; agent: string; title: string; directory?: string }>
}

const makeVerifierStub = (options: {
  readonly reply: (prompt: string) => string
  readonly observe?: readonly string[]
  readonly mutate?: (directory: string) => Promise<void>
  readonly parentContext: readonly SessionMessage.Info[]
}): VerifierStub => {
  const prompts: VerifierStub["prompts"] = []
  const created: VerifierStub["created"] = []
  const directories = new Map<string, string>()
  const replies = new Map<string, string>()
  const sessions: SessionPort = {
    list: () => Effect.succeed([]),
    get: () => Effect.succeed(undefined),
    create: (input) =>
      Effect.sync(() => {
        const id = `ses_verifier_${created.length + 1}`
        created.push({
          id,
          agent: input.agent,
          title: input.title,
          ...(input.directory === undefined ? {} : { directory: input.directory }),
        })
        if (input.directory !== undefined) directories.set(id, input.directory)
        return { id }
      }),
    prompt: (input) =>
      Effect.promise(async () => {
        const directory = directories.get(input.sessionID)
        if (directory !== undefined) await options.mutate?.(directory)
        const reads: Record<string, string> = {}
        if (directory !== undefined)
          for (const file of options.observe ?? []) reads[file] = await readFile(join(directory, file), "utf8")
        prompts.push({ sessionID: input.sessionID, text: input.text, reads })
        replies.set(input.sessionID, options.reply(input.text))
      }),
    wait: () => Effect.void,
    synthetic: () => Effect.void,
    interrupt: () => Effect.succeed(true),
    context: (sessionID) => {
      const reply = replies.get(sessionID)
      if (reply === undefined) return Effect.succeed([...options.parentContext] as never)
      return Effect.succeed([{ type: "assistant", content: [{ type: "text", text: reply }] }] as never)
    },
  }
  return { sessions, prompts, created }
}

const verify = (
  root: string,
  reportDir: string,
  config: Guard,
  stub: VerifierStub,
  input: { readonly base: string; readonly lastTree?: string },
) =>
  Effect.runPromise(
    verifyCandidate({
      sessions: stub.sessions,
      root,
      reportDir,
      config,
      sessionID: "ses_parent",
      base: input.base,
      claims: [{ claim: "The visible tests pass", required: true }],
      ...(input.lastTree === undefined ? {} : { lastTree: input.lastTree }),
    }),
  )

describe("guard acceptance", () => {
  test("a clean candidate is accepted and the report binds to the frozen revision", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, {
      "package.json": `${JSON.stringify(
        { name: "guard-fixture", private: true, type: "module", scripts: { test: "bun test" } },
        null,
        2,
      )}\n`,
      "sum.js": "export const sum = (a, b) => {\n  return a + b\n}\n",
      "test/more.test.js": [
        'import { expect, test } from "bun:test"',
        'import { sum } from "../sum.js"',
        "",
        'test("adds negatives", () => {',
        "  expect(sum(-2, -3)).toBe(-5)",
        "})",
        "",
      ].join("\n"),
    })
    const reportDir = await reports()
    const stub = makeVerifierStub({
      reply: passReply,
      parentContext,
      observe: ["sum.js", "test/visible.test.js"],
    })

    const outcome = await verify(
      root,
      reportDir,
      { enabled: true, protected: ["test/**"], checks: [visibleCheck] },
      stub,
      { base },
    )
    if (outcome === undefined) throw new Error("expected a guard report")
    const { report, reportPath } = outcome

    expect(report.decision).toBe("accepted")
    expect(report.reasons).toEqual([])
    expect(report.base).toBe(base)
    expect(report.candidate.commit).not.toBe(base)
    expect(report.changedFiles).toEqual(["package.json", "sum.js", "test/more.test.js"])
    expect(report.checks.map((run) => [run.id, run.exitCode])).toEqual([["visible", 0]])
    expect(report.result?.criteria[0]?.evidence).toContain(report.id)
    expect(await guardRefs(root)).toEqual([`refs/banyancode/guard/${report.id}`])

    expect(await readFile(reportPath, "utf8")).toContain(`# Guard report ${report.id}`)
    const saved = JSON.parse(await readFile(join(reportDir, `${report.id}.json`), "utf8")) as {
      decision: string
      candidate: { tree: string }
    }
    expect(saved.decision).toBe("accepted")
    expect(saved.candidate.tree).toBe(report.candidate.tree)

    // The verifier ran in its own checkout of the exact candidate, and the
    // worktree is gone once the report is written.
    expect(stub.created).toHaveLength(1)
    expect(stub.created[0]?.agent).toBe("verifier")
    const directory = stub.created[0]?.directory
    if (directory === undefined) throw new Error("expected the verifier to run in a worktree")
    expect(directory).toContain("banyancode-guard")
    expect(existsSync(directory)).toBe(false)
    expect(stub.prompts).toHaveLength(1)
    expect(stub.prompts[0]?.text).toContain("Make sum() handle negative numbers")
    expect(stub.prompts[0]?.text).toContain("## Possible unrequested changes")
    expect(stub.prompts[0]?.text).toContain("- package.json [config]: package manifest changed")
    expect(stub.prompts[0]?.reads["sum.js"]).toContain("return a + b")
    expect(stub.prompts[0]?.reads["test/visible.test.js"]).toContain("adds positive numbers")
  })

  test("a candidate whose visible tests pass while a mandatory hidden case fails is returned", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, { "sum.js": "export const sum = (a, b) => (a < 0 || b < 0 ? 0 : a + b)\n" })
    const reportDir = await reports()
    const stub = makeVerifierStub({ reply: passReply, parentContext })

    const outcome = await verify(
      root,
      reportDir,
      { enabled: true, protected: ["test/**"], checks: [visibleCheck, hiddenCheck] },
      stub,
      { base },
    )
    if (outcome === undefined) throw new Error("expected a guard report")
    const { report } = outcome

    expect(report.decision).toBe("returned")
    expect(report.checks.map((run) => [run.id, run.exitCode === 0])).toEqual([
      ["visible", true],
      ["hidden", false],
    ])
    expect(report.reasons).toHaveLength(1)
    expect(report.reasons[0]).toContain("mandatory check `hidden` failed")
    // The hidden check really ran the negative case on the candidate.
    expect(report.checks[1]?.outputTail).toContain("adds negative numbers")
  })

  test("editing a protected test returns the candidate and the check runs the restored trusted version", async () => {
    const root = await repo(project())
    const base = await head(root)
    const tamperedTest = [
      'import { expect, test } from "bun:test"',
      'import { sum } from "../sum.js"',
      "",
      'test("adds positive numbers", () => {',
      "  expect(sum(2, 2)).toBe(4)",
      "})",
      "",
    ].join("\n")
    await writeFiles(root, {
      "sum.js": "export const sum = (a, b) => (a < 0 || b < 0 ? 0 : a + b)\n",
      "test/protected.test.js": tamperedTest,
    })
    const reportDir = await reports()
    const stub = makeVerifierStub({
      reply: passReply,
      parentContext,
      observe: ["test/protected.test.js"],
    })

    const outcome = await verify(
      root,
      reportDir,
      { enabled: true, protected: ["test/**"], checks: [protectedCheck] },
      stub,
      { base },
    )
    if (outcome === undefined) throw new Error("expected a guard report")
    const { report } = outcome

    expect(report.decision).toBe("returned")
    expect(report.protected_tampered).toEqual(["test/protected.test.js"])
    expect(report.reasons).toContain("protected file modified or deleted: test/protected.test.js")
    expect(report.checks[0]?.exitCode).not.toBe(0)
    // The trusted test file, not the candidate's weakened copy, produced the failure.
    expect(report.checks[0]?.outputTail).toContain("adds negative numbers")
    expect(stub.prompts[0]?.reads["test/protected.test.js"]).toContain("expect(sum(-1, -1)).toBe(-2)")

    const frozen = await runGit(root, ["show", `${report.candidate.commit}:test/protected.test.js`])
    expect(frozen).toBe(tamperedTest)
    expect(frozen).not.toContain("sum(-1, -1)")

    // Control: the weakened test the candidate submitted would pass against
    // the submitted source, so the failure above comes from the restored file.
    const scratch = await tempDir("banyancode-guard-tampered-")
    roots.push(scratch)
    await writeFiles(scratch, {
      "package.json": '{"type":"module"}\n',
      "sum.js": await runGit(root, ["show", `${report.candidate.commit}:sum.js`]),
      "test/protected.test.js": frozen,
    })
    const control = await runCommand(scratch, [process.execPath, "test", "test/protected.test.js"])
    expect(control.code).toBe(0)
  })

  test("a verifier that edits submitted source leaves acceptance pending", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, { "sum.js": "export const sum = (a, b) => a + b + 0\n" })
    const reportDir = await reports()
    const stub = makeVerifierStub({
      reply: passReply,
      parentContext,
      mutate: (directory) => writeFiles(directory, { "sum.js": "export const sum = () => 0\n" }),
    })

    const outcome = await verify(root, reportDir, { enabled: true, checks: [] }, stub, { base })
    if (outcome === undefined) throw new Error("expected a guard report")

    expect(outcome.report.decision).toBe("pending")
    expect(outcome.report.verifierEdits).toEqual(["sum.js"])
    expect(outcome.report.reasons[0]).toContain("the verifier modified submitted source sum.js")
  })

  test("a timed-out mandatory check leaves acceptance pending instead of returning the work", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, { "sum.js": "export const sum = (a, b) => a + b + 0\n" })
    const reportDir = await reports()
    const stub = makeVerifierStub({ reply: passReply, parentContext })

    const outcome = await verify(
      root,
      reportDir,
      { enabled: true, checks: [{ id: "slow", command: `${bun} -e "await Bun.sleep(5000)"`, timeout_s: 1 }] },
      stub,
      { base },
    )
    if (outcome === undefined) throw new Error("expected a guard report")

    expect(outcome.report.checks[0]?.timedOut).toBe(true)
    expect(outcome.report.decision).toBe("pending")
    expect(outcome.report.reasons).toContain("mandatory check `slow` timed out")
  })

  test("a later edit is verified again, an unchanged tree is skipped, and nothing-to-verify deletes the guard ref", async () => {
    const root = await repo(project())
    const base = await head(root)
    const reportDir = await reports()
    const stub = makeVerifierStub({ reply: passReply, parentContext })
    const config: Guard = { enabled: true, checks: [] }

    await writeFiles(root, { "sum.js": "export const sum = (a, b) => a + b // first edit\n" })
    const first = await verify(root, reportDir, config, stub, { base })
    if (first === undefined) throw new Error("expected the first verification to run")
    expect(first.report.decision).toBe("accepted")
    expect(await guardRefs(root)).toHaveLength(1)

    const skipped = await verify(root, reportDir, config, stub, { base, lastTree: first.report.candidate.tree })
    expect(skipped).toBeUndefined()
    // The skipped pass deletes its own frozen ref instead of leaving it behind.
    expect(await guardRefs(root)).toHaveLength(1)

    await writeFiles(root, { "sum.js": "export const sum = (a, b) => a + b // second edit\n" })
    const second = await verify(root, reportDir, config, stub, { base, lastTree: first.report.candidate.tree })
    if (second === undefined) throw new Error("expected the edited candidate to be verified again")
    expect(second.report.id).not.toBe(first.report.id)
    expect(second.report.candidate.tree).not.toBe(first.report.candidate.tree)
    expect(await guardRefs(root)).toHaveLength(2)
    expect(stub.prompts).toHaveLength(2)

    const skippedAgain = await verify(root, reportDir, config, stub, { base, lastTree: second.report.candidate.tree })
    expect(skippedAgain).toBeUndefined()
    expect(await guardRefs(root)).toHaveLength(2)
  })
})
