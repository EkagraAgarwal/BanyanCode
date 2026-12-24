import { describe, expect, test } from "bun:test"
import { LLMEvent } from "@opencode/ai/effect"
import { Agent } from "@opencode/core/agent"
import { Model } from "@opencode/core/model"
import { Provider } from "@opencode/core/provider"
import { SessionMessage } from "@opencode/core/session/message"
import { SessionRunnerRepeat } from "@opencode/core/session/runner/repeat"
import { DateTime } from "effect"

const created = DateTime.makeUnsafe(0)
const model = { id: Model.ID.make("model"), providerID: Provider.ID.make("provider") }

/** One assistant Step holding completed calls, each `[name, input, output]`. */
const step = (...calls: ReadonlyArray<readonly [string, Record<string, unknown>, string]>) =>
  SessionMessage.Assistant.make({
    id: SessionMessage.ID.create(),
    type: "assistant",
    agent: Agent.defaultID,
    model,
    content: calls.map(([name, input, output]) =>
      SessionMessage.AssistantTool.make({
        type: "tool",
        id: "call",
        name,
        state: { status: "completed", input, content: [{ type: "text", text: output }] },
        time: { created },
      }),
    ),
    time: { created, completed: created },
  })

const user = (text: string) =>
  SessionMessage.User.make({ id: SessionMessage.ID.create(), type: "user", text, time: { created } })

const call = (name: string, input: Record<string, unknown>) => LLMEvent.toolCall({ id: "call_now", name, input })

/** The model-visible text of the current call after the repeat check. */
const run = (
  history: ReadonlyArray<SessionMessage.Info>,
  name: string,
  input: Record<string, unknown>,
  output: string,
) =>
  SessionRunnerRepeat.completed(SessionRunnerRepeat.streak(history), call(name, input), {
    content: [{ type: "text", text: output }],
  }).content.flatMap((item) => (item.type === "text" ? [item.text] : []))

const read = { filePath: "src/a.ts" }

describe("SessionRunnerRepeat", () => {
  test("notes the third identical call with an identical result", () => {
    const history = [user("Fix it"), step(["read", read, "line 1"]), step(["read", read, "line 1"])]

    const [text] = run(history, "read", read, "line 1")

    expect(text).toStartWith("line 1\n\n[Repeated call: you have made this exact call 3 times in a row")
    expect(run(history.slice(0, 2), "read", read, "line 1")).toEqual(["line 1"])
  })

  test("keeps counting past a stored note", () => {
    const [noted] = run([step(["read", read, "line 1"]), step(["read", read, "line 1"])], "read", read, "line 1")
    const history = [step(["read", read, "line 1"]), step(["read", read, "line 1"]), step(["read", read, noted])]

    expect(run(history, "read", read, "line 1")[0]).toContain("this exact call 4 times in a row")
  })

  test("matches inputs whose keys are in a different order", () => {
    const history = [
      step(["grep", { pattern: "a", path: "src" }, "none"]),
      step(["grep", { path: "src", pattern: "a" }, "none"]),
    ]

    expect(run(history, "grep", { pattern: "a", path: "src" }, "none")[0]).toContain("3 times")
  })

  test("does not note identical calls whose result changed", () => {
    expect(
      run(
        [step(["bash", { command: "ls" }, "a"]), step(["bash", { command: "ls" }, "b"])],
        "bash",
        { command: "ls" },
        "c",
      ),
    ).toEqual(["c"])
    expect(
      run(
        [step(["bash", { command: "ls" }, "a"]), step(["bash", { command: "ls" }, "a"])],
        "bash",
        { command: "ls" },
        "b",
      ),
    ).toEqual(["b"])
  })

  test("a different call or user input in between starts a new count", () => {
    const repeated = step(["read", read, "line 1"])

    expect(
      run([repeated, step(["read", read, "line 1"], ["glob", { pattern: "*" }, "a.ts"])], "read", read, "line 1"),
    ).toEqual(["line 1"])
    expect(run([repeated, step(["read", read, "line 1"]), user("Read it again")], "read", read, "line 1")).toEqual([
      "line 1",
    ])
  })

  test("never notes the gateway's deliberate repeat for raw text", () => {
    const swapped = step(["read", read, "[gateway: read -> outline. Repeat this read for raw text.]"])

    // The repeat that gets the raw text, and one more raw read after it, both stay plain.
    expect(run([swapped], "read", read, "line 1")).toEqual(["line 1"])
    expect(run([swapped, step(["read", read, "line 1"])], "read", read, "line 1")).toEqual(["line 1"])
  })

  test("notes a call that keeps failing with the same error", () => {
    const failing = () =>
      SessionMessage.Assistant.make({
        id: SessionMessage.ID.create(),
        type: "assistant",
        agent: Agent.defaultID,
        model,
        content: [
          SessionMessage.AssistantTool.make({
            type: "tool",
            id: "call",
            name: "edit",
            state: {
              status: "error",
              input: { oldString: "x" },
              error: { type: "tool.execution", message: "oldString not found" },
            },
            time: { created },
          }),
        ],
        time: { created, completed: created },
      })
    const streak = SessionRunnerRepeat.streak([failing(), failing()])
    const error = { type: "tool.execution" as const, message: "oldString not found" }

    expect(SessionRunnerRepeat.failed(streak, call("edit", { oldString: "x" }), error).message).toContain("3 times")
    expect(SessionRunnerRepeat.failed(streak, call("edit", { oldString: "y" }), error)).toBe(error)
  })
})
