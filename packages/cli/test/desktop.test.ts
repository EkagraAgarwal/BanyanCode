import { afterEach, describe, expect, test } from "bun:test"
import { execFile } from "node:child_process"
import { createHash } from "node:crypto"
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { promisify } from "node:util"
import { Desktop } from "../src/services/desktop"
import { isolatedEnv } from "./fixture/environment"
import type { BunPlugin } from "bun"

const execFileAsync = promisify(execFile)
const servers: Array<{ stop: () => void }> = []
const roots: string[] = []

afterEach(async () => {
  for (const server of servers.splice(0)) server.stop()
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })))
})

async function fixtureZip() {
  const root = await mkdtemp(path.join(os.tmpdir(), "banyancode-desktop-test-"))
  roots.push(root)
  const source = path.join(root, "source")
  await mkdir(source, { recursive: true })
  await writeFile(path.join(source, "banyancode-desktop.exe"), "fake desktop binary\n")
  const zip = path.join(root, "banyancode-native-windows-x64.zip")
  // The system tar, because Git Bash puts a GNU tar first on PATH that cannot write a zip.
  const tar = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe")
  await execFileAsync(tar, ["-a", "-cf", zip, "-C", source, "banyancode-desktop.exe"])
  const raw = await readFile(zip)
  const bytes = raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength) as ArrayBuffer
  return { root, bytes, sha256: createHash("sha256").update(raw).digest("hex") }
}

type ServerOptions = { sha256?: string; missing?: boolean; delayMs?: number }

function startServer(zip: ArrayBuffer, options: ServerOptions = {}) {
  const counts = { zip: 0, sha: 0 }
  const server = Bun.serve({
    port: 0,
    async fetch(request) {
      const url = new URL(request.url)
      if (options.missing) return new Response("not found", { status: 404 })
      if (url.pathname.endsWith(".zip.sha256")) {
        counts.sha += 1
        return new Response(`${options.sha256 ?? ""}  banyancode-native-windows-x64.zip\n`)
      }
      if (url.pathname.endsWith(".zip")) {
        counts.zip += 1
        if (options.delayMs) await new Promise((done) => setTimeout(done, options.delayMs))
        return new Response(zip)
      }
      return new Response("not found", { status: 404 })
    },
  })
  servers.push(server)
  return { baseUrl: `http://127.0.0.1:${server.port}`, counts }
}

function resolveOptions(root: string, baseUrl: string) {
  return {
    version: "1.2.3",
    platform: "win32",
    arch: "x64",
    cacheDir: path.join(root, "cache"),
    executablePath: path.join(root, "elsewhere", "banyancode.exe"),
    baseUrl,
    envBin: "",
  }
}

async function exists(target: string) {
  return access(target).then(
    () => true,
    () => false,
  )
}

async function runDesktopCommand(args: string[], root: string) {
  const proc = Bun.spawn(args, {
    cwd: path.join(import.meta.dir, ".."),
    env: isolatedEnv(root),
    stdout: "pipe",
    stderr: "pipe",
  })
  const [exitCode, stdout, stderr] = await Promise.all([
    proc.exited,
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
  ])
  return { exitCode, stdout, stderr }
}

function expectPlainFailure(result: { exitCode: number; stderr: string }) {
  expect(result.exitCode).toBe(1)
  expect(result.stderr).toContain("The folder does not exist. Pass a folder that exists")
  expect(result.stderr).not.toContain("DesktopError")
  expect(result.stderr).not.toContain("\n    at ")
}

// Only Windows has a desktop download so far, and its zip needs the Windows tar.
describe.skipIf(process.platform !== "win32")("desktop binary download", () => {
  test("downloads, verifies and unpacks on first run", async () => {
    const zip = await fixtureZip()
    const server = startServer(zip.bytes, { sha256: zip.sha256 })
    const binary = await Desktop.resolve(resolveOptions(zip.root, server.baseUrl))
    expect(binary).toBe(path.join(zip.root, "cache", "1.2.3", "banyancode-desktop.exe"))
    expect(await readFile(binary, "utf8")).toBe("fake desktop binary\n")
    expect(server.counts).toEqual({ zip: 1, sha: 1 })
  })

  test("second run uses the cache", async () => {
    const zip = await fixtureZip()
    const server = startServer(zip.bytes, { sha256: zip.sha256 })
    const options = resolveOptions(zip.root, server.baseUrl)
    const first = await Desktop.resolve(options)
    const second = await Desktop.resolve(options)
    expect(second).toBe(first)
    expect(server.counts).toEqual({ zip: 1, sha: 1 })
  })

  test("wrong checksum deletes the download and fails", async () => {
    const zip = await fixtureZip()
    const server = startServer(zip.bytes, { sha256: "0".repeat(64) })
    await expect(Desktop.resolve(resolveOptions(zip.root, server.baseUrl))).rejects.toThrow(
      "did not match its checksum",
    )
    expect(await exists(path.join(zip.root, "cache", "1.2.3", "banyancode-desktop.exe"))).toBe(false)
    expect(await exists(path.join(zip.root, "cache", "1.2.3"))).toBe(false)
  })

  test("missing asset fails with a plain message", async () => {
    const zip = await fixtureZip()
    const server = startServer(zip.bytes, { missing: true })
    await expect(Desktop.resolve(resolveOptions(zip.root, server.baseUrl))).rejects.toThrow(
      "No desktop app build is available for version 1.2.3",
    )
    expect(await exists(path.join(zip.root, "cache", "1.2.3", "banyancode-desktop.exe"))).toBe(false)
  })

  test("two downloads at the same time share one install", async () => {
    const zip = await fixtureZip()
    const server = startServer(zip.bytes, { sha256: zip.sha256, delayMs: 200 })
    const options = resolveOptions(zip.root, server.baseUrl)
    const [first, second] = await Promise.all([Desktop.resolve(options), Desktop.resolve(options)])
    expect(second).toBe(first)
    expect(await readFile(first, "utf8")).toBe("fake desktop binary\n")
    expect(server.counts.zip).toBe(1)
  })

  test("unsupported platform fails without a download", async () => {
    const zip = await fixtureZip()
    const server = startServer(zip.bytes, { sha256: zip.sha256 })
    await expect(
      Desktop.resolve({ ...resolveOptions(zip.root, server.baseUrl), platform: "darwin", arch: "arm64" }),
    ).rejects.toThrow("No desktop app build is available for this system")
    expect(server.counts).toEqual({ zip: 0, sha: 0 })
  })

  test("older cache versions are removed after a new download", async () => {
    const zip = await fixtureZip()
    const old = path.join(zip.root, "cache", "0.9.0")
    await mkdir(old, { recursive: true })
    await writeFile(path.join(old, "banyancode-desktop.exe"), "old\n")
    const server = startServer(zip.bytes, { sha256: zip.sha256 })
    await Desktop.resolve(resolveOptions(zip.root, server.baseUrl))
    expect(await exists(old)).toBe(false)
  })
})

describe("desktop command", () => {
  test("from source, a missing folder prints a plain message and exits 1", async () => {
    const root = await mkdtemp(path.join(os.tmpdir(), "banyancode-desktop-command-"))
    roots.push(root)
    const missing = path.join(root, "no-such-folder")
    const result = await runDesktopCommand(
      [process.execPath, "run", path.join(import.meta.dir, "../src/index.ts"), "desktop", missing],
      root,
    )
    expectPlainFailure(result)
  }, 30_000)

  // The local build bundles the whole CLI, then runs the bundle: far more
  // work than the 30s package timeout allows for a source run.
  test("in a local build, a missing folder prints a plain message and exits 1", async () => {
    // The build output stays inside this package so the bundle can resolve
    // the repo's node_modules at runtime, like the import-boundary builds.
    const root = await mkdtemp(path.join(import.meta.dir, ".desktop-build-"))
    roots.push(root)
    const outdir = path.join(root, "build")
    const stubAssets: BunPlugin = {
      name: "desktop-test-app-assets",
      setup(build) {
        build.onResolve({ filter: /^virtual:opencode-app-assets$/ }, () => ({ path: "stub", namespace: "stub" }))
        build.onLoad({ filter: /^stub$/, namespace: "stub" }, () => ({
          loader: "js",
          contents: "export default () => new Uint8Array(0)",
        }))
      },
    }
    const built = await Bun.build({
      entrypoints: [path.join(import.meta.dir, "../src/index.ts")],
      target: "bun",
      format: "esm",
      packages: "bundle",
      external: ["@opentui/core-*", "@parcel/watcher-*"],
      outdir,
      naming: "cli.js",
      plugins: [stubAssets],
    })
    expect(built.logs).toEqual([])
    expect(built.success).toBe(true)

    const missing = path.join(root, "no-such-folder")
    const result = await runDesktopCommand([process.execPath, path.join(outdir, "cli.js"), "desktop", missing], root)
    expectPlainFailure(result)
  }, 180_000)
})
