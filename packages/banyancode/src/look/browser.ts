export * as LookBrowser from "./browser.js"

import { spawn } from "node:child_process"
import { existsSync } from "node:fs"
import os from "node:os"
import path from "node:path"

/** An installed Chromium-family browser, driven over the DevTools protocol. Nothing is downloaded. */

export const MISSING =
  "look needs an installed Chromium-family browser and found none. Install Microsoft Edge, Google Chrome, Chromium or Brave, or set BANYANCODE_BROWSER to the browser executable."

export const find = (env: NodeJS.ProcessEnv = process.env, platform: NodeJS.Platform = process.platform) => {
  if (env.BANYANCODE_BROWSER) return existsSync(env.BANYANCODE_BROWSER) ? env.BANYANCODE_BROWSER : undefined
  return candidates(env, platform).find((file) => existsSync(file))
}

const candidates = (env: NodeJS.ProcessEnv, platform: NodeJS.Platform) => {
  if (platform === "win32")
    return [env.PROGRAMFILES, env["PROGRAMFILES(X86)"], env.LOCALAPPDATA]
      .filter((root): root is string => Boolean(root))
      .flatMap((root) =>
        [
          "Google/Chrome/Application/chrome.exe",
          "Microsoft/Edge/Application/msedge.exe",
          "Chromium/Application/chrome.exe",
          "BraveSoftware/Brave-Browser/Application/brave.exe",
        ].map((file) => path.join(root, file)),
      )
  if (platform === "darwin")
    return ["/Applications", path.join(os.homedir(), "Applications")].flatMap((root) =>
      ["Google Chrome", "Microsoft Edge", "Chromium", "Brave Browser"].map((name) =>
        path.join(root, `${name}.app/Contents/MacOS/${name}`),
      ),
    )
  return (env.PATH ?? "")
    .split(path.delimiter)
    .filter(Boolean)
    .flatMap((directory) =>
      [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
        "brave-browser",
      ].map((name) => path.join(directory, name)),
    )
}

/** Starts a headless browser on a throwaway profile. The sandbox is always left on. */
export const launch = (executable: string, profile: string, proxyPort: number) => {
  const child = spawn(
    executable,
    [
      "--headless=new",
      "--remote-debugging-port=0",
      "--remote-debugging-address=127.0.0.1",
      `--user-data-dir=${profile}`,
      `--proxy-server=http://127.0.0.1:${proxyPort}`,
      "--proxy-bypass-list=<-loopback>",
      "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
      "--disable-quic",
      "--dns-prefetch-disable",
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-background-networking",
      "--disable-component-update",
      "--disable-default-apps",
      "--disable-extensions",
      "--disable-sync",
      "--disable-breakpad",
      "--disable-features=Translate,MediaRouter,OptimizationHints",
      "--metrics-recording-only",
      "--mute-audio",
      "--hide-scrollbars",
      // Without it the first screenshot waits seconds for the GPU compositor; WebGL still works.
      "--disable-gpu-compositing",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"], detached: process.platform !== "win32", windowsHide: true },
  )
  const exited = new Promise<void>((done) => {
    child.once("exit", () => done())
    child.once("error", () => done())
  })
  const endpoint = new Promise<string>((done, fail) => {
    let output = ""
    child.stderr?.setEncoding("utf8")
    child.stderr?.on("data", (chunk: string) => {
      output = (output + chunk).slice(-4_000)
      const url = output.match(/DevTools listening on (ws:\/\/\S+)\s/)?.[1]
      if (url) done(url)
    })
    child.once("error", (error) => fail(new Error(`could not start ${executable}: ${error.message}`)))
    child.once("exit", (code) =>
      fail(new Error(`${executable} exited (${code}) before it was ready: ${output.trim().slice(-800)}`)),
    )
  })
  // Observed by whoever awaits it; a kill before that must not be an unhandled rejection.
  endpoint.catch(() => {})

  /** Kills the whole process tree this call started. */
  const kill = async () => {
    const pid = child.pid
    if (pid === undefined) return
    if (process.platform === "win32") {
      if (child.exitCode !== null || child.signalCode !== null) return
      await new Promise<void>((done) => {
        const killer = spawn("taskkill", ["/pid", String(pid), "/t", "/f"], { stdio: "ignore", windowsHide: true })
        killer.once("close", () => done())
        killer.once("error", () => done())
      })
    }
    // Fails only when the group is already gone.
    if (process.platform !== "win32") await Promise.resolve().then(() => process.kill(-pid, "SIGKILL")).catch(() => {})
    await exited
  }

  return { pid: child.pid, endpoint, exited, kill }
}

export type Listener = (params: never, sessionId: string | undefined) => void

interface Message {
  readonly id?: number
  readonly method?: string
  readonly params?: unknown
  readonly result?: unknown
  readonly error?: { readonly message: string }
  readonly sessionId?: string
}

/** A DevTools protocol connection with flattened sessions. */
export const connect = async (endpoint: string) => {
  const socket = new WebSocket(endpoint)
  const pending = new Map<number, { done: (value: never) => void; fail: (error: Error) => void }>()
  const listeners = new Map<string, Set<Listener>>()
  let next = 0
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(String(event.data)) as Message
    if (message.id === undefined) {
      listeners.get(message.method ?? "")?.forEach((listener) => listener(message.params as never, message.sessionId))
      return
    }
    const waiting = pending.get(message.id)
    pending.delete(message.id)
    if (message.error) return waiting?.fail(new Error(message.error.message))
    waiting?.done(message.result as never)
  })
  socket.addEventListener("close", () => {
    pending.forEach((waiting) => waiting.fail(new Error("the browser connection closed")))
    pending.clear()
  })
  await new Promise<void>((done, fail) => {
    socket.addEventListener("open", () => done(), { once: true })
    socket.addEventListener("error", () => fail(new Error("could not connect to the browser")), { once: true })
  })

  return {
    send: <T = unknown>(method: string, params: object = {}, sessionId?: string) =>
      new Promise<T>((done, fail) => {
        if (socket.readyState !== WebSocket.OPEN) return fail(new Error("the browser connection closed"))
        const id = ++next
        pending.set(id, { done, fail })
        socket.send(JSON.stringify({ id, method, params, sessionId }))
      }),
    on: (method: string, listener: Listener) => {
      const set = listeners.get(method) ?? new Set<Listener>()
      listeners.set(method, set.add(listener))
      return () => void set.delete(listener)
    },
    close: () => socket.close(),
  }
}

export type Connection = Awaited<ReturnType<typeof connect>>
