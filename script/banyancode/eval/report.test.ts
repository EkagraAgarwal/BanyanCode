import { describe, expect, test } from "bun:test"
import { emptyTokens } from "./events"
import { answerMatches, formatTable, resultsDocument, summarize, type ArmResult, type RunResult } from "./report"
import type { Task } from "./tasks"

const task: Task = { id: "alpha", fixture: "ts-clean", prompt: "Do the thing.", check: "bun test" }

function run(overrides: Partial<RunResult> = {}): RunResult {
  return {
    repeat: 1,
    pass: true,
    exitCode: 0,
    timedOut: false,
    durationMs: 1000,
    steps: 2,
    toolsUsed: ["read", "edit"],
    toolCalls: [],
    tokens: { ...emptyTokens(), input: 100, total: 100 },
    check: null,
    answer: null,
    missingTools: [],
    forbiddenTools: [],
    changedProtected: [],
    maxSteps: null,
    ...overrides,
  }
}

function arm(tasks: ArmResult["tasks"]): ArmResult {
  return { name: "default", config: {}, tasks }
}

describe("summarize", () => {
  test("counts passes and takes medians", () => {
    const summary = summarize(
      arm([
        {
          task,
          runs: [
            run({ repeat: 1, pass: true, durationMs: 1000, tokens: { ...emptyTokens(), total: 100 } }),
            run({ repeat: 2, pass: false, durationMs: 3000, tokens: { ...emptyTokens(), total: 300 } }),
          ],
        },
      ]),
    )
    expect(summary).toEqual({
      runs: 2,
      passed: 1,
      passAt1: 0.5,
      medianTokens: 200,
      medianSteps: 2,
      medianMs: 2000,
      inBudget: summary.inBudget,
      medianFreshInput: 0,
    })
    expect(summary.inBudget).toBeLessThanOrEqual(2)
  })
})

describe("formatTable", () => {
  test("prints pass@1, one row per task and the mismatch notes", () => {
    const table = formatTable(
      [
        arm([
          { task, runs: [run()] },
          {
            task: { ...task, id: "beta" },
            runs: [
              run({
                repeat: 1,
                pass: false,
                missingTools: ["repo"],
                changedProtected: ["tests/a.test.ts"],
                check: { command: "bun test", exitCode: 1, timedOut: false, durationMs: 5, output: "fail" },
              }),
            ],
          },
        ]),
      ],
      { model: "provider/model", agent: "build", bin: "banyancode", repeat: 1 },
    )
    expect(table).toContain("model provider/model")
    expect(table).toContain("arm default  pass@1 1/2 (50.0%)")
    expect(table).toContain("alpha")
    expect(table).toContain("beta")
    expect(table).toContain("notes:")
    expect(table).toContain("beta #1: missing expected tools: repo")
    expect(table).toContain("beta #1: changed protected files: tests/a.test.ts")
    expect(table).toContain("beta #1: check exited 1: bun test")
  })
})

describe("answerMatches", () => {
  test("supports contains and regex checks", () => {
    expect(answerMatches({ kind: "contains", value: "report.ts" }, "see report.ts")).toBe(true)
    expect(answerMatches({ kind: "contains", value: "cart.ts" }, "see report.ts")).toBe(false)
    expect(answerMatches({ kind: "regex", value: "summarize[\\s\\S]*report\\.ts", flags: "i" }, "Summarize in REPORT.ts")).toBe(
      true,
    )
  })
})

describe("resultsDocument", () => {
  test("keeps the task metadata, config and summary", () => {
    const document = resultsDocument([arm([{ task, runs: [run()] }])], {
      model: "provider/model",
      agent: "build",
      bin: "banyancode",
      repeat: 1,
    })
    expect(document.arms[0]?.config).toEqual({})
    expect(document.arms[0]?.summary.passAt1).toBe(1)
    expect(document.arms[0]?.tasks[0]?.task).toEqual(task)
    expect(document.arms[0]?.tasks[0]?.runs).toHaveLength(1)
  })
})
