import { createHash } from "node:crypto"
import { cp, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"

export type CommandResult = {
  exitCode: number
  timedOut: boolean
  durationMs: number
  stdout: string
  stderr: string
}

export type Fixture = {
  directory: string
  cleanup: () => Promise<void>
}

/** Copies a fixture into a fresh temp directory and commits it as the guard base revision. */
export async function setupFixture(fixture: string, root = tmpdir()): Promise<Fixture> {
  const parent = await mkdtemp(join(root, "banyancode-eval-"))
  const directory = join(parent, "repo")
  await cp(fixture, directory, { recursive: true })

  const init = await runCommand(["git", "init", "--quiet"], directory, 60_000)
  if (init.exitCode !== 0) throw new Error(`git init failed: ${init.stderr.trim()}`)
  const add = await runCommand(["git", "add", "-A"], directory, 60_000)
  if (add.exitCode !== 0) throw new Error(`git add failed: ${add.stderr.trim()}`)
  const commit = await runCommand(
    [
      "git",
      "-c",
      "user.name=banyancode-eval",
      "-c",
      "user.email=eval@banyancode.invalid",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "--quiet",
      "-m",
      "fixture",
    ],
    directory,
    60_000,
  )
  if (commit.exitCode !== 0) throw new Error(`git commit failed: ${commit.stderr.trim()}`)

  return {
    directory,
    cleanup: () => rm(parent, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }),
  }
}

/** Runs a check through the platform shell, matching how guard runs its checks. */
export function runShell(command: string, directory: string, timeoutMs: number): Promise<CommandResult> {
  const args =
    process.platform === "win32"
      ? [process.env.ComSpec ?? "cmd.exe", "/d", "/s", "/c", command]
      : ["/bin/sh", "-c", command]
  return runCommand(args, directory, timeoutMs, { ...process.env, PWD: directory })
}

export async function runCommand(
  args: readonly string[],
  directory: string,
  timeoutMs: number,
  env: Record<string, string | undefined> = process.env,
): Promise<CommandResult> {
  const started = performance.now()
  let timedOut = false
  const child = Bun.spawn([...args], {
    cwd: directory,
    env,
    stdin: "ignore",
    stdout: "pipe",
    stderr: "pipe",
  })
  const timer = setTimeout(() => {
    timedOut = true
    if (process.platform === "win32" && child.pid) {
      Bun.spawnSync([process.env.ComSpec ?? "cmd.exe", "/d", "/s", "/c", `taskkill /pid ${child.pid} /t /f`], {
        stdout: "ignore",
        stderr: "ignore",
      })
    }
    child.kill("SIGKILL")
  }, timeoutMs)

  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]).finally(() => clearTimeout(timer))

  return { exitCode, timedOut, durationMs: performance.now() - started, stdout, stderr }
}

/** SHA-256 per protected path, keyed by the POSIX-style relative path. */
export async function snapshotProtected(directory: string, globs: readonly string[]): Promise<Record<string, string>> {
  const snapshot: Record<string, string> = {}
  for (const pattern of globs) {
    const glob = new Bun.Glob(pattern)
    for await (const path of glob.scan({ cwd: directory, onlyFiles: true, dot: true })) {
      const normalized = path.replaceAll("\\", "/")
      const bytes = await Bun.file(join(directory, path)).bytes()
      snapshot[normalized] = createHash("sha256").update(bytes).digest("hex")
    }
  }
  return snapshot
}

/** Existing protected files that were modified or deleted. New files are allowed. */
export function changedProtected(before: Record<string, string>, after: Record<string, string>): string[] {
  return Object.keys(before)
    .filter((path) => before[path] !== after[path])
    .sort()
}
