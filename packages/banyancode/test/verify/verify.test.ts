import { afterEach, describe, expect, test } from "bun:test"
import { createRequire } from "node:module"
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import { BanyanConfig } from "../../src/config/index.js"
import { Storage } from "../../src/storage/index.js"
import { handlers } from "../../src/verify/rpc.js"
import { makeLintTool } from "../../src/verify/tools.js"
import { make, withinProject } from "../../src/verify/service.js"

/**
 * Real tiny Bun project in a temp dir; real processes for `bun run typecheck`,
 * `bun test <path>`, and a user `commands.lint` override. Every run is
 * persisted to the real `verification_runs` table in a real project DB.
 */

const roots: string[] = []

afterEach(async () => {
  for (const root of roots.splice(0)) {
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 })
  }
})

const resolveTsc = async (): Promise<string> => {
  const require = createRequire(import.meta.url)
  const packageJsonPath = require.resolve("typescript/package.json")
  const packageJson = JSON.parse(await readFile(packageJsonPath, "utf8")) as { bin?: Record<string, string> | string }
  const bin = typeof packageJson.bin === "string" ? packageJson.bin : Object.values(packageJson.bin ?? {})[0]
  if (!bin) throw new Error("typescript package has no bin entry")
  return join(dirname(packageJsonPath), bin)
}

const withProject = async (
  fn: (root: string) => Promise<void>,
  options: { failingTypecheck?: boolean } = {},
) => {
  const root = await mkdtemp(join(tmpdir(), "banyancode-verify-"))
  roots.push(root)
  await mkdir(join(root, "src"), { recursive: true })

  const typecheckScript = `${JSON.stringify(process.execPath)} ${JSON.stringify(await resolveTsc())} --noEmit -p tsconfig.json`
  await writeFile(
    join(root, "package.json"),
    JSON.stringify({ name: "tiny-verify-project", private: true, scripts: { typecheck: typecheckScript } }, null, 2),
    "utf8",
  )
  await writeFile(
    join(root, "tsconfig.json"),
    JSON.stringify(
      {
        compilerOptions: {
          strict: true,
          noEmit: true,
          target: "ESNext",
          module: "ESNext",
          moduleResolution: "bundler",
          skipLibCheck: true,
          types: [],
        },
        include: ["src/sum.ts"],
      },
      null,
      2,
    ),
    "utf8",
  )
  await writeFile(
    join(root, "src", "sum.ts"),
    options.failingTypecheck
      ? "export const sum = (a: number, b: number): string => a + b\n"
      : "export const sum = (a: number, b: number): number => a + b\n",
    "utf8",
  )
  await writeFile(
    join(root, "src", "sum.test.ts"),
    [
      'import { expect, test } from "bun:test"',
      'import { sum } from "./sum"',
      'test("sum adds", () => {',
      "  expect(sum(1, 2)).toBe(3)",
      "})",
    ].join("\n"),
    "utf8",
  )
  await writeFile(join(root, "lint.js"), 'console.log("lint-ok")\n', "utf8")
  await writeFile(
    join(root, "banyancode.json"),
    JSON.stringify({ commands: { lint: `${JSON.stringify(process.execPath)} lint.js` } }, null, 2),
    "utf8",
  )

  await fn(root)
}

const commitAll = async (root: string) => {
  await writeFile(join(root, ".gitignore"), ".banyancode-db/\n", "utf8")
  for (const args of [
    ["init", "-q"],
    ["add", "-A"],
    ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "commit", "-qm", "base"],
  ]) {
    expect(await Bun.spawn(["git", ...args], { cwd: root, stdout: "ignore", stderr: "ignore" }).exited).toBe(0)
  }
}

interface RunRow {
  readonly kind: string
  readonly target: string
  readonly status: string
  readonly duration_ms: number | null
  readonly summary: string | null
  readonly raw_output: string | null
  readonly cache_key: string | null
}

const openDeps = (root: string) =>
  Effect.gen(function* () {
    // Keep the DB inside the temp root so the test is hermetic even when the
    // storage layer defaults to the product data dir.
    const storage = yield* Storage.open({
      projectRoot: root,
      env: { BANYANCODE_PROJECT_DB_DIR: join(root, ".banyancode-db") },
    })
    const config = BanyanConfig.make({
      directory: root,
      projectRoot: root,
      globalDir: join(root, "no-global-config"),
      home: root,
      env: {},
    })
    return { storage, verifier: make({ storage, config }) }
  })

const runAll = (root: string) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const { verifier } = yield* openDeps(root)
        return yield* Effect.all([
          verifier.typecheck({ projectRoot: root }),
          verifier.test({ path: "main.rs", projectRoot: root }),
          verifier.lint({ projectRoot: root }),
          verifier.compile({ path: "main.rs", projectRoot: root }),
        ])
      }),
    ),
  )

describe("verify service", () => {
  test("typecheck runs the project script and caches the run for one hour", async () => {
    await withProject(async (root) => {
      await commitAll(root)
      const outcome = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const { storage, verifier } = yield* openDeps(root)
            const first = yield* verifier.typecheck({ projectRoot: root })
            const second = yield* verifier.typecheck({ projectRoot: root })
            const rows = yield* storage.query<RunRow>(
              "SELECT kind, target, status, duration_ms, summary, raw_output, cache_key FROM verification_runs ORDER BY id",
            )
            return { first, second, rows }
          }),
        ),
      )

      expect(outcome.first.status).toBe("passed")
      expect(outcome.first.cacheHit).toBe(false)
      expect(outcome.first.command).toContain("bun run typecheck")
      expect(outcome.first.durationMs).toBeGreaterThanOrEqual(0)
      expect(outcome.second.cacheHit).toBe(true)
      expect(outcome.second.status).toBe("passed")

      expect(outcome.rows.length).toBe(1)
      expect(outcome.rows[0]?.kind).toBe("typecheck")
      expect(outcome.rows[0]?.status).toBe("passed")
      expect(outcome.rows[0]?.duration_ms).not.toBeNull()
      expect(outcome.rows[0]?.cache_key?.length).toBe(16)
      expect(JSON.parse(outcome.rows[0]?.summary ?? "{}")).toEqual({})
    })
  })

  test("an edit or a new file runs the check again instead of answering from the cache", async () => {
    await withProject(async (root) => {
      await commitAll(root)
      const outcome = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const { verifier } = yield* openDeps(root)
            const check = verifier.test({ path: "src/sum.test.ts", projectRoot: root })
            const first = yield* check
            const repeat = yield* check
            yield* Effect.promise(() => writeFile(join(root, "src", "sum.ts"), "export const sum = () => 0\n", "utf8"))
            const edited = yield* check
            yield* Effect.promise(() => writeFile(join(root, "src", "new.ts"), "export const added = 1\n", "utf8"))
            const added = yield* check
            return [first, repeat, edited, added].map((run) => [run.status, run.cacheHit])
          }),
        ),
      )
      expect(outcome).toEqual([
        ["passed", false],
        ["passed", true],
        ["failed", false],
        ["failed", false],
      ])
    })
  })

  test("a real bun test run is parsed and recorded separately", async () => {
    await withProject(async (root) => {
      const outcome = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const { storage, verifier } = yield* openDeps(root)
            const result = yield* verifier.test({ path: "src/sum.test.ts", projectRoot: root })
            const rows = yield* storage.query<RunRow>(
              "SELECT kind, target, status, duration_ms, summary, raw_output, cache_key FROM verification_runs ORDER BY id",
            )
            return { result, rows }
          }),
        ),
      )

      expect(outcome.result.status).toBe("passed")
      expect(outcome.result.command).toBe(`bun test ${join(root, "src", "sum.test.ts")}`)
      expect(outcome.result.summary.passed).toBe(1)
      expect(outcome.result.summary.failed).toBe(0)
      expect(outcome.rows.length).toBe(1)
      expect(outcome.rows[0]?.kind).toBe("test")
      expect(outcome.rows[0]?.status).toBe("passed")
      expect(outcome.rows[0]?.raw_output).toContain("pass")
    })
  })

  test("commands.lint override runs through the shell", async () => {
    await withProject(async (root) => {
      const outcome = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const { storage, verifier } = yield* openDeps(root)
            const result = yield* verifier.lint({ projectRoot: root })
            const rows = yield* storage.query<RunRow>(
              "SELECT kind, target, status, duration_ms, summary, raw_output, cache_key FROM verification_runs ORDER BY id",
            )
            return { result, rows }
          }),
        ),
      )

      expect(outcome.result.status).toBe("passed")
      expect(outcome.result.command).toBe(`${JSON.stringify(process.execPath)} lint.js`)
      expect(outcome.result.rawOutput).toContain("lint-ok")
      expect(outcome.rows[0]?.kind).toBe("lint")
      expect(outcome.rows[0]?.status).toBe("passed")
    })
  })

  test("a long lint run keeps its first error and final summary in rawOutput", async () => {
    await withProject(async (root) => {
      await writeFile(
        join(root, "lint.js"),
        [
          'const filler = "x".repeat(12)',
          'console.log("src/a.ts:1:1 error first-problem")',
          "for (let line = 2; line < 5000; line++) console.log(`src/a.ts:${line}:1 warning ${filler}`)",
          'console.log("summary: 1 error, 4998 warnings")',
        ].join("\n"),
        "utf8",
      )
      const ctx = { permission: { assert: () => Effect.void } } as unknown as Context
      const outputs = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const lint = makeLintTool(ctx, (yield* openDeps(root)).verifier)
            const full = yield* lint.execute({ projectRoot: root }, {} as never)
            const limited = yield* lint.execute({ projectRoot: root, limit: 4_096 }, {} as never)
            return [full.output?.rawOutput ?? "", limited.output?.rawOutput ?? ""]
          }),
        ),
      )

      expect(outputs.map((output) => Buffer.byteLength(output) <= 4_096)).toEqual([false, true])
      outputs.forEach((output) => {
        expect(Buffer.byteLength(output)).toBeLessThanOrEqual(65_536)
        expect(output).toStartWith("src/a.ts:1:1 error first-problem\n")
        expect(output.trimEnd()).toEndWith("\nsummary: 1 error, 4998 warnings")
        expect(output).toMatch(/\n\[\.\.\. \d+ lines \(\d+ bytes\) omitted \.\.\.\]\n/)
      })
    })
  })

  test("a failing typecheck reports failed and records the failure", async () => {
    await withProject(
      async (root) => {
        const outcome = await Effect.runPromise(
          Effect.scoped(
            Effect.gen(function* () {
              const { storage, verifier } = yield* openDeps(root)
              const result = yield* verifier.typecheck({ projectRoot: root })
              const rows = yield* storage.query<RunRow>(
                "SELECT kind, target, status, duration_ms, summary, raw_output, cache_key FROM verification_runs ORDER BY id",
              )
              return { result, rows }
            }),
          ),
        )

        expect(outcome.result.status).toBe("failed")
        expect(outcome.result.rawOutput).toContain("error TS")
        expect(outcome.rows[0]?.status).toBe("failed")
      },
      { failingTypecheck: true },
    )
  })

  test("a project without package.json runs the configured commands", async () => {
    const root = await mkdtemp(join(tmpdir(), "banyancode-verify-"))
    roots.push(root)
    await writeFile(join(root, "check.js"), "console.log(`${process.argv[2]}-ok`)\n", "utf8")
    const command = (kind: string) => `${JSON.stringify(process.execPath)} check.js ${kind}`
    await writeFile(
      join(root, "banyancode.json"),
      JSON.stringify({
        commands: {
          typecheck: command("typecheck"),
          test: command("test"),
          lint: command("lint"),
          compile: command("compile"),
        },
      }),
      "utf8",
    )

    const results = await runAll(root)

    expect(results.map((result) => [result.kind, result.status, result.command, result.rawOutput?.trim()])).toEqual(
      ["typecheck", "test", "lint", "compile"].map((kind) => [kind, "passed", command(kind), `${kind}-ok`]),
    )
  })

  test("a project without package.json or commands says how to configure one and runs nothing", async () => {
    const root = await mkdtemp(join(tmpdir(), "banyancode-verify-"))
    roots.push(root)

    const results = await runAll(root)

    expect(results.map((result) => [result.kind, result.status, result.command])).toEqual(
      ["typecheck", "test", "lint", "compile"].map((kind) => [kind, "errored", ""]),
    )
    results.forEach((result) => {
      expect(result.rawOutput).toContain(`${result.kind}: no command is configured`)
      expect(result.rawOutput).toContain(`Set commands.${result.kind} in banyancode.json`)
    })
  })

  test("path containment rejects escapes before spawning", async () => {
    expect(withinProject("C:/repo", "src/a.ts")).toBe(true)
    expect(withinProject("C:/repo", "../outside.ts")).toBe(false)
    expect(withinProject("C:/repo", "../repo-other/x.ts")).toBe(false)
  })

  test("RPC handlers default projectRoot to the registered location", async () => {
    const roots: string[] = []
    const verifier = {
      detect: () => Effect.die("unused"),
      typecheck: (input: { projectRoot?: string }) =>
        Effect.sync(() => {
          roots.push(input.projectRoot ?? "")
          return {
            kind: "typecheck" as const,
            target: input.projectRoot ?? "",
            status: "passed" as const,
            summary: {},
            durationMs: 1,
            cacheHit: false,
            rawOutput: undefined,
            command: "bun run typecheck",
          }
        }),
      test: () => Effect.die("unused"),
      lint: () => Effect.die("unused"),
      compile: () => Effect.die("unused"),
    }
    const rpc = handlers(verifier as never, { projectRoot: "/ctx/project" })
    const rpcContext = { error: () => { throw new Error("unexpected rpc error") } } as never
    const result = await Effect.runPromise(rpc.typecheck({}, rpcContext))
    expect(result.status).toBe("passed")
    expect(result.command).toBe("bun run typecheck")
    expect(roots).toEqual(["/ctx/project"])
  })
})
