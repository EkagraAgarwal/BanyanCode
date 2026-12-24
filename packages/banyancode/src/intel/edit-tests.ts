import path from "node:path"
import { Duration, Effect, type Scope } from "effect"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { Tool } from "@opencode/schema/tool"
import { Checkout } from "../checkout.js"
import { bfs } from "./bfs.js"
import type { CodegraphPort } from "./codegraph-port.js"
import { isTestFilePath } from "./paths.js"
import { ALL_EDGE_KINDS } from "./resolve.js"

/**
 * Names the tests that cover a file after edit/write/patch, as one line on the
 * tool result. Telling a model which tests touch the code it just changed cut
 * its test regressions (TDAD, arXiv 2603.17973); telling it to "do TDD" did
 * not, so this is a fact line, not an instruction.
 *
 * Reads only the graph that is already built: a file missing from the index
 * (cold graph, new file, non-code file) adds nothing, and a slow lookup is cut
 * off at the deadline with the result unchanged.
 */

const TARGETS = new Set(["edit", "write", "patch"])

export const EDIT_TESTS_TIMEOUT_MS = 500
const MAX_NAMED = 4
// Depth 1: tests that use the file directly. Depth 2: tests of its direct users.
const MAX_DEPTH = 2
const RESULT_LIMIT = 200

export const registerEditTestsHook = (
  ctx: Context,
  port: CodegraphPort,
  timeoutMs: number = EDIT_TESTS_TIMEOUT_MS,
): Effect.Effect<void, never, Scope.Scope> =>
  ctx.tool.hook("execute.after", (event) => {
    if (event.status !== "completed") return Effect.void
    if (!TARGETS.has(event.tool)) return Effect.void
    const edited = editedFiles(event.tool, event.input, event.result, ctx.location.directory).filter(
      (file) => !isTestFilePath(file),
    )
    if (edited.length === 0) return Effect.void
    const roots = Checkout.linked(ctx.location)
    return coveringTests(
      port,
      roots ? edited.map((file) => Checkout.movePaths(file, roots.checkout, roots.main) as string) : edited,
    ).pipe(
      Effect.timeoutOption(Duration.millis(timeoutMs)),
      Effect.map((found) => {
        if (found._tag === "None" || found.value.length === 0) return
        const names = found.value.map((file) =>
          path
            .relative(
              ctx.location.directory,
              roots ? (Checkout.movePaths(file, roots.main, roots.checkout) as string) : file,
            )
            .replaceAll("\\", "/"),
        )
        const more = names.length - MAX_NAMED
        const line = `\n\nTests covering ${edited.length === 1 ? "this file" : "these files"}: ${names.slice(0, MAX_NAMED).join(", ")}${more > 0 ? ` and ${more} more` : ""}.`
        event.result = { ...event.result, content: append(event.result.content, line) }
      }),
      Effect.catchCause(() => Effect.void),
    )
  })

/** Indexed test files reaching the edited files within two incoming hops, nearest first. */
const coveringTests = (port: CodegraphPort, files: readonly string[]) =>
  Effect.gen(function* () {
    const indexed = (yield* Effect.forEach(files, (file) => port.getFileByPath(file))).filter(
      (file) => file !== undefined,
    )
    if (indexed.length === 0) return []
    const start = (yield* Effect.forEach(indexed, (file) => port.nodesByFile(file.id))).flat().map((node) => node.id)
    const run = yield* bfs(port, {
      start,
      direction: "incoming",
      edgeKinds: ALL_EDGE_KINDS,
      maxDepth: MAX_DEPTH,
      resultLimit: RESULT_LIMIT,
    })
    // Nearest depth per file; ties sort by path so the line is stable between edits.
    const depthByFileID = new Map<string, number>()
    for (const result of run.results.toSorted((a, b) => a.depth - b.depth)) {
      if (!depthByFileID.has(result.node.fileID)) depthByFileID.set(result.node.fileID, result.depth)
    }
    for (const file of indexed) depthByFileID.delete(file.id)
    const tests = yield* Effect.forEach([...depthByFileID], ([id, depth]) =>
      port.fileByID(id).pipe(Effect.map((file) => ({ path: file?.path, depth }))),
    )
    return tests
      .filter((test): test is { path: string; depth: number } => test.path !== undefined && isTestFilePath(test.path))
      .toSorted((a, b) => a.depth - b.depth || a.path.localeCompare(b.path))
      .map((test) => test.path)
  })

const editedFiles = (tool: string, input: unknown, result: Tool.Result, directory: string): string[] => {
  if (tool === "patch") {
    const output = result.output as { applied?: { type?: string; target?: string }[] } | undefined
    return (output?.applied ?? [])
      .filter((item) => item.type !== "delete" && typeof item.target === "string")
      .map((item) => path.resolve(directory, item.target!))
  }
  const value = (input as { path?: unknown } | undefined)?.path
  return typeof value === "string" ? [path.resolve(directory, value)] : []
}

// Hooks see content as parts, and the model sees text parts joined with "\n", so a
// separate part would add a blank line: extend the last text part instead.
const append = (content: Tool.Result["content"], suffix: string): Tool.Result["content"] => {
  if (typeof content === "string") return content + suffix
  if (content === undefined) return suffix
  const last = content.at(-1)
  if (last?.type === "text") return [...content.slice(0, -1), { ...last, text: last.text + suffix }]
  return [...content, { type: "text", text: suffix }]
}
