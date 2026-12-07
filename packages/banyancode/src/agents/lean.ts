import type { SessionContext } from "@opencode/plugin/effect/session"
import type { JsonSchema } from "effect"

/**
 * Lean agent profile for slow local models (llama.cpp on CPU reads prompts at
 * about 20 tok/s). A lean agent gets one short policy instead of the
 * orchestration and repository-intelligence blocks, and the five tools it uses
 * keep one-line descriptions and only the properties it needs.
 */

export type AgentProfile = "default" | "lean"

/** Replaces the orchestration block and the codegraph policy + tool guide. */
export const LEAN_POLICY = [
  "## Lean worker",
  "",
  "Act only on the packet in your prompt. Its paths, line ranges and excerpts are the whole task.",
  "",
  "- Prefer the given excerpts; do not re-read what the packet quotes.",
  "- Use ranged reads (offset/limit); never read a whole file.",
  "- Do not search unless the packet says to.",
  "- Make the smallest edit; keep the diff tight.",
  "- Run the packet's check command if it names one.",
  "",
  "Finish with: status, files changed, a one-paragraph summary, and the last lines of the check output.",
].join("\n")

/** One-line descriptions for the tools a lean worker is allowed to call. */
export const LEAN_TOOL_DESCRIPTIONS: Readonly<Record<string, string>> = {
  read: "Read one file by line range with offset and limit. Never read a whole file.",
  edit: "Replace oldString with newString in path. Make the smallest exact edit.",
  shell: "Run one shell command and return the output tail.",
  grep: "Search file contents for pattern when the packet asks; path and include narrow the scope.",
  code_find: "Locate a symbol or file by name; pass intent, query and limit only.",
}

/**
 * Optional input properties a lean worker may still send, per tool. Required
 * properties always survive, so this list never changes what a call needs.
 * `edit` keeps only its required fields.
 */
const KEEP_PROPERTIES: Readonly<Record<string, ReadonlySet<string>>> = {
  read: new Set(["path", "offset", "limit"]),
  edit: new Set(),
  shell: new Set(["command", "timeout"]),
  grep: new Set(["pattern", "path", "include"]),
  code_find: new Set(["intent", "query", "limit"]),
}

const requiredNames = (schema: JsonSchema.JsonSchema): ReadonlySet<string> => {
  const required = schema.required
  if (!Array.isArray(required)) return new Set()
  return new Set(required.filter((key): key is string => typeof key === "string"))
}

const slimInput = (schema: JsonSchema.JsonSchema, keep: ReadonlySet<string>): JsonSchema.JsonSchema => {
  const properties = schema.properties
  if (typeof properties !== "object" || properties === null || Array.isArray(properties)) return schema
  const required = requiredNames(schema)
  return {
    ...schema,
    properties: Object.fromEntries(
      Object.entries(properties).filter(([key]) => keep.has(key) || required.has(key)),
    ),
  }
}

/**
 * Replace the five lean descriptions, drop the optional properties they do not
 * need, and drop every other tool. Permission rules alone let some through
 * (`write` rides on the `edit` permission; `skill` and plugin tools such as
 * `opencode_worktree_remove` use their own keys), and each one costs a slow
 * local model prompt tokens on every request.
 */
export const slimTools = (tools: SessionContext["tools"]): SessionContext["tools"] => {
  for (const name of Object.keys(tools)) {
    if (!(name in LEAN_TOOL_DESCRIPTIONS)) delete tools[name]
  }
  for (const [name, description] of Object.entries(LEAN_TOOL_DESCRIPTIONS)) {
    const tool = tools[name]
    if (tool === undefined) continue
    tool.description = description
    const keep = KEEP_PROPERTIES[name]
    if (keep !== undefined) tool.input = slimInput(tool.input, keep)
  }
  return tools
}

/**
 * The whole lean context change. Both BanyanCode `context` hooks call this, so
 * the policy is pushed once per request no matter which hook runs first.
 */
export const applyLeanContext = (event: SessionContext): void => {
  if (!event.system.some((part) => part.text === LEAN_POLICY)) {
    // The part is static, so it carries no `metadata.system.volatility` marker (core reads only that
    // key); `source` stays for tracing.
    event.system.push({
      type: "text",
      text: LEAN_POLICY,
      metadata: { banyancode: { source: "lean" } },
    })
  }
  slimTools(event.tools)
}
