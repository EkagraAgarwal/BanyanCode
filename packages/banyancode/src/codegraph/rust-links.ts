import type { CodegraphNode } from "./types.js"

/**
 * Links between Rust symbols.
 *
 * Rust names what it uses by module path (`use crate::theme::Palette`), by type
 * (`Palette::sheer`) or through a value (`palette.sheer()`), so the JavaScript
 * scoping rules of the indexer find almost none of it. This follows `use` and
 * `mod` to files, and `impl` blocks to the type a method belongs to. A name that
 * could mean several symbols makes no link.
 */

export interface RustFile {
  readonly id: string
  /** Absolute, with forward slashes. */
  readonly path: string
}

export interface RustCrate {
  /** The name other crates use, with underscores. */
  readonly name: string
  /** Folder of its Cargo.toml, with forward slashes. */
  readonly dir: string
}

export interface RustLink {
  readonly from: string
  readonly to: string
  readonly kind: "calls" | "references"
}

export interface RustLinks {
  readonly links: readonly RustLink[]
  /** Files this file names in `use` and `mod`. */
  readonly imports: readonly string[]
}

interface Impl {
  readonly owner: string
  readonly start: number
  readonly end: number
}

interface Source {
  readonly lines: readonly string[]
  readonly impls: readonly Impl[]
  readonly words: ReadonlySet<string>
  /** Local name to the path it stands for. */
  readonly uses: ReadonlyMap<string, readonly string[]>
  /** Paths ending in `::*`. */
  readonly globs: readonly (readonly string[])[]
  readonly mods: readonly string[]
}

export interface RustProject {
  readonly crates: readonly RustCrate[]
  readonly files: readonly RustFile[]
  readonly nodesByName: (name: string) => readonly CodegraphNode[]
  readonly nodesByFile: (fileID: string) => readonly CodegraphNode[]
  readonly read: (path: string) => string | undefined
}

const SYMBOL_KINDS: ReadonlySet<string> = new Set(["function", "method", "class", "type"])

// Names so common on standard library values that a call says nothing about whose
// method it is, unless the receiver is `self`.
const COMMON_METHODS = new Set(
  (
    "all any append as_bytes as_deref as_mut as_ref as_slice as_str borrow borrow_mut bytes ceil chain chars clear " +
    "clone cloned collect contains contains_key copied count default drain elapsed entry enumerate eq expect extend " +
    "filter filter_map find first flat_map flatten floor flush fold for_each from get get_mut get_or_insert_with hash " +
    "insert into into_iter is_empty is_none is_ok is_some iter iter_mut join keys last len lines lock map map_err max " +
    "min new next ok or or_else parse peek pop position push push_str read recv remove replace retain rev round send " +
    "set skip sort sort_by split split_at starts_with step_by sum swap take then to_owned to_string to_vec trim " +
    "truncate unwrap unwrap_or unwrap_or_default unwrap_or_else update values windows with_capacity write zip"
  ).split(" "),
)

const KEYWORDS = new Set(
  (
    "as async await box break const continue crate dyn else enum extern false fn for if impl in let loop match mod move " +
    "mut pub ref return self Self static struct super trait true type union unsafe use where while"
  ).split(" "),
)

/** Blanks comments and the contents of strings and characters; every newline stays where it was. */
export const blankRust = (source: string): string => {
  const pattern =
    /\/\/[^\n]*|\/\*|\bb?r(#*)"[\s\S]*?"\1|\bb?c?"(?:\\[\s\S]|[^"\\])*"|"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:u\{[^}]*\}|x[0-9a-fA-F]{2}|[\s\S])|[^'\\\n])'/g
  const blank = (text: string) => text.replace(/[^\n]/g, " ")
  const out: string[] = []
  let at = 0
  for (let match = pattern.exec(source); match !== null; match = pattern.exec(source)) {
    let end = pattern.lastIndex
    if (match[0] === "/*") {
      // Block comments nest in Rust.
      const edges = /\/\*|\*\//g
      edges.lastIndex = match.index
      let depth = 0
      end = source.length
      for (let edge = edges.exec(source); edge !== null; edge = edges.exec(source)) {
        depth += edge[0] === "/*" ? 1 : -1
        if (depth > 0) continue
        end = edges.lastIndex
        break
      }
    }
    out.push(source.slice(at, match.index), blank(source.slice(match.index, end)))
    at = end
    pattern.lastIndex = end
  }
  out.push(source.slice(at))
  return out.join("")
}

/** Each leaf of a `use` tree as its full path, with the name it is bound to. */
export const useLeaves = (tree: string): { readonly path: string[]; readonly local: string }[] => {
  const walk = (text: string, prefix: readonly string[]): { path: string[]; local: string }[] => {
    const item = text.trim()
    if (item === "") return []
    const brace = item.indexOf("{")
    if (brace >= 0) {
      const head = item.slice(0, brace).split("::").map((part) => part.trim()).filter(Boolean)
      const body = item.slice(brace + 1, item.lastIndexOf("}"))
      const parts: string[] = []
      let depth = 0
      let start = 0
      for (let index = 0; index < body.length; index++) {
        if (body[index] === "{") depth++
        if (body[index] === "}") depth--
        if (body[index] !== "," || depth > 0) continue
        parts.push(body.slice(start, index))
        start = index + 1
      }
      return [...parts, body.slice(start)].flatMap((part) => walk(part, [...prefix, ...head]))
    }
    const [name, alias] = item.split(/\s+as\s+/)
    const segments = [...prefix, ...name!.split("::").map((part) => part.trim()).filter(Boolean)]
    // `use a::b::{self}` binds `b`.
    const path = segments.at(-1) === "self" && segments.length > 1 ? segments.slice(0, -1) : segments
    return path.length === 0 ? [] : [{ path, local: alias?.trim() ?? path.at(-1)! }]
  }
  return walk(tree, [])
}

const implsOf = (code: string): Impl[] => {
  const lineAt = lineFinder(code)
  return [...code.matchAll(/^[ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?(impl|trait)\b([^{;]*)\{/gm)].flatMap((match) => {
    const open = match.index + match[0].length
    let depth = 1
    let end = open
    while (end < code.length && depth > 0) {
      const char = code.charCodeAt(end++)
      if (char === 123) depth++
      if (char === 125) depth--
    }
    const head = withoutGenerics(match[2]!).replace(/\bwhere\b[\s\S]*/, "")
    const target = match[1] === "impl" ? head.split(/\sfor\s/).at(-1)! : head.split(":")[0]!
    const owner = target.match(/([A-Za-z_]\w*)\s*$/)?.[1]
    return owner === undefined ? [] : [{ owner, start: lineAt(match.index), end: lineAt(end - 1) }]
  })
}

/** Drops `<…>` groups; the `>` of `->` does not close one. */
const withoutGenerics = (text: string): string => {
  let depth = 0
  return [...text]
    .filter((char, index) => {
      if (char === "<") depth++
      if (char !== ">" || text[index - 1] === "-") return depth === 0
      depth = Math.max(0, depth - 1)
      return false
    })
    .join("")
}

const lineFinder = (text: string) => {
  const starts = [0, ...[...text.matchAll(/\n/g)].map((match) => match.index + 1)]
  return (offset: number) => {
    let low = 0
    let high = starts.length
    while (low + 1 < high) {
      const middle = (low + high) >> 1
      if (starts[middle]! <= offset) low = middle
      else high = middle
    }
    return low + 1
  }
}

const analyze = (text: string): Source => {
  const code = blankRust(text)
  const leaves = [...code.matchAll(/\buse\s+([^;]+);/g)].flatMap((match) => useLeaves(match[1]!))
  return {
    lines: code.split("\n"),
    impls: implsOf(code),
    words: new Set(code.match(/\b[A-Za-z_]\w*\b/g)),
    uses: new Map(leaves.filter((leaf) => leaf.local !== "*" && leaf.local !== "_").map((leaf) => [leaf.local, leaf.path])),
    globs: leaves.filter((leaf) => leaf.local === "*").map((leaf) => leaf.path.slice(0, -1)),
    mods: [...code.matchAll(/^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/gm)].map((match) => match[1]!),
  }
}

export const makeRustLinks = (project: RustProject) => {
  const byPath = new Map(project.files.map((file) => [file.path, file]))
  const byID = new Map(project.files.map((file) => [file.id, file]))
  const crates = project.crates.toSorted((left, right) => right.dir.length - left.dir.length)
  const crateNames = new Map(project.crates.map((crate) => [crate.name, crate]))
  const crateOf = (path: string) => crates.find((crate) => path.startsWith(`${crate.dir}/`))

  const sources = new Map<string, Source | undefined>()
  const source = (file: RustFile) => {
    if (sources.has(file.id)) return sources.get(file.id)
    const text = project.read(file.path)
    const analyzed = text === undefined ? undefined : analyze(text)
    sources.set(file.id, analyzed)
    return analyzed
  }

  const ownerOf = (node: CodegraphNode): string | undefined => {
    const file = byID.get(node.fileID)
    if (file === undefined) return undefined
    // The innermost block: an impl inside a function body wins over one around it.
    return source(file)
      ?.impls.filter((impl) => impl.start <= node.startLine && node.startLine <= impl.end)
      .toSorted((left, right) => right.start - left.start)[0]?.owner
  }

  /** The folder a file's child modules live in. */
  const childFolder = (path: string) =>
    /\/(mod|lib|main)\.rs$/.test(path) ? path.replace(/\/[^/]+$/, "") : path.replace(/\.rs$/, "")

  const moduleFile = (folder: string, name: string) =>
    byPath.get(`${folder}/${name}.rs`) ?? byPath.get(`${folder}/${name}/mod.rs`)

  const crateRoot = (crate: RustCrate) => byPath.get(`${crate.dir}/src/lib.rs`) ?? byPath.get(`${crate.dir}/src/main.rs`)

  const parentModule = (path: string) => {
    const folder = childFolder(path).replace(/\/[^/]+$/, "")
    return (
      byPath.get(`${folder}/mod.rs`) ?? byPath.get(`${folder}.rs`) ?? byPath.get(`${folder}/lib.rs`) ?? byPath.get(`${folder}/main.rs`)
    )
  }

  interface Place {
    readonly file: RustFile
    /** Path segments no file stands for: an item, a type and its method, or a re-export. */
    readonly rest: readonly string[]
  }

  /** Where a path leads, or nothing when it belongs to another project. */
  const locate = (from: RustFile, path: readonly string[], seen = 0): Place | undefined => {
    const [head, ...tail] = path
    if (head === undefined || seen > 4) return undefined
    const own = crateOf(from.path)
    const walk = (start: RustFile | undefined, segments: readonly string[]): Place | undefined => {
      if (start === undefined) return undefined
      const next = segments[0] === undefined ? undefined : moduleFile(childFolder(start.path), segments[0])
      return next === undefined ? { file: start, rest: segments } : walk(next, segments.slice(1))
    }
    if (head === "crate") return own === undefined ? undefined : walk(crateRoot(own), tail)
    if (head === "self") return walk(from, tail)
    if (head === "super") {
      const up = tail.findIndex((segment) => segment !== "super")
      const levels = up === -1 ? tail.length + 1 : up + 1
      const start = Array.from({ length: levels }).reduce<RustFile | undefined>(
        (file) => (file === undefined ? undefined : parentModule(file.path)),
        from,
      )
      return walk(start, tail.slice(levels - 1))
    }
    const bound = source(from)?.uses.get(head)
    if (bound !== undefined && !(bound.length === 1 && bound[0] === head)) return locate(from, [...bound, ...tail], seen + 1)
    const child = moduleFile(childFolder(from.path), head)
    if (child !== undefined) return walk(child, tail)
    const crate = crateNames.get(head)
    return crate === undefined ? undefined : walk(crateRoot(crate), tail)
  }

  const symbols = (name: string) =>
    project.nodesByName(name).filter((node) => SYMBOL_KINDS.has(node.kind) && byID.has(node.fileID))

  const only = (nodes: readonly CodegraphNode[]) => (nodes.length === 1 ? nodes : [])

  /** An item in the file its path leads to, or the only one of that name in that crate when it is re-exported. */
  const itemAt = (place: Place, name: string): readonly CodegraphNode[] => {
    const items = symbols(name).filter((node) => node.kind !== "method")
    const here = items.filter((node) => node.fileID === place.file.id)
    if (here.length > 0) return here
    const crate = crateOf(place.file.path)
    return only(items.filter((node) => crateOf(byID.get(node.fileID)!.path) === crate))
  }

  /** Methods of a type, told apart by where the type is declared when several types share the name. */
  const methodsOf = (from: RustFile, type: string, name: string): readonly CodegraphNode[] => {
    const path = source(from)?.uses.get(type)
    const actual = path?.at(-1) ?? type
    const methods = symbols(name).filter((node) => node.kind === "method" && ownerOf(node) === actual)
    if (methods.length <= 1) return methods
    const here = methods.filter((node) => node.fileID === from.id)
    if (here.length > 0) return here
    const place = path === undefined ? undefined : locate(from, path)
    const declared = place === undefined ? [] : itemAt(place, actual)
    const near = methods.filter((node) => declared.some((item) => item.fileID === node.fileID))
    if (near.length > 0) return near
    const crate = crateOf(from.path)
    return only(methods.filter((node) => crateOf(byID.get(node.fileID)!.path) === crate))
  }

  const reachable = (from: RustFile, node: CodegraphNode) =>
    node.fileID === from.id || /^pub\b/.test(node.signature ?? "") || ownerOf(node) !== undefined

  const resolve = (
    from: RustFile,
    file: Source,
    self: string | undefined,
    mention: { readonly name: string; readonly before: "." | "::" | ""; readonly receiver: string | undefined; readonly call: boolean; readonly passed: boolean },
  ): readonly CodegraphNode[] => {
    const { name, before, receiver } = mention
    if (before === ".") {
      // Without the call it is a field.
      if (!mention.call) return []
      if (receiver === "self" && self !== undefined) {
        const own = methodsOf(from, self, name)
        if (own.length > 0) return own
      }
      if (COMMON_METHODS.has(name)) return []
      // `div().children(…)`: nothing says what a chained call is made on, so only a distinctive name counts.
      if (receiver === undefined && !name.includes("_")) return []
      const methods = symbols(name).filter((node) => node.kind === "method" && reachable(from, node))
      const known = methods.filter((node) => node.fileID === from.id || file.words.has(ownerOf(node) ?? ""))
      // A name with an underscore is rarely from another library when this project declares it once.
      return known.length > 0 ? only(known) : name.includes("_") ? only(methods) : []
    }
    if (before === "::") {
      if (receiver === undefined) return []
      if (receiver === "Self") return self === undefined ? [] : methodsOf(from, self, name)
      if (/^[A-Z]/.test(receiver)) return methodsOf(from, receiver, name)
      const place = locate(from, [receiver])
      return place === undefined ? [] : itemAt(place, name)
    }
    // A variable often shares its name with a function; `.map(parse_line)` is how one is passed on.
    const meant = (node: CodegraphNode) => node.kind !== "function" || mention.call || mention.passed
    const path = file.uses.get(name)
    const here = symbols(name).filter((node) => node.fileID === from.id && node.kind !== "method" && meant(node))
    if (here.length > 0) return here
    if (path !== undefined) {
      const place = locate(from, path)
      return place === undefined ? [] : itemAt(place, path.at(-1)!).filter(meant)
    }
    for (const glob of file.globs) {
      const place = locate(from, glob)
      if (place === undefined) continue
      const found = itemAt(place, name).filter(meant)
      if (found.length > 0) return found
    }
    return []
  }

  return (from: RustFile): RustLinks => {
    const file = source(from)
    if (file === undefined) return { links: [], imports: [] }
    const imports = new Set<string>()
    for (const name of file.mods) {
      const child = moduleFile(childFolder(from.path), name)
      if (child !== undefined) imports.add(child.id)
    }
    for (const path of [...file.uses.values(), ...file.globs]) {
      const place = locate(from, path)
      if (place === undefined) continue
      const item = place.rest.length === 0 ? [] : itemAt(place, path.at(-1)!)
      for (const id of item.length > 0 ? item.map((node) => node.fileID) : [place.file.id]) imports.add(id)
    }
    imports.delete(from.id)

    const links: RustLink[] = []
    for (const node of project.nodesByFile(from.id)) {
      if (!SYMBOL_KINDS.has(node.kind)) continue
      const code = file.lines.slice(node.startLine - 1, node.endLine).join("\n")
      const self = ownerOf(node)
      const done = new Set<string>()
      const found = new Map<string, RustLink["kind"]>()
      for (const mention of mentionsIn(code)) {
        if (mention.name.length < 2 || KEYWORDS.has(mention.name)) continue
        const key = `${mention.before}${mention.receiver ?? ""}|${mention.name}|${mention.call}|${mention.passed}`
        if (done.has(key)) continue
        done.add(key)
        for (const target of resolve(from, file, self, mention)) {
          if (target.id === node.id) continue
          // Its own declaration, or an overload with the same name beside it.
          if (target.name === node.name && target.fileID === node.fileID) continue
          const called = mention.call && target.kind !== "class" && target.kind !== "type"
          // A call says more than a mention of the same symbol.
          if (called || !found.has(target.id)) found.set(target.id, called ? "calls" : "references")
        }
      }
      for (const [to, kind] of found) links.push({ from: node.id, to, kind })
    }
    return { links, imports: [...imports] }
  }
}

/** Every identifier with what stands before it and whether it is called. */
export const mentionsIn = (code: string) =>
  // A name before `!` is a macro; `!=` is a comparison.
  [...code.matchAll(/\b[A-Za-z_]\w*\b(?!!(?!=))/g)].map((match) => {
    const start = match.index
    const before = code.slice(Math.max(0, start - 160), start).trimEnd()
    const after = code.slice(start + match[0].length, start + match[0].length + 120)
    // `..name` is a range or a struct rest, not a member.
    const joint = before.endsWith("::") ? "::" : before.endsWith(".") && !before.endsWith("..") ? "." : ""
    const receiver =
      joint === "" ? undefined : withoutTrailingGenerics(before.slice(0, -joint.length)).match(/([A-Za-z_]\w*)\s*$/)?.[1]
    return {
      name: match[0],
      before: joint as "." | "::" | "",
      receiver,
      passed: before.endsWith("(") && /^\s*\)/.test(after),
      call: /^\s*(?:::\s*<[^;{}()]*>\s*)?\(/.test(after),
    }
  })

/** `Vec::<T>` and `Foo<T>` read as `Vec` and `Foo`. */
const withoutTrailingGenerics = (text: string) => text.trimEnd().replace(/(?:::)?\s*<[^<>]*>$/, "")
