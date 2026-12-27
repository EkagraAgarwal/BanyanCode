import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Effect, Schema } from "effect"
import path from "node:path"
import { extract, kindOf, type Kind } from "./extract.js"

const MAX_FILE_BYTES = 100 * 1024 * 1024
const CACHED_DOCUMENTS = 8
// The limits of the `read` tool, so an agent pages through a document like through any long file.
const MAX_LINES = 2_000
const MAX_PAGE_BYTES = 50 * 1024
const MAX_LINE_LENGTH = 2_000

const isPdfFile = Schema.is(Schema.Struct({ type: Schema.Literal("file"), mime: Schema.Literal("application/pdf") }))

const Page = Schema.Struct({
  type: Schema.Literal("text-page"),
  content: Schema.String,
  mime: Schema.String,
  offset: Schema.Number,
  truncated: Schema.Boolean,
  next: Schema.optionalKey(Schema.Number),
})

type Input = { readonly path: string; readonly offset?: number; readonly limit?: number }

/**
 * Lets the `read` tool return PDF, Word, PowerPoint and Excel files as text. The original tool always
 * runs first, so its permission checks apply. A model that accepts PDFs still gets the PDF itself.
 */
export const register = Effect.fn("BanyanDocuments.register")(function* (ctx: Context) {
  // By path, size and time of change, oldest first: later pages should not parse the file again.
  const documents = new Map<string, string>()

  const load = async (file: string, kind: Kind) => {
    const stat = await Bun.file(file).stat()
    if (stat.size > MAX_FILE_BYTES) throw new Error("it is larger than 100 MB")
    const key = [file, stat.size, stat.mtimeMs].join("\0")
    const text = documents.get(key) ?? (await extract(kind, await Bun.file(file).bytes()))
    documents.delete(key)
    documents.set(key, text)
    for (const oldest of [...documents.keys()].slice(0, -CACHED_DOCUMENTS)) documents.delete(oldest)
    return text
  }

  const read = Effect.fn("BanyanDocuments.read")(function* (input: Input, kind: Kind) {
    const text = yield* Effect.tryPromise({
      try: () => load(path.resolve(ctx.location.directory, input.path), kind),
      catch: (cause) =>
        new Tool.Error({
          message: `Cannot read ${input.path} as text: ${cause instanceof Error ? cause.message : String(cause)}`,
        }),
    })
    const lines = text.split("\n")
    if ((input.offset ?? 1) > lines.length)
      return yield* new Tool.Error({ message: `Offset ${input.offset} is past the end: ${input.path} has ${lines.length} lines as text` })
    return page(input, lines)
  })

  const acceptsPdf = Effect.fn("BanyanDocuments.acceptsPdf")(function* (sessionID: Tool.Context["sessionID"]) {
    const session = yield* ctx.session.get({ sessionID })
    const models = yield* ctx.model.list()
    const model = session.model
      ? models.data.find((item) => item.providerID === session.model?.providerID && item.id === session.model.id)
      : (yield* ctx.model.default()).data
    return model?.capabilities.input.includes("pdf") ?? false
  })

  yield* ctx.tool
    .transform((editor) =>
      editor.update("read", (tool) => {
        const original = tool.execute
        tool.description +=
          " Word, PowerPoint and Excel files (docx, pptx, xlsx) are returned as text, and so are PDFs when the model cannot view them."
        // The tool's own text page is a class of core, and only its instances pass that schema.
        if (Schema.isSchema(tool.output)) tool.output = Schema.Union([tool.output, Page])
        tool.execute = (input: Input, context) => {
          const kind = kindOf(input.path)
          if (kind === undefined) return original(input, context)
          return original(input, context).pipe(
            Effect.matchEffect({
              onSuccess: (result) => {
                if (!isPdfFile(result.output)) return Effect.succeed(result)
                return acceptsPdf(context.sessionID).pipe(
                  Effect.orElseSucceed(() => false),
                  Effect.flatMap((accepted) => (accepted ? Effect.succeed(result) : read(input, kind))),
                )
              },
              // Both errors come after the permission check, once the file has been opened.
              onFailure: (error) =>
                /^(Cannot read binary file|Media exceeds)/.test(error.message) ? read(input, kind) : Effect.fail(error),
            }),
          )
        }
      }),
    )
    .pipe(Effect.orDie)
})

function page(input: Input, lines: string[]) {
  const offset = input.offset || 1
  const limit = Math.min(input.limit || MAX_LINES, MAX_LINES)
  const shown: string[] = []
  let bytes = 0
  for (const line of lines.slice(offset - 1, offset - 1 + limit)) {
    const short =
      line.length > MAX_LINE_LENGTH
        ? `${line.slice(0, MAX_LINE_LENGTH)}... (line truncated to ${MAX_LINE_LENGTH} chars)`
        : line
    bytes += Buffer.byteLength(short) + 1
    if (bytes > MAX_PAGE_BYTES) break
    shown.push(short)
  }
  const next = offset + shown.length
  const truncated = next <= lines.length
  return {
    output: {
      type: "text-page" as const,
      content: shown.join("\n"),
      mime: "text/plain",
      offset,
      truncated,
      ...(truncated ? { next } : {}),
    },
    content: [
      `Read file ${input.path} as text, lines ${offset}-${next - 1} of ${lines.length}`,
      ...shown.map((line, index) => `${offset + index}: ${line}`),
      ...(truncated ? [`[Output truncated. Continue reading with offset: ${next}]`] : []),
    ].join("\n"),
    metadata: { truncated },
  }
}
