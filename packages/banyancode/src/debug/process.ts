import { execFile, spawn } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import path from "node:path"

const TAIL_LIMIT = 4000

export type Running = ReturnType<typeof launch>

/** Resolves a command word the way a shell would, including the Windows shim npm installs for Bun. */
export const executable = (name: string, cwd: string): string | undefined => {
  if (name.includes("/") || name.includes("\\")) {
    const direct = path.resolve(cwd, name)
    return [direct, `${direct}.exe`].find((file) => existsSync(file))
  }
  const windows = process.platform === "win32"
  const bare = windows ? name.replace(/\.exe$/i, "") : name
  return (process.env.PATH ?? "")
    .split(path.delimiter)
    .filter((directory) => directory.length > 0)
    .flatMap((directory) =>
      !windows
        ? [path.join(directory, bare)]
        : existsSync(path.join(directory, `${bare}.cmd`))
          ? [path.join(directory, `${bare}.exe`), path.join(directory, "node_modules", bare, "bin", `${bare}.exe`)]
          : [path.join(directory, `${bare}.exe`)],
    )
    .find((file) => existsSync(file))
}

/**
 * The program that runs `name`. Python tools run in the environment they were installed in, and many Linux systems
 * have a `python3` but no `python`.
 */
export const interpreter = (name: string, cwd: string): string | undefined => {
  const found = executable(name, cwd)
  if (path.basename(name).replace(/\.exe$/i, "") !== "pytest")
    return found ?? (name === "python" ? executable("python3", cwd) : undefined)
  if (found === undefined) return interpreter("python", cwd)
  // The script's first line names its interpreter, unless that path was too long or it goes through `env`.
  const named = readFileSync(found, "utf8").match(/^#!\s*(\/\S*python[\d.]*)(\s|$)/)?.[1]
  return [named, path.join(path.dirname(found), process.platform === "win32" ? "python.exe" : "python")].find(
    (file) => file !== undefined && existsSync(file),
  ) ?? interpreter("python", cwd)
}

/** Spawns without a shell, in its own process group on POSIX so the whole tree can be killed. */
export const launch = (command: string, args: readonly string[], cwd: string) => {
  const env: NodeJS.ProcessEnv = { ...process.env, NO_COLOR: "1" }
  delete env.FORCE_COLOR
  delete env.BUN_INSPECT
  delete env.BUN_INSPECT_CONNECT_TO
  const startedAt = Date.now()
  const child = spawn(command, [...args], {
    cwd,
    env,
    shell: false,
    windowsHide: true,
    detached: process.platform !== "win32",
    stdio: ["ignore", "pipe", "pipe"],
  })
  let output = ""
  let errors = ""
  let inspector: ((url: string) => void) | undefined
  const append = (chunk: string) => {
    output += chunk
    if (output.length > TAIL_LIMIT * 4) output = output.slice(-TAIL_LIMIT * 2)
  }
  child.stdout.setEncoding("utf8")
  child.stderr.setEncoding("utf8")
  child.stdout.on("data", append)
  child.stderr.on("data", (chunk: string) => {
    append(chunk)
    if (inspector === undefined) return
    errors += chunk
    const url = errors.match(/ws:\/\/127\.0\.0\.1:\d+\/[\w-]+/)?.[0]
    if (url === undefined) return
    inspector(url)
    inspector = undefined
  })
  const closed = new Promise<void>((resolve) => child.once("close", () => resolve()))
  const exited = new Promise<number>((resolve) => {
    child.once("error", (error) => {
      append(error.message)
      resolve(-1)
    })
    child.once("exit", (code) => resolve(code ?? -1))
  })
  const url = new Promise<string>((resolve) => (inspector = resolve))
  return {
    child,
    startedAt,
    /** Exit code, once the output has been read. A grandchild holding a pipe open cannot delay it for long. */
    finished: exited.then((code) =>
      Promise.race([closed, new Promise<void>((resolve) => setTimeout(resolve, 250))]).then(() => code),
    ),
    /** The inspector address the runtime printed, or undefined when it exited without one. */
    inspectorUrl: () => Promise.race([url, exited.then(() => undefined)]),
    output: () =>
      output
        .split(/\r?\n/)
        .filter(
          (line) =>
            !/Bun Inspector|^Listening:|^\s+ws:\/\/127|^Inspect in browser:|debug\.bun\.sh|^Debugger (listening|attached|ending)|^For help, see: https:\/\/nodejs\.org\/|^Waiting for the debugger/.test(
              line,
            ),
        )
        .join("\n")
        .trim()
        .slice(-TAIL_LIMIT),
  }
}

/** Kills the process and everything it started. Safe to call after it exited. */
export const killTree = async (running: Running): Promise<void> => {
  const pid = running.child.pid
  running.child.stdout.destroy()
  running.child.stderr.destroy()
  if (pid === undefined) return
  if (process.platform !== "win32") return signal(-pid)
  if (running.child.exitCode === null && running.child.signalCode === null) {
    await capture("taskkill", ["/T", "/F", "/PID", String(pid)])
  }
  // Windows keeps a dead parent's id on its children, so survivors are found by walking the process table.
  // The creation time guards against an older process whose dead parent had the same id.
  const table = (
    await capture("powershell", [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      "Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,CreationDate | ForEach-Object { if ($_.CreationDate) { '{0} {1} {2}' -f $_.ProcessId, $_.ParentProcessId, ([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds() } }",
    ])
  )
    .split(/\r?\n/)
    .map((line) => line.split(" ").map(Number))
    .filter((row) => row.length === 3 && row[2] >= running.startedAt - 1000)
  const descendants = (parent: number): number[] =>
    table.filter((row) => row[1] === parent && row[0] !== parent).flatMap((row) => [row[0], ...descendants(row[0])])
  descendants(pid).forEach(signal)
}

const signal = (pid: number): void => {
  // `process.kill` throws when the target is already gone, which is the normal case.
  try {
    process.kill(pid, "SIGKILL")
  } catch {}
}

const capture = (command: string, args: string[]) =>
  new Promise<string>((resolve) =>
    execFile(command, args, { windowsHide: true, timeout: 10_000, maxBuffer: 8 * 1024 * 1024 }, (_error, stdout) =>
      resolve(stdout),
    ),
  )
