import { describe, expect, test } from "bun:test"
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { make as makeIndexer } from "../../src/codegraph/codegraph-indexer.js"
import { make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import { makeService as makeSearch } from "../../src/codegraph/search/search.js"
import type { SmartSearch } from "../../src/config/schema.js"
import { computeCodeFind, renderCodeFind } from "../../src/intel/code-find.js"
import { make as makePort } from "../../src/integration/codegraph-port.js"
import { make as makeSmartSearch, type Interface } from "../../src/smart-search/index.js"
import { choose, type Host } from "../../src/smart-search/models.js"
import { isPlainLanguage, queryWords } from "../../src/smart-search/words.js"
import { nearest, pack, shorten, unpack } from "../../src/smart-search/vectors.js"
import { Storage } from "../../src/storage/index.js"

const GO = ["opencode-go/gemini-decision-2", "opencode-go/jev-1.16"]

const FILES: Readonly<Record<string, string>> = {
  "src/session/resume.ts": "export function resumeSession(id: string) {\n  return restoreAfterRestart(id)\n}\nexport function restoreAfterRestart(id: string) {\n  return id\n}\n",
  "src/billing/invoice.ts": "export function printInvoice(total: number) {\n  return `invoice ${total}`\n}\n",
  "src/session/list.ts": "export function listSessions() {\n  return ['session']\n}\n",
  "test/resume.test.ts": "export function resumeSessionAfterRestartFixture() {\n  return 'session resume restart'\n}\n",
}

interface Calls {
  readonly decisions: string[][]
  readonly embedded: string[]
}

/** The network edge only: which models exist, the credential, and what the two endpoints answer. */
const makeHost = (calls: Calls, decide: (paths: string[]) => Effect.Effect<Record<string, number>, unknown>) =>
  ({
    model: { list: () => Effect.succeed({ data: GO.map((name) => ({ providerID: "opencode-go", id: name.slice(12) })) }) },
    provider: { get: () => Effect.fail("unknown provider") },
    integration: {
      connection: {
        active: () => Effect.succeed({ type: "credential", id: "cred" }),
        resolve: () => Effect.succeed({ type: "key", key: "test-key" }),
      },
    },
    experimental: {
      generate: {
        decisions: (input: { questions: Array<{ name: string; choices: Array<{ value: string }> }> }) => {
          const paths = input.questions[0]!.choices.map((choice) => choice.value)
          calls.decisions.push(paths)
          return decide(paths).pipe(
            Effect.map((scores) => ({
              answers: [
                {
                  type: "choice",
                  name: input.questions[0]!.name,
                  value: paths[0],
                  probabilities: paths.map((value) => ({ value, probability: scores[value] ?? 0 })),
                },
              ],
            })),
          )
        },
      },
    },
  }) as unknown as Host

/** Embeds a text as [mentions money, everything else]. */
const embeddings = (calls: Calls, status = 200) =>
  (async (_url: string, init: { body: string }) => {
    const input = (JSON.parse(init.body) as { input: string[] }).input
    calls.embedded.push(...input)
    if (status !== 200) return new Response("no", { status })
    return Response.json({
      data: input.map((text, index) => ({ index, embedding: /invoice|money/.test(text) ? [1, 0] : [0, 1] })),
    })
  }) as unknown as typeof fetch

const withProject = async (
  input: {
    setting?: SmartSearch
    decide?: (paths: string[]) => Effect.Effect<Record<string, number>, unknown>
    status?: number
    files?: Readonly<Record<string, string>>
  },
  run: (project: { smart: Interface; calls: Calls; root: string; reindex: () => Effect.Effect<unknown>; find: (target: string, include?: string) => Effect.Effect<string> }) => Effect.Effect<void>,
) => {
  const root = await mkdtemp(path.join(tmpdir(), "banyancode-smart-"))
  for (const [file, content] of Object.entries({ ...FILES, ...input.files })) {
    await mkdir(path.dirname(path.join(root, file)), { recursive: true })
    await writeFile(path.join(root, file), content)
  }
  const calls: Calls = { decisions: [], embedded: [] }
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const storage = yield* Storage.open({ projectRoot: root, env: { BANYANCODE_PROJECT_DB_DIR: path.join(root, ".db") } })
        const repo = makeRepo(storage)
        const indexer = yield* makeIndexer(repo, storage)
        const reindex = () =>
          indexer
            .index({ root, force: true })
            .pipe(Effect.flatMap((result) => repo.bumpVersion({ eligibleFiles: result.eligibleFiles, indexedRoot: root })), Effect.orDie)
        yield* reindex()
        const names = makeSearch(repo)
        const smart = yield* makeSmartSearch({
          host: makeHost(calls, input.decide ?? (() => Effect.succeed({}))),
          storage,
          repo,
          names,
          config: { get: () => Effect.succeed({ config: { banyancode_smart_search: input.setting ?? { enabled: true } } } as never) },
          fetch: embeddings(calls, input.status),
        })
        const find = (target: string, include?: string) =>
          computeCodeFind(
            makePort(repo),
            { intent: "search", target, ...(include === undefined ? {} : { include }) },
            { search: names, structural: {} as never, smart },
          ).pipe(Effect.map(renderCodeFind))
        yield* run({ smart, calls, root, reindex, find })
      }),
    ),
  ).finally(() => rm(root, { recursive: true, force: true }))
}

const paths = (found: { readonly hits: ReadonlyArray<{ readonly path: string }> }) => found.hits.map((hit) => hit.path)

describe("smart search setting", () => {
  test("is off until turned on, then defaults to the Go plan's models", () => {
    expect(choose(undefined, GO)).toEqual({ enabled: false, source: "off" })
    expect(choose({ read_sections: true }, GO)).toEqual({ enabled: false, source: "off" })
    expect(choose({ enabled: true }, GO)).toEqual({
      enabled: true,
      source: "setting",
      decision: "opencode-go/gemini-decision-2",
      embedding: "opencode-go/qwen3-embedding-8b",
    })
    expect(choose({ enabled: true }, ["opencode/jev-1.13-free"])).toEqual({ enabled: true, source: "setting" })
  })

  test("an explicit setting wins, and each model can be replaced or dropped", () => {
    expect(choose({ enabled: false }, GO)).toEqual({ enabled: false, source: "setting" })
    expect(choose({ enabled: true, decision_model: "openrouter/x/y", embedding_model: false }, [])).toEqual({
      enabled: true,
      source: "setting",
      decision: "openrouter/x/y",
    })
    expect(choose({ enabled: true, embedding_model: "openai/text-embedding-3-small" }, GO)).toMatchObject({
      decision: "opencode-go/gemini-decision-2",
      embedding: "openai/text-embedding-3-small",
    })
  })
})

describe("queries and vectors", () => {
  test("only descriptions count as plain language", () => {
    expect(isPlainLanguage("where sessions are resumed after restart")).toBe(true)
    expect(isPlainLanguage("resumeSession")).toBe(false)
    expect(isPlainLanguage("SessionRunner.resume")).toBe(false)
    expect(isPlainLanguage("the session")).toBe(false)
    expect(queryWords("Fix the resumeSession bug in resumeSession")).toEqual(["resume", "session", "bug"])
  })

  test("packed vectors keep their order of similarity", () => {
    const vectors = [
      unpack("far", pack([0, 1, 0])),
      unpack("near", pack([0.02, 0.001, 0])),
      unpack("between", pack([1, 1, 0])),
      unpack("other model", pack([1, 0])),
    ]
    expect(nearest([1, 0, 0], vectors, 3)).toEqual(["near", "between", "far"])
  })

  test("only models trained for it are shortened", () => {
    const vector = Array.from({ length: 1024 }, () => 1)
    expect(shorten("opencode-go/qwen3-embedding-8b", vector)).toHaveLength(256)
    expect(shorten("local/bge-m3", vector)).toHaveLength(1024)
  })
})

describe("smart search", () => {
  test("off: ranks locally, leaves out tests unless asked, and sends nothing", () =>
    withProject({ setting: { enabled: false } }, ({ smart, calls }) =>
      Effect.gen(function* () {
        const found = yield* smart.search("resume a session after restart", 10)
        expect(found.ranking).toBe("keywords")
        expect(paths(found)[0]).toBe("src/session/resume.ts")
        const tests = yield* smart.search("test fixture for resume after restart", 10)
        expect(paths(tests)).toContain("test/resume.test.ts")
        expect(calls).toEqual({ decisions: [], embedded: [] })
      }),
    ))

  test("the decision model orders the candidates and never sees code", () =>
    withProject(
      { setting: { enabled: true, embedding_model: false }, decide: () => Effect.succeed({ "src/session/list.ts": 0.9 }) },
      ({ smart, calls }) =>
        Effect.gen(function* () {
          const found = yield* smart.search("resume a session after restart", 10)
          expect(found.ranking).toBe("keywords+decision")
          expect(paths(found).slice(0, 2)).toEqual(["src/session/list.ts", "src/session/resume.ts"])
          expect(new Set(calls.decisions[0]).size).toBe(calls.decisions[0]!.length)
          expect(calls.embedded).toEqual([])
        }),
    ))

  test("a failing decision model leaves the local order", () =>
    withProject({ setting: { enabled: true, embedding_model: false }, decide: () => Effect.fail("429") }, ({ smart }) =>
      Effect.gen(function* () {
        const found = yield* smart.search("resume a session after restart", 10)
        expect(found.ranking).toBe("keywords")
        expect(paths(found)[0]).toBe("src/session/resume.ts")
      }),
    ))

  const settled = (smart: Interface) =>
    Effect.gen(function* () {
      while (true) {
        const status = yield* smart.status()
        if (status.problem !== undefined || (status.total > 0 && status.embedded === status.total)) return status
        yield* Effect.sleep("5 millis")
      }
    })

  test("embeddings add files the words miss, skip tests, and only resend changed code", () =>
    withProject({ setting: { enabled: true, decision_model: false } }, ({ smart, calls, root, reindex }) =>
      Effect.gen(function* () {
        const first = yield* smart.search("session money owed", 10)
        expect(first.ranking).toBe("keywords")
        yield* settled(smart)
        expect(calls.embedded.some((text) => text.includes("Fixture"))).toBe(false)
        expect(calls.embedded.some((text) => text.startsWith("src/billing/invoice.ts\n"))).toBe(true)
        const second = yield* smart.search("session money owed", 10)
        expect(second.ranking).toBe("keywords+embeddings")
        expect(paths(second)).toContain("src/billing/invoice.ts")

        calls.embedded.length = 0
        yield* Effect.promise(() => writeFile(path.join(root, "src/session/list.ts"), "export function listAll() {\n  return 1\n}\n"))
        yield* reindex()
        yield* smart.search("session money owed", 10)
        const status = yield* settled(smart)
        expect(calls.embedded.filter((text) => text.startsWith("src/"))).toHaveLength(1)
        expect(status.problem).toBeUndefined()
      }),
    ))

  test("a first search in a large project also starts the embeddings", () =>
    withProject(
      {
        setting: { enabled: true, decision_model: false },
        files: Object.fromEntries(
          Array.from({ length: 301 }, (_, index) => [`src/many/file${index}.ts`, `export function many${index}() {}\n`]),
        ),
      },
      ({ smart, calls }) =>
        Effect.gen(function* () {
          yield* smart.search("resume a session after restart", 10)
          expect((yield* settled(smart)).embedded).toBeGreaterThan(301)
          expect(calls.embedded.filter((text) => text === "resume a session after restart")).toEqual([])
        }),
    ))

  test("a refused embedding request is reported once and leaves the local ranking", () =>
    withProject({ setting: { enabled: true, decision_model: false }, status: 401 }, ({ smart, calls }) =>
      Effect.gen(function* () {
        yield* smart.search("resume a session after restart", 10)
        expect((yield* settled(smart)).problem).toContain("HTTP 401")
        const requests = calls.embedded.length
        const found = yield* smart.search("resume a session after restart", 10)
        expect(found.ranking).toBe("keywords")
        expect(paths(found)[0]).toBe("src/session/resume.ts")
        expect(calls.embedded).toHaveLength(requests)
      }),
    ))

  test("code_find shows ranked paths for a description and keeps the scope", () =>
    withProject({ setting: { enabled: false } }, ({ find }) =>
      Effect.gen(function* () {
        const text = yield* find("resume a session after restart")
        expect(text).toContain("ranking=keywords")
        expect(text).toMatch(/1\. \w+ \w+ \(src\/session\/resume\.ts:\d+-\d+\)/)
        const scoped = yield* find("resume a session after restart", "src/billing/**")
        expect(scoped).not.toContain("src/session")
        const name = yield* find("resumeSession")
        expect(name).not.toContain("ranking=")
        expect(name.replaceAll("\\", "/")).toContain("src/session/resume.ts:")
      }),
    ))
})
