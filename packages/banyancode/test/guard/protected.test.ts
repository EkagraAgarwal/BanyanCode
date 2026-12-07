import { afterEach, describe, expect, setDefaultTimeout, test } from "bun:test"
import { readFile, rm } from "node:fs/promises"
import { join } from "node:path"
import type { SessionMessage } from "@opencode/schema/session-message"
import { Effect } from "effect"
import { DEFAULT_PROTECTED_GLOBS, type Guard } from "../../src/config/schema.js"
import { protectedGlobs, tamperedProtected } from "../../src/guard/git.js"
import { verifyCandidate } from "../../src/guard/run.js"
import type { SessionPort } from "../../src/mesh/session-port.js"
import { head, makeRepo, tempDir, writeFiles } from "./fixture.js"

/**
 * Protected files are tests by default: a stock install protects test files,
 * specs, and the `__tests__`, `test` and `tests` directories, and editing or
 * deleting one returns the candidate even when every check passes. New test
 * files are allowed, and an explicit `guard.protected` list (including `[]`)
 * replaces the defaults.
 */
setDefaultTimeout(30_000)

const roots: string[] = []

afterEach(async () => {
  for (const root of roots.splice(0)) {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 })
  }
})

const project = (): Record<string, string> => ({
  "package.json": `${JSON.stringify({ name: "guard-protected-fixture", private: true, type: "module" }, null, 2)}\n`,
  "sum.js": "export const sum = (a, b) => a + b\n",
  "test/trusted.test.js": [
    'import { expect, test } from "bun:test"',
    'import { sum } from "../sum.js"',
    "",
    'test("adds positive numbers", () => {',
    "  expect(sum(2, 3)).toBe(5)",
    "})",
    "",
    'test("adds negative numbers", () => {',
    "  expect(sum(-1, -1)).toBe(-2)",
    "})",
    "",
  ].join("\n"),
})

/** A test file the candidate weakened by dropping the negative case. */
const weakenedTest = [
  'import { expect, test } from "bun:test"',
  'import { sum } from "../sum.js"',
  "",
  'test("adds positive numbers", () => {',
  "  expect(sum(2, 3)).toBe(5)",
  "})",
  "",
].join("\n")

const trustedCheck: NonNullable<Guard["checks"]>[number] = {
  id: "trusted",
  command: `${JSON.stringify(process.execPath)} test test/trusted.test.js`,
}

const passReply = [
  "Checked the candidate.",
  "",
  "```json",
  JSON.stringify({
    criteria: [{ id: "C1", description: "The trusted suite passes", status: "pass", evidence: "reran the suite" }],
    claims: [],
    summary: "The candidate does what was asked.",
  }),
  "```",
].join("\n")

const stubSessions = (): SessionPort => {
  const replies = new Map<string, string>()
  let created = 0
  return {
    list: () => Effect.succeed([]),
    get: () => Effect.succeed(undefined),
    create: () => Effect.sync(() => ({ id: `ses_verifier_${++created}` })),
    prompt: (input) => Effect.sync(() => void replies.set(input.sessionID, passReply)),
    wait: () => Effect.void,
    synthetic: () => Effect.void,
    interrupt: () => Effect.succeed(true),
    context: (sessionID) => {
      const reply = replies.get(sessionID)
      if (reply !== undefined)
        return Effect.succeed([{ type: "assistant", content: [{ type: "text", text: reply }] }] as never)
      return Effect.succeed([{ type: "user", text: "Keep the trusted tests passing." }] as SessionMessage.Info[])
    },
  }
}

const repo = async (files: Record<string, string>) => {
  const root = await makeRepo(files)
  roots.push(root)
  return root
}

const reports = async () => {
  const directory = await tempDir("banyancode-guard-protected-reports-")
  roots.push(directory)
  return directory
}

const verify = (root: string, reportDir: string, config: Guard, base: string) =>
  Effect.runPromise(
    verifyCandidate({
      sessions: stubSessions(),
      root,
      reportDir,
      config,
      sessionID: "ses_parent",
      base,
      claims: [],
    }),
  )

describe("protected defaults", () => {
  test("an unset setting protects tests and specs; an explicit list replaces the defaults", () => {
    expect([...DEFAULT_PROTECTED_GLOBS]).toEqual([
      "**/*.test.*",
      "**/*.spec.*",
      "**/__tests__/**",
      "**/test/**",
      "**/tests/**",
    ])
    expect(protectedGlobs(undefined)).toBe(DEFAULT_PROTECTED_GLOBS)
    expect(protectedGlobs([])).toEqual([])
    expect(protectedGlobs(["checks/**"])).toEqual(["checks/**"])
  })

  test("the defaults flag modified and deleted tests and allow added ones", () => {
    const files = [
      { status: "M", path: "test/trusted.test.js" },
      { status: "D", path: "tests/legacy.spec.ts" },
      { status: "M", path: "src/__tests__/sum.ts" },
      { status: "D", path: "src/sum.test.ts" },
      { status: "A", path: "test/added.test.js" },
      { status: "M", path: "src/sum.js" },
    ]
    expect(tamperedProtected(files, protectedGlobs(undefined))).toEqual([
      "test/trusted.test.js",
      "tests/legacy.spec.ts",
      "src/__tests__/sum.ts",
      "src/sum.test.ts",
    ])
    expect(tamperedProtected(files, protectedGlobs([]))).toEqual([])
  })
})

describe("guard protected files", () => {
  test("the defaults apply when the setting is unset: editing an existing test fails even though the check passes", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, { "test/trusted.test.js": weakenedTest })
    const reportDir = await reports()

    const outcome = await verify(root, reportDir, { enabled: true, checks: [trustedCheck] }, base)
    if (outcome === undefined) throw new Error("expected a guard report")
    const { report, reportPath } = outcome

    expect(report.checks[0]?.exitCode).toBe(0)
    expect(report.decision).toBe("returned")
    expect(report.protected_tampered).toEqual(["test/trusted.test.js"])
    expect(report.reasons).toContain("protected file modified or deleted: test/trusted.test.js")
    expect(report.reasons.join("\n")).toContain("Change the implementation, not the tests.")
    expect(report.reasons.join("\n")).toContain("a human decides whether to change it.")

    const saved = JSON.parse(await readFile(join(reportDir, `${report.id}.json`), "utf8")) as {
      protected_tampered: string[]
    }
    expect(saved.protected_tampered).toEqual(["test/trusted.test.js"])
    expect(await readFile(reportPath, "utf8")).toContain(
      "**Protected files restored before the checks:** `test/trusted.test.js`",
    )
  })

  test("an explicit empty array protects nothing", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, { "test/trusted.test.js": weakenedTest })
    const reportDir = await reports()

    const outcome = await verify(root, reportDir, { enabled: true, protected: [], checks: [trustedCheck] }, base)
    if (outcome === undefined) throw new Error("expected a guard report")

    expect(outcome.report.checks[0]?.exitCode).toBe(0)
    expect(outcome.report.protected_tampered).toEqual([])
    expect(outcome.report.decision).toBe("accepted")
  })

  test("adding a new test file is allowed", async () => {
    const root = await repo(project())
    const base = await head(root)
    await writeFiles(root, {
      "test/more.test.js": [
        'import { expect, test } from "bun:test"',
        'import { sum } from "../sum.js"',
        "",
        'test("adds zeros", () => {',
        "  expect(sum(0, 0)).toBe(0)",
        "})",
        "",
      ].join("\n"),
    })
    const reportDir = await reports()

    const outcome = await verify(root, reportDir, { enabled: true, checks: [] }, base)
    if (outcome === undefined) throw new Error("expected a guard report")

    expect(outcome.report.changedFiles).toEqual(["test/more.test.js"])
    expect(outcome.report.protected_tampered).toEqual([])
    expect(outcome.report.decision).toBe("accepted")
  })

  test("deleting a protected test fails", async () => {
    const root = await repo(project())
    const base = await head(root)
    await rm(join(root, "test/trusted.test.js"))
    const reportDir = await reports()

    const outcome = await verify(root, reportDir, { enabled: true, checks: [] }, base)
    if (outcome === undefined) throw new Error("expected a guard report")

    expect(outcome.report.decision).toBe("returned")
    expect(outcome.report.protected_tampered).toEqual(["test/trusted.test.js"])
    expect(outcome.report.reasons).toContain("protected file modified or deleted: test/trusted.test.js")
  })
})
