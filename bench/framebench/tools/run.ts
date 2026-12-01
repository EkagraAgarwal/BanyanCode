import { mkdir, realpath, rm } from "node:fs/promises"
import { dirname, join } from "node:path"
import { parseArgs } from "node:util"
import { fingerprint, json, outPath, shellQuote, writeJson } from "./common"
import {
  buildArgv,
  containerName,
  dockerBinary,
  dockerEnv,
  dockerProbe,
  ensureImage,
  harnessRunArgs,
  harnessVersion,
  seedHome,
} from "./docker"
import { sessionLog } from "./usage"
import { render } from "./render"
import { harnessArgs, harnessEnvironment, harnessHome, runPaths, runs } from "./run-config"
import type { Run, RunState } from "./run-config"

const args = parseArgs({
  args: Bun.argv.slice(2),
  allowPositionals: true,
  options: {
    out: { type: "string" },
    hours: { type: "string" },
    "dry-run": { type: "boolean" },
    smoke: { type: "boolean" },
  },
})
const hours = Number(args.values.hours ?? 1)
if (!args.values.out || args.positionals.length !== 1 || !Number.isFinite(hours) || hours < 1 || hours > 3) {
  throw new Error("Usage: bun tools/run.ts <runs.json> --out <new-dir> [--hours <1-3>] [--dry-run | --smoke]")
}
if (args.values["dry-run"] && args.values.smoke) throw new Error("Choose --dry-run or --smoke, not both")
const requested = runs(await json(outPath(args.positionals[0]!)))
const out = outPath(args.values.out)
const budget = args.values.smoke ? 5 * 60_000 : hours * 3_600_000
await mkdir(dirname(out), { recursive: true })
await mkdir(out, { mode: 0o700 })
await Bun.write(join(out, ".active"), `${process.pid}\n`)
await writeJson(join(out, "runs.json"), requested)
const stopped = new AbortController()
const interrupt = () => stopped.abort()
process.on("SIGINT", interrupt)
process.on("SIGTERM", interrupt)

try {
  if (!args.values["dry-run"]) await ensureImage()
  // Complete setup for all cells before launching any harness.
  const prepared = await Promise.all(requested.map(prepare))
  const states = await Promise.all(prepared.map((cell) => execute(cell)))
  if (stopped.signal.aborted || states.some((status) => status === "blocked" || status === "failed"))
    process.exitCode = 1
} finally {
  process.off("SIGINT", interrupt)
  process.off("SIGTERM", interrupt)
  await rm(join(out, ".active"))
}

async function prepare(run: Run) {
  const paths = runPaths(out, run)
  await render(run.arm, paths.ws)
  await writeJson(paths.initial, await fingerprint(paths.ws))
  await Promise.all([Bun.write(paths.stdout, ""), Bun.write(paths.stderr, "")])
  await Promise.all(
    harnessHome(run.harness).dirs.map((dir) => mkdir(join(paths.home, dir), { recursive: true, mode: 0o700 })),
  )
  const found = run.binary ?? Bun.which(run.harness)
  if (!found) return { run, paths, found: null, binary: `/usr/bin/${run.harness}` }
  return { run, paths, found, binary: await realpath(found) }
}

async function execute(cell: Awaited<ReturnType<typeof prepare>>) {
  const { run, paths, found, binary } = cell
  const state: RunState = {
    status: "blocked",
    startedAt: null,
    stoppedAt: "",
    exitCode: null,
    signal: null,
    sessionID: null,
    snapshots: [],
    errors: [],
  }
  try {
    if (!found) {
      state.status = "skipped"
      state.errors.push(`${run.harness} not installed; skipping ${run.id}`)
      return state.status
    }
    const argv = harnessRunArgs(run, paths.ws, paths.home, binary, harnessArgs(run))
    if (args.values["dry-run"]) {
      state.status = "dry-run"
      if (!found) console.warn(`${run.id}: ${run.harness} not installed; showing planned command`)
      console.log(`# one-time image build\n${buildArgv().map(shellQuote).join(" ")}`)
      console.log(`${run.id}: ${argv.map(shellQuote).join(" ")}`)
      return state.status
    }
    if (!Bun.which("rsync")) throw new Error("rsync not installed")
    // Fail closed: a probe failure means no harness starts and no unsandboxed fallback exists.
    await Bun.write(join(paths.dir, "sandbox-probe.log"), await dockerProbe(run, paths.ws, paths.home, binary))
    await seedHome(run, paths.home)
    await Bun.write(
      join(paths.dir, "harness-version.log"),
      (await harnessVersion(run, paths.ws, paths.home, binary)) + "\n",
    )
    if (stopped.signal.aborted) {
      state.status = "interrupted"
      return state.status
    }
    const name = containerName(run)
    const start = performance.now()
    state.startedAt = new Date().toISOString()
    const child = Bun.spawn(argv, {
      env: dockerEnv(harnessEnvironment(run)),
      stdin: "ignore",
      stdout: Bun.file(paths.stdout),
      stderr: Bun.file(paths.stderr),
    })
    let outcome: "deadline" | "interrupted" | undefined
    const kill = (cause: "deadline" | "interrupted") => {
      if (child.exitCode !== null || child.signalCode !== null) return
      outcome = cause
      Bun.spawn([dockerBinary(), "kill", name], { stdout: "ignore", stderr: "ignore" })
    }
    const abort = () => kill("interrupted")
    stopped.signal.addEventListener("abort", abort, { once: true })
    const deadline = setTimeout(() => kill("deadline"), budget)
    let copying: Promise<void> | undefined
    const clock = args.values.smoke
      ? undefined
      : setInterval(() => {
          if (!copying)
            copying = snapshot(Math.floor((performance.now() - start + 1000) / 60_000)).finally(() => {
              copying = undefined
            })
        }, 600_000)
    try {
      await child.exited
      state.stoppedAt = new Date().toISOString()
      state.exitCode = child.exitCode
      state.signal = child.signalCode === null ? null : String(child.signalCode)
      state.status = outcome ?? (child.exitCode === 0 ? "exited" : "failed")
    } finally {
      clearTimeout(deadline)
      clearInterval(clock)
      stopped.signal.removeEventListener("abort", abort)
      Bun.spawn([dockerBinary(), "rm", "-f", name], { stdout: "ignore", stderr: "ignore" })
    }
    await copying
    if (args.values.smoke) await snapshot(outcome === "deadline" ? 5 : Math.floor((performance.now() - start) / 60_000))
    if (run.harness === "banyancode") {
      const log = await sessionLog(paths.stdout)
      state.sessionID = log.sessionID
      if (log.streamError && state.status === "exited") {
        state.status = "failed"
        state.errors.push("BanyanCode reported a session error; see stdout.log")
      }
    }
    return state.status
  } catch (error) {
    state.errors.push(error instanceof Error ? error.message : String(error))
    if (state.startedAt) state.status = "failed"
    return state.status
  } finally {
    if (!state.stoppedAt) state.stoppedAt = new Date().toISOString()
    if (state.errors.length) console.error(`${run.id}: ${state.errors.join("; ")}`)
    if (!args.values["dry-run"]) console.log(`${run.id}: ${state.status}`)
    await writeJson(paths.state, state)
  }

  async function snapshot(minute: number) {
    const dir = join(paths.snapshots, String(minute))
    try {
      await mkdir(dir, { recursive: true })
      const copy = Bun.spawn(["rsync", "-rltp", "--exclude=.git", "--exclude=build", `${paths.ws}/`, `${dir}/`], {
        stdout: "ignore",
        stderr: "pipe",
      })
      const [code, error] = await Promise.all([copy.exited, new Response(copy.stderr).text()])
      if (code !== 0 && code !== 24) {
        await rm(dir, { recursive: true })
        throw new Error(`rsync exit ${code}: ${error.trim()}`)
      }
      if (code === 24) state.errors.push(`Snapshot ${minute}m: files vanished during copy`)
      state.snapshots.push(minute)
    } catch (error) {
      state.errors.push(`Snapshot ${minute}m: ${String(error)}`)
    }
  }
}
