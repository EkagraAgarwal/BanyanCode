import { afterAll, beforeAll, beforeEach, expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { NpmRegistry } from "./npm-registry"

// The real npm client against a local registry, so a change in how npm words
// the conflict or exits shows up here.
const entry = { name: "banyancode-registry-test", version: "1.0.0" }
const state = { reply: { status: 200, error: "" }, listedAfter: 0, reads: 0 }
const previous = { ...process.env }
let directory = ""
let server: ReturnType<typeof Bun.serve>

beforeAll(async () => {
  server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch(request) {
      if (request.method === "PUT") {
        return Response.json(state.reply.status === 200 ? {} : { error: state.reply.error }, {
          status: state.reply.status,
        })
      }
      state.reads++
      if (state.reads <= state.listedAfter) return Response.json({ error: "Not found" }, { status: 404 })
      return Response.json({
        name: entry.name,
        "dist-tags": { latest: entry.version },
        versions: { [entry.version]: { ...entry, dist: { tarball: `${server.url}x.tgz` } } },
      })
    },
  })
  directory = await mkdtemp(path.join(tmpdir(), "banyancode-registry-"))
  await Bun.write(path.join(directory, "package.json"), JSON.stringify(entry))
  await Bun.write(
    path.join(directory, "npmrc"),
    `registry=${server.url}\n//127.0.0.1:${server.port}/:_authToken=test\n`,
  )
  process.env.npm_config_userconfig = path.join(directory, "npmrc")
  process.env.npm_config_cache = path.join(directory, "cache")
  process.env.npm_config_registry = server.url.href
  process.env.npm_config_update_notifier = "false"
})

afterAll(async () => {
  for (const key of [
    "npm_config_userconfig",
    "npm_config_cache",
    "npm_config_registry",
    "npm_config_update_notifier",
  ]) {
    delete process.env[key]
    if (previous[key] !== undefined) process.env[key] = previous[key]
  }
  server.stop(true)
  await rm(directory, { recursive: true, force: true })
})

beforeEach(() => {
  state.reply = { status: 200, error: "" }
  state.listedAfter = Infinity
  state.reads = 0
})

test("an accepted upload is reported as uploaded", async () => {
  expect(await NpmRegistry.upload(entry, directory, "latest")).toBe("uploaded")
}, 30_000)

test.each([
  [409, 'Cannot publish over previously staged version "1.0.0".'],
  [403, "You cannot publish over the previously published versions: 1.0.0."],
])(
  "a %i for a version npm already has is not a failure",
  async (status, error) => {
    state.reply = { status, error }
    expect(await NpmRegistry.upload(entry, directory, "latest")).toBe("already uploaded")
  },
  30_000,
)

test("any other rejection fails with npm's message", async () => {
  state.reply = { status: 403, error: "You do not have permission to publish this package." }
  await expect(NpmRegistry.upload(entry, directory, "latest")).rejects.toThrow("do not have permission")
}, 30_000)

test("waits until npm lists the version", async () => {
  state.listedAfter = 2
  await NpmRegistry.waitUntilVisible([entry], { intervalMs: 10 })
  expect(state.reads).toBeGreaterThan(2)
}, 30_000)

test("gives up and names the package when npm never lists it", async () => {
  await expect(NpmRegistry.waitUntilVisible([entry], { timeoutMs: 0, intervalMs: 10 })).rejects.toThrow(
    "banyancode-registry-test@1.0.0",
  )
}, 30_000)
