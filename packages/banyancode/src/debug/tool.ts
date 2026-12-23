import { existsSync, statSync } from "node:fs"
import path from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Effect, Option, Schema } from "effect"
import { Checkout } from "../checkout.js"
import { withinProject } from "../verify/service.js"
import { parse, tokenize, type Command } from "./command.js"
import { key, prepareJavaScript, run } from "./javascript.js"
import { interpreter, killTree, launch, type Running } from "./process.js"
import { preparePython } from "./python.js"
import { render } from "./report.js"
import type { Point, Trace } from "./types.js"

export const NAME_DEBUG = "debug"

const DEFAULT_TIMEOUT_MS = 60_000
const MAX_TIMEOUT_MS = 300_000
const DEFAULT_MAX_HITS = 5
const MAX_HITS = 20
/**
 * Calls, assignments and the like, including the ones without a call or a plain `=`: shift assignments, spreads and
 * unpacking (they run iterators), and Python comprehensions (they also assign to their target). Property access,
 * arithmetic and comparisons only read.
 */
const ACTS = /[(`]|(^|[^=!<>])=(?!=)|<<=|>>=|\+\+|--|\.\.\.|[[{,]\s*\*|\b(new|delete|await|import|for)\b/

export const Input = Schema.Struct({
  command: Schema.String.annotate({
    description:
      "Program to run, without shell operators: `bun test ./test/cart.test.ts`, `node src/main.js`, `python -m pytest tests -k total`, `python app.py`.",
  }),
  points: Schema.Array(
    Schema.Struct({
      file: Schema.String.annotate({ description: "Source file, relative to cwd or the project root." }),
      line: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)).annotate({
        description: "1-based line in that source file. Values are read before the line runs.",
      }),
      expressions: Schema.optional(Schema.Array(Schema.String)).annotate({
        description: "Expressions to evaluate in that frame, in the program's language. They execute.",
      }),
      condition: Schema.optional(Schema.String).annotate({
        description: "Only record hits where this expression is true.",
      }),
    }),
  )
    .check(Schema.isMinLength(1), Schema.isMaxLength(10))
    .annotate({ description: "1 to 10 places to observe. Put them all in one call." }),
  cwd: Schema.optional(Schema.String).annotate({
    description: "Directory to run in, inside the project. Defaults to the session directory.",
  }),
  timeoutMs: Schema.optional(Schema.Number).annotate({ description: "Default 60000, at most 300000." }),
  maxHits: Schema.optional(Schema.Number).annotate({ description: "Hits recorded per point. Default 5, at most 20." }),
})

export const DESCRIPTION =
  "Run a program once and see runtime values at chosen lines. Use when: a test or script fails and the cause is not obvious; use this instead of adding print or console.log statements.\n" +
  "Supports Node, Bun (incl. bun test) and Python (incl. pytest). No stepping: name every line you care about in one call.\n" +
  "Returns: per point the hits with call stack, local variables and your expressions (or why it was never reached), any uncaught exception with its locals, exit code and output tail."

export const make = (ctx: Context): Tool.Info<typeof Input> => ({
  name: NAME_DEBUG,
  description: DESCRIPTION,
  input: Input,
  options: { permission: NAME_DEBUG, codemode: false },
  execute: (input, context) =>
    Effect.gen(function* () {
      const root = path.resolve(Checkout.root(ctx.location))
      const cwd = path.resolve(root, input.cwd ?? ctx.location.directory)
      if (!inside(root, cwd) || !existsSync(cwd) || !statSync(cwd).isDirectory())
        return yield* refuse(`cwd "${cwd}" is not a directory inside the project "${root}".`)
      const command = parse(input.command, cwd)
      if ("error" in command) return yield* refuse(command.error)
      if (command.script !== undefined && !inside(root, path.resolve(cwd, command.script)))
        return yield* refuse(`"${command.script}" is outside the project "${root}".`)
      const points: Point[] = []
      for (const point of input.points) {
        const file = [path.resolve(cwd, point.file), path.resolve(root, point.file)].find(
          (candidate) => existsSync(candidate) && statSync(candidate).isFile(),
        )
        if (file === undefined) return yield* refuse(`Point file "${point.file}" does not exist.`)
        if (!inside(root, file)) return yield* refuse(`Point file "${point.file}" is outside the project "${root}".`)
        if (command.runtime !== "python" && point.condition !== undefined && !isExpression(point.condition))
          return yield* refuse(`condition is not a valid JavaScript expression: ${point.condition}`)
        points.push({
          file,
          line: point.line,
          expressions: point.expressions ?? [],
          ...(point.condition === undefined ? {} : { condition: point.condition }),
        })
      }
      const program = interpreter(command.program, cwd)
      if (program === undefined) return yield* refuse(`"${command.program}" was not found on PATH.`)

      // This runs project code, so it answers to the same rules as the shell tool. Re-joining the words keeps
      // quoting and spacing from slipping past a rule. An expression that can act, rather than only read values,
      // is asked for on its own: approving `bun test` does not approve whatever is evaluated inside it.
      const words = tokenize(input.command)
      const resources = [
        "argv" in words ? words.argv.join(" ") : input.command,
        ...points
          .flatMap((point) => [...point.expressions, ...(point.condition === undefined ? [] : [point.condition])])
          .filter((expression) => ACTS.test(expression))
          .map((expression) => `debug: ${expression}`),
      ]
      yield* ctx.permission.assert({
        action: "shell",
        resources,
        save: resources,
        metadata: {
          tool: NAME_DEBUG,
          command: input.command,
          cwd,
          expressions: points.flatMap((point) => point.expressions),
          conditions: points.flatMap((point) => point.condition ?? []),
        },
        sessionID: context.sessionID,
        agent: context.agent,
        source: { type: "tool", messageID: context.messageID, id: context.id },
      })

      return {
        content: yield* execute({
          command,
          program,
          root,
          cwd,
          points,
          timeoutMs: Math.min(MAX_TIMEOUT_MS, Math.max(1, input.timeoutMs ?? DEFAULT_TIMEOUT_MS)),
          maxHits: Math.min(MAX_HITS, Math.max(1, Math.trunc(input.maxHits ?? DEFAULT_MAX_HITS))),
        }),
      }
    }),
})

const refuse = (message: string) => Effect.fail(new Tool.Error({ message: `debug: ${message}` }))

/** Containment after symlinks are resolved, so a link cannot lead outside the project. */
const inside = (root: string, file: string) => withinProject(key(root), key(file))

const isExpression = (source: string) => {
  // Parses without running: `Function` only compiles its body until called.
  try {
    new Function(`return (${source}\n)`)
    return true
  } catch {
    return false
  }
}

const execute = (input: {
  readonly command: Command
  readonly program: string
  readonly root: string
  readonly cwd: string
  readonly points: readonly Point[]
  readonly timeoutMs: number
  readonly maxHits: number
}): Effect.Effect<string, Tool.Error> =>
  Effect.acquireUseRelease(
    Effect.promise(() =>
      input.command.runtime === "python"
        ? preparePython({ ...input, command: input.command })
        : prepareJavaScript(input.command, input.timeoutMs),
    ),
    (runtime) =>
      Effect.gen(function* () {
        const trace: Trace = {
          points: input.points.map(() => ({ total: 0, hits: [], loaded: false })),
          others: 0,
        }
        const startedAt = Date.now()
        const finished = yield* Effect.acquireUseRelease(
          Effect.sync(() => launch(input.program, runtime.args, input.cwd)),
          (running) =>
            Effect.tryPromise({ try: () => drive(input, running, trace), catch: (error) => error }).pipe(
              Effect.map((code) => ({ code, problem: undefined as string | undefined })),
              // A broken debugger connection still reports what the program printed.
              Effect.catch((error) => Effect.succeed({ code: -1, problem: `debugger failed: ${String(error)}` })),
              Effect.timeoutOption(input.timeoutMs),
              Effect.map(Option.getOrElse(() => ({ code: undefined, problem: undefined }))),
              Effect.map((result) => ({ ...result, output: running.output() })),
            ),
          (running) => Effect.promise(() => killTree(running)),
        )
        yield* Effect.promise(() => runtime.collect(trace))
        const seconds = ((Date.now() - startedAt) / 1000).toFixed(1)
        const status =
          finished.problem ??
          (finished.code === undefined
            ? `Timed out after ${input.timeoutMs} ms; the process tree was killed. Values seen before that are below.`
            : `Exit code ${finished.code} after ${seconds}s.`)
        return render({ root: input.root, status, points: input.points, trace, output: finished.output })
      }),
    (runtime) => Effect.promise(() => runtime.dispose()),
  )

const drive = async (input: Parameters<typeof execute>[0], running: Running, trace: Trace): Promise<number> => {
  if (input.command.runtime !== "python")
    await run({ runtime: input.command.runtime, running, points: input.points, maxHits: input.maxHits, trace })
  return running.finished
}
