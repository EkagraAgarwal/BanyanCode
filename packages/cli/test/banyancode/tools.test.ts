import { describe, expect, test } from "bun:test"
import { classify, summary } from "../../src/commands/handlers/banyancode/tools-catalog"
import { cli, fakeServer, plain, rpcOutput, tmpRoot } from "./fixture"

const registry = {
  tools: [
    { id: "read", description: "Read the contents of a file or directory. Supports text files." },
    { id: "repo", description: "Repository intelligence over the indexed graph. Use when: you need structure." },
    {
      id: "mesh_status",
      description: 'Use when:\n  you need a snapshot of the subagent mesh.\nExamples\n  - "What\'s the state?"',
    },
    { id: "opencode_models", namespace: "opencode", description: "Search the models available to use." },
    { id: "browser_click", namespace: "browser", description: "Click a ref from this tab's latest snapshot." },
    { id: "browser_tabs_open", namespace: "browser.tabs", description: "Open a browser tab." },
    { id: "docs_search", namespace: "docs", source: "mcp", description: "Search the docs." },
    { id: "brand_new_tool", description: "# brand_new_tool\n\nDo something new. More detail." },
  ],
}

describe("tools catalog", () => {
  test("groups by source, namespace and known names, with Other for unknown tools", () => {
    expect(classify({ id: "read" })).toBe("Primitive")
    expect(classify({ id: "repo" })).toBe("Repository")
    expect(classify({ id: "opencode_worktree_list", namespace: "opencode" })).toBe("Primitive")
    expect(classify({ id: "browser_tabs_open", namespace: "browser.tabs" })).toBe("Browser")
    expect(classify({ id: "repo", namespace: "github", source: "mcp" })).toBe("MCP")
    expect(classify({ id: "brand_new_tool" })).toBe("Other")
  })

  test("summarises a description as its first sentence", () => {
    expect(summary(registry.tools[0]!.description)).toBe("Read the contents of a file or directory.")
    expect(summary(registry.tools[2]!.description)).toBe("Use when: you need a snapshot of the subagent mesh.")
    expect(summary("Verify the project. Use when:\n  tests must pass.\nExamples")).toBe(
      "Verify the project. Use when: tests must pass.",
    )
    expect(summary("# brand_new_tool\n\nDo something new in the project. More detail.")).toBe(
      "Do something new in the project.",
    )
  })

  test("prints the server's tools with usage counts and filters by category", async () => {
    const root = await tmpRoot("banyancode-cli-tools-")
    const server = fakeServer((_request, url) => {
      if (url.pathname === "/api/rpc/banyancode/tools") return rpcOutput(registry)
      if (url.pathname === "/api/rpc/banyancode.usage/toolUsage")
        return rpcOutput({ tools: [{ toolId: "repo", useCount: 7, lastUsedAt: 1 }] })
      return undefined
    })
    try {
      const all = await cli(root, ["tools", "--server", server.url])
      expect(all.exitCode).toBe(0)
      const output = plain(all.stderr)
      expect(output).toContain("tools: 8")
      expect(output).toContain("repo (7 uses)")
      expect(output).toContain("Repository intelligence over the indexed graph.")
      expect(output).toContain("Browser (only when the desktop app attaches its browser)")
      expect(output).toContain("2 tools; `--category Browser` lists them")
      expect(output).not.toContain("browser_click")
      expect(output).toContain("docs_search")
      expect(output).toMatch(/Other\n\s+✓ brand_new_tool/)

      const mesh = await cli(root, ["tools", "--category", "Mesh", "--server", server.url])
      expect(plain(mesh.stderr)).toContain("mesh_status")
      expect(mesh.stderr).not.toContain("Repository")

      const browser = await cli(root, ["tools", "--category", "Browser", "--server", server.url])
      expect(plain(browser.stderr)).toContain("browser_click")
    } finally {
      server.stop()
    }
  }, 180_000)

  test("lists the tools even when the usage namespace is missing", async () => {
    const root = await tmpRoot("banyancode-cli-tools-nousage-")
    const server = fakeServer((_request, url) =>
      url.pathname === "/api/rpc/banyancode/tools" ? rpcOutput(registry) : new Response("not found", { status: 404 }),
    )
    try {
      const result = await cli(root, ["tools", "--server", server.url])
      expect(result.exitCode).toBe(0)
      expect(plain(result.stderr)).toContain("✓ read")
    } finally {
      server.stop()
    }
  }, 180_000)
})
