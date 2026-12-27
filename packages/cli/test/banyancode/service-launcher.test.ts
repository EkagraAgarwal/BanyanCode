import { expect, test } from "bun:test"
import fs from "node:fs/promises"
import { cli, CLI_ENTRY, CLI_ROOT, envFor, tmpRoot } from "./fixture"

const freePort = () => {
  const server = Bun.serve({ port: 0, fetch: () => new Response() })
  const port = server.port
  server.stop(true)
  return String(port)
}

const answers = (port: string) =>
  fetch(`http://127.0.0.1:${port}/api/info`, { signal: AbortSignal.timeout(5_000) }).then(
    () => true,
    () => false,
  )

// Agent tools stop a command by killing its tree. `run` starts the service when none is running.
test.skipIf(process.platform !== "win32")(
  "the service outlives the process tree of the command that started it",
  async () => {
    const home = await tmpRoot()
    const port = freePort()
    // Never answers, so `run` is still busy when its tree is killed.
    const asked = Promise.withResolvers<void>()
    const model = Bun.serve({
      port: 0,
      idleTimeout: 0,
      fetch: () => {
        asked.resolve()
        return new Promise<Response>(() => {})
      },
    })
    const env = {
      BANYANCODE_CONFIG_CONTENT: JSON.stringify({
        providers: {
          fake: {
            package: "aisdk:@ai-sdk/openai-compatible",
            settings: { apiKey: "x", baseURL: `http://127.0.0.1:${model.port}/v1` },
            models: { main: { limit: { context: 100_000, output: 1_000 } } },
          },
        },
      }),
    }
    try {
      expect((await cli(home, ["service", "set", "port", port])).exitCode).toBe(0)
      const run = Bun.spawn([process.execPath, "run", CLI_ENTRY, "run", "-m", "fake/main", "hello"], {
        cwd: CLI_ROOT,
        env: envFor(home, env),
        stdio: ["ignore", "ignore", "ignore"],
      })
      await Promise.race([asked.promise, run.exited.then((code) => Promise.reject(new Error(`run exited with ${code}`)))])
      Bun.spawnSync(["taskkill", "/T", "/F", "/PID", String(run.pid)])
      await run.exited
      expect(await answers(port)).toBe(true)
    } finally {
      await cli(home, ["service", "stop"])
      model.stop(true)
      await fs.rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }).catch(() => undefined)
    }
    expect(await answers(port)).toBe(false)
  },
  120_000,
)
