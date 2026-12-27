import { expect, test } from "bun:test"
import { createSessionPort } from "../src/session-client"

test("a session counts as deleted only when the server says so", async () => {
  const server = Bun.serve({
    port: 0,
    fetch: () =>
      Response.json({ _tag: "SessionNotFoundError", sessionID: "ses_1", message: "Session not found" }, { status: 404 }),
  })
  const port = createSessionPort({ baseUrl: server.url.origin })
  expect(await port.getSession({ sessionID: "ses_1" })).toBeUndefined()

  // The background service restarts, for example after an update.
  await server.stop(true)
  await expect(port.getSession({ sessionID: "ses_1" })).rejects.toThrow()
})
