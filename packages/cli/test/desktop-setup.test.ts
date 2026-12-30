import { afterEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { DesktopSetup } from "../src/services/desktop-setup"

const program = "a setup program"
const checksum = createHash("sha256").update(program).digest("hex")
const servers: Array<{ stop: () => void }> = []
const roots: string[] = []

afterEach(async () => {
  for (const server of servers.splice(0)) server.stop()
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })))
})

const mark = (directory: string, version: string) =>
  writeFile(path.join(directory, "banyancode-setup.json"), JSON.stringify({ installer: "windows-setup", version }))

async function fixture(input: { version?: string; sha256?: string; missing?: boolean } = {}) {
  const root = await mkdtemp(path.join(os.tmpdir(), "banyancode-setup-test-"))
  roots.push(root)
  const directory = path.join(root, "app")
  await mkdir(directory)
  if (input.version) await mark(directory, input.version)
  const requests: string[] = []
  const server = Bun.serve({
    port: 0,
    fetch(request) {
      const name = new URL(request.url).pathname
      requests.push(name)
      if (input.missing) return new Response("not found", { status: 404 })
      return new Response(name.endsWith(".sha256") ? `${input.sha256 ?? checksum}  setup.exe\n` : program)
    },
  })
  servers.push(server)
  const runs: string[] = []
  return {
    directory,
    requests,
    runs,
    cacheDir: path.join(root, "cache"),
    baseUrl: `http://127.0.0.1:${server.port}`,
    runSetup: async (setup: string, into: string) => {
      runs.push(await readFile(setup, "utf8"))
      await mark(into, "1.3.0")
      return 0
    },
  }
}

describe("updating the app of the Windows setup program", () => {
  test("downloads, checks and runs the newer setup program", async () => {
    const app = await fixture({ version: "1.2.0" })
    const result = await DesktopSetup.update({ ...app, target: "v1.3.0" })
    expect(result).toEqual({ status: "updated", installed: "1.3.0", target: "1.3.0" })
    expect(app.runs).toEqual([program])
    expect(await access(path.join(app.cacheDir, "1.3.0")).then(() => true, () => false)).toBe(false)
  })

  test("two updates at once run the setup program once", async () => {
    const app = await fixture({ version: "1.2.0" })
    const results = await Promise.all([1, 2].map(() => DesktopSetup.update({ ...app, target: "1.3.0" })))
    expect(results.map((result) => result.status)).toEqual(["updated", "updated"])
    expect(app.runs).toHaveLength(1)
  })

  test("only looks when asked to", async () => {
    const app = await fixture({ version: "1.2.0" })
    expect((await DesktopSetup.update({ ...app, target: "1.3.0", checkOnly: true })).status).toBe("available")
    expect(app.runs).toEqual([])
  })

  test("another dev build of the same base counts as newer, an older release does not", async () => {
    const dev = await fixture({ version: "1.3.0-dev.aaaaaaa" })
    expect((await DesktopSetup.update({ ...dev, target: "1.3.0-dev.bbbbbbb", checkOnly: true })).status).toBe("available")
    const app = await fixture({ version: "1.3.0" })
    expect((await DesktopSetup.update({ ...app, target: "1.2.0" })).status).toBe("current")
    expect(app.requests).toEqual([])
  })

  test("waits for a setup program that is not uploaded yet", async () => {
    const app = await fixture({ version: "1.2.0", missing: true })
    expect((await DesktopSetup.update({ ...app, target: "1.3.0" })).status).toBe("waiting")
  })

  test("does nothing without an installed app", async () => {
    const app = await fixture()
    expect(await DesktopSetup.update({ ...app, target: "1.3.0" })).toEqual({ status: "none", target: "1.3.0" })
    expect(app.requests).toEqual([])
  })

  test("never runs a download that does not match its checksum", async () => {
    const app = await fixture({ version: "1.2.0", sha256: "0".repeat(64) })
    await expect(DesktopSetup.update({ ...app, target: "1.3.0" })).rejects.toThrow("did not match its checksum")
    expect(app.runs).toEqual([])
  })

  test("reports a setup program that failed", async () => {
    const app = await fixture({ version: "1.2.0" })
    await expect(DesktopSetup.update({ ...app, target: "1.3.0", runSetup: async () => 5 })).rejects.toThrow("code 5")
  })
})
