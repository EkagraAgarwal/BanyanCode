import { afterAll, describe, expect, test } from "bun:test"
import { format, send } from "../../src/notify/push.js"

const message = { title: "Finished: Fix <login>", body: "shop\nafter 5 min" }
const text = "Finished: Fix <login>\nshop\nafter 5 min"

const received: { url: string; authorization: string | null; body: unknown }[] = []
const server = Bun.serve({
  port: 0,
  fetch: async (request) => {
    received.push({
      url: new URL(request.url).pathname,
      authorization: request.headers.get("authorization"),
      body: await request.json(),
    })
    return new Response(null, { status: request.url.endsWith("/refuse") ? 403 : 200 })
  },
})
afterAll(() => server.stop(true))

const formatted = (url: string) => {
  const { target, body } = format(new URL(url), message)
  return { target: target.href, body }
}

describe("message formats", () => {
  test("ntfy gets the topic in the body and keeps its access token", () => {
    const body = { topic: "my-topic", title: message.title, message: message.body }
    expect(formatted("https://ntfy.sh/my-topic")).toEqual({ target: "https://ntfy.sh/", body })
    expect(formatted("https://ntfy.example.org/my-topic?auth=abc")).toEqual({
      target: "https://ntfy.example.org/?auth=abc",
      body,
    })
  })

  test("Telegram, Discord and Slack get their own fields", () => {
    expect(formatted("https://api.telegram.org/bot1:x/sendMessage?chat_id=42")).toEqual({
      target: "https://api.telegram.org/bot1:x/sendMessage",
      body: { chat_id: "42", text },
    })
    expect(formatted("https://discord.com/api/webhooks/1/x").body).toEqual({
      content: text,
      allowed_mentions: { parse: [] },
    })
    expect(formatted("https://hooks.slack.com/services/x").body).toEqual({
      text: "Finished: Fix &lt;login&gt;\nshop\nafter 5 min",
    })
  })

  test("any other address gets plain JSON, with a login sent as a header", async () => {
    expect(await send(`http://me:p%40ss@localhost:${server.port}/hook`, message)).toBeUndefined()
    expect(received.at(-1)).toEqual({
      url: "/hook",
      authorization: `Basic ${Buffer.from("me:p@ss").toString("base64")}`,
      body: { ...message, text },
    })
  })
})

test("a failure names the host and nothing else from the address", async () => {
  expect(await send(`http://user:secret@localhost:${server.port}/token/refuse`, message)).toBe(
    "localhost answered with status 403",
  )
  expect(await send("http://user:secret@localhost:1/token", message)).toBe("localhost could not be reached")
})
