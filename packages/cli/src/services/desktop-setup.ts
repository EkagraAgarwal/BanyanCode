import { Global } from "@opencode/util/global"
import { execFile, spawn } from "node:child_process"
import { createHash } from "node:crypto"
import { createWriteStream } from "node:fs"
import { mkdir, readFile, rm } from "node:fs/promises"
import path from "node:path"
import { Readable, Transform } from "node:stream"
import { pipeline } from "node:stream/promises"
import { Desktop } from "./desktop"
import { action } from "./updater-action"

// The app the Windows setup program installed. A newer setup program updates it in place while the app and the
// service keep running (/INPLACE, see packages/native/installer/banyancode.iss); the app then needs a restart.

export type Result = {
  /** `waiting`: the version is out, but its setup program is not uploaded yet. */
  readonly status: "none" | "current" | "available" | "waiting" | "updated"
  readonly installed?: string
  readonly target: string
}

export type Options = {
  readonly target: string
  readonly checkOnly?: boolean
  /** Folder of the installed app. Found through the marker beside this program, then the uninstall entry. */
  readonly directory?: string
  readonly cacheDir?: string
  readonly baseUrl?: string
  readonly runSetup?: (setup: string, directory: string) => Promise<number | null>
}

const asset = "banyancode-setup-windows-x64.exe"
const uninstallKey =
  "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{6d805f17-e2dd-4add-8676-f77bd30e5ab0}_is1"

export async function update(options: Options): Promise<Result> {
  const target = options.target.trim().replace(/^v/, "")
  const directory = options.directory ?? (await findDirectory())
  const installed = directory === undefined ? undefined : await installedVersion(directory)
  if (directory === undefined || installed === undefined) return { status: "none", target }
  if (!Desktop.usableVersion(target)) throw new Desktop.DesktopError(`Invalid version: ${target}`)
  if (action(installed, target, "auto") === "none") return { status: "current", installed, target }

  const url = `${(options.baseUrl ?? Desktop.defaultBaseUrl).replace(/\/+$/, "")}/v${target}/${asset}`
  const expected = await publishedChecksum(`${url}.sha256`)
  if (expected === undefined) return { status: "waiting", installed, target }
  if (options.checkOnly) return { status: "available", installed, target }

  const cacheDir = options.cacheDir ?? path.join(Global.Path.cache, "desktop-setup")
  const release = await Desktop.acquireLock(path.join(cacheDir, ".locks", "update.lock"), 120_000)
  const download = path.join(cacheDir, target)
  try {
    // Another process may have finished the same update while this one waited.
    if ((await installedVersion(directory)) === target) return { status: "updated", installed: target, target }
    await mkdir(download, { recursive: true })
    const setup = path.join(download, asset)
    await fetchSetup(url, setup, expected)
    const code = await (options.runSetup ?? runSetup)(setup, directory)
    if (code !== 0 || (await installedVersion(directory)) !== target)
      throw new Desktop.DesktopError(`The setup program could not update the desktop app (code ${code}).`)
    return { status: "updated", installed: target, target }
  } finally {
    await rm(download, { recursive: true, force: true }).catch(() => undefined)
    await release()
  }
}

export function describe(result: Result) {
  if (result.status === "updated") return `Updated to ${result.target}. Restart the desktop app to use it.`
  if (result.status === "available") return `Version ${result.target} is available.`
  if (result.status === "waiting") return `Version ${result.target} is not ready for this app yet. Try again in an hour.`
  if (result.status === "none") return "No app from the Windows setup program is installed."
  return `Version ${result.installed} is already installed.`
}

async function findDirectory() {
  if (process.platform !== "win32") return undefined
  const beside = path.dirname(process.execPath)
  if ((await installedVersion(beside)) !== undefined) return beside
  return new Promise<string | undefined>((done) => {
    execFile("reg.exe", ["query", uninstallKey, "/v", "InstallLocation"], { windowsHide: true }, (error, stdout) =>
      done(error ? undefined : stdout.match(/InstallLocation\s+REG_SZ\s+(.+)/)?.[1]?.trim()),
    )
  })
}

async function installedVersion(directory: string) {
  const text = await readFile(path.join(directory, "banyancode-setup.json"), "utf8").catch(() => undefined)
  if (text === undefined) return undefined
  const data: { installer?: string; version?: string } = JSON.parse(text)
  return data.installer === "windows-setup" ? data.version : undefined
}

async function publishedChecksum(url: string) {
  const response = await fetch(url, { signal: AbortSignal.timeout(30_000) }).catch((cause) => {
    throw Desktop.downloadFailed(cause)
  })
  if (response.status === 404) return undefined
  if (!response.ok) throw Desktop.downloadFailed()
  const checksum = (await response.text()).trim().split(/\s+/)[0]?.toLowerCase()
  if (checksum && /^[0-9a-f]{64}$/.test(checksum)) return checksum
  throw new Desktop.DesktopError("The setup program's checksum file is not valid. Nothing was run.")
}

// Streamed to disk: the setup program is over 100 MB.
async function fetchSetup(url: string, file: string, expected: string) {
  const response = await fetch(url, { signal: AbortSignal.timeout(1_800_000) }).catch((cause) => {
    throw Desktop.downloadFailed(cause)
  })
  if (!response.ok || !response.body) throw Desktop.downloadFailed()
  const hash = createHash("sha256")
  const hashing = new Transform({
    transform(chunk, _, next) {
      hash.update(chunk)
      next(null, chunk)
    },
  })
  await pipeline(Readable.from(response.body), hashing, createWriteStream(file)).catch((cause) => {
    throw Desktop.downloadFailed(cause)
  })
  if (hash.digest("hex") !== expected)
    throw new Desktop.DesktopError("The setup program did not match its checksum. The download was deleted. Nothing was run.")
}

function runSetup(setup: string, directory: string) {
  return new Promise<number | null>((done, fail) => {
    const child = spawn(
      setup,
      ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCLOSEAPPLICATIONS", "/INPLACE=1", `/DIR=${directory}`],
      { stdio: "ignore", windowsHide: true },
    )
    child.once("error", (cause) => fail(new Desktop.DesktopError("The setup program could not start.", { cause })))
    child.once("close", done)
  })
}

export * as DesktopSetup from "./desktop-setup"
