import { readFileSync, realpathSync } from "node:fs"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import type { Command } from "./command.js"
import preview from "./preview.js.txt"
import type { Running } from "./process.js"
import { generated, original, parse, type SourceMap } from "./sourcemap.js"
import { COUNT_LIMIT, LOCALS_LIMIT, STACK_LIMIT, type Point, type Trace, type Values } from "./types.js"

/**
 * One-shot breakpoint run over the two inspector protocols: Node speaks V8's
 * Chrome DevTools Protocol, Bun speaks WebKit's. They share the shapes below.
 */

interface RemoteObject {
  readonly type: string
  readonly subtype?: string
  readonly value?: unknown
  readonly description?: string
  readonly objectId?: string
}

interface Position {
  readonly scriptId: string
  readonly lineNumber: number
  readonly columnNumber?: number
}

interface Frame {
  readonly callFrameId: string
  readonly functionName: string
  readonly location: Position
  readonly scopeChain: ReadonlyArray<{
    readonly type: string
    readonly name?: string
    readonly empty?: boolean
    readonly object: RemoteObject
  }>
}

interface Paused {
  readonly reason: string
  readonly callFrames: Frame[]
  readonly hitBreakpoints?: string[]
  readonly data?: RemoteObject & { readonly breakpointId?: string; readonly scriptId?: string }
}

interface Evaluation {
  readonly result: RemoteObject
  readonly wasThrown?: boolean
  readonly exceptionDetails?: unknown
}

interface Property {
  readonly name: string
  readonly value?: RemoteObject
}

interface Script {
  readonly id: string
  readonly path?: string
  readonly map?: SourceMap
  /** Real paths of `map.sources`, in order. */
  readonly sources: readonly string[]
}

/** Path identity for comparisons: symlinks resolved, case folded on Windows. */
export const key = (file: string) => {
  const real = realpath(file)
  return process.platform === "win32" ? real.toLowerCase() : real
}

const realpath = (file: string) => {
  try {
    return realpathSync.native(file)
  } catch {
    return path.resolve(file)
  }
}

/** `child_process.fork` copies these flags; an inherited inspector flag would leave the child waiting for a debugger. */
const PRELOAD = `process.execArgv.splice(0, process.execArgv.length, ...process.execArgv.filter((flag) => !flag.startsWith("--inspect")))\n`

/** Arguments that start the runtime paused, with its inspector on an ephemeral loopback port. */
export const prepareJavaScript = async (command: Extract<Command, { runtime: "node" | "bun" }>, timeoutMs: number) => {
  const directory = await mkdtemp(path.join(tmpdir(), "banyancode-debug-"))
  const preload = path.join(directory, "preload.cjs")
  await writeFile(preload, PRELOAD)
  return {
    args: inspectorArgs(command, preload, timeoutMs),
    collect: async (_trace: Trace) => {},
    dispose: () => rm(directory, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }),
  }
}

const inspectorArgs = (command: Extract<Command, { runtime: "node" | "bun" }>, preload: string, timeoutMs: number) => {
  if (command.runtime === "node") return ["--inspect-brk=127.0.0.1:0", "--require", preload, ...command.args]
  if (command.script !== undefined) return ["--inspect-wait=127.0.0.1:0", "--preload", preload, ...command.args]
  const test = command.args.indexOf("test") + 1
  return [
    "--inspect-wait=127.0.0.1:0",
    ...command.args.slice(0, test),
    "--preload",
    preload,
    // Time spent paused counts against bun's per-test timeout.
    ...(command.args.some((arg) => arg.startsWith("--timeout")) ? [] : [`--timeout=${timeoutMs}`]),
    ...command.args.slice(test),
  ]
}

export const run = async (input: {
  readonly runtime: "node" | "bun"
  readonly running: Running
  readonly points: readonly Point[]
  readonly maxHits: number
  readonly trace: Trace
}): Promise<void> => {
  const url = await input.running.inspectorUrl()
  if (url === undefined) return
  const bun = input.runtime === "bun"
  const socket = await connect(url)
  const targets = input.points.map((point) => key(point.file))
  const scripts = new Map<string, Script>()
  /** Breakpoint id to the indexes of the points on it. */
  const breakpoints = new Map<string, number[]>()
  const installed = new Set<string>()
  /** Bun only: pauses at a target module's first statement, when its source map is known. */
  const starts = new Set<string>()

  const describe = async (object: RemoteObject | undefined) => (await render([object]))[0]

  /** Previews many values with one call into the program. */
  const render = async (objects: ReadonlyArray<RemoteObject | undefined>): Promise<string[]> => {
    const complex = objects.filter((object) => object?.objectId !== undefined)
    const rendered =
      complex.length === 0
        ? []
        : await socket
            .send<Evaluation>("Runtime.callFunctionOn", {
              objectId: complex[0]!.objectId,
              functionDeclaration: preview,
              arguments: complex.map((object) => ({ objectId: object!.objectId })),
              returnByValue: true,
            })
            .then((reply) => reply.result.value as string[] | undefined)
    let next = 0
    return objects.map((object) => {
      if (object === undefined) return "[unreadable]"
      if (object.objectId !== undefined) return rendered?.[next++] ?? "[unreadable]"
      if (object.type === "undefined") return "undefined"
      if (object.subtype === "null") return "null"
      if (typeof object.value !== "string") return object.description ?? String(object.value)
      return object.value.length > 200
        ? `${JSON.stringify(object.value.slice(0, 200))}… (${object.value.length} chars)`
        : JSON.stringify(object.value)
    })
  }

  const evaluate = (frame: Frame, expression: string) =>
    socket.send<Evaluation>("Debugger.evaluateOnCallFrame", {
      callFrameId: frame.callFrameId,
      expression,
      generatePreview: false,
      ...(bun ? { doNotPauseOnExceptionsAndMuteConsole: true } : { silent: true }),
    })

  const failed = (reply: Evaluation) => reply.wasThrown === true || reply.exceptionDetails !== undefined

  const properties = (objectId: string) =>
    socket
      .send<{ result?: Property[]; properties?: Property[] }>("Runtime.getProperties", {
        objectId,
        ownProperties: true,
      })
      .then((reply) => reply.properties ?? reply.result ?? [])

  const locals = async (frame: Frame): Promise<Values> => {
    const chain = frame.scopeChain.slice(
      0,
      frame.scopeChain.findIndex((scope) => scope.type === "global" || scope.type === "globalLexicalEnvironment"),
    )
    // Module scopes hold every import; they are only shown when the frame has nothing of its own.
    const moduleScope = (scope: Frame["scopeChain"][number]) =>
      scope.type === "module" || scope.type === "script" || /[\\/]/.test(scope.name ?? "")
    const read = async (scopes: Frame["scopeChain"]) => {
      const found = new Map<string, RemoteObject>()
      for (const scope of scopes) {
        if (scope.empty || scope.object.objectId === undefined) continue
        for (const property of await properties(scope.object.objectId)) {
          if (/^(arguments|exports|require|module|__filename|__dirname|__proto__)$/.test(property.name)) continue
          if (property.value && !found.has(property.name)) found.set(property.name, property.value)
        }
      }
      return [...found].slice(0, LOCALS_LIMIT)
    }
    const own = await read(chain.filter((scope) => !moduleScope(scope)))
    const entries =
      own.length > 0 ? own : (await read(chain.filter(moduleScope))).filter(([, value]) => value.type !== "function")
    const values = await render(entries.map(([, value]) => value))
    return entries.map(([name], index) => [name, values[index]] as const)
  }

  const location = (position: Position) => {
    const script = scripts.get(position.scriptId)
    if (script?.path === undefined) return undefined
    const mapped = script.map && original(script.map, position.lineNumber, position.columnNumber ?? 0)
    if (!mapped) return { file: script.path, line: position.lineNumber + 1 }
    return { file: script.sources[mapped.source] ?? script.path, line: mapped.originalLine + 1 }
  }

  const stack = (frames: Frame[]) =>
    frames
      .flatMap((frame) => {
        const found = location(frame.location)
        return found ? [`${found.file}:${found.line}`] : []
      })
      .slice(0, STACK_LIMIT)

  const record = async (id: string, frame: Frame, frames: Frame[]) => {
    const wanted = []
    for (const index of breakpoints.get(id) ?? []) {
      const condition = input.points[index].condition
      const reply = condition === undefined ? undefined : await evaluate(frame, `!!(${condition}\n)`)
      if (reply && !failed(reply) && reply.result.value !== true) continue
      const result = input.trace.points[index]
      result.total++
      if (result.total > input.maxHits) continue
      wanted.push({
        index,
        result,
        note: reply && failed(reply) ? `condition threw: ${await describe(reply.result)}` : undefined,
      })
    }
    // Kept while any point on the line still needs hits, e.g. one with a condition that is not true yet.
    if ((breakpoints.get(id) ?? []).every((index) => input.trace.points[index].total >= COUNT_LIMIT)) {
      breakpoints.delete(id)
      await socket.send("Debugger.removeBreakpoint", { breakpointId: id })
    }
    if (wanted.length === 0) return
    const values = await locals(frame)
    for (const item of wanted) {
      const expressions: Values = []
      for (const expression of input.points[item.index].expressions) {
        const reply = await evaluate(frame, expression)
        const value = await describe(reply.result)
        expressions.push([expression, failed(reply) ? `threw ${value}` : value])
      }
      item.result.hits.push({
        number: item.result.total,
        name: frame.functionName,
        stack: stack(frames),
        locals: values,
        expressions,
        ...(item.note === undefined ? {} : { note: item.note }),
      })
    }
  }

  /** Sets every point that lives in this script. `here` is where execution is paused, if inside it. */
  const install = async (script: Script, here?: Frame, frames: Frame[] = []) => {
    if (installed.has(script.id)) return
    installed.add(script.id)
    const wanted = input.points.flatMap((point, index) => {
      const source = script.sources.findIndex((file) => key(file) === targets[index])
      if (source === -1 && !(script.path !== undefined && key(script.path) === targets[index])) return []
      input.trace.points[index].loaded = true
      return [{ index, line: point.line, source: Math.max(0, source) }]
    })
    // One breakpoint per line, shared by every point on it.
    const lines = new Map<string, typeof wanted>()
    for (const item of wanted) {
      const group = `${item.source}:${item.line}`
      lines.set(group, [...(lines.get(group) ?? []), item])
    }
    const placed: string[] = []
    for (const group of lines.values()) {
      const conditions = group.map((item) => input.points[item.index].condition)
      // Filtering in the program keeps a hot loop fast. A condition that throws still pauses, to be reported.
      const condition = conditions.every((item) => item !== undefined)
        ? conditions.map((item) => `(() => { try { return !!(${item}\n) } catch { return true } })()`).join(" || ")
        : undefined
      const reply = await set(script, group[0].source, group[0].line, condition)
      for (const item of group) {
        const result = input.trace.points[item.index]
        if ("problem" in reply) result.problem = reply.problem
        if ("line" in reply && reply.line !== item.line) result.placed = reply.line
      }
      if ("problem" in reply) continue
      breakpoints.set(reply.id, [...(breakpoints.get(reply.id) ?? []), ...group.map((item) => item.index)])
      if (
        here &&
        reply.location.lineNumber === here.location.lineNumber &&
        reply.location.columnNumber === here.location.columnNumber
      )
        placed.push(reply.id)
    }
    // The debugger will not pause again for the statement it is already stopped on.
    for (const id of placed) await record(id, here!, frames)
  }

  /** Breaks on the 1-based `line`, or the nearest later line that can hold a breakpoint. */
  const set = async (script: Script, source: number, line: number, condition: string | undefined) => {
    const map = script.map
    const candidates = map
      ? generated(map, source, line - 1)
          .slice(0, 5)
          .map((item) => ({ lineNumber: item.line, columnNumber: item.column }))
      : [{ lineNumber: line - 1, columnNumber: 0 }]
    let problem = "no executable code at or after this line"
    for (const candidate of candidates) {
      const reply = await socket
        .send<{ breakpointId: string; actualLocation: Position }>("Debugger.setBreakpoint", {
          location: { scriptId: script.id, ...candidate },
          ...(condition === undefined ? {} : bun ? { options: { condition } } : { condition }),
        })
        .catch((error: Error) => error)
      if (reply instanceof Error) {
        if (!reply.message.includes("resolve")) problem = `could not set a breakpoint: ${reply.message}`
        continue
      }
      const actual = reply.actualLocation
      const found = map
        ? original(map, actual.lineNumber, actual.columnNumber ?? 0)?.originalLine
        : actual.lineNumber
      const asked = map ? original(map, candidate.lineNumber, candidate.columnNumber)?.originalLine : line - 1
      return { id: reply.breakpointId, location: actual, line: Math.max(found ?? 0, asked ?? 0) + 1 }
    }
    return { problem }
  }

  const exception = async (paused: Paused) => {
    if (input.trace.exception) {
      input.trace.others++
      return
    }
    // Locals only from a frame that has a file; a runtime-internal frame would be noise.
    const frame = paused.callFrames.find((item) => location(item.location))
    input.trace.exception = {
      message: headline(paused.data?.description ?? String(paused.data?.value)),
      stack: stack(paused.callFrames),
      locals: frame ? await locals(frame) : [],
    }
  }

  const pause = async (paused: Paused) => {
    const frame = paused.callFrames[0]
    if (paused.reason === "exception" || paused.reason === "promiseRejection") return exception(paused)
    if (paused.reason === "instrumentation") {
      const script = scripts.get(paused.data?.scriptId ?? "")
      if (script) await install(script)
      return
    }
    // Node's first pause replaces the instrumentation pause for a CommonJS entry script.
    const entry = scripts.get(frame.location.scriptId)
    if (!bun && entry) await install(entry, frame, paused.callFrames)
    for (const id of paused.hitBreakpoints ?? [paused.data?.breakpointId ?? ""]) {
      if (!starts.has(id)) {
        await record(id, frame, paused.callFrames)
        continue
      }
      starts.delete(id)
      await socket.send("Debugger.removeBreakpoint", { breakpointId: id })
      const script = scripts.get(frame.location.scriptId)
      if (script) await install(script, frame, paused.callFrames)
    }
  }

  socket.listen((method, params) => {
    if (method === "Debugger.scriptParsed") {
      const script = parsed(params as { scriptId: string; url: string; sourceMapURL?: string })
      scripts.set(script.id, script)
      return
    }
    if (method === "Debugger.paused") {
      // The program stays paused until resumed, so a failed inspection must not skip the resume.
      void pause(params as Paused)
        .catch(() => undefined)
        .then(() => socket.send("Debugger.resume"))
        .catch(() => undefined)
      return
    }
    if (method === "Runtime.exceptionThrown") {
      const details = (params as { exceptionDetails: { text: string; exception?: RemoteObject } }).exceptionDetails
      input.trace.exception ??= {
        message: headline(details.exception?.description ?? details.text),
        stack: [],
        locals: [],
      }
      return
    }
    // Node waits for the debugger to leave before it exits.
    if (method === "Runtime.executionContextDestroyed" && (params as { executionContextId: number }).executionContextId === 1)
      socket.close()
  })

  if (bun) await socket.send("Inspector.enable")
  await socket.send("Runtime.enable")
  await socket.send("Debugger.enable")
  await socket.send("Debugger.setPauseOnExceptions", { state: "uncaught" })
  if (bun) {
    await socket.send("Debugger.setBreakpointsActive", { active: true })
    for (const file of new Set(input.points.map((point) => realpath(point.file)))) {
      const reply = await socket.send<{ breakpointId: string }>("Debugger.setBreakpointByUrl", {
        url: file,
        lineNumber: 0,
        columnNumber: 0,
      })
      starts.add(reply.breakpointId)
    }
    await socket.send("Inspector.initialized")
  }
  if (!bun) {
    await socket.send("Debugger.setInstrumentationBreakpoint", { instrumentation: "beforeScriptExecution" })
    await socket.send("Runtime.runIfWaitingForDebugger")
  }
  await input.running.finished
  socket.close()
}

/** V8 puts the stack in an error's description; the report prints its own. */
const headline = (description: string) => description.split(/\n\s+at /)[0]

const parsed = (event: { readonly scriptId: string; readonly url: string; readonly sourceMapURL?: string }): Script => {
  const file = event.url.startsWith("file:")
    ? fileURLToPath(event.url)
    : path.isAbsolute(event.url)
      ? event.url
      : undefined
  if (file === undefined) return { id: event.scriptId, sources: [] }
  const map = sourceMap(file, event.sourceMapURL)
  if (!map) return { id: event.scriptId, path: file, sources: [] }
  // Bun names the one source of its own transpiled output relative to nothing, so trust the script path.
  const sources =
    map.sources.length === 1 && path.basename(map.sources[0]) === path.basename(file)
      ? [file]
      : map.sources.map((source) =>
          source.startsWith("file:") ? fileURLToPath(source) : path.resolve(path.dirname(file), source),
        )
  return { id: event.scriptId, path: file, map, sources }
}

const sourceMap = (file: string, url: string | undefined): SourceMap | undefined => {
  if (!url) return undefined
  // A missing or malformed map only costs the line mapping for that one script.
  try {
    if (!url.startsWith("data:"))
      return parse(readFileSync(fileURLToPath(new URL(url, pathToFileURL(file))), "utf8"))
    const data = url.slice(url.indexOf(",") + 1)
    return parse(url.includes(";base64,") ? Buffer.from(data, "base64").toString("utf8") : decodeURIComponent(data))
  } catch {
    return undefined
  }
}

const connect = async (url: string) => {
  // The header keeps Bun from holding the program's event loop open while a debugger is attached.
  // Both Bun's and Node's WebSocket accept `headers`, which the DOM typing does not know.
  const socket = new WebSocket(url, { headers: { "Ref-Event-Loop": "0" } } as unknown as string[])
  const pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>()
  let next = 0
  let listener: (method: string, params: unknown) => void = () => {}
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(String(event.data)) as {
      id?: number
      method?: string
      params?: unknown
      result?: unknown
      error?: { message: string }
    }
    if (message.id === undefined) return listener(message.method!, message.params)
    const request = pending.get(message.id)
    pending.delete(message.id)
    if (message.error) return request?.reject(new Error(message.error.message))
    request?.resolve(message.result)
  })
  socket.addEventListener("close", () => {
    pending.forEach((request) => request.reject(new Error("the program exited")))
    pending.clear()
  })
  await new Promise<void>((resolve, reject) => {
    socket.addEventListener("open", () => resolve())
    socket.addEventListener("error", () => reject(new Error("could not connect to the inspector")))
  })
  return {
    listen: (value: typeof listener) => (listener = value),
    close: () => socket.close(),
    send: <T = unknown>(method: string, params: Record<string, unknown> = {}) =>
      new Promise<T>((resolve, reject) => {
        if (socket.readyState !== WebSocket.OPEN) return reject(new Error("the program exited"))
        pending.set(++next, { resolve: resolve as (value: unknown) => void, reject })
        socket.send(JSON.stringify({ id: next, method, params }))
      }),
  }
}
