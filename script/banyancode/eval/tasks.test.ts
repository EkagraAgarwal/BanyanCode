import { afterAll, describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { loadTasks, parseTask } from "./tasks"

const roots: string[] = []

afterAll(async () => {
  await Promise.all(roots.map((root) => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 })))
})

async function workspace() {
  const root = await mkdtemp(join(tmpdir(), "banyancode-eval-tasks-"))
  roots.push(root)
  await mkdir(join(root, "tasks"), { recursive: true })
  await mkdir(join(root, "fixtures", "tiny"), { recursive: true })
  return root
}

async function writeTask(root: string, file: string, value: unknown) {
  await Bun.write(join(root, "tasks", file), JSON.stringify(value, null, 2))
}

const valid = {
  id: "tiny-fix",
  fixture: "tiny",
  prompt: "Fix the bug.",
  check: "bun test",
  expect_tools: ["read", "edit"],
  max_steps: 5,
  protected: ["tests/**"],
}

describe("parseTask", () => {
  test("keeps the optional fields it was given", () => {
    expect(parseTask(valid, "valid.json")).toEqual(valid)
  })

  test("accepts an explanation task with only a check_answer", () => {
    expect(
      parseTask(
        {
          id: "explain",
          fixture: "tiny",
          prompt: "Which function calls mean?",
          check_answer: { kind: "regex", value: "average", flags: "i" },
        },
        "explain.json",
      ),
    ).toMatchObject({ id: "explain", check_answer: { kind: "regex", value: "average", flags: "i" } })
  })

  test("rejects missing and unknown fields", () => {
    expect(() => parseTask({ ...valid, extra: true }, "x.json")).toThrow('unknown field "extra"')
    expect(() => parseTask({ ...valid, check: undefined }, "x.json")).toThrow("needs a check or a check_answer")
    expect(() => parseTask({ ...valid, id: "bad id" }, "x.json")).toThrow("id must match")
    expect(() => parseTask({ ...valid, fixture: "../tiny" }, "x.json")).toThrow("fixture must be a directory name")
    expect(() => parseTask({ ...valid, max_steps: 0 }, "x.json")).toThrow("max_steps must be a positive integer")
    expect(() => parseTask({ ...valid, expect_tools: ["read"], forbid_tools: ["read"] }, "x.json")).toThrow(
      "tools both expected and forbidden",
    )
    expect(() =>
      parseTask({ ...valid, check: undefined, check_answer: { kind: "regex", value: "[" } }, "x.json"),
    ).toThrow("check_answer regex")
  })
})

describe("loadTasks", () => {
  test("loads every task in file order", async () => {
    const root = await workspace()
    await writeTask(root, "b.json", { ...valid, id: "b-task" })
    await writeTask(root, "a.json", { ...valid, id: "a-task" })
    const tasks = await loadTasks(join(root, "tasks"), join(root, "fixtures"))
    expect(tasks.map((task) => task.id)).toEqual(["a-task", "b-task"])
    expect(tasks[0]).toEqual({ ...valid, id: "a-task" })
  })

  test("selects by exact id and by glob", async () => {
    const root = await workspace()
    await writeTask(root, "a.json", { ...valid, id: "clean-alpha" })
    await writeTask(root, "b.json", { ...valid, id: "broken-beta" })
    const tasks = join(root, "tasks")
    const fixtures = join(root, "fixtures")
    expect((await loadTasks(tasks, fixtures, "clean-alpha")).map((task) => task.id)).toEqual(["clean-alpha"])
    expect((await loadTasks(tasks, fixtures, "clean-*")).map((task) => task.id)).toEqual(["clean-alpha"])
    expect((await loadTasks(tasks, fixtures, "clean-*,broken-*")).map((task) => task.id)).toEqual([
      "clean-alpha",
      "broken-beta",
    ])
    await expect(loadTasks(tasks, fixtures, "missing-*")).rejects.toThrow("no tasks matched: missing-*")
  })

  test("rejects duplicate ids and unknown fixtures", async () => {
    const root = await workspace()
    await writeTask(root, "a.json", { ...valid, id: "same" })
    await writeTask(root, "b.json", { ...valid, id: "same" })
    await expect(loadTasks(join(root, "tasks"), join(root, "fixtures"))).rejects.toThrow("duplicate task id: same")

    await rm(join(root, "tasks", "b.json"))
    await writeTask(root, "c.json", { ...valid, id: "other", fixture: "absent" })
    await expect(loadTasks(join(root, "tasks"), join(root, "fixtures"))).rejects.toThrow("fixture not found: absent")
  })
})
