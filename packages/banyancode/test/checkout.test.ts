import { describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Checkout } from "../src/checkout.js"

const location = (directory: string, canonical: string) =>
  ({ directory, project: { id: "p", directory, canonical } }) as unknown as Context["location"]

describe("checkout", () => {
  test("a linked worktree works in its own tree", () => {
    expect(Checkout.root(location("/work/tree", "/repo"))).toBe("/work/tree")
    expect(Checkout.linked(location("/repo", "/repo"))).toBeUndefined()
    expect(Checkout.linked(location("/work/tree", "/repo"))?.checkout).toEndWith("/work/tree")
  })

  test("paths move between checkouts in every string, whatever the separator", () => {
    const moved = Checkout.movePaths(
      { files: ["/repo/src/a.ts", "/repository/b.ts", "src/c.ts"], text: "see /repo/src/a.ts:12, \\repo\\d.ts and /repo" },
      "/repo",
      "/work/tree",
    )
    expect(moved).toEqual({
      files: ["/work/tree/src/a.ts", "/repository/b.ts", "src/c.ts"],
      text: "see /work/tree/src/a.ts:12, /work/tree\\d.ts and /work/tree",
    })
  })

  test("a worktree inside the main checkout is not moved twice", () => {
    expect(Checkout.movePaths("/repo/.trees/x/a.ts /repo/a.ts", "/repo", "/repo/.trees/x")).toBe(
      "/repo/.trees/x/a.ts /repo/.trees/x/a.ts",
    )
  })
})
