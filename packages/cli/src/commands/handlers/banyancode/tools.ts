import { Effect, Option } from "effect"
import { EOL } from "node:os"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { connect, here, onError } from "./client"
import { BanyanRpc, UsageRpc } from "./rpc"
import { dim, println, Style } from "./ui"
import { classify, FOLDED, NOTES, ORDER, summary, type Category } from "./tools-catalog"

const handler = Effect.fn("cli.tools")(function* (input: Runtime.Input<typeof Commands.commands.tools>) {
  if (process.env.BANYANCODE_ENABLE === "0") {
    process.stderr.write("Tool catalog unavailable: BanyanCode tools are disabled (BANYANCODE_ENABLE=0)." + EOL)
    process.exitCode = 1
    return
  }

  const filter = Option.getOrUndefined(input.category)
  if (filter !== undefined && !ORDER.includes(filter as Category)) {
    process.stderr.write(`Unknown category "${filter}". Expected one of: ${ORDER.join(", ")}${EOL}`)
    process.exitCode = 1
    return
  }

  const { client } = yield* connect()
  const registry = yield* Effect.tryPromise({
    try: () => client.rpc(BanyanRpc).tools({}, here()),
    catch: (cause) => cause,
  })
  // Usage is a bonus marker, never a reason to fail: a plugin without the
  // usage namespace still lists the tools.
  const usage = yield* Effect.tryPromise({
    try: () => client.rpc(UsageRpc).toolUsage({}, here()),
    catch: () => undefined,
  }).pipe(Effect.catch(() => Effect.succeed(undefined)))
  const used = new Map((usage?.tools ?? []).map((tool) => [tool.toolId, tool.useCount]))

  const grouped = Map.groupBy(
    registry.tools.toSorted((a, b) => a.id.localeCompare(b.id)),
    classify,
  )
  const width = process.stderr.columns ?? 120

  println(Style.TEXT_HIGHLIGHT + "Tool Catalog" + Style.TEXT_NORMAL)
  println(dim(`  tools: ${registry.tools.length}`))
  println("")

  const categories: ReadonlyArray<Category> = filter ? [filter as Category] : ORDER
  for (const category of categories) {
    const entries = (grouped.get(category) ?? []).map((tool) => ({
      label: used.has(tool.id) ? `${tool.id} (${used.get(tool.id)} uses)` : tool.id,
      summary: summary(tool.description),
    }))
    if (entries.length === 0) continue
    const note = NOTES[category]
    println(Style.TEXT_INFO_BOLD + category + Style.TEXT_NORMAL + (note ? dim(` (${note})`) : ""))
    if (!filter && FOLDED.has(category)) {
      println(dim(`  ${entries.length} tools; \`--category ${category}\` lists them`))
      println("")
      continue
    }
    const column = Math.max(...entries.map((entry) => entry.label.length)) + 2
    // "  ✓ " + label column; a description narrower than this is noise, so drop it.
    const room = width - 4 - column
    for (const entry of entries) {
      const text = room < 16 ? "" : truncate(entry.summary, room)
      println(
        `  ${Style.TEXT_SUCCESS}✓${Style.TEXT_NORMAL} ${entry.label}${text && " ".repeat(column - entry.label.length) + dim(text)}`,
      )
    }
    println("")
  }
})

function truncate(text: string, max: number) {
  if (text.length <= max) return text
  return text.slice(0, max - 1).trimEnd() + "…"
}

export default Runtime.handler(Commands.commands.tools, (input) =>
  handler(input).pipe(Effect.catch(onError({ id: "banyancode", method: "tools" }))),
)
