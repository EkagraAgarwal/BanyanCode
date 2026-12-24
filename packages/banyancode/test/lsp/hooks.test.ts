import { describe, expect, test } from "bun:test"
import { join } from "node:path"
import { Effect } from "effect"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { Tool } from "@opencode/schema/tool"
import { normalizePath } from "../../src/lsp/fs.js"
import { DIAGNOSTICS_TIMEOUT_MS, registerDiagnosticsHook } from "../../src/lsp/hooks.js"
import type { Manager } from "../../src/lsp/manager.js"
import type { Diagnostic } from "../../src/lsp/types.js"
import { cleanup, tempDir, write } from "./harness.js"

type HookEvent = {
  tool: string
  status: string
  input: unknown
  result: Tool.Result
}

const runHook = async (manager: Manager, event: HookEvent, timeoutMs?: number) => {
  let callback: ((event: HookEvent) => Effect.Effect<void>) | undefined
  const ctx = {
    tool: {
      hook: (name: string, fn: (event: HookEvent) => Effect.Effect<void>) =>
        Effect.sync(() => {
          if (name === "execute.after") callback = fn
          return { dispose: Effect.void }
        }),
    },
  } as unknown as Context
  await Effect.runPromise(Effect.scoped(registerDiagnosticsHook(ctx, manager, timeoutMs)))
  if (!callback) throw new Error("execute.after hook was not registered")
  await Effect.runPromise(callback(event))
}

const stubManager = (
  directory: string,
  overrides: { touch?: Manager["touch"]; diagnostics?: Manager["diagnostics"] } = {},
): Manager =>
  ({
    instance: { directory, worktree: directory },
    enabled: () => true,
    touch: overrides.touch ?? (async () => {}),
    diagnostics: overrides.diagnostics ?? (async () => ({})),
  }) as unknown as Manager

const diagnostic = (line: number, message: string): Diagnostic => ({
  range: { start: { line: line - 1, character: 0 }, end: { line: line - 1, character: 1 } },
  severity: 1,
  message,
})

describe("registerDiagnosticsHook", () => {
  test("the default advisory budget is 2000ms", () => {
    expect(DIAGNOSTICS_TIMEOUT_MS).toBe(2_000)
  })

  test("a hung touch returns at the deadline with the edit result unchanged", async () => {
    const directory = await tempDir("hook-hung")
    try {
      const target = join(directory, "sample.txt")
      await write(target, "clean\n")
      const manager = stubManager(directory, { touch: () => new Promise<void>(() => {}) })
      const original: Tool.Result = { content: "Edited sample.txt (1 replacement)" }
      const event: HookEvent = { tool: "edit", status: "completed", input: { path: target }, result: original }

      const started = performance.now()
      await runHook(manager, event, 100)
      // 1.5s is deliberately generous against the 100ms test budget; the point
      // is that the hook resolves at all instead of following the hung promise.
      expect(performance.now() - started).toBeLessThan(1_500)
      expect(event.result).toBe(original)
      expect(event.result.content).toBe("Edited sample.txt (1 replacement)")
    } finally {
      await cleanup(directory)
    }
  })

  test("a fast manager still appends the v1 diagnostics block", async () => {
    const directory = await tempDir("hook-fast")
    try {
      const target = join(directory, "sample.txt")
      await write(target, "BAD\n")
      const key = normalizePath(target)
      const issues = [diagnostic(1, "BAD token")]
      const manager = stubManager(directory, { diagnostics: async () => ({ [key]: issues }) })
      const event: HookEvent = {
        tool: "edit",
        status: "completed",
        input: { path: target },
        result: { content: "Edited sample.txt (1 replacement)" },
      }

      await runHook(manager, event)

      expect(event.result.content).toBe(
        [
          "Edited sample.txt (1 replacement)",
          "",
          "LSP errors detected in this file, please fix:",
          `<diagnostics file="${key}">`,
          "ERROR [1:1] BAD token",
          "</diagnostics>",
        ].join("\n"),
      )
      expect(event.result.metadata?.diagnostics).toEqual({ [key]: issues })
    } finally {
      await cleanup(directory)
    }
  })

  test("extends the last text part so the model sees one blank line before the block", async () => {
    const directory = await tempDir("hook-parts")
    try {
      const target = join(directory, "sample.txt")
      await write(target, "BAD\n")
      const key = normalizePath(target)
      const manager = stubManager(directory, {
        diagnostics: async () => ({ [key]: [diagnostic(1, "BAD token")] }),
      })
      // The runtime hands hooks content as parts and joins text parts with "\n" for the model.
      const event: HookEvent = {
        tool: "edit",
        status: "completed",
        input: { path: target },
        result: { content: [{ type: "text", text: "Edited sample.txt (1 replacement)" }] },
      }

      await runHook(manager, event)

      expect(event.result.content).toEqual([
        {
          type: "text",
          text: [
            "Edited sample.txt (1 replacement)",
            "",
            "LSP errors detected in this file, please fix:",
            `<diagnostics file="${key}">`,
            "ERROR [1:1] BAD token",
            "</diagnostics>",
          ].join("\n"),
        },
      ])
    } finally {
      await cleanup(directory)
    }
  })

  test("appended errors are capped at five per file with a +N more line", async () => {
    const directory = await tempDir("hook-cap")
    try {
      const target = join(directory, "many.txt")
      await write(target, "BAD\n")
      const key = normalizePath(target)
      const issues = Array.from({ length: 8 }, (_, index) => diagnostic(index + 1, `error ${index + 1}`))
      const manager = stubManager(directory, { diagnostics: async () => ({ [key]: issues }) })
      const event: HookEvent = {
        tool: "edit",
        status: "completed",
        input: { path: target },
        result: { content: "Edited many.txt" },
      }

      await runHook(manager, event)

      const content = String(event.result.content)
      expect(content.match(/ERROR \[/g)).toHaveLength(5)
      expect(content).toContain("ERROR [5:1] error 5")
      expect(content).not.toContain("ERROR [6:1]")
      expect(content).toContain("+3 more")
    } finally {
      await cleanup(directory)
    }
  })

  test("a diagnostics failure leaves the edit result unchanged", async () => {
    const directory = await tempDir("hook-failure")
    try {
      const target = join(directory, "sample.txt")
      await write(target, "clean\n")
      const manager = stubManager(directory, {
        diagnostics: async () => {
          throw new Error("language server exploded")
        },
      })
      const original: Tool.Result = { content: "Edited sample.txt (1 replacement)" }
      const event: HookEvent = { tool: "edit", status: "completed", input: { path: target }, result: original }

      await runHook(manager, event)

      expect(event.result).toBe(original)
    } finally {
      await cleanup(directory)
    }
  })
})
