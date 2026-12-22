import { expect, test } from "bun:test"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { make as makeIndexer } from "../../src/codegraph/codegraph-indexer.js"
import { make as makeRepo } from "../../src/codegraph/codegraph-repo.js"
import type { SmartSearch } from "../../src/config/schema.js"
import { make as makeSections, type SectionsDeps } from "../../src/smart-search/sections.js"
import { Storage } from "../../src/storage/index.js"

const SOURCE = Array.from({ length: 6 }, (_, index) => `export function step${index}() {\n  return "body ${index}"\n}`).join("\n")

const read = async (input: {
  readonly setting?: SmartSearch
  readonly scores?: Readonly<Record<string, number>>
  readonly fail?: boolean
}) => {
  const root = await mkdtemp(path.join(tmpdir(), "banyancode-sections-"))
  await writeFile(path.join(root, "steps.ts"), SOURCE)
  const asked: string[] = []
  const host = {
    model: { list: () => Effect.succeed({ data: [{ providerID: "opencode-go", id: "gemini-decision-2" }] }) },
    session: {
      context: () => Effect.succeed([{ type: "user", text: "Change what the fourth step returns" }]),
    },
    experimental: {
      generate: {
        decisions: (request: {
          input: Array<{ text: string }>
          questions: Array<{ name: string; choices: Array<{ value: string; description: string }> }>
        }) => {
          asked.push(JSON.stringify(request))
          if (input.fail === true) return Effect.fail("429")
          const question = request.questions[0]!
          return Effect.succeed({
            answers: [
              {
                type: "choice",
                name: question.name,
                probabilities: question.choices.map((choice) => ({
                  value: choice.value,
                  probability: input.scores?.[choice.description.split(" ")[1]!] ?? 0,
                })),
              },
            ],
          })
        },
      },
    },
  } as unknown as SectionsDeps["host"]
  const text = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const storage = yield* Storage.open({ projectRoot: root, env: { BANYANCODE_PROJECT_DB_DIR: path.join(root, ".db") } })
        const repo = makeRepo(storage)
        const indexer = yield* makeIndexer(repo, storage)
        const result = yield* indexer.index({ root, force: true })
        yield* repo.bumpVersion({ eligibleFiles: result.eligibleFiles, indexedRoot: root })
        return yield* makeSections({
          host,
          repo,
          config: {
            get: () =>
              Effect.succeed({ config: { banyancode_smart_search: input.setting ?? { enabled: true, read_sections: true } } } as never),
          },
        })({ sessionID: "ses_1", path: "steps.ts" })
      }),
    ),
  ).finally(() => rm(root, { recursive: true, force: true }))
  return { text, asked }
}

test("adds the likely sections with real line numbers and sends no source", async () => {
  const { text, asked } = await read({ scores: { step3: 0.8, step1: 0.15, step5: 0.01 } })
  expect(text).toContain('10: export function step3() {\n11:   return "body 3"\n12: }')
  expect(asked[0]).toContain("Change what the fourth step returns")
  expect(asked[0]).not.toContain("body 3")
})

test("adds nothing when it is off, unsure or the model fails", async () => {
  const off = await read({ setting: {}, scores: { step3: 0.8 } })
  expect(off).toEqual({ text: undefined, asked: [] })
  const disabled = await read({ setting: { enabled: false, read_sections: true }, scores: { step3: 0.8 } })
  expect(disabled).toEqual({ text: undefined, asked: [] })
  expect((await read({ scores: { step3: 0.02 } })).text).toBeUndefined()
  expect((await read({ fail: true })).text).toBeUndefined()
})
