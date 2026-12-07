import { promises as fs } from "node:fs"
import path from "node:path"
import { Effect } from "effect"
import { bfs } from "./bfs.js"
import type { CodegraphPort } from "./codegraph-port.js"
import { formatOutline, repoRelativePath } from "./format.js"
import { computeOutline } from "./outline.js"
import { CALLER_EDGE_KINDS, resolveFileByPath, resolveGraphTarget } from "./resolve.js"
import type {
  ExcerptCaller,
  ExcerptCandidate,
  ExcerptInput,
  ExcerptOutput,
  ExcerptTarget,
  GraphFile,
  GraphNode,
  Outline,
} from "./types.js"

/**
 * `repo op=excerpt`: the source a work packet needs, not a map of where it
 * lives.
 *
 * Symbols resolve through the shared resolver cascade (`resolve.ts`), paths
 * through the graph file table. Code is read from disk so line numbers match
 * what an edit will see, falling back to the node's stored `code` when the
 * read fails. `budget_tokens` counts chars / 4 and is spread across targets in
 * order; the first target that cannot fit its share is truncated with a
 * visible marker and the remaining targets are skipped.
 */

const DEFAULT_BUDGET_TOKENS = 1500
const MAX_BUDGET_TOKENS = 8000
const CHARS_PER_TOKEN = 4
const MAX_TARGETS = 20
const MAX_CALLERS = 5
/** Node kinds that count as callers in an excerpt; everything else is skipped. */
const CALLER_NODE_KINDS: ReadonlySet<string> = new Set(["function", "method", "class", "test", "route", "variable"])
/**
 * Data and doc files index their keys as `variable` nodes, so a manifest like
 * `package.json` ("version") can look like a caller. Only code files are calls.
 */
const CALLER_FILE_EXTENSIONS: ReadonlySet<string> = new Set([
  "json",
  "jsonc",
  "yaml",
  "yml",
  "toml",
  "lock",
  "md",
  "mdx",
  "txt",
  "ini",
  "env",
])
const MAX_CANDIDATES = 3
const MAX_SIGNATURE_CHARS = 120
// Headroom for the `… truncated (N more lines)` marker while fitting lines.
const TRUNCATION_RESERVE = 40

const RANGE = /^(.*):(\d+)-(\d+)$/

type RangeTarget = { readonly path: string; readonly startLine: number; readonly endLine: number }

const parseRange = (target: string): RangeTarget | undefined => {
  const match = RANGE.exec(target.trim())
  if (!match) return undefined
  const startLine = Number(match[2])
  const endLine = Number(match[3])
  if (!Number.isInteger(startLine) || !Number.isInteger(endLine)) return undefined
  if (startLine < 1 || endLine < startLine) return undefined
  return { path: match[1]!, startLine, endLine }
}

const absolutePath = (root: string, filePath: string): string =>
  path.isAbsolute(filePath) ? filePath : path.join(root, filePath)

const readFileLines = (root: string, file: GraphFile): Effect.Effect<readonly string[] | undefined> =>
  Effect.promise(() => fs.readFile(absolutePath(root, file.path), "utf8")).pipe(
    Effect.map((content) => content.split(/\r?\n/)),
    Effect.orElseSucceed(() => undefined),
  )

const clampRange = (
  lines: readonly string[],
  startLine: number,
  endLine: number,
): { readonly startLine: number; readonly endLine: number } => {
  const start = Math.max(1, Math.min(startLine, Math.max(1, lines.length)))
  const end = Math.max(start, Math.min(endLine, Math.max(start, lines.length)))
  return { startLine: start, endLine: end }
}

const sliceLines = (lines: readonly string[], startLine: number, endLine: number): string[] => {
  if (lines.length === 0) return []
  const range = clampRange(lines, startLine, endLine)
  return lines.slice(range.startLine - 1, range.endLine)
}

const truncationMarker = (omitted: number): string => `\u2026 truncated (${omitted} more lines)`

// Whole lines only: a partial line would misrepresent the file an edit sees.
const takeLines = (lines: readonly string[], maxChars: number): number => {
  let used = 0
  let taken = 0
  for (const line of lines) {
    const cost = line.length + (taken === 0 ? 0 : 1)
    if (used + cost > maxChars) break
    used += cost
    taken += 1
  }
  return taken
}

type Block = {
  readonly content: string
  readonly code?: string
  readonly truncated: boolean
  readonly omittedLines: number
}

type Caller = ExcerptCaller
type Candidate = ExcerptCandidate

/** Header plus body, truncated by whole lines to `maxChars`. */
const fitText = (header: string, body: readonly string[], maxChars: number): Block => {
  const full = body.length === 0 ? header : `${header}\n${body.join("\n")}`
  if (full.length <= maxChars) {
    return { content: full, ...(body.length > 0 ? { code: body.join("\n") } : {}), truncated: false, omittedLines: 0 }
  }
  const reserve = truncationMarker(body.length).length + 1
  const taken = takeLines(body, Math.max(0, maxChars - header.length - 1 - reserve))
  const omitted = body.length - taken
  const content = [header, ...body.slice(0, taken), truncationMarker(omitted)].join("\n")
  return { content, code: body.slice(0, taken).join("\n"), truncated: true, omittedLines: omitted }
}

type ResolvedSpec = {
  readonly path: string
  readonly startLine: number
  readonly endLine: number
  readonly kind: string
  readonly name: string
  readonly language?: string
  readonly source: "disk" | "graph" | "none"
  readonly lines: readonly string[]
  readonly callers: readonly Caller[]
  readonly outline?: Outline
}

const renderResolved = (spec: ResolvedSpec, maxChars: number): Block => {
  const header = `${spec.path}:${spec.startLine}-${spec.endLine} ${spec.kind} ${spec.name}`
  if (spec.outline) return fitText(header, formatOutline(spec.outline, spec.path).split("\n"), maxChars)

  const fence = "```" + (spec.language ?? "")
  const callerLines: string[] =
    spec.callers.length === 0
      ? []
      : ["callers:", ...spec.callers.map((caller) => `  ${caller.path}:${caller.line} ${caller.signature}`)]
  const assemble = (codeLines: readonly string[], marker?: string, withCallers = true): string =>
    [header, fence, ...codeLines, "```", ...(marker ? [marker] : []), ...(withCallers ? callerLines : [])].join("\n")

  const fullCode = spec.lines.join("\n")
  const full = assemble(spec.lines)
  if (full.length <= maxChars) {
    return { content: full, ...(fullCode.length > 0 ? { code: fullCode } : {}), truncated: false, omittedLines: 0 }
  }

  // Prefer keeping the caller lines; drop them only when they would leave no
  // room for code at all.
  const withCallersOverhead = assemble([], undefined, true).length + 1
  const useCallers = callerLines.length === 0 || withCallersOverhead + TRUNCATION_RESERVE < maxChars
  const overhead = assemble([], undefined, useCallers).length + 1
  const available = maxChars - overhead - TRUNCATION_RESERVE
  const taken = takeLines(spec.lines, Math.max(0, available))
  const omitted = spec.lines.length - taken
  const code = spec.lines.slice(0, taken).join("\n")
  return {
    content: assemble(spec.lines.slice(0, taken), truncationMarker(omitted), useCallers),
    ...(code.length > 0 ? { code } : {}),
    truncated: true,
    omittedLines: omitted,
  }
}

type TargetResult = { readonly entry: ExcerptTarget; readonly block: Block }

const unresolvedResult = (target: string, candidates: readonly Candidate[], maxChars: number): TargetResult => {
  const header = `unresolved: ${target}`
  const body = candidates.map(
    (candidate) =>
      `  ${candidate.kind ? `${candidate.kind} ` : ""}${candidate.name}${
        candidate.path ? ` (${candidate.path}${candidate.line === undefined ? "" : `:${candidate.line}`})` : ""
      }`,
  )
  const block = fitText(header, body, maxChars)
  return {
    entry: {
      target,
      resolved: false,
      truncated: block.truncated,
      ...(block.omittedLines > 0 ? { omittedLines: block.omittedLines } : {}),
      callers: [],
      candidates: [...candidates],
    },
    block,
  }
}

export interface ExcerptResult {
  readonly output: ExcerptOutput
  readonly content: string
}

const normalizeBudget = (value: number | undefined): number => {
  if (value === undefined || !Number.isFinite(value)) return DEFAULT_BUDGET_TOKENS
  return Math.max(1, Math.min(MAX_BUDGET_TOKENS, Math.floor(value)))
}

export const computeExcerpt = (port: CodegraphPort, input: ExcerptInput): Effect.Effect<ExcerptResult> =>
  Effect.gen(function* () {
    const targets = input.targets.map((target) => target.trim()).filter((target) => target.length > 0).slice(0, MAX_TARGETS)
    const budgetTokens = normalizeBudget(input.budget_tokens)
    const budgetChars = budgetTokens * CHARS_PER_TOKEN
    const withCallers = input.callers !== false
    const meta = yield* port.meta()
    const indexedRoot = meta?.indexedRoot as string | undefined
    const diskRoot = indexedRoot ?? process.cwd()
    const files = yield* port.listFiles()
    const fileByID = new Map(files.map((file) => [file.id, file]))
    const pathByID = new Map(files.map((file) => [file.id, repoRelativePath(file.path, indexedRoot)]))
    const displayPath = (file: GraphFile | undefined, fallback: string): string =>
      file ? (pathByID.get(file.id) ?? repoRelativePath(file.path, indexedRoot)) : fallback

    const loadCallers = (node: GraphNode): Effect.Effect<Caller[]> =>
      Effect.gen(function* () {
        if (!withCallers) return []
        const run = yield* bfs(port, {
          start: [node.id],
          direction: "incoming",
          edgeKinds: CALLER_EDGE_KINDS,
          maxDepth: 1,
          resultLimit: MAX_CALLERS * 6,
        })
        const seen = new Set<string>([node.id])
        const callers: Caller[] = []
        for (const result of run.results) {
          if (seen.has(result.node.id)) continue
          // A worker's brief only needs code that calls the target: docs,
          // manifests and config nodes that merely mention it cost tokens.
          if (!CALLER_NODE_KINDS.has(result.node.kind)) continue
          const file = fileByID.get(result.node.fileID)
          const callerPath = displayPath(file, result.node.fileID)
          const extension = path.extname(callerPath).slice(1).toLowerCase()
          if (CALLER_FILE_EXTENSIONS.has(extension)) continue
          seen.add(result.node.id)
          callers.push({
            path: callerPath,
            line: result.node.startLine,
            signature: (result.node.signature ?? result.node.name).slice(0, MAX_SIGNATURE_CHARS),
          })
        }
        return callers
          .sort((a, b) => a.path.localeCompare(b.path) || a.line - b.line || a.signature.localeCompare(b.signature))
          .slice(0, MAX_CALLERS)
      })

    const nearQuery = (target: string): string => {
      const withoutRange = target.replace(/:\d+-\d+$/, "")
      if (/[\\/]/.test(withoutRange) || /\.[a-z0-9]+$/i.test(withoutRange)) {
        const base = withoutRange.replace(/\\/g, "/").split("/").pop() ?? withoutRange
        return base.replace(/\.[^.]+$/, "") || base
      }
      return withoutRange.includes(".") ? withoutRange.split(".").pop()! : withoutRange
    }

    const nearMatches = (target: string): Effect.Effect<Candidate[]> =>
      Effect.gen(function* () {
        const leaf = nearQuery(target)
        const fts = port.searchFullText
          ? yield* port.searchFullText({ query: leaf, limit: 10 }).pipe(Effect.orElseSucceed(() => []))
          : []
        const raw = fts.length > 0 ? fts : yield* port.searchByName({ name: leaf, limit: 10 })
        const seen = new Set<string>()
        const candidates: Candidate[] = []
        for (const node of raw) {
          if (seen.has(node.id)) continue
          seen.add(node.id)
          const file = fileByID.get(node.fileID)
          candidates.push({
            kind: node.kind,
            name: node.name,
            ...(file ? { path: displayPath(file, node.fileID) } : {}),
            line: node.startLine,
          })
          if (candidates.length >= MAX_CANDIDATES) break
        }
        return candidates
      })

    const processSymbol = (target: string, maxChars: number): Effect.Effect<TargetResult> =>
      Effect.gen(function* () {
        const resolved = yield* resolveGraphTarget(port, { target, limit: 5 })
        if (resolved._tag === "Miss") {
          return unresolvedResult(target, yield* nearMatches(target), maxChars)
        }
        const node = resolved.value.node
        const file = fileByID.get(node.fileID) ?? (yield* port.fileByID(node.fileID))
        const startLine = Math.max(1, node.startLine)
        const endLine = Math.max(startLine, node.endLine)
        const diskLines = file ? yield* readFileLines(diskRoot, file) : undefined
        const lines = diskLines ? sliceLines(diskLines, startLine, endLine) : node.code ? node.code.split(/\r?\n/) : []
        const source: ResolvedSpec["source"] = diskLines ? "disk" : node.code ? "graph" : "none"
        const callers = yield* loadCallers(node)
        const display = displayPath(file, node.fileID)
        const spec: ResolvedSpec = {
          path: display,
          startLine,
          endLine,
          kind: node.kind,
          name: node.name,
          ...(file?.language ? { language: file.language } : {}),
          source,
          lines,
          callers,
        }
        const block = renderResolved(spec, maxChars)
        return {
          entry: {
            target,
            resolved: true,
            path: display,
            startLine,
            endLine,
            kind: node.kind,
            name: node.name,
            ...(file?.language ? { language: file.language } : {}),
            ...(block.code !== undefined ? { code: block.code } : {}),
            source,
            truncated: block.truncated,
            ...(block.omittedLines > 0 ? { omittedLines: block.omittedLines } : {}),
            callers,
            candidates: [],
          },
          block,
        }
      })

    const processRange = (target: string, range: RangeTarget, maxChars: number): Effect.Effect<TargetResult> =>
      Effect.gen(function* () {
        const file = yield* resolveFileByPath(port, range.path, indexedRoot)
        if (!file) return unresolvedResult(target, yield* nearMatches(target), maxChars)
        const diskLines = yield* readFileLines(diskRoot, file)
        const lines = diskLines ? diskLines : []
        const clamped = clampRange(lines, range.startLine, range.endLine)
        const codeLines = sliceLines(lines, range.startLine, range.endLine)
        const display = displayPath(file, file.path)
        const spec: ResolvedSpec = {
          path: display,
          startLine: clamped.startLine,
          endLine: clamped.endLine,
          kind: "range",
          name: path.posix.basename(display.replace(/\\/g, "/")),
          ...(file.language ? { language: file.language } : {}),
          source: diskLines ? "disk" : "none",
          lines: codeLines,
          callers: [],
        }
        const block = renderResolved(spec, maxChars)
        return {
          entry: {
            target,
            resolved: true,
            path: display,
            startLine: clamped.startLine,
            endLine: clamped.endLine,
            kind: "range",
            name: spec.name,
            ...(file.language ? { language: file.language } : {}),
            ...(block.code !== undefined ? { code: block.code } : {}),
            source: spec.source,
            truncated: block.truncated,
            ...(block.omittedLines > 0 ? { omittedLines: block.omittedLines } : {}),
            callers: [],
            candidates: [],
          },
          block,
        }
      })

    const processPath = (target: string, maxChars: number): Effect.Effect<TargetResult | undefined> =>
      Effect.gen(function* () {
        const file = yield* resolveFileByPath(port, target, indexedRoot)
        if (!file) return undefined
        const outline = yield* computeOutline(port, { path: file.path })
        if (!outline) return undefined
        const display = displayPath(file, file.path)
        const first = outline.symbols[0]
        const last = outline.symbols[outline.symbols.length - 1]
        const startLine = first?.startLine ?? 1
        const endLine = last?.endLine ?? 1
        const name = path.posix.basename(display.replace(/\\/g, "/"))
        const spec: ResolvedSpec = {
          path: display,
          startLine,
          endLine,
          kind: "outline",
          name,
          ...(file.language ? { language: file.language } : {}),
          source: "none",
          lines: [],
          callers: [],
          outline,
        }
        const block = renderResolved(spec, maxChars)
        return {
          entry: {
            target,
            resolved: true,
            path: display,
            startLine,
            endLine,
            kind: "outline",
            name,
            ...(file.language ? { language: file.language } : {}),
            ...(block.code !== undefined ? { code: block.code } : {}),
            source: "none",
            truncated: block.truncated,
            ...(block.omittedLines > 0 ? { omittedLines: block.omittedLines } : {}),
            callers: [],
            candidates: [],
            outline,
          },
          block,
        }
      })

    const processTarget = (target: string, maxChars: number): Effect.Effect<TargetResult> =>
      Effect.gen(function* () {
        const range = parseRange(target)
        if (range) return yield* processRange(target, range, maxChars)
        const byPath = yield* processPath(target, maxChars)
        if (byPath) return byPath
        return yield* processSymbol(target, maxChars)
      })

    let remaining = budgetChars
    let truncated = false
    const entries: ExcerptTarget[] = []
    const blocks: string[] = []
    for (let index = 0; index < targets.length; index += 1) {
      if (remaining <= 0) break
      const share = Math.max(1, Math.floor(remaining / (targets.length - index)))
      const result = yield* processTarget(targets[index]!, share)
      entries.push(result.entry)
      // Count the block plus the blank line before it, so `usedTokens` matches
      // the text the caller reads.
      remaining -= result.block.content.length + (blocks.length === 0 ? 0 : 2)
      blocks.push(result.block.content)
      if (result.block.truncated) {
        truncated = true
        break
      }
    }

    const content = blocks.join("\n\n")
    return {
      output: {
        targets: entries,
        budgetTokens,
        usedTokens: Math.ceil(content.length / CHARS_PER_TOKEN),
        truncated,
        ...(meta
          ? {
              meta: {
                graphBuiltAt: meta.graphBuiltAt,
                graphVersion: meta.graphVersion,
                graphCoverage: meta.graphCoverage,
                totalFiles: meta.totalFiles,
                totalNodes: meta.totalNodes,
                totalEdges: meta.totalEdges,
              },
            }
          : {}),
      },
      content,
    }
  })
