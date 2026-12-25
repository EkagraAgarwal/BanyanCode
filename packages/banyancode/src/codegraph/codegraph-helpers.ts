/**
 * Ported from v1 `packages/core/src/banyancode/codegraph-helpers.ts`.
 * Extracts bare module names from a test file's import statements so the
 * indexer can emit `tested_by` edges by filename, and parses import/export
 * statements for cross-file edge derivation.
 */
const IMPORT_CLAUSE =
  String.raw`(?:[A-Za-z_$][\w$]*[ \t]*,[ \t]*)?(?:\*[ \t]*as[ \t]+[A-Za-z_$][\w$]*|\{[^}]*\}|[A-Za-z_$][\w$]*)`

const IMPORT_STATEMENT_SOURCE = String.raw`import\s+(?:type\s+)?(?:(${IMPORT_CLAUSE})\s+from\s+)?["']([^"']+)["']`
const IMPORT_PART_REGEX = /^([A-Za-z_$][\w$]*)(?:\s+as\s+([A-Za-z_$][\w$]*))?$/

const STAR_REEXPORT_REGEX = /export\s+\*\s+from\s*["']([^"']+)["']/g
const NAMESPACE_REEXPORT_REGEX = /export\s+\*\s+as\s+([A-Za-z_$][\w$]*)\s+from\s*["']([^"']+)["']/g
const NAMED_REEXPORT_REGEX = /export\s+(?:type\s+)?\{([^}]*)\}\s*from\s*["']([^"']+)["']/g

export type ImportPart = { readonly imported: string; readonly local: string }
export type ImportStatement = {
  readonly specifier: string
  readonly defaultBinding?: string
  readonly namespaceBinding?: string
  readonly named: ReadonlyArray<ImportPart>
}

export type ReexportStatement =
  | { readonly kind: "star"; readonly specifier: string }
  | { readonly kind: "namespace"; readonly specifier: string; readonly exported: string }
  | {
      readonly kind: "named"
      readonly specifier: string
      readonly entries: ReadonlyArray<{ readonly exported: string; readonly imported: string }>
    }

const parseImportClause = (clause: string | undefined): Omit<ImportStatement, "specifier"> => {
  if (!clause) return { named: [] }
  let rest = clause.trim()
  let defaultBinding: string | undefined
  if (!rest.startsWith("*") && !rest.startsWith("{")) {
    const commaIndex = rest.indexOf(",")
    if (commaIndex < 0) return { defaultBinding: rest, named: [] }
    defaultBinding = rest.slice(0, commaIndex).trim()
    rest = rest.slice(commaIndex + 1).trim()
  }
  if (rest.startsWith("*")) {
    const namespaceBinding = /\*\s*as\s+([A-Za-z_$][\w$]*)/.exec(rest)?.[1]
    return { defaultBinding, namespaceBinding, named: [] }
  }
  const body = rest.startsWith("{") ? rest.slice(1, rest.lastIndexOf("}")) : ""
  const named = body
    .split(",")
    .map((raw) => raw.trim())
    .filter((raw) => raw.length > 0 && !raw.startsWith("type "))
    .flatMap((raw) => {
      const part = IMPORT_PART_REGEX.exec(raw)
      if (!part?.[1]) return []
      return [{ imported: part[1], local: part[2] ?? part[1] }]
    })
  return { defaultBinding, named }
}

export const parseImportStatements = (code: string): ImportStatement[] => {
  const statements: ImportStatement[] = []
  for (const match of code.matchAll(new RegExp(IMPORT_STATEMENT_SOURCE, "g"))) {
    const specifier = match[2]
    if (!specifier) continue
    statements.push({ specifier, ...parseImportClause(match[1]) })
  }
  return statements
}

export const stripImportStatements = (code: string): string =>
  code.replace(new RegExp(IMPORT_STATEMENT_SOURCE, "g"), "")

export const parseReexportStatements = (code: string): ReexportStatement[] => {
  const statements: ReexportStatement[] = []
  for (const match of code.matchAll(NAMESPACE_REEXPORT_REGEX)) {
    const exported = match[1]
    const specifier = match[2]
    if (exported && specifier) statements.push({ kind: "namespace", exported, specifier })
  }
  for (const match of code.matchAll(STAR_REEXPORT_REGEX)) {
    const specifier = match[1]
    if (specifier) statements.push({ kind: "star", specifier })
  }
  for (const match of code.matchAll(NAMED_REEXPORT_REGEX)) {
    const specifier = match[2]
    if (!specifier) continue
    const entries = (match[1] ?? "")
      .split(",")
      .map((raw) => raw.trim())
      .filter((raw) => raw.length > 0 && !raw.startsWith("type "))
      .flatMap((raw) => {
        const part = IMPORT_PART_REGEX.exec(raw)
        if (!part?.[1]) return []
        return [{ exported: part[2] ?? part[1], imported: part[1] }]
      })
    if (entries.length > 0) statements.push({ kind: "named", specifier, entries })
  }
  return statements
}

// `from` and `import` statements at any indentation (imports inside functions
// and `try:` blocks count). Backslash continuations are joined first, and a
// parenthesized name list may span lines.
const PYTHON_FROM_IMPORT_REGEX = /^[ \t]*from[ \t]+([.\w]+)[ \t]+import[ \t]*(\([^)]*\)|[^\n#;]*)/gm
const PYTHON_IMPORT_REGEX = /^[ \t]*import[ \t]+([^\n#;]+)/gm
const PYTHON_IMPORT_PART_REGEX = /^([A-Za-z_][\w.]*)(?:\s+as\s+([A-Za-z_]\w*))?$/

export type PythonImport = {
  /** Leading dots of a relative import: 0 for absolute, 1 for `.`, 2 for `..`. */
  readonly level: number
  /** Dotted module path without the leading dots; empty for `from . import x`. */
  readonly module: string
  /** Names of a `from` import, without `*`. Empty for a plain `import`. */
  readonly names: ReadonlyArray<ImportPart>
  /** Names a plain `import` binds: the alias, or the first and last segment. */
  readonly bindings: ReadonlyArray<string>
}

export const parsePythonImports = (code: string): PythonImport[] => {
  const joined = code.replace(/\\\r?\n/g, " ")
  const fromImports = [...joined.matchAll(PYTHON_FROM_IMPORT_REGEX)].flatMap((match) => {
    const level = /^\.*/.exec(match[1]!)![0].length
    const module = match[1]!.slice(level)
    if (module.startsWith(".")) return []
    const names = pythonImportParts(match[2]!.replace(/[()]/g, "")).flatMap((part) =>
      part.imported.includes(".") ? [] : [part],
    )
    return [{ level, module, names, bindings: [] }]
  })
  const plainImports = [...joined.matchAll(PYTHON_IMPORT_REGEX)].flatMap((match) =>
    pythonImportParts(match[1]!).map((part) => {
      const segments = part.imported.split(".")
      const bindings = part.local === part.imported ? [...new Set([segments[0]!, segments.at(-1)!])] : [part.local]
      return { level: 0, module: part.imported, names: [], bindings }
    }),
  )
  return [...fromImports, ...plainImports]
}

function pythonImportParts(list: string) {
  return list
    .split(",")
    .map((raw) => raw.trim().replace(/\s+/g, " "))
    .flatMap((raw) => {
      const part = PYTHON_IMPORT_PART_REGEX.exec(raw)
      if (!part?.[1]) return []
      return [{ imported: part[1], local: part[2] ?? part[1] }]
    })
}

export const extractTestFileImports = (code: string): Set<string> => {
  const imports = new Set<string>()
  for (const m of code.matchAll(/import\s+(?:(?:\{[^}]*\}|\*\s+as\s+\w+|\w+)\s+from\s+)?["']([^"']+)["']/g)) {
    const spec = m[1]
    if (!spec) continue
    const tail = spec.split("/").pop()
    if (tail) imports.add(tail.replace(/\.(ts|tsx|js|jsx|mts|cts|mjs|cjs)$/, ""))
  }
  return imports
}
