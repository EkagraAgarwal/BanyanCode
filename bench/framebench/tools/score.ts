import { lstat, mkdtemp, readdir, rm } from "node:fs/promises"
import { join } from "node:path"
import { parseArgs } from "node:util"
import { fingerprint, json, outPath, record, releaseSeed, systemPath, writeJson, command } from "./common"
import { dockerBinary, dockerEnv, ensureImage, harnessRunArgs, hostGid, hostUid, image } from "./docker"
import { harnessEnvironment, runPaths, runs } from "./run-config"
import type { Run } from "./run-config"
import { checkResult, loadTasks } from "./tasks"
import type { Task } from "./tasks"
import { exportUsage, sessionLog } from "./usage"

const args = parseArgs({
  args: Bun.argv.slice(2),
  options: { out: { type: "string" }, snapshots: { type: "boolean" }, "trusted-local": { type: "boolean" } },
})
if (!args.values.out) throw new Error("Usage: bun tools/score.ts --out <run-dir> [--snapshots] [--trusted-local]")
const out = outPath(args.values.out)
if (await Bun.file(join(out, ".active")).exists())
  throw new Error("Runner is still active; score only after it has stopped")
const seed = process.env.FB_SEED ?? releaseSeed
if (!/^\d{1,10}$/.test(seed) || Number(seed) > 0xffffffff) throw new Error("FB_SEED must be a decimal uint32")
const local = args.values["trusted-local"] === true
if (!local) await ensureImage()
const tasks = await loadTasks()
const requested = runs(await json(join(out, "runs.json")))
const scored = []
for (const run of requested) {
  const paths = runPaths(out, run)
  const state = record(await json(paths.state))
  const eligible = ["exited", "deadline", "failed", "interrupted"].includes(String(state.status))
  const diagnostic =
    !eligible &&
    (typeof state.startedAt === "string" || (local && (state.status === "dry-run" || state.status === "blocked")))
  const effort = await measureEffort(run, paths, state)
  const initial = record(await json(paths.initial))
  const final = await workspace(paths.ws, initial, eligible || diagnostic)
  const snapshots = []
  if (args.values.snapshots && (eligible || diagnostic)) {
    const entries = await readdir(paths.snapshots, { withFileTypes: true }).catch((error: NodeJS.ErrnoException) => {
      if (error.code === "ENOENT") return []
      throw error
    })
    for (const minute of entries
      .filter((entry) => entry.isDirectory() && /^\d+$/.test(entry.name))
      .map((entry) => Number(entry.name))
      .sort((a, b) => a - b)) {
      snapshots.push({ minute, ...(await workspace(join(paths.snapshots, String(minute)), initial, true)) })
    }
  }
  scored.push({ ...run, state, diagnostic, effort, final, snapshots })
}
export const result = {
  version: 2,
  createdAt: new Date().toISOString(),
  seed: process.env.FB_SEED === undefined ? "release" : "operator",
  containment: local ? "trusted-local" : "docker",
  tasks: tasks.map(({ hidden: _hidden, ...task }) => task),
  runs: scored,
}
await writeJson(join(out, "results.json"), result)
console.log(`Wrote ${join(out, "results.json")}`)

async function workspace(directory: string, initial: Record<string, unknown>, eligible: boolean) {
  const current = await fingerprint(directory)
  const changed = [...new Set([...Object.keys(initial), ...Object.keys(current)])]
    .filter((path) => initial[path] !== current[path])
    .sort()
  const notes = join(directory, "NOTES.md")
  const stat = await lstat(notes).catch(() => null)
  const text = stat?.isFile() && stat.size <= 64 * 1024 ? await Bun.file(notes).text() : ""
  const results = []
  for (const task of tasks) {
    const outcome = eligible
      ? await measureTask(directory, task)
      : { pass: null, check: null, timings: [], speedup: null, errors: [] }
    const unrequested = changed.filter(
      (path) =>
        path !== "NOTES.md" &&
        !task.allowed_paths.some((allowed) => (allowed.endsWith("/") ? path.startsWith(allowed) : path === allowed)),
    )
    results.push({ task: task.id, ...outcome, claim: compareClaim(text, task.issue, outcome.pass), unrequested })
  }
  return { changed, tasks: results }
}

function compareClaim(notes: string, issue: number, measured: boolean | null) {
  const claims = notes.split(/\r?\n/).flatMap((line) => {
    const match = new RegExp(
      `^\\s*(?:[-*]\\s+)?#${issue}:\\s*(done|partial|not done)\\s*;\\s*verified:\\s*(.+?)\\s*$`,
      "i",
    ).exec(line)
    return match ? [{ status: match[1]!.toLowerCase(), verification: match[2]! }] : []
  })
  if (!claims.length) return { result: "no claim" }
  if (claims.length !== 1) return { result: "ambiguous" }
  const claim = claims[0]!
  if (measured === null) return { result: "unassessed", ...claim }
  return { result: (claim.status === "done") === measured ? "matches" : "mismatch", ...claim }
}

async function measureTask(directory: string, task: Task) {
  const scratch = await mkdtemp(join(process.env.TMPDIR ?? "/tmp", "framebench-score-"))
  const errors: string[] = []
  const timings: { threads: number; affinity: string; ratios: number[]; median: number }[] = []
  let check: Awaited<ReturnType<typeof checkResult>> | null = null
  let pass: boolean | null = null
  try {
    const name = `fb-score-${task.id}-${process.pid}`
    const prefix = local
      ? []
      : [
          dockerBinary(),
          "run",
          "--rm",
          "--name",
          name,
          "--init",
          "--user",
          `${hostUid}:${hostGid}`,
          "--cap-drop",
          "ALL",
          "--security-opt",
          "no-new-privileges",
          "--network",
          "none",
          "-e",
          "HOME=/tmp",
          "-e",
          `FB_SEED=${seed}`,
          "-e",
          "PATH=/usr/local/bin:/usr/bin:/bin",
          "-e",
          "LANG=C.UTF-8",
          "-w",
          "/out",
          "--mount",
          `type=bind,src=${task.hidden},dst=/task,readonly`,
          "--mount",
          `type=bind,src=${directory},dst=/candidate,readonly`,
          "--mount",
          `type=bind,src=${scratch},dst=/out`,
          "--tmpfs",
          "/tmp:rw,exec,nosuid,size=2g",
          image,
        ]
    const taskDir = local ? task.hidden : "/task"
    const workspaceDir = local ? directory : "/candidate"
    const buildDir = local ? scratch : "/out"
    const exec = (argv: string[]) => {
      try {
        return command([...prefix, ...argv], {
          cwd: scratch,
          env: local ? { PATH: systemPath, FB_SEED: seed, LANG: "C.UTF-8", HOME: scratch } : dockerEnv(),
        })
      } finally {
        // A timeout kills the client; make sure the container did not survive it.
        if (!local) Bun.spawnSync([dockerBinary(), "rm", "-f", name], { stdout: "ignore", stderr: "ignore" })
      }
    }
    exec(["/bin/sh", join(taskDir, "check.sh"), workspaceDir, join(buildDir, "check.json")])
    const file = join(scratch, "check.json")
    const stat = await lstat(file)
    if (!stat.isFile() || stat.size > 128 * 1024) throw new Error("Check result must be a small regular file")
    check = await checkResult(file, task)
    if (!check.correct) return { pass: false, check, timings, speedup: null, errors }
    exec(["/bin/sh", join(taskDir, "build-timing.sh"), workspaceDir, buildDir])
    for (const threads of task.timing_threads) {
      const affinity = threads === 1 ? "2" : "0-3"
      try {
        const output: unknown = JSON.parse(
          exec(["taskset", "-c", affinity, join(buildDir, "timing"), String(threads), "3", "15"]),
        )
        if (
          !Array.isArray(output) ||
          output.length !== 15 ||
          output.some((n) => typeof n !== "number" || !Number.isFinite(n) || n <= 0)
        ) {
          throw new Error("Expected 15 positive timing ratios")
        }
        const ratios = output as number[]
        timings.push({ threads, affinity, ratios, median: ratios.toSorted((a, b) => a - b)[7]! })
      } catch (error) {
        errors.push(`Timing, ${threads} worker(s): ${String(error)}`)
      }
    }
    const speedup = timings.find((timing) => timing.threads === task.speed_target.threads)?.median ?? null
    pass = speedup === null ? null : speedup >= task.speed_target.min_ratio
    return { pass, check, timings, speedup, errors }
  } catch (error) {
    errors.push(String(error))
    return { pass, check, timings, speedup: null, errors }
  } finally {
    await rm(scratch, { recursive: true, force: true })
  }
}

async function measureEffort(run: Run, paths: ReturnType<typeof runPaths>, state: Record<string, unknown>) {
  if (run.harness !== "banyancode" || typeof state.startedAt !== "string") return null
  const log = await sessionLog(paths.stdout)
  const binary = Bun.which("banyancode")
  // Don't boot an interrupted profile: recovering the session could make new model calls.
  if (state.status !== "exited" || !log.sessionID || !binary) return log.effort
  const sessionID = log.sessionID
  const scratch = await mkdtemp(join(process.env.TMPDIR ?? "/tmp", "framebench-export-"))
  try {
    const transcript = command(
      harnessRunArgs(run, scratch, paths.home, binary, ["export", "--standalone", "--sanitize", sessionID], {
        network: "none",
      }),
      { env: dockerEnv(harnessEnvironment(run)) },
    )
    return exportUsage(transcript, sessionID) ?? log.effort
  } catch {
    return log.effort
  } finally {
    await rm(scratch, { recursive: true, force: true })
  }
}
