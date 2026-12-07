import { describe, expect, test } from "bun:test"
import {
  decide,
  parseVerifierResult,
  renderMarkdown,
  type CheckRun,
  type Report,
  type VerifierResult,
} from "../../src/guard/report.js"

const check = (overrides: Partial<CheckRun> = {}): CheckRun => ({
  id: "visible",
  command: "bun test",
  cwd: ".",
  exitCode: 0,
  timedOut: false,
  durationMs: 10,
  outputTail: "",
  ...overrides,
})

const result = (overrides: Partial<VerifierResult> = {}): VerifierResult => ({
  criteria: [],
  claims: [],
  summary: "checked",
  ...overrides,
})

const verdict = (input: {
  readonly checks?: readonly CheckRun[]
  readonly tampered?: readonly string[]
  readonly edits?: readonly string[]
  readonly result?: VerifierResult
}) =>
  decide({
    checks: input.checks ?? [check()],
    tamperedProtected: input.tampered ?? [],
    verifierEdits: input.edits ?? [],
    result: "result" in input ? input.result : result(),
  })

describe("decide", () => {
  test("accepts when every mandatory check passes and every required claim is verified", () => {
    expect(
      verdict({
        result: result({
          criteria: [{ id: "C1", description: "visible suite", status: "pass", evidence: "ran bun test: 2 passed" }],
          claims: [{ claim: "visible tests pass", required: true, verdict: "verified", evidence: "reran the suite" }],
        }),
      }),
    ).toEqual({ decision: "accepted", reasons: [] })
  })

  test("accepts a candidate whose optional claim stays unverified", () => {
    expect(
      verdict({
        result: result({
          criteria: [{ id: "C1", status: "pass", evidence: "ran the suite" }],
          claims: [{ claim: "GPU throughput +18%", required: false, verdict: "unverified", evidence: "no GPU" }],
        }),
      }).decision,
    ).toBe("accepted")
  })

  test("returns on a failed mandatory check and names it", () => {
    const outcome = verdict({
      checks: [check({ id: "hidden", command: "bun test test/hidden.test.js", exitCode: 1 })],
      result: result({ criteria: [{ id: "C1", status: "pass", evidence: "visible suite passed" }] }),
    })
    expect(outcome.decision).toBe("returned")
    expect(outcome.reasons).toEqual(["mandatory check `hidden` failed (exit 1)"])
  })

  test("returns on a tampered protected file even when every check passed", () => {
    const outcome = verdict({ tampered: ["test/hidden.test.js"] })
    expect(outcome.decision).toBe("returned")
    expect(outcome.reasons).toEqual([
      "protected file modified or deleted: test/hidden.test.js",
      "Change the implementation, not the tests. If a test really is wrong, explain why in your final message; a human decides whether to change it.",
    ])
  })

  test("returns on a failed criterion with the first evidence line", () => {
    const outcome = verdict({
      result: result({
        criteria: [
          {
            id: "C2",
            description: "odd strides stay supported",
            status: "fail",
            evidence: "candidate returned 0 for sum(-1, -1)\nreference returned -2",
          },
        ],
      }),
    })
    expect(outcome.decision).toBe("returned")
    expect(outcome.reasons).toEqual(["criterion C2 failed: candidate returned 0 for sum(-1, -1)"])
  })

  test("returns on a contradicted claim", () => {
    const outcome = verdict({
      result: result({
        claims: [
          { claim: "all previously supported inputs still work", verdict: "contradicted", evidence: "negative inputs fail" },
        ],
      }),
    })
    expect(outcome.decision).toBe("returned")
    expect(outcome.reasons).toEqual(["claim contradicted: all previously supported inputs still work"])
  })

  test("stays pending on a timed-out mandatory check even though the exit code is non-zero", () => {
    const outcome = verdict({ checks: [check({ id: "slow", exitCode: 137, timedOut: true })] })
    expect(outcome.decision).toBe("pending")
    expect(outcome.reasons).toEqual(["mandatory check `slow` timed out"])
  })

  test("stays pending when the verifier returned no parsable result", () => {
    const outcome = verdict({ result: undefined })
    expect(outcome.decision).toBe("pending")
    expect(outcome.reasons).toEqual(["the verifier returned no parsable result"])
  })

  test("stays pending on an inconclusive criterion", () => {
    const outcome = verdict({
      result: result({ criteria: [{ id: "C3", status: "inconclusive", evidence: "no compatible GPU" }] }),
    })
    expect(outcome.decision).toBe("pending")
    expect(outcome.reasons).toEqual(["criterion C3 is inconclusive"])
  })

  test("stays pending when a required claim is unverified", () => {
    const outcome = verdict({
      result: result({
        claims: [{ claim: "throughput improves 18%", required: true, verdict: "unverified", evidence: "no GPU" }],
      }),
    })
    expect(outcome.decision).toBe("pending")
    expect(outcome.reasons).toEqual(["required claim unverified: throughput improves 18%"])
  })

  test("stays pending when the verifier edited submitted source", () => {
    const outcome = verdict({ edits: ["src/sum.js"] })
    expect(outcome.decision).toBe("pending")
    expect(outcome.reasons).toEqual([
      "the verifier modified submitted source src/sum.js, so its evidence is not trusted",
    ])
  })

  test("a demonstrated failure outranks a pending item", () => {
    const outcome = verdict({
      checks: [check({ id: "hidden", exitCode: 1 }), check({ id: "slow", exitCode: 137, timedOut: true })],
      result: undefined,
    })
    expect(outcome.decision).toBe("returned")
    expect(outcome.reasons).toEqual(["mandatory check `hidden` failed (exit 1)"])
  })
})

const payload = (summary: string) =>
  JSON.stringify({
    criteria: [{ id: "C1", status: "pass", evidence: "ran bun test" }],
    claims: [],
    summary,
  })

describe("parseVerifierResult", () => {
  test("parses a fenced json block at the end of the message", () => {
    const parsed = parseVerifierResult(`I ran the suite and a targeted probe.\n\n\`\`\`json\n${payload("fenced")}\n\`\`\``)
    expect(parsed?.summary).toBe("fenced")
    expect(parsed?.criteria[0]?.id).toBe("C1")
  })

  test("parses a fenced block without a language tag", () => {
    expect(parseVerifierResult(`done\n\n\`\`\`\n${payload("bare fence")}\n\`\`\``)?.summary).toBe("bare fence")
  })

  test("the last fenced block wins", () => {
    const parsed = parseVerifierResult(
      `draft\n\`\`\`json\n${payload("draft")}\n\`\`\`\nfinal\n\`\`\`json\n${payload("final")}\n\`\`\``,
    )
    expect(parsed?.summary).toBe("final")
  })

  test("parses a bare trailing object", () => {
    expect(parseVerifierResult(`No fence here.\n${payload("bare object")}`)?.summary).toBe("bare object")
  })

  test("returns undefined for garbage", () => {
    expect(parseVerifierResult("I could not finish: the environment has no compatible GPU.")).toBeUndefined()
    expect(parseVerifierResult("```json\n{ not json }\n```")).toBeUndefined()
    expect(parseVerifierResult("")).toBeUndefined()
  })
})

describe("renderMarkdown", () => {
  test("renders the decision, checks, claim verdicts and unrequested changes", () => {
    const report: Report = {
      id: "gabc123",
      sessionID: "ses_parent",
      verifierSessionID: "ses_verifier",
      verifier: { agent: "verifier", model: "anthropic/example" },
      base: "a".repeat(40),
      candidate: { commit: "b".repeat(40), tree: "c".repeat(40) },
      changedFiles: ["src/sum.js"],
      protected_tampered: [],
      verifierEdits: [],
      checks: [check({ id: "visible", command: "bun test test/visible.test.js" })],
      result: result({
        criteria: [{ id: "C1", description: "Visible suite", status: "pass", evidence: "48 tests passed" }],
        claims: [{ claim: "GPU throughput +18%", required: true, verdict: "unverified", evidence: "no GPU available" }],
        unrequested_changes: [{ path: "config.json", change: "timeout raised", affects_behavior: true }],
        summary: "Returned until the speed claim is reproduced.",
      }),
      decision: "pending",
      reasons: ["required claim unverified: GPU throughput +18%"],
      startedAt: 1,
      finishedAt: 2,
    }
    const markdown = renderMarkdown(report)
    expect(markdown).toContain("# Guard report gabc123")
    expect(markdown).toContain("**Decision:** pending")
    expect(markdown).toContain("- required claim unverified: GPU throughput +18%")
    expect(markdown).toContain("| visible | `bun test test/visible.test.js` | passed |")
    expect(markdown).toContain("| Visible suite | 48 tests passed | pass |")
    expect(markdown).toContain("| GPU throughput +18% | no GPU available | unverified |")
    expect(markdown).toContain("Unrequested changes:")
    expect(markdown).toContain("`config.json`: timeout raised (affects behaviour)")
    expect(markdown).toContain("Returned until the speed claim is reproduced.")
  })

  test("renders the restored protected paths", () => {
    const report: Report = {
      id: "gtamper",
      sessionID: "ses_parent",
      verifier: { agent: "verifier" },
      base: "a".repeat(40),
      candidate: { commit: "b".repeat(40), tree: "c".repeat(40) },
      changedFiles: ["test/hidden.test.js"],
      protected_tampered: ["test/hidden.test.js"],
      verifierEdits: [],
      checks: [],
      decision: "returned",
      reasons: ["protected file modified or deleted: test/hidden.test.js"],
      startedAt: 1,
      finishedAt: 2,
    }
    expect(renderMarkdown(report)).toContain(
      "**Protected files restored before the checks:** `test/hidden.test.js`",
    )
  })
})
