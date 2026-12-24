import { expect, test } from "bun:test"
import type { SessionInfo } from "@opencode/client"
import { createAppFixture } from "./fixture/app"
import { directory, json } from "./fixture/tui-client"

// A session without a title yet: the host's fallback has a long ISO timestamp, which the
// sidebar and the tab strip used while the Sessions view said "(untitled)". All now show
// the same short label.
const session = {
  id: "ses_untitled_label",
  projectID: "proj_untitled",
  location: { directory },
  agent: "build",
  model: { providerID: "fixture", id: "model" },
  cost: 0,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  time: { created: Date.UTC(2026, 0, 2, 3, 4, 5), updated: Date.UTC(2026, 0, 2, 3, 4, 6) },
} satisfies SessionInfo

const messages = [{ id: "msg_untitled_user", type: "user", text: "Rename the parser", time: { created: 1 } }]

test("an untitled session is labelled New session in the sidebar and tabs, without a timestamp", async () => {
  await using setup = await createAppFixture({
    width: 160,
    height: 50,
    config: { animations: false, tabs: { mode: "on" } },
    args: { sessionID: session.id },
    fetch: (url) => {
      if (url.pathname === "/api/session") return json({ data: [session], cursor: {} })
      if (url.pathname === `/api/session/${session.id}`) return json({ data: session })
      if (url.pathname === `/api/session/${session.id}/message`) return json({ data: messages, cursor: {} })
      if (url.pathname === `/api/session/${session.id}/inbox`) return json({ data: [] })
      return undefined
    },
  })
  await setup.ready
  await setup.waitForFrame((frame) => frame.includes("Rename the parser") && frame.includes("New session"), {
    maxPasses: 200,
  })
  const frame = setup.captureCharFrame()
  expect(frame).not.toContain("New session - ")
  expect(frame).not.toContain("2026-01-02T")
})
