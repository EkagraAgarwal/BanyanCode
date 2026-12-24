/**
 * Grouping and one-line summaries for `banyancode tools`.
 *
 * The tool list itself comes from the server (`banyancode.tools` RPC, the
 * host's registry after every plugin's transforms), so a tool that is added,
 * renamed or removed shows up as it is. This file only decides where a tool is
 * listed: a tool it does not know lands in "Other" instead of disappearing.
 */

export type Category =
  | "Primitive"
  | "Repository"
  | "Codegraph"
  | "Search"
  | "Verify"
  | "Mesh"
  | "System"
  | "Browser"
  | "MCP"
  | "Other"

export const ORDER: ReadonlyArray<Category> = [
  "Primitive",
  "Repository",
  "Codegraph",
  "Search",
  "Verify",
  "Mesh",
  "System",
  "Browser",
  "MCP",
  "Other",
]

/** Shown after the category heading when its tools are not always usable. */
export const NOTES: Partial<Record<Category, string>> = {
  Browser: "only when the desktop app attaches its browser",
  MCP: "from configured MCP servers",
}

/** Tools most users cannot call, counted instead of listed unless `--category` asks for them. */
export const FOLDED: ReadonlySet<Category> = new Set(["Browser"])

const CATEGORIES: Record<string, Category> = {
  read: "Primitive",
  write: "Primitive",
  edit: "Primitive",
  patch: "Primitive",
  glob: "Primitive",
  grep: "Primitive",
  shell: "Primitive",
  webfetch: "Primitive",
  websearch: "Primitive",
  subagent: "Primitive",
  skill: "Primitive",
  question: "Primitive",
  experimental_image_generate: "Primitive",
  repo: "Repository",
  change_check: "Repository",
  safe_rename: "Repository",
  codegraph: "Codegraph",
  code_find: "Search",
  banyan_test: "Verify",
  banyan_typecheck: "Verify",
  banyan_lint: "Verify",
  banyan_compile: "Verify",
  debug: "Verify",
  look: "Verify",
  guard_claims: "Verify",
  guard_report: "Verify",
  subagent_message: "Mesh",
  mesh_control: "Mesh",
  mesh_subscribe: "Mesh",
  mesh_status: "Mesh",
  shared_memory: "Mesh",
  delegate_local: "Mesh",
  banyan_status: "System",
  system_status: "System",
  systeminfo: "System",
  banyan_tool_search: "System",
  goal: "System",
}

export function classify(tool: {
  readonly id: string
  readonly namespace?: string
  readonly source?: "mcp"
}): Category {
  if (tool.source === "mcp") return "MCP"
  const known = CATEGORIES[tool.id]
  if (known) return known
  // Host tools under a namespace: `opencode_*` (sessions, worktrees, models, MCP resources) and the desktop browser.
  const root = tool.namespace?.split(".")[0]
  if (root === "opencode") return "Primitive"
  if (root === "browser") return "Browser"
  return "Other"
}

/**
 * First sentence of a tool description, for one line of output. Markdown
 * headings are skipped. A first sentence too short to tell tools apart
 * ("Verify the project.") takes the next one with it.
 */
export function summary(description: string) {
  const text = description
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("#"))
    .join("\n")
    .trim()
    .split(/\n\s*\n/)[0]!
    .replace(/\s+/g, " ")
  const sentences = text.match(/.*?[.!?](?=\s|$)/g) ?? [text]
  return (sentences[0]!.length < 20 && sentences.length > 1 ? sentences[0]! + sentences[1]! : sentences[0]!).trim()
}
