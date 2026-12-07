import { describe, expect, test } from "bun:test"
import { Effect } from "effect"
import * as Gateway from "../../src/gateway/gateway.js"
import {
  decide,
  DEFAULT_READ_OUTLINE_LINES,
  LEAN_READ_LIMIT,
  LEAN_READ_OUTLINE_LINES,
} from "../../src/gateway/routing.js"
import type { DecideInput, GatewayProbe, ProbeResult } from "../../src/gateway/types.js"
import type { Harness } from "./harness.js"
import { callHook, configFor, makeContext, withStorage, withTemp } from "./harness.js"

const ROOT = "D:/repo"
const LEAN_AGENT = "worker-local"
const DEFAULT_AGENT = "build"
const FRESH: ProbeResult = { graphBuilt: true, stale: false }
const OVER_OUTLINE: ProbeResult = { ...FRESH, indexed: true, fileStale: false, lines: 100, bytes: 4_000 }
const CLAMP_NOTE = "[gateway: read clamped to 200 lines for a lean worker; use offset/limit to continue]"
const LEAN_OUTLINE_NOTE =
  "[gateway: read -> repo (outline). Symbols only, not the file body. Use a ranged read (offset and limit) for raw lines.]"
const DEFAULT_OUTLINE_NOTE =
  "[gateway: read -> repo (outline). Symbols only, not the file body. Repeat this read for raw text.]"

interface CallOptions {
  readonly probe?: Partial<ProbeResult>
  readonly repeat?: boolean
  readonly readOutlineLines?: number
}

/** `lean` is omitted unless a test opts in, so the default input surface is unchanged. */
const inputFor = (
  tool: string,
  args: Record<string, unknown>,
  options: CallOptions = {},
  lean?: boolean,
): DecideInput & { readonly lean?: boolean } => ({
  tool,
  arguments: args,
  probe: { ...FRESH, ...options.probe },
  repeat: options.repeat ?? false,
  ...(lean === undefined ? {} : { lean }),
  root: ROOT,
  readOutlineLines: options.readOutlineLines ?? DEFAULT_READ_OUTLINE_LINES,
  allows: () => true,
})

const call = (tool: string, args: Record<string, unknown>, options: CallOptions = {}, lean?: boolean) =>
  decide(inputFor(tool, args, options, lean))

describe("lean routing", () => {
  const decisions = (lean: boolean | undefined) => ({
    wholeFile100: call("read", { path: "src/app.ts" }, { probe: OVER_OUTLINE }, lean),
    wholeFile1000: call("read", { path: "src/app.ts" }, { probe: { ...OVER_OUTLINE, lines: 1000 } }, lean),
    smallFile: call("read", { path: "src/app.ts" }, { probe: { ...OVER_OUTLINE, lines: 20 } }, lean),
    ranged: call("read", { path: "src/app.ts", offset: 10, limit: 50 }, { probe: OVER_OUTLINE }, lean),
    grep: call("grep", { pattern: "AuthManager" }, { probe: { symbolHits: 2 } }, lean),
    glob: call("glob", { pattern: "**/*.ts" }, { probe: { matchCount: 2 } }, lean),
    repeatRead: call("read", { path: "src/app.ts" }, { probe: OVER_OUTLINE, repeat: true }, lean),
    repeatGrep: call("grep", { pattern: "AuthManager" }, { probe: { symbolHits: 2 }, repeat: true }, lean),
    outside: call("read", { path: "D:/other/app.ts" }, { probe: OVER_OUTLINE }, lean),
  })

  test("a default agent's decisions are identical with and without the lean input", () => {
    const legacy = decisions(undefined)
    expect(decisions(false)).toEqual(legacy)
    expect(legacy.wholeFile100).toMatchObject({ route: "augment", reason: "small-file" })
    expect(legacy.wholeFile1000).toMatchObject({ route: "swap", reason: "outline" })
    expect(legacy.smallFile).toMatchObject({ route: "augment", reason: "small-file" })
    expect(legacy.ranged).toMatchObject({ route: "augment", reason: "ranged-read" })
    expect(legacy.grep).toMatchObject({ route: "swap", reason: "identifier" })
    expect(legacy.glob).toMatchObject({ route: "swap", reason: "code-files" })
    expect(legacy.repeatRead).toMatchObject({ route: "direct", reason: "repeat" })
    expect(legacy.repeatGrep).toMatchObject({ route: "direct", reason: "repeat" })
    expect(legacy.outside).toMatchObject({ route: "direct", reason: "outside-project" })
  })

  test("the outline threshold is 80 for lean and 400 for default", () => {
    expect(call("read", { path: "src/app.ts" }, { probe: OVER_OUTLINE }, true)).toMatchObject({
      route: "swap",
      reason: "outline",
    })
    expect(
      call("read", { path: "src/app.ts" }, { probe: { ...OVER_OUTLINE, lines: LEAN_READ_OUTLINE_LINES } }, true),
    ).toMatchObject({ route: "augment", reason: "small-file" })
    expect(call("read", { path: "src/app.ts" }, { probe: OVER_OUTLINE }, false)).toMatchObject({
      route: "augment",
      reason: "small-file",
    })
    // The lean threshold wins even when the caller still passes the 400 default.
    expect(
      call(
        "read",
        { path: "src/app.ts" },
        { probe: OVER_OUTLINE, readOutlineLines: DEFAULT_READ_OUTLINE_LINES },
        true,
      ),
    ).toMatchObject({ route: "swap", reason: "outline" })
  })

  test("a lean repeat does not bypass the swap", () => {
    expect(call("read", { path: "src/app.ts" }, { probe: OVER_OUTLINE, repeat: true }, true)).toMatchObject({
      route: "swap",
      reason: "outline",
    })
    expect(call("grep", { pattern: "AuthManager" }, { probe: { symbolHits: 2 }, repeat: true }, true)).toMatchObject({
      route: "swap",
      reason: "identifier",
    })
  })
})

const probeOf = (result: Partial<ProbeResult>): GatewayProbe => ({
  probe: () => Effect.succeed({ ...FRESH, ...result }),
  augmentRead: ({ path }) => Effect.succeed(`Symbol: ${path} | Imports: 0 | References: 0 | Callers: 0 | Dependents: 0`),
})

const eventFor = (tool: string, input: Record<string, unknown>, id: string, agent: string) => ({
  tool,
  sessionID: "ses_test",
  agent,
  messageID: "msg_1",
  id,
  input,
})

const completed = (tool: string, input: Record<string, unknown>, content: string, id: string, agent: string) => ({
  ...eventFor(tool, input, id, agent),
  status: "completed" as const,
  result: { content, metadata: { truncated: false } },
})

interface RunOptions {
  readonly lean?: boolean
  readonly probe: GatewayProbe
}

const run = async (options: RunOptions, body: (harness: Harness, agent: string) => Promise<void>): Promise<void> => {
  const lean = options.lean === true
  const agent = lean ? LEAN_AGENT : DEFAULT_AGENT
  await withTemp(async (directory) => {
    const values = lean ? { agent: { [LEAN_AGENT]: { profile: "lean" } } } : {}
    const config = await configFor(directory, values)
    const harness = makeContext(directory)
    await withStorage(directory, (storage) =>
      Effect.gen(function* () {
        yield* Gateway.register(harness.ctx, { storage, config, codegraph: options.probe })
        yield* Effect.tryPromise(() => body(harness, agent)).pipe(Effect.orDie)
      }),
    ).pipe(Effect.runPromise)
  })
}

const SMALL_CODE = probeOf({ indexed: true, fileStale: false, lines: 20, bytes: 800 })

describe("lean gateway reads", () => {
  test("a read with no limit is clamped to 200 and notes how to continue", async () => {
    await run({ lean: true, probe: SMALL_CODE }, async (harness, agent) => {
      const event = eventFor("read", { path: "src/app.ts" }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
      expect(event.tool).toBe("read")
      expect(event.input).toEqual({ path: "src/app.ts", limit: LEAN_READ_LIMIT })
      const after = completed("read", event.input, "1: one\n2: two", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
      expect(after.result.content).toEndWith(CLAMP_NOTE)
      expect(after.result.metadata).toMatchObject({ gateway: { route: "augmented", from: "read" } })
    })
  })

  test("clamping applies to non-code files as well", async () => {
    await run({ lean: true, probe: SMALL_CODE }, async (harness, agent) => {
      const event = eventFor("read", { path: "notes.txt" }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
      expect(event.tool).toBe("read")
      expect(event.input).toEqual({ path: "notes.txt", limit: LEAN_READ_LIMIT })
      const after = completed("read", event.input, "line one", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
      expect(after.result.content).toEndWith(CLAMP_NOTE)
    })
  })

  test("a limit above 200 is clamped and the offset is kept", async () => {
    await run({ lean: true, probe: probeOf(OVER_OUTLINE) }, async (harness, agent) => {
      const event = eventFor("read", { path: "src/app.ts", offset: 100, limit: 500 }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
      expect(event.tool).toBe("read")
      expect(event.input).toEqual({ path: "src/app.ts", offset: 100, limit: LEAN_READ_LIMIT })
      const after = completed("read", event.input, "101: page", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
      expect(after.result.content).toEndWith(CLAMP_NOTE)
    })
  })

  test("a small limit and a limit of exactly 200 are untouched", async () => {
    await run({ lean: true, probe: SMALL_CODE }, async (harness, agent) => {
      const cases: ReadonlyArray<[string, Record<string, unknown>]> = [
        ["call-1", { path: "src/app.ts", limit: 60 }],
        ["call-2", { path: "src/app.ts", offset: 10, limit: LEAN_READ_LIMIT }],
      ]
      for (const [id, input] of cases) {
        const event = eventFor("read", input, id, agent)
        await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
        expect(event.input).toEqual(input)
        const after = completed("read", event.input, "1: one", id, agent)
        await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
        expect(after.result.content).not.toContain("clamped")
      }
    })
  })

  test("a 100-line indexed code file is outlined for lean but read for default", async () => {
    await run({ lean: true, probe: probeOf(OVER_OUTLINE) }, async (harness, agent) => {
      const event = eventFor("read", { path: "src/app.ts" }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
      expect(event.tool).toBe("repo")
      expect(event.input).toEqual({ op: "outline", path: "src/app.ts" })
      const after = completed("repo", event.input, "Symbol: App | symbols (3)", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
      expect(after.result.content).toEndWith(LEAN_OUTLINE_NOTE)
      expect(after.result.content).not.toContain("clamped")
    })
    await run({ lean: false, probe: probeOf(OVER_OUTLINE) }, async (harness, agent) => {
      const event = eventFor("read", { path: "src/app.ts" }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
      expect(event.tool).toBe("read")
      expect(event.input).toEqual({ path: "src/app.ts" })
      const after = completed("read", event.input, "1: one", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
      expect(after.result.content).toStartWith("Symbol: src/app.ts")
      expect(after.result.content).not.toContain("clamped")
    })
  })

  test("at exactly 80 lines a lean read is clamped, not outlined", async () => {
    await run({ lean: true, probe: probeOf({ ...OVER_OUTLINE, lines: LEAN_READ_OUTLINE_LINES }) }, async (harness, agent) => {
      const event = eventFor("read", { path: "src/app.ts" }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
      expect(event.tool).toBe("read")
      expect(event.input).toEqual({ path: "src/app.ts", limit: LEAN_READ_LIMIT })
      const after = completed("read", event.input, "1: one", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
      expect(after.result.content).toEndWith(CLAMP_NOTE)
    })
  })

  test("a lean repeat gets the outline again with a ranged-read note", async () => {
    await run({ lean: true, probe: probeOf(OVER_OUTLINE) }, async (harness, agent) => {
      for (const id of ["call-1", "call-2"]) {
        const event = eventFor("read", { path: "src/app.ts" }, id, agent)
        await Effect.runPromise(callHook(harness.tool.get("execute.before"), event))
        expect(event.tool).toBe("repo")
        expect(event.input).toEqual({ op: "outline", path: "src/app.ts" })
        const after = completed("repo", event.input, "Symbol: App | symbols (3)", id, agent)
        await Effect.runPromise(callHook(harness.tool.get("execute.after"), after))
        expect(after.result.content).toEndWith(LEAN_OUTLINE_NOTE)
        expect(after.result.metadata).toMatchObject({
          gateway: { route: "swapped", from: "read", to: "repo", op: "outline" },
        })
      }
    })
  })

  test("a default agent keeps the 400 threshold, real repeats, and the old note", async () => {
    await run({ lean: false, probe: probeOf({ ...OVER_OUTLINE, lines: 1000 }) }, async (harness, agent) => {
      const first = eventFor("read", { path: "src/app.ts" }, "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), first))
      expect(first.tool).toBe("repo")
      const outlined = completed("repo", first.input, "Symbol: App | symbols (3)", "call-1", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), outlined))
      expect(outlined.result.content).toEndWith(DEFAULT_OUTLINE_NOTE)

      const second = eventFor("read", { path: "src/app.ts" }, "call-2", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.before"), second))
      expect(second.tool).toBe("read")
      expect(second.input).toEqual({ path: "src/app.ts" })
      const raw = completed("read", second.input, "1: one", "call-2", agent)
      await Effect.runPromise(callHook(harness.tool.get("execute.after"), raw))
      expect(raw.result.content).not.toContain("clamped")
      expect(raw.result.metadata).toMatchObject({ gateway: { route: "direct", from: "read", reason: "repeat" } })
    })
  })
})
