import { readFile } from "node:fs/promises"
import path from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import type { Interface as CodegraphRepo } from "../codegraph/codegraph-repo.js"
import type { CodegraphNode } from "../codegraph/types.js"
import type { Interface as Config } from "../config/service.js"
import { buildPathCandidates } from "../intel/resolve.js"
import { choose, decisionModels, rank, type Host } from "./models.js"

/**
 * The parts of a large file an agent most likely wants next.
 *
 * An outline is nearly always followed by another read of the same file. A
 * decision model sees the task and the file's symbol list (never its source) and
 * picks the symbols; their source is then read from disk and added to the outline.
 */

const KINDS: ReadonlySet<string> = new Set(["function", "method", "class", "type"])
const MAX_SYMBOLS = 200
const MAX_PICKS = 5
/** Below this the model is guessing, and a wrong section costs more than it saves. */
const MIN_PROBABILITY = 0.04
const CONTEXT_LINES = 12
const MAX_SECTION_LINES = 260
const MAX_CHARS = 28_000
const MAX_TASK_CHARS = 6_000
const TIMEOUT = "2 seconds"

export interface SectionsInput {
  readonly sessionID: string
  readonly path: string
}

export type Sections = (input: SectionsInput) => Effect.Effect<string | undefined>

export interface SectionsDeps {
  readonly host: Host & Pick<Context, "session">
  readonly repo: Pick<CodegraphRepo, "getMeta" | "getFileByPath" | "listNodesByFile">
  readonly config: Pick<Config, "get">
}

export const make =
  (deps: SectionsDeps): Sections =>
  (input) =>
    Effect.gen(function* () {
      const setting = (yield* deps.config.get()).config.banyancode_smart_search
      if (setting?.read_sections !== true) return undefined
      const model = choose(setting, yield* decisionModels(deps.host)).decision
      if (model === undefined) return undefined

      const task = yield* taskOf(deps.host, input.sessionID)
      if (task === "") return undefined
      const root = (yield* deps.repo.getMeta())?.indexedRoot
      const file = yield* findFile(deps.repo, input.path, root)
      if (file === undefined) return undefined
      const symbols = candidates(yield* deps.repo.listNodesByFile(file.id))
      if (symbols.length < 2) return undefined

      const scores = yield* rank(deps.host, model, {
        text: `Task for a coding agent:\n${task}\n\nThe agent has opened ${input.path}.`,
        instructions: "Which symbol in this file does the agent most need to read or edit for the task?",
        choices: symbols.map((symbol, index) => ({
          value: String(index),
          description: `${symbol.kind} ${symbol.name} lines ${symbol.startLine}-${symbol.endLine} ${(symbol.signature ?? "").slice(0, 110)}`,
        })),
      })
      const picked = symbols
        .map((symbol, index) => ({ symbol, score: scores.get(String(index)) ?? 0 }))
        .filter((item) => item.score >= MIN_PROBABILITY)
        .toSorted((left, right) => right.score - left.score)
        .slice(0, MAX_PICKS)
        .map((item) => item.symbol)
      if (picked.length === 0) return undefined

      const absolute = path.isAbsolute(input.path) ? input.path : path.join(root ?? "", input.path)
      const lines = (yield* Effect.tryPromise(() => readFile(absolute, "utf8"))).split(/\r?\n/)
      return render(picked, lines)
    }).pipe(
      Effect.timeout(TIMEOUT),
      // An extra: without it the agent simply asks for the lines it wants.
      Effect.catchCause(() => Effect.succeed(undefined)),
    )

const taskOf = (host: SectionsDeps["host"], sessionID: string) =>
  host.session.context({ sessionID: sessionID as never }).pipe(
    Effect.map((messages) => {
      const request = messages.findLast((message) => message.type === "user")
      const said = messages.findLast((message) => message.type === "assistant")
      const plan =
        said?.type === "assistant" ? said.content.flatMap((part) => (part.type === "text" ? [part.text] : [])).join("\n") : ""
      const text = request?.type === "user" ? request.text : ""
      return [text.slice(0, MAX_TASK_CHARS), plan.slice(-800)].filter((part) => part !== "").join("\n\n")
    }),
  )

const findFile = (repo: SectionsDeps["repo"], target: string, root: string | undefined) =>
  Effect.gen(function* () {
    for (const candidate of buildPathCandidates(target, root))
      for (const spelling of [candidate, candidate.replaceAll("/", "\\")]) {
        const file = yield* repo.getFileByPath(spelling)
        if (file !== undefined) return file
      }
    return undefined
  })

const candidates = (nodes: readonly CodegraphNode[]): readonly CodegraphNode[] => {
  const seen = new Set<string>()
  return nodes
    .filter((node) => KINDS.has(node.kind))
    .toSorted((left, right) => left.startLine - right.startLine)
    .filter((node) => {
      const key = `${node.name}:${node.startLine}`
      if (seen.has(key)) return false
      seen.add(key)
      return true
    })
    .slice(0, MAX_SYMBOLS)
}

/** Whole symbols with a little context, best first until the budget is used, then shown in file order. */
const render = (picked: readonly CodegraphNode[], lines: readonly string[]): string | undefined => {
  const shown = new Set<number>()
  let left = MAX_CHARS
  for (const symbol of picked) {
    const from = Math.max(1, symbol.startLine - CONTEXT_LINES)
    const to = Math.min(symbol.endLine + CONTEXT_LINES, from + MAX_SECTION_LINES - 1, lines.length)
    const added = Array.from({ length: Math.max(0, to - from + 1) }, (_, index) => from + index).filter(
      (line) => !shown.has(line),
    )
    const size = added.reduce((sum, line) => sum + lines[line - 1]!.length + 7, 0)
    if (size > left) continue
    left -= size
    added.forEach((line) => shown.add(line))
  }
  if (shown.size === 0) return undefined
  const body = [...shown]
    .toSorted((left, right) => left - right)
    .flatMap((line, index, all) => [
      ...(index > 0 && all[index - 1] !== line - 1 ? ["..."] : []),
      `${line}: ${lines[line - 1]}`,
    ])
  return `The parts of this file most likely needed for the task, exact and current:\n${body.join("\n")}`
}
