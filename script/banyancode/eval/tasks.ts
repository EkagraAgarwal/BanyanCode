import { readdir, stat } from "node:fs/promises"
import { join, relative } from "node:path"

export type CheckAnswer = {
  kind: "contains" | "regex"
  value: string
  flags?: string
}

export type Task = {
  id: string
  fixture: string
  prompt: string
  check?: string
  check_answer?: CheckAnswer
  expect_tools?: string[]
  forbid_tools?: string[]
  max_steps?: number
  protected?: string[]
  agent?: string
}

const KEYS = new Set([
  "id",
  "fixture",
  "prompt",
  "check",
  "check_answer",
  "expect_tools",
  "forbid_tools",
  "max_steps",
  "protected",
  "agent",
])

const ID = /^[a-zA-Z0-9][a-zA-Z0-9._-]*$/

export async function loadTasks(directory: string, fixtures: string, selector?: string): Promise<Task[]> {
  const files = (await readdir(directory)).filter((file) => file.endsWith(".json")).sort()
  const loaded: { task: Task; source: string }[] = []
  for (const file of files) {
    const source = join(directory, file)
    const text = await Bun.file(source).text()
    let value: unknown
    try {
      value = JSON.parse(text)
    } catch (error) {
      throw new Error(`invalid task ${source}: ${error instanceof Error ? error.message : String(error)}`)
    }
    loaded.push({ task: parseTask(value, source), source })
  }

  const ids = new Set<string>()
  for (const entry of loaded) {
    if (ids.has(entry.task.id)) throw new Error(`duplicate task id: ${entry.task.id}`)
    ids.add(entry.task.id)
    const fixture = join(fixtures, entry.task.fixture)
    const info = await stat(fixture).catch(() => undefined)
    if (!info?.isDirectory()) throw new Error(`invalid task ${entry.source}: fixture not found: ${entry.task.fixture}`)
  }

  if (!selector) return loaded.map((entry) => entry.task)

  const selected = new Set<string>()
  const unknown: string[] = []
  for (const item of selector.split(",").map((part) => part.trim()).filter(Boolean)) {
    const exact = loaded.find((entry) => entry.task.id === item)
    if (exact) {
      selected.add(exact.task.id)
      continue
    }
    const glob = new Bun.Glob(item)
    const matches = loaded.filter(
      (entry) =>
        glob.match(entry.task.id) || glob.match(relative(process.cwd(), entry.source).replaceAll("\\", "/")),
    )
    if (matches.length === 0) unknown.push(item)
    for (const match of matches) selected.add(match.task.id)
  }
  if (unknown.length > 0)
    throw new Error(
      `no tasks matched: ${unknown.join(", ")} (known: ${loaded.map((entry) => entry.task.id).join(", ")})`,
    )
  return loaded.filter((entry) => selected.has(entry.task.id)).map((entry) => entry.task)
}

export function parseTask(value: unknown, source: string): Task {
  if (!isRecord(value)) fail(source, "must be a JSON object")
  for (const key of Object.keys(value)) if (!KEYS.has(key)) fail(source, `unknown field "${key}"`)

  const id = text(source, value.id, "id")
  if (!ID.test(id)) fail(source, "id must match [a-zA-Z0-9][a-zA-Z0-9._-]*")
  const fixture = text(source, value.fixture, "fixture")
  if (fixture === "." || fixture === ".." || /[\\/]/.test(fixture)) fail(source, "fixture must be a directory name")
  const prompt = text(source, value.prompt, "prompt")
  const check = value.check === undefined ? undefined : text(source, value.check, "check")
  const checkAnswer = value.check_answer === undefined ? undefined : answer(source, value.check_answer)
  if (check === undefined && checkAnswer === undefined) fail(source, "needs a check or a check_answer")

  const expect = strings(source, value.expect_tools, "expect_tools")
  const forbid = strings(source, value.forbid_tools, "forbid_tools")
  const overlap = (expect ?? []).filter((tool) => (forbid ?? []).includes(tool))
  if (overlap.length > 0) fail(source, `tools both expected and forbidden: ${overlap.join(", ")}`)

  return {
    id,
    fixture,
    prompt,
    ...(check === undefined ? {} : { check }),
    ...(checkAnswer === undefined ? {} : { check_answer: checkAnswer }),
    ...(expect === undefined ? {} : { expect_tools: expect }),
    ...(forbid === undefined ? {} : { forbid_tools: forbid }),
    ...(value.max_steps === undefined ? {} : { max_steps: positive(source, value.max_steps, "max_steps") }),
    ...(value.protected === undefined ? {} : { protected: strings(source, value.protected, "protected") }),
    ...(value.agent === undefined ? {} : { agent: text(source, value.agent, "agent") }),
  }
}

function answer(source: string, value: unknown): CheckAnswer {
  if (!isRecord(value)) fail(source, "check_answer must be an object")
  for (const key of Object.keys(value)) if (!["kind", "value", "flags"].includes(key)) fail(source, `unknown check_answer field "${key}"`)
  const kind = value.kind
  if (kind !== "contains" && kind !== "regex") fail(source, "check_answer.kind must be contains or regex")
  const pattern = text(source, value.value, "check_answer.value")
  const flags = value.flags === undefined ? undefined : text(source, value.flags, "check_answer.flags", false)
  if (kind === "regex") {
    try {
      new RegExp(pattern, flags)
    } catch (error) {
      fail(source, `check_answer regex: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
  return { kind, value: pattern, ...(flags === undefined ? {} : { flags }) }
}

function text(source: string, value: unknown, field: string, trim = true): string {
  if (typeof value !== "string") fail(source, `${field} must be a string`)
  const result = trim ? value.trim() : value
  if (result.length === 0) fail(source, `${field} must not be empty`)
  return result
}

function strings(source: string, value: unknown, field: string): string[] | undefined {
  if (value === undefined) return undefined
  if (!Array.isArray(value)) fail(source, `${field} must be an array of strings`)
  return value.map((item) => text(source, item, field))
}

function positive(source: string, value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 1)
    fail(source, `${field} must be a positive integer`)
  return value
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
}

function fail(source: string, message: string): never {
  throw new Error(`invalid task ${source}: ${message}`)
}
