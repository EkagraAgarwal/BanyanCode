import path from "node:path"
import { COUNT_LIMIT, type Point, type Trace, type Values } from "./types.js"

const LIMIT = 12_000
const OUTPUT_LIMIT = 2000

/** Detail levels, tried in order until the report fits: hits shrink first, then values. */
const LEVELS = [
  { value: 600, hits: 20 },
  { value: 200, hits: 5 },
  { value: 120, hits: 3 },
  { value: 80, hits: 2 },
  { value: 40, hits: 1 },
]

export interface Report {
  readonly root: string
  readonly status: string
  readonly points: readonly Point[]
  readonly trace: Trace
  readonly output: string
}

export const render = (report: Report): string => {
  for (const level of LEVELS) {
    const text = format(report, level)
    if (text.length <= LIMIT) return text
  }
  return `${format(report, LEVELS.at(-1)!).slice(0, LIMIT - 40)}\n… (report cut at ${LIMIT} chars)`
}

const format = (report: Report, level: (typeof LEVELS)[number]) => {
  const relative = (file: string) => {
    const short = path.relative(report.root, file)
    return (short.startsWith("..") || path.isAbsolute(short) ? file : short).replaceAll("\\", "/")
  }
  const clip = (text: string) => (text.length > level.value ? `${text.slice(0, level.value)}…` : text)
  const values = (items: Values) => items.map(([name, value]) => `${name}=${clip(value)}`).join(", ")
  const stack = (items: readonly string[]) => items.map(relative).join(" < ")

  const exception = report.trace.exception
  const uncaught = exception
    ? [
        "",
        `Uncaught ${exception.message.split("\n").slice(0, 8).join("\n").slice(0, 1000)}`,
        ...(exception.stack.length > 0 ? [`  at ${stack(exception.stack)}`] : []),
        ...(exception.locals.length > 0 ? [`  locals: ${values(exception.locals)}`] : []),
        ...(report.trace.others > 0 ? [`  (+${report.trace.others} more uncaught)`] : []),
      ]
    : []

  const points = report.points.flatMap((point, index) => {
    const result = report.trace.points[index]
    const moved = result.placed === undefined ? "" : ` (no code on that line, used line ${result.placed})`
    const head = `\n[${index + 1}] ${relative(point.file)}:${point.line}${moved}`
    if (result.problem !== undefined) return [`${head}: not placed, ${result.problem}`]
    if (result.total === 0)
      return [
        `${head}: never reached${
          !result.loaded
            ? " (the program never loaded this file)"
            : point.condition === undefined
              ? ""
              : " with the condition true"
        }`,
      ]
    const shown = result.hits.slice(0, level.hits)
    const total = result.total >= COUNT_LIMIT ? `at least ${result.total}` : String(result.total)
    return [
      `${head}: hit ${total} time(s), showing ${shown.length}`,
      ...shown.flatMap((hit) => [
        `  #${hit.number} ${hit.name || "<anonymous>"} at ${stack(hit.stack)}`,
        ...(hit.expressions.length > 0 ? hit.expressions.map(([name, value]) => `     ${name} => ${clip(value)}`) : []),
        ...(hit.locals.length > 0 ? [`     locals: ${values(hit.locals)}`] : []),
        ...(hit.note === undefined ? [] : [`     ${hit.note}`]),
      ]),
    ]
  })

  return [
    report.status,
    ...uncaught,
    ...points,
    "",
    report.output ? `Program output (tail):\n${report.output.slice(-OUTPUT_LIMIT)}` : "Program printed nothing.",
  ].join("\n")
}
