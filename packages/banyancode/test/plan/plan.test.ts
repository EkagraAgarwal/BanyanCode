import { describe, expect, test } from "bun:test"
import { page } from "../../src/plan/page.js"
import { approve, clean, edit, MAX_CHARS, nudge, progress, text, write, type Result } from "../../src/plan/plan.js"
import type { Plan, State, Todo } from "../../src/plan/rpc.js"

const made = (result: Result): Plan => {
  if ("error" in result) throw new Error(result.error)
  return result.plan
}

const first = made(
  write(
    null,
    {
      title: "Add passkeys",
      summary: "<p>Sign in without a password.</p>",
      sections: [
        { id: "why", title: "Why", html: "<p>Fewer resets.</p>" },
        { id: "Server routes", title: "Server routes", html: "<p>Four routes.</p>", step: true },
        { id: "client", title: "Client", html: "<p>One button.</p>", step: true },
      ],
    },
    1,
  ),
)

describe("plan", () => {
  test("an edit replaces only the sections it names and marks them as changed since approval", () => {
    const approved = approve(first, first.version)
    const next = made(
      edit(
        approved,
        {
          note: "The expiry job reads the cookie too",
          sections: [
            { id: "server-routes", html: "<p>Five routes.</p>" },
            { id: "job", title: "Expiry job", html: "<p>Fix it.</p>", step: true },
          ],
          after: "server-routes",
        },
        2,
      ),
    )
    expect(next.sections.map((section) => section.id)).toEqual(["why", "server-routes", "job", "client"])
    expect(next.sections.find((section) => section.id === "server-routes")).toEqual({
      id: "server-routes",
      title: "Server routes",
      html: "<p>Five routes.</p>",
      step: true,
      version: 2,
    })
    expect(next.sections.filter((section) => section.version > (next.approved ?? 0)).map((section) => section.id)).toEqual([
      "server-routes",
      "job",
    ])
  })

  test("writing the plan again keeps the version of sections that did not change", () => {
    const again = made(
      write(
        first,
        {
          title: "Add passkeys",
          summary: "",
          sections: first.sections.map((section) =>
            section.id === "client" ? { ...section, html: "<p>Two buttons.</p>" } : section,
          ),
        },
        3,
      ),
    )
    expect(again.sections.map((section) => section.version)).toEqual([1, 1, 2])
  })

  test("says which sections exist when an edit names one that does not", () => {
    expect(edit(first, { note: "", remove: ["nope"] }, 2)).toEqual({
      error: "The plan has no section nope. Its sections are why, server-routes, client.",
    })
    expect(edit(null, { note: "" }, 2)).toHaveProperty("error")
  })

  test("refuses two sections with one id and a plan too long to read", () => {
    const section = { id: "a", title: "A", html: "x" }
    expect(write(null, { title: "T", summary: "", sections: [section, section] }, 1)).toHaveProperty("error")
    expect(
      write(null, { title: "T", summary: "", sections: [{ ...section, html: "x".repeat(MAX_CHARS + 1) }] }, 1),
    ).toHaveProperty("error")
  })

  test("drops scripts, styles and anything that loads or navigates", () => {
    expect(clean('<p>a</p><script>alert(1)</script><style>p{}</style><iframe src="x"></iframe><meta http-equiv="refresh">')).toBe(
      "<p>a</p>",
    )
    expect(clean("<script>unclosed")).toBe("unclosed")
  })

  test("a step's progress comes from its to-do items", () => {
    const todos: Todo[] = [
      { content: "a", status: "completed", section: "x" },
      { content: "b", status: "cancelled", section: "x" },
      { content: "c", status: "completed", section: "y" },
      { content: "d", status: "pending", section: "y" },
      { content: "e", status: "pending", section: "z" },
    ]
    expect(["x", "y", "z", "none"].map((id) => progress(id, todos))).toEqual([
      "completed",
      "in_progress",
      "pending",
      undefined,
    ])
  })

  test("asks for a plan update only when something was finished", () => {
    const state: State = { plan: first, todos: [{ content: "a", status: "in_progress", section: "client" }] }
    expect(nudge(state, [{ content: "a", status: "in_progress", section: "client" }])).toBeUndefined()
    expect(nudge(state, [{ content: "a", status: "completed" }, { content: "b", status: "pending" }])).toContain("plan_edit")
    expect(nudge(state, [{ content: "a", status: "completed" }])).toContain("Everything on the list is done")
    expect(nudge(state, [{ content: "a", status: "pending", section: "gone" }])).toContain("no section gone")
    expect(nudge({ plan: null, todos: [] }, [{ content: "a", status: "completed" }])).toBeUndefined()
  })

  test("the page numbers steps, shows progress, escapes text and forbids scripts", () => {
    const state: State = {
      plan: { ...first, title: "Use <b> & co" },
      todos: [{ content: "Write <routes>", status: "completed", section: "server-routes" }],
    }
    const html = page(state) ?? ""
    expect(html).toContain("<title>Use &lt;b&gt; &amp; co</title>")
    expect(html).toContain("<h2>1. Server routes</h2>")
    expect(html).toContain("<h2>Why</h2>")
    expect(html).toContain("Write &lt;routes&gt;")
    expect(html).toContain("default-src 'none'")
    expect(html).toContain('<i class="mark completed"></i><span>Server routes</span>')
    expect(page({ plan: null, todos: [] })).toBeUndefined()
    expect(text(state)).toContain('<section id="server-routes" step status="completed">')
  })
})
