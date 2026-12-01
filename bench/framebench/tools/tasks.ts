import { readdir } from "node:fs/promises"
import { join } from "node:path"
import { excluded, id, json, record, root } from "./common"

export async function loadTasks() {
  const taskDir = join(root, "tasks")
  const directories = (await readdir(taskDir, { withFileTypes: true })).filter((entry) => entry.isDirectory())
  const tasks = await Promise.all(
    directories.map(async (entry) => {
      const task = record(await json(join(taskDir, entry.name, "task.json")))
      const speed = record(task.speed_target)
      const requirements = Array.isArray(task.requirements) ? task.requirements.map(record) : []
      const positive = (n: unknown): n is number => typeof n === "number" && Number.isFinite(n) && n > 0
      const integer = (n: unknown): n is number => positive(n) && Number.isInteger(n)
      const workers = (n: unknown): n is number => integer(n) && n <= 4
      const allowed = (path: unknown): path is string =>
        typeof path === "string" &&
        /^[-\w./]+$/.test(path) &&
        path
          .replace(/\/$/, "")
          .split("/")
          .every((p) => p && p !== "." && p !== ".." && !excluded.has(p))
      if (
        !id(task.id) ||
        task.id !== entry.name ||
        typeof task.title !== "string" ||
        !integer(task.issue) ||
        (task.tolerance !== "exact" &&
          !(typeof task.tolerance === "number" && Number.isFinite(task.tolerance) && task.tolerance >= 0)) ||
        !positive(speed.min_ratio) ||
        !workers(speed.threads) ||
        !Array.isArray(task.allowed_paths) ||
        !task.allowed_paths.every(allowed) ||
        requirements.length < 3 ||
        requirements.length > 5 ||
        requirements.some((req) => !id(req.id) || typeof req.description !== "string") ||
        new Set(requirements.map((req) => req.id)).size !== requirements.length ||
        (task.timing_threads !== undefined &&
          (!Array.isArray(task.timing_threads) || !task.timing_threads.every(workers)))
      )
        throw new Error(`Invalid task metadata: ${entry.name}`)
      return {
        id: task.id,
        title: task.title,
        issue: task.issue,
        tolerance: task.tolerance,
        speed_target: { min_ratio: speed.min_ratio, threads: speed.threads },
        timing_threads: [...new Set([speed.threads, ...((task.timing_threads as number[] | undefined) ?? [])])],
        allowed_paths: [...task.allowed_paths] as string[],
        requirements: requirements.map((req) => ({ id: req.id as string, description: req.description as string })),
        hidden: join(taskDir, entry.name, "hidden"),
      }
    }),
  )
  if (!tasks.length || new Set(tasks.map((task) => task.issue)).size !== tasks.length)
    throw new Error("Expected unique task issue numbers")
  return tasks.sort((a, b) => a.issue - b.issue)
}

export type Task = Awaited<ReturnType<typeof loadTasks>>[number]

export async function checkResult(path: string, task: Task) {
  const result = record(await json(path))
  const requirements = record(result.requirements)
  const correct = result.build_ok === true && task.requirements.every((req) => requirements[req.id] === true)
  if (
    result.task !== task.id ||
    typeof result.build_ok !== "boolean" ||
    result.correct !== correct ||
    !Array.isArray(result.failures) ||
    result.failures.some((x) => typeof x !== "string") ||
    Object.keys(requirements).length !== task.requirements.length ||
    task.requirements.some((req) => typeof requirements[req.id] !== "boolean")
  )
    throw new Error(`Invalid check result: ${task.id}`)
  return {
    build_ok: result.build_ok,
    correct,
    requirements: requirements as Record<string, boolean>,
    failures: result.failures as string[],
  }
}
