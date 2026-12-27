import type { Notify } from "../config/schema.js"

export type Message = { readonly title: string; readonly body: string }

const TIMEOUT_MS = 10_000
const DISCORD_MAX_CHARS = 1_900

export const address = (setting: Notify) => new URL(typeof setting === "string" ? setting : setting.url)

/**
 * Sends one message and returns why it failed, if it did. The address usually contains a secret, so
 * only its host is ever named.
 */
export async function send(setting: Notify, message: Message): Promise<string | undefined> {
  const url = address(setting)
  const { target, body } = format(url, message)
  const headers = new Headers({ "content-type": "application/json" })
  // `fetch` refuses addresses with a login in them.
  if (target.username || target.password) {
    const login = `${decodeURIComponent(target.username)}:${decodeURIComponent(target.password)}`
    headers.set("authorization", `Basic ${Buffer.from(login).toString("base64")}`)
    target.username = ""
    target.password = ""
  }
  return fetch(target, {
    method: "POST",
    headers,
    body: JSON.stringify(body),
    redirect: "error",
    signal: AbortSignal.timeout(TIMEOUT_MS),
  }).then(
    (response) => (response.ok ? undefined : `${url.hostname} answered with status ${response.status}`),
    () => `${url.hostname} could not be reached`,
  )
}

export function format(url: URL, message: Message) {
  const target = new URL(url)
  const text = `${message.title}\n${message.body}`
  if (url.hostname === "ntfy.sh" || url.hostname.startsWith("ntfy.")) {
    // ntfy takes JSON at its root, with the topic in the body.
    target.pathname = "/"
    return { target, body: { topic: url.pathname.split("/").filter(Boolean).at(-1), title: message.title, message: message.body } }
  }
  if (url.hostname === "api.telegram.org") {
    target.search = ""
    return { target, body: { chat_id: url.searchParams.get("chat_id"), text } }
  }
  if (url.hostname === "discord.com" || url.hostname === "discordapp.com")
    return { target, body: { content: text.slice(0, DISCORD_MAX_CHARS), allowed_mentions: { parse: [] } } }
  if (url.hostname === "hooks.slack.com")
    return { target, body: { text: text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;") } }
  return { target, body: { ...message, text } }
}
