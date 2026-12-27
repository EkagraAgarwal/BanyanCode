import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Effect, Schema } from "effect"
import { register } from "../../src/documents/index.js"
import { docx, pdf } from "./files.js"

const root = mkdtempSync(path.join(tmpdir(), "banyancode-documents-"))
const call = { sessionID: "ses_1", agent: "build", messageID: "msg_1", id: "call_1" } as Tool.Context
const paragraph = (text: string) => `<w:p><w:r><w:t>${text}</w:t></w:r></w:p>`

beforeAll(async () => {
  await Bun.write(path.join(root, "plan.docx"), docx(Array.from({ length: 30 }, (_, i) => paragraph(`p${i + 1}`)).join("")))
  await Bun.write(path.join(root, "study.pdf"), pdf(["Findings"]))
  await Bun.write(path.join(root, "broken.docx"), "not a zip")
})
afterAll(() => rmSync(root, { recursive: true, force: true }))

// Like the real tool's page: only instances of the class are valid.
class OriginalPage extends Schema.Class<OriginalPage>("OriginalPage")({ content: Schema.String }) {}

/** The `read` tool after registration, over an original tool that answers with `original`. */
async function readTool(original: Effect.Effect<Tool.Result, Tool.Error>, input: string[] = ["text"]) {
  const tool: { -readonly [K in keyof Tool.Info]: Tool.Info[K] } = {
    name: "read",
    description: "Reads.",
    input: Schema.Struct({ path: Schema.String }),
    output: OriginalPage,
    execute: () => original,
  }
  const model = { providerID: "p", id: "m" }
  const ctx = {
    location: { directory: root },
    session: { get: () => Effect.succeed({ model }) },
    model: { list: () => Effect.succeed({ data: [{ ...model, capabilities: { input } }] }) },
    tool: {
      transform: (change: (editor: { update: (name: string, edit: (info: typeof tool) => void) => void }) => void) =>
        Effect.sync(() => change({ update: (_, edit) => edit(tool) })),
    },
  }
  await Effect.runPromise(Effect.scoped(register(ctx as unknown as Context)))
  return async (args: { path: string; offset?: number; limit?: number }) => {
    const result = await Effect.runPromise(
      tool.execute(args, call).pipe(Effect.catch((error) => Effect.succeed(error.message))),
    )
    if (typeof result !== "string" && result !== pdfResult && Schema.isSchema(tool.output))
      Schema.encodeUnknownSync(tool.output as Schema.Codec<unknown>)(result.output)
    return result
  }
}

const binary = (file: string) => Effect.fail(new Tool.Error({ message: `Cannot read binary file: ${file}` }))
const pdfResult = { output: { type: "file", mime: "application/pdf", encoding: "base64" }, content: "PDF read successfully" }

describe("reading documents", () => {
  test("pages through a Word file like through a text file", async () => {
    const read = await readTool(binary("plan.docx"))
    expect(await read({ path: "plan.docx", offset: 11, limit: 2 })).toEqual({
      output: { type: "text-page", content: "p11\np12", mime: "text/plain", offset: 11, truncated: true, next: 13 },
      content:
        "Read file plan.docx as text, lines 11-12 of 30\n11: p11\n12: p12\n[Output truncated. Continue reading with offset: 13]",
      metadata: { truncated: true },
    })
    expect(await read({ path: "plan.docx", offset: 29 })).toMatchObject({
      output: { content: "p29\np30", truncated: false },
    })
    expect(await read({ path: "plan.docx", offset: 31 })).toContain("has 30 lines")
  })

  test("a PDF becomes text only for a model that cannot view it", async () => {
    const textOnly = await readTool(Effect.succeed(pdfResult))
    expect(await textOnly({ path: "study.pdf" })).toMatchObject({
      output: { content: "--- page 1 of 1 ---\nFindings" },
    })
    const viewer = await readTool(Effect.succeed(pdfResult), ["text", "pdf"])
    expect(await viewer({ path: "study.pdf" })).toBe(pdfResult)
    // Too large to hand to any model, but its text is fine.
    const large = await readTool(
      Effect.fail(new Tool.Error({ message: "Media exceeds 1 byte ingestion limit: study.pdf" })),
      ["text", "pdf"],
    )
    expect(await large({ path: "study.pdf" })).toMatchObject({ output: { type: "text-page" } })
  })

  test("a refused or missing file stays refused", async () => {
    const read = await readTool(Effect.fail(new Tool.Error({ message: "Permission denied: read" })))
    expect(await read({ path: "plan.docx" })).toBe("Permission denied: read")
  })

  test("says why a damaged file cannot be read, and leaves other binaries alone", async () => {
    const read = await readTool(binary("x"))
    expect(await read({ path: "broken.docx" })).toContain("Cannot read broken.docx as text: the file is damaged")
    expect(await read({ path: "app.exe" })).toBe("Cannot read binary file: x")
  })
})
