import type { ChangedFile } from "./git.js"

/**
 * Cheap, deterministic heuristics over the candidate diff. The ledger decides
 * nothing: it points the verifier at lines that look like unrequested behaviour
 * drift (configuration, defaults, weakened tests, timing), and the verifier
 * confirms or dismisses each one against the diff.
 */
export type LedgerCategory = "config" | "default" | "test" | "timing" | "summary"

export interface LedgerHint {
  readonly path: string
  readonly category: LedgerCategory
  readonly detail: string
}

const HINT_LIMIT = 40

/** Patterns from the guard spec: manifests, CI and environment files changed by the candidate. */
const CONFIG_EXTENSION = /\.(?:json|jsonc|ya?ml|toml|ini)$/i

export const changeLedger = (input: {
  readonly changedFiles: readonly ChangedFile[]
  readonly diff: string
}): readonly LedgerHint[] => {
  const hints: readonly LedgerHint[] = [...configHints(input.changedFiles), ...lineHints(parseDiffLines(input.diff))]
  const unique = dedupe(hints)
  if (unique.length <= HINT_LIMIT) return unique
  return [
    ...unique.slice(0, HINT_LIMIT),
    { path: "…", category: "summary", detail: `${unique.length - HINT_LIMIT} more possible unrequested changes omitted` },
  ]
}

const configHints = (files: readonly ChangedFile[]): readonly LedgerHint[] =>
  [...files]
    .sort((left, right) => (left.path < right.path ? -1 : left.path > right.path ? 1 : 0))
    .flatMap((file) => {
      const detail = configKind(file.path)
      return detail === undefined ? [] : [{ path: file.path, category: "config" as const, detail }]
    })

const configKind = (file: string): string | undefined => {
  const base = file.slice(file.lastIndexOf("/") + 1)
  if (base === "package.json") return "package manifest changed: scripts, dependencies or metadata"
  if (/^tsconfig.*\.json$/i.test(base)) return "TypeScript configuration changed"
  if (/^\.env(?:\.|$)/.test(base)) return "environment file changed"
  if (/^(?:Dockerfile|docker-compose\.ya?ml|compose\.ya?ml)/i.test(base)) return "container build configuration changed"
  if (file.startsWith(".github/workflows/") || file.startsWith(".gitlab-ci") || file.startsWith(".circleci/"))
    return "CI workflow changed"
  if (CONFIG_EXTENSION.test(base)) return "configuration file changed"
  return undefined
}

interface DiffLine {
  readonly path: string
  readonly op: "+" | "-"
  readonly text: string
}

/**
 * Added and removed content lines with their file, ignoring headers, hunk
 * markers and the `--stat` block that precedes the first `diff --git`.
 */
const parseDiffLines = (diff: string): readonly DiffLine[] => {
  const lines: DiffLine[] = []
  let minus: string | undefined
  let plus: string | undefined
  for (const raw of diff.split("\n")) {
    if (raw.startsWith("diff --git ")) {
      minus = undefined
      plus = undefined
      continue
    }
    if (raw.startsWith("--- ") && isHeaderPath(raw.slice(4))) {
      minus = diffPath(raw.slice(4))
      continue
    }
    if (raw.startsWith("+++ ") && isHeaderPath(raw.slice(4))) {
      plus = diffPath(raw.slice(4))
      continue
    }
    if (raw.startsWith("@@")) continue
    const file = plus !== undefined && plus !== "/dev/null" ? plus : minus
    if (file === undefined || file === "/dev/null") continue
    const op = raw[0]
    if (op !== "+" && op !== "-") continue
    lines.push({ path: file, op, text: raw.slice(1) })
  }
  return lines
}

const diffPath = (value: string): string => {
  const trimmed = value.trim()
  const unquoted = trimmed.startsWith('"') && trimmed.endsWith('"') ? trimmed.slice(1, -1) : trimmed
  return unquoted.startsWith("a/") || unquoted.startsWith("b/") ? unquoted.slice(2) : unquoted
}

/** A removed line whose content starts with `-- ` is `--- …` in the patch; only real header targets count. */
const isHeaderPath = (value: string): boolean => {
  const trimmed = value.trim()
  return trimmed === "/dev/null" || trimmed.startsWith("a/") || trimmed.startsWith("b/") || trimmed.startsWith('"')
}

const ASSIGNMENT = /(?:^|[^\w$])([A-Za-z_$][\w$]*)\s*[:=]\s*(-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?|true|false)\b/
const DEFAULT_IDENTIFIER =
  /^(?:lr|learning_?rate|batch_?size|n_?steps|max_?steps|epochs?|threads?|num_?threads|num_?workers|workers|timeout(?:_s)?|temperature|top_?[pk]|epsilon|eps|momentum|weight_?decay|dropout|seed|default(?:_[a-z0-9_]+)?)$/i
const REMOVED_ASSERTION = /(?:\bassert(?:_[a-z]+)?\b|\bexpect\s*\()/
const ADDED_SKIP = /(?:\.skip\s*\(|\b(?:xit|xtest|xdescribe)\s*\(|@pytest\.mark\.skip|\b(?:it|test|describe)\.todo\s*\()/
const TIMING = /\b(?:Bun\.sleep|sleep|usleep|nanosleep|setTimeout|setInterval|setImmediate|time\.sleep)\s*\(/

const lineHints = (lines: readonly DiffLine[]): readonly LedgerHint[] => {
  const hints: LedgerHint[] = []
  for (const line of lines) {
    const text = oneLine(line.text)
    const add = (category: LedgerCategory, detail: string) => hints.push({ path: line.path, category, detail })
    if (line.op === "-" && REMOVED_ASSERTION.test(line.text)) add("test", `removed assertion: \`${text}\``)
    if (line.op === "+" && ADDED_SKIP.test(line.text)) add("test", `added a skipped test: \`${text}\``)
    if (TIMING.test(line.text)) add("timing", `sleep or timer line ${line.op === "+" ? "added" : "removed"}: \`${text}\``)
    const assignment = ASSIGNMENT.exec(line.text)
    if (assignment !== null && looksLikeDefault(assignment[1]!, assignment[2]!))
      add("default", `default or hyperparameter literal ${line.op === "+" ? "added" : "removed"}: \`${text}\``)
  }
  return hints
}

/** A named default/hyperparameter, or any changed decimal/exponent literal as in the spec's `= 0.001`. */
const looksLikeDefault = (identifier: string, literal: string) =>
  DEFAULT_IDENTIFIER.test(identifier) || literal.includes(".") || /[eE][-+]?\d/.test(literal)

const oneLine = (text: string) => text.replace(/\s+/g, " ").trim().slice(0, 160)

const dedupe = (hints: readonly LedgerHint[]): readonly LedgerHint[] => {
  const seen = new Set<string>()
  return hints.filter((hint) => {
    const key = `${hint.path}\u0000${hint.category}\u0000${hint.detail}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}
