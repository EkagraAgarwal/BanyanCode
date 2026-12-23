import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import type { Command } from "./command.js"
import helper from "./python-helper.py.txt"
import { LOCALS_LIMIT, STACK_LIMIT, type Hit, type Point, type Trace } from "./types.js"

/**
 * Python runs under a stdlib-only tracer. It appends events to a file as they
 * happen, so what was seen survives a timeout kill.
 */

type Event =
  | { readonly e: "loaded"; readonly i: number }
  | { readonly e: "placed"; readonly i: number; readonly line: number }
  | { readonly e: "problem"; readonly i: number; readonly text: string }
  | { readonly e: "count"; readonly i: number; readonly n: number }
  | ({ readonly e: "hit"; readonly i: number; readonly note: string | null } & Omit<Hit, "note">)
  | ({ readonly e: "exception" } & NonNullable<Trace["exception"]>)
  | { readonly e: "other" }

export const preparePython = async (input: {
  readonly command: Extract<Command, { runtime: "python" }>
  readonly root: string
  readonly points: readonly Point[]
  readonly maxHits: number
}) => {
  const directory = await mkdtemp(path.join(tmpdir(), "banyancode-debug-"))
  const script = path.join(directory, "_banyancode_debug.py")
  const config = path.join(directory, "config.json")
  const out = path.join(directory, "events.jsonl")
  await writeFile(script, helper)
  await writeFile(
    config,
    JSON.stringify({
      out,
      root: input.root,
      points: input.points,
      maxHits: input.maxHits,
      localsLimit: LOCALS_LIMIT,
      stackLimit: STACK_LIMIT,
      mode: input.command.mode,
      target: input.command.target,
      args: input.command.args,
    }),
  )
  return {
    args: [...input.command.flags, script, config],
    collect: async (trace: Trace) => {
      const text = await readFile(out, "utf8").catch(() => "")
      // A killed process can leave the last line unfinished.
      for (const line of text.split("\n").slice(0, -1)) apply(trace, JSON.parse(line) as Event)
    },
    dispose: () => rm(directory, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }),
  }
}

const apply = (trace: Trace, event: Event) => {
  if (event.e === "other") {
    trace.others++
    return
  }
  if (event.e === "exception") {
    trace.exception = { message: event.message, stack: event.stack, locals: event.locals }
    return
  }
  const point = trace.points[event.i]
  if (event.e === "loaded") point.loaded = true
  if (event.e === "placed") point.placed = event.line
  if (event.e === "problem") point.problem = event.text
  if (event.e === "count") point.total = Math.max(point.total, event.n)
  if (event.e !== "hit") return
  point.total = Math.max(point.total, event.number)
  point.hits.push({
    number: event.number,
    name: event.name,
    stack: event.stack,
    locals: event.locals,
    expressions: event.expressions,
    ...(event.note === null ? {} : { note: event.note }),
  })
}
