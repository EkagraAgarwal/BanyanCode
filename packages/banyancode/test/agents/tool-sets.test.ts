import { describe, expect, test } from "bun:test"
import type { Permission } from "@opencode/schema/permission"
import { definitions } from "../../src/agents/definitions.js"

/**
 * Every tool name that can be visible to a BanyanCode agent. `external_directory`
 * is a permission action, not a tool definition, so it is deliberately absent:
 * both recon agents still allow it for reads outside the workspace.
 */
const TOOL_NAMES: readonly string[] = [
  "bash", "read", "grep", "glob", "webfetch", "websearch", "shell", "edit", "write", "patch", "todowrite",
  "question", "goal", "subagent", "delegate_local", "code_find", "repo", "change_check", "safe_rename",
  "codegraph", "codegraph_staleness", "banyan_status", "banyan_test", "banyan_typecheck", "banyan_lint",
  "banyan_compile", "banyan_tool_search", "system_status", "systeminfo", "lsp", "guard_claims", "guard_report",
  "mesh_status", "mesh_control", "mesh_subscribe", "subagent_message", "shared_memory",
].sort()

// Mirrored from packages/core/src/util/wildcard.ts; the plugin cannot import core.
const wildcard = (input: string, pattern: string) => {
  const normalized = input.replaceAll("\\", "/")
  let escaped = pattern
    .replaceAll("\\", "/")
    .replace(/[.+^${}()|[\]\\]/g, "\\$&")
    .replace(/\*/g, ".*")
    .replace(/\?/g, ".")
  if (escaped.endsWith(" .*")) escaped = escaped.slice(0, -3) + "( .*)?"
  return new RegExp("^" + escaped + "$", "s").test(normalized)
}

const effect = (rules: Permission.Ruleset, action: string, resource = "*") =>
  rules.findLast((rule) => wildcard(action, rule.action) && wildcard(resource, rule.resource))?.effect

const agent = (id: string) => {
  const spec = definitions(5).find((candidate) => candidate.id === id)
  expect(spec, `agent ${id} is not defined`).toBeDefined()
  return spec!
}

/** Tools advertised after the agent's permissions filter the registry. */
const resolved = (id: string) =>
  TOOL_NAMES.filter((name) => effect(agent(id).permissions, name) === "allow")

const EXPLORE = ["code_find", "codegraph", "glob", "grep", "read", "repo", "webfetch"]
const SCOUT = ["code_find", "codegraph", "glob", "grep", "read", "repo"]

const UNCHANGED: ReadonlyArray<readonly [string, readonly string[]]> = [
  ["build", ["banyan_compile", "banyan_lint", "banyan_status", "banyan_test", "banyan_tool_search", "banyan_typecheck", "change_check", "code_find", "codegraph", "delegate_local", "goal", "mesh_control", "mesh_status", "mesh_subscribe", "question", "repo", "safe_rename", "shared_memory", "subagent_message", "system_status", "systeminfo"]],
  ["plan", ["banyan_tool_search", "change_check", "code_find", "question", "repo", "system_status", "systeminfo"]],
  ["coder", ["banyan_compile", "banyan_lint", "banyan_status", "banyan_test", "banyan_tool_search", "banyan_typecheck", "change_check", "code_find", "codegraph", "mesh_control", "mesh_status", "mesh_subscribe", "question", "repo", "safe_rename", "shared_memory", "subagent_message", "system_status", "systeminfo", "todowrite"]],
  ["worker-local", ["code_find", "edit", "grep", "read", "shell"]],
  ["reviewer", ["banyan_compile", "banyan_lint", "banyan_status", "banyan_test", "banyan_tool_search", "banyan_typecheck", "change_check", "code_find", "codegraph", "glob", "grep", "read", "repo", "safe_rename", "system_status", "systeminfo", "webfetch"]],
  ["verifier", ["banyan_compile", "banyan_lint", "banyan_status", "banyan_test", "banyan_tool_search", "banyan_typecheck", "change_check", "code_find", "codegraph", "glob", "grep", "read", "repo", "safe_rename", "shell", "system_status", "systeminfo", "webfetch"]],
  ["researcher", ["banyan_compile", "banyan_lint", "banyan_status", "banyan_test", "banyan_tool_search", "banyan_typecheck", "change_check", "code_find", "codegraph", "glob", "grep", "mesh_control", "mesh_status", "mesh_subscribe", "read", "repo", "safe_rename", "shared_memory", "subagent_message", "system_status", "systeminfo", "webfetch", "websearch"]],
  ["orchestrator", ["banyan_compile", "banyan_lint", "banyan_status", "banyan_test", "banyan_tool_search", "banyan_typecheck", "change_check", "code_find", "codegraph", "delegate_local", "goal", "mesh_control", "mesh_status", "mesh_subscribe", "question", "repo", "safe_rename", "shared_memory", "subagent_message", "system_status", "systeminfo", "todowrite"]],
  ["compaction", ["codegraph_staleness", "mesh_status"]],
  ["title", ["codegraph_staleness", "mesh_status"]],
  ["summary", ["codegraph_staleness", "mesh_status"]],
]

describe("recon agent tool sets", () => {
  test("explore sees exactly the read-only graph tools plus webfetch", () => {
    expect(resolved("explore")).toEqual(EXPLORE)
  })

  test("scout sees exactly the read-only graph tools", () => {
    expect(resolved("scout")).toEqual(SCOUT)
  })

  test("dropped mesh, verify, editor and web tools are denied", () => {
    const dropped = [
      "mesh_status", "mesh_control", "mesh_subscribe", "subagent_message", "shared_memory",
      "banyan_test", "banyan_typecheck", "banyan_lint", "banyan_compile",
      "change_check", "safe_rename", "system_status", "systeminfo", "banyan_status",
      "banyan_tool_search", "websearch",
    ]
    for (const id of ["explore", "scout"]) {
      const rules = agent(id).permissions
      for (const name of dropped) expect(effect(rules, name), `${id} still allows ${name}`).toBe("deny")
      // Reads outside the workspace are a permission, not a tool definition.
      expect(effect(rules, "external_directory")).toBe("allow")
    }
    expect(effect(agent("explore").permissions, "webfetch")).toBe("allow")
    expect(effect(agent("scout").permissions, "webfetch")).toBe("deny")
  })

  test.each(UNCHANGED)("%s keeps its resolved tool set", (id, expected) => {
    expect(resolved(id)).toEqual([...expected])
  })

  test("prompts name only retained tools", () => {
    const dropped = ["change_check", "safe_rename", "websearch", "mesh_status", "shared_memory", "banyan_test", "banyan_typecheck", "banyan_lint", "banyan_compile", "banyan_tool_search", "system_status", "systeminfo"]
    for (const id of ["explore", "scout"]) {
      const system = agent(id).system ?? ""
      for (const name of dropped) expect(system, `${id} prompt names ${name}`).not.toContain(name)
      expect(system).toContain("repo op=impact")
    }
  })
})
