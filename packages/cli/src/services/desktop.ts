import { Global } from "@opencode/util/global"
import { spawn, type ChildProcess } from "node:child_process"
import { createHash, randomBytes } from "node:crypto"
import { copyFile, mkdir, readdir, rename, rm, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { repo } from "../brand"
import { OPENCODE_VERSION } from "../version"

export class DesktopError extends Error {}

export type ResolveOptions = {
  readonly version?: string
  readonly platform?: string
  readonly arch?: string
  readonly cacheDir?: string
  readonly executablePath?: string
  readonly baseUrl?: string
  readonly envBin?: string | undefined
  readonly lockTimeoutMs?: number
}

export const defaultBaseUrl = `${repo}/releases/download`

function cleanVersion(raw: string | undefined) {
  return (raw ?? OPENCODE_VERSION).trim().replace(/^v/, "")
}

export function usableVersion(version: string) {
  return version !== "" && version !== "local" && !version.includes("..") && /^[0-9A-Za-z][0-9A-Za-z._-]*$/.test(version)
}

export function binaryName(platform: string = process.platform) {
  return platform === "win32" ? "banyancode-desktop.exe" : "banyancode-desktop"
}

async function isFile(target: string) {
  try {
    return (await stat(target)).isFile()
  } catch {
    return false
  }
}

async function cleanupOld(cacheDir: string, keep: string) {
  const entries = await readdir(cacheDir, { withFileTypes: true }).catch(() => [])
  for (const entry of entries) {
    if (!entry.isDirectory() || entry.name === keep || entry.name.startsWith(".")) continue
    // A version still in use can be locked on Windows. That is not an error.
    await rm(path.join(cacheDir, entry.name), { recursive: true, force: true }).catch(() => undefined)
  }
}

async function findFile(directory: string, name: string): Promise<string | undefined> {
  const entries = await readdir(directory, { withFileTypes: true }).catch(() => [])
  for (const entry of entries) {
    const target = path.join(directory, entry.name)
    if (entry.isFile() && entry.name === name) return target
    if (entry.isDirectory()) {
      const found = await findFile(target, name)
      if (found) return found
    }
  }
  return undefined
}

function runTar(zip: string, destination: string) {
  // The Windows system tar is the extraction path the ripgrep installer already uses.
  const tar =
    process.platform === "win32" && process.env.SystemRoot ? path.join(process.env.SystemRoot, "System32", "tar.exe") : "tar"
  return new Promise<void>((resolvePromise, rejectPromise) => {
    const child = spawn(tar, ["-xf", zip, "-C", destination], { stdio: "ignore" })
    child.on("error", rejectPromise)
    child.on("close", (code) => (code === 0 ? resolvePromise() : rejectPromise(new Error("extraction failed"))))
  })
}

async function fetchText(url: string) {
  return fetch(url, { signal: AbortSignal.timeout(30_000), headers: { accept: "text/plain" } })
}

async function fetchBytes(url: string) {
  return fetch(url, { signal: AbortSignal.timeout(300_000) })
}

export async function acquireLock(lockDir: string, timeoutMs: number) {
  await mkdir(path.dirname(lockDir), { recursive: true })
  const deadline = Date.now() + timeoutMs
  while (true) {
    try {
      await mkdir(lockDir)
      await writeFile(path.join(lockDir, "owner.txt"), `${process.pid}\n${new Date().toISOString()}\n`).catch(
        () => undefined,
      )
      return async () => {
        await rm(lockDir, { recursive: true, force: true }).catch(() => undefined)
      }
    } catch (cause) {
      if (!(cause instanceof Error) || !("code" in cause) || cause.code !== "EEXIST") throw cause
      const info = await stat(lockDir).catch(() => undefined)
      if (info && Date.now() - info.mtimeMs > 600_000) {
        await rm(lockDir, { recursive: true, force: true }).catch(() => undefined)
        continue
      }
      if (Date.now() >= deadline) {
        throw new DesktopError("Another desktop app download is still running. Try again in a moment.")
      }
      await new Promise((done) => setTimeout(done, 50))
    }
  }
}

// The one text for every download failure that is not a missing build:
// the user can only retry or point at a binary, so say exactly that.
export function downloadFailed(cause?: unknown) {
  return new DesktopError(
    "The desktop app download failed. Check the network connection and try again.",
    cause === undefined ? undefined : { cause },
  )
}

function missingVersion(version: string) {
  return new DesktopError(
    `No desktop app build is available for version ${version}. Check for a newer BanyanCode release, or set BANYANCODE_DESKTOP_BIN to a desktop binary.`,
  )
}

async function fetchExpectedChecksum(url: string, version: string) {
  const response = await fetchText(url).catch((cause) => {
    throw downloadFailed(cause)
  })
  if (response.status === 404) throw missingVersion(version)
  if (!response.ok) throw downloadFailed()
  const expected = (await response.text()).trim().split(/\s+/)[0]?.toLowerCase()
  if (!expected || !/^[0-9a-f]{64}$/.test(expected)) {
    throw new DesktopError("The desktop app checksum file is not valid. Nothing was run.")
  }
  return expected
}

async function downloadZip(url: string, version: string, expected: string) {
  const response = await fetchBytes(url).catch((cause) => {
    throw downloadFailed(cause)
  })
  if (response.status === 404) throw missingVersion(version)
  if (!response.ok) throw downloadFailed()
  const bytes = Buffer.from(await response.arrayBuffer())
  const actual = createHash("sha256").update(bytes).digest("hex")
  if (actual !== expected) {
    throw new DesktopError("The desktop app download did not match its checksum. The download was deleted. Nothing was run.")
  }
  return bytes
}

export async function resolve(options: ResolveOptions = {}): Promise<string> {
  const platform = options.platform ?? process.platform
  const arch = options.arch ?? process.arch
  const name = binaryName(platform)

  const override = options.envBin === undefined ? process.env.BANYANCODE_DESKTOP_BIN : options.envBin
  if (override !== undefined && override.trim() !== "") {
    const target = path.resolve(override.trim())
    if (await isFile(target)) return target
    throw new DesktopError("The desktop app path in BANYANCODE_DESKTOP_BIN does not exist. Fix the path or clear the variable.")
  }

  const executable = options.executablePath ?? process.execPath
  const adjacent = path.join(path.dirname(executable), name)
  if (await isFile(adjacent)) return adjacent

  const version = cleanVersion(options.version)
  const cacheDir = options.cacheDir ?? path.join(Global.Path.cache, "desktop")
  if (usableVersion(version)) {
    const cached = path.join(cacheDir, version, name)
    if (await isFile(cached)) {
      await cleanupOld(cacheDir, version)
      return cached
    }
  }

  if (!usableVersion(version)) {
    throw new DesktopError(
      "No desktop app build is available for this local build. Build the app in packages/native, or set BANYANCODE_DESKTOP_BIN to a desktop binary.",
    )
  }
  if (platform !== "win32" || arch !== "x64") {
    throw new DesktopError(
      "No desktop app build is available for this system. Use Windows x64, or set BANYANCODE_DESKTOP_BIN to a desktop binary.",
    )
  }

  const asset = "banyancode-native-windows-x64.zip"
  const baseUrl = (options.baseUrl ?? defaultBaseUrl).replace(/\/+$/, "")
  const zipUrl = `${baseUrl}/v${version}/${asset}`
  const lockDir = path.join(cacheDir, ".locks", `download-${version}.lock`)
  const release = await acquireLock(lockDir, options.lockTimeoutMs ?? 120_000)
  let tempRoot: string | undefined
  let installTemp: string | undefined
  try {
    const cached = path.join(cacheDir, version, name)
    if (await isFile(cached)) {
      await cleanupOld(cacheDir, version)
      return cached
    }
    const suffix = randomBytes(8).toString("hex")
    tempRoot = path.join(cacheDir, `.tmp-${version}-${suffix}`)
    installTemp = path.join(cacheDir, `.install-${version}-${suffix}`)
    await mkdir(tempRoot, { recursive: true })
    await mkdir(installTemp, { recursive: true })

    const expected = await fetchExpectedChecksum(`${zipUrl}.sha256`, version)
    const bytes = await downloadZip(zipUrl, version, expected)

    const zipPath = path.join(tempRoot, asset)
    await writeFile(zipPath, bytes)
    const extractDir = path.join(tempRoot, "extract")
    await mkdir(extractDir, { recursive: true })
    await runTar(zipPath, extractDir).catch(() => {
      throw new DesktopError("The desktop app download could not be opened. Nothing was run. Try again later.")
    })
    const found = await findFile(extractDir, name)
    if (!found) {
      throw new DesktopError("The downloaded desktop app file is missing. Nothing was run. Try again later.")
    }
    await copyFile(found, path.join(installTemp, name))
    const finalDir = path.join(cacheDir, version)
    if (await isFile(path.join(finalDir, name))) {
      await rm(installTemp, { recursive: true, force: true }).catch(() => undefined)
      installTemp = undefined
      await cleanupOld(cacheDir, version)
      return path.join(finalDir, name)
    }
    await rm(finalDir, { recursive: true, force: true }).catch(() => undefined)
    await rename(installTemp, finalDir)
    installTemp = undefined
    await cleanupOld(cacheDir, version)
    return path.join(finalDir, name)
  } catch (cause) {
    if (cause instanceof DesktopError) throw cause
    throw downloadFailed(cause)
  } finally {
    if (tempRoot) await rm(tempRoot, { recursive: true, force: true }).catch(() => undefined)
    if (installTemp) await rm(installTemp, { recursive: true, force: true }).catch(() => undefined)
    await release()
  }
}

export function launch(binary: string, directory: string, demo: boolean) {
  const args = [...(demo ? ["--demo"] : []), directory]
  // A spawn failure (the binary vanished between resolve and launch, say)
  // arrives as an async 'error' event. Without a listener that event
  // crashes the CLI with a stack trace, so settle the promise from it
  // and report a plain message instead.
  return new Promise<number | undefined>((resolvePromise, rejectPromise) => {
    let child: ChildProcess
    try {
      child = spawn(binary, args, { cwd: directory, detached: true, stdio: "ignore", windowsHide: false })
    } catch (cause) {
      rejectPromise(new DesktopError(`Could not open the desktop app at ${binary}. Nothing was run.`, { cause }))
      return
    }
    child.once("error", (cause) => {
      rejectPromise(new DesktopError(`Could not open the desktop app at ${binary}. Nothing was run.`, { cause }))
    })
    child.once("spawn", () => {
      child.unref()
      resolvePromise(child.pid)
    })
  })
}

export async function ensureDirectory(directory: string) {
  const info = await stat(directory).catch(() => undefined)
  if (!info?.isDirectory()) {
    throw new DesktopError("The folder does not exist. Pass a folder that exists, or leave the folder out to use the current folder.")
  }
  return directory
}

export * as Desktop from "./desktop"
