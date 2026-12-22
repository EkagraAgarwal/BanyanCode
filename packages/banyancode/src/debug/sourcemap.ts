/** The subset of source map v3 the debugger needs: original line to generated position and back. */

const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"

interface Segment {
  readonly line: number
  readonly column: number
  readonly source: number
  readonly originalLine: number
}

export interface SourceMap {
  readonly sources: readonly string[]
  readonly segments: readonly Segment[]
}

export const parse = (json: string): SourceMap => {
  const raw = JSON.parse(json) as { sources: string[]; sourceRoot?: string; mappings: string }
  let source = 0
  let originalLine = 0
  const segments = raw.mappings.split(";").flatMap((group, line) => {
    let column = 0
    return group.split(",").flatMap((text) => {
      const fields = decode(text)
      if (fields.length === 0) return []
      column += fields[0]
      if (fields.length < 4) return []
      source += fields[1]
      originalLine += fields[2]
      return [{ line, column, source, originalLine }]
    })
  })
  return { sources: raw.sources.map((item) => (raw.sourceRoot ?? "") + item), segments }
}

/** First generated position of each original line from the 0-based `line` on, nearest first. */
export const generated = (map: SourceMap, source: number, line: number) => [
  ...map.segments
    .filter((item) => item.source === source && item.originalLine >= line)
    .reduce(
      (found, item) => (found.has(item.originalLine) ? found : found.set(item.originalLine, item)),
      new Map<number, Segment>(),
    )
    .values(),
].sort((left, right) => left.originalLine - right.originalLine)

export const original = (map: SourceMap, line: number, column: number) =>
  map.segments.findLast((item) => item.line === line && item.column <= column) ??
  map.segments.find((item) => item.line === line) ??
  map.segments.findLast((item) => item.line < line)

const decode = (text: string): number[] => {
  const fields: number[] = []
  let value = 0
  let shift = 0
  for (const char of text) {
    const digit = BASE64.indexOf(char)
    value += (digit & 31) * 2 ** shift
    shift += 5
    if (digit & 32) continue
    fields.push(value % 2 === 1 ? -Math.floor(value / 2) : value / 2)
    value = 0
    shift = 0
  }
  return fields
}
