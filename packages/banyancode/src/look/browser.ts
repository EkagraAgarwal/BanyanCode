export * as LookBrowser from "./browser.js"

import { spawn } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { mkdir } from "node:fs/promises"
import os from "node:os"
import path from "node:path"

/** An installed Chromium-family browser, driven over the DevTools protocol. Nothing is downloaded. */

export const MISSING =
  "look needs an installed Chromium-family browser and found none. Install Microsoft Edge, Google Chrome, Chromium or Brave, or set BANYANCODE_BROWSER to the browser executable."

export const find = (env: NodeJS.ProcessEnv = process.env, platform: NodeJS.Platform = process.platform) => {
  if (env.BANYANCODE_BROWSER) return existsSync(env.BANYANCODE_BROWSER) ? env.BANYANCODE_BROWSER : undefined
  return candidates(env, platform).find((file) => existsSync(file))
}

/**
 * Where the throwaway profile goes. A snap has a private /tmp: a profile there is invisible from outside and would
 * never be removed. Its own data folder is the one place both sides can always use.
 */
export const profileRoot = async (executable: string) => {
  const name = snapName(executable)
  if (name === undefined) return os.tmpdir()
  const directory = path.join(accountHome(), "snap", name, "common")
  await mkdir(directory, { recursive: true })
  return directory
}

/** The home folder snapd uses, whatever HOME says. Bun's `os.userInfo()` only repeats HOME. */
const accountHome = () => {
  const account = readFileSync("/etc/passwd", "utf8")
    .split("\n")
    .map((line) => line.split(":"))
    .find((fields) => fields[2] === String(os.userInfo().uid))
  return account?.[5] ?? os.homedir()
}

const snapName = (executable: string) => {
  // Ubuntu's `chromium-browser` is a script that starts the snap.
  if (executable === "/usr/bin/chromium-browser" && existsSync("/snap/bin/chromium")) return "chromium"
  // Commands there are named `snap` or `snap.command`.
  return executable.match(/\/snap\/bin\/([^/.]+)[^/]*$/)?.[1]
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
  // Services often run without /snap/bin on their PATH.
  const directories = [...(env.PATH ?? "").split(path.delimiter).filter(Boolean), "/snap/bin"]
  return [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "microsoft-edge",
    "microsoft-edge-stable",
    "brave-browser",
    "brave",
    // Last: on Ubuntu this is a slow wrapper that also edits desktop settings, or only says what to install.
    "chromium-browser",
  ].flatMap((name) => directories.map((directory) => path.join(directory, name)))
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
    child.once("exit", (code, signal) =>
      fail(
        new Error(
          `${executable} exited (${code ?? signal}) before it was ready. ${advice(output)}Its output: ${output.trim().slice(-800) || "none"}`,
        ),
      ),
    )
  })
  // Observed by whoever awaits it; a kill before that must not be an unhandled rejection.
  endpoint.catch(() => {})

  /** Stops the whole process tree this call started. */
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
    if (process.platform !== "win32") {
      // Fails only when the group is already gone.
      const signal = (name: NodeJS.Signals) =>
        Promise.resolve()
          .then(() => process.kill(-pid, name))
          .catch(() => {})
      // A browser stopped politely takes its temporary files with it.
      await signal("SIGTERM")
      await Promise.race([exited, new Promise((done) => setTimeout(done, 1_000).unref())])
      await signal("SIGKILL")
    }
    await exited
  }

  return { pid: child.pid, endpoint, exited, kill }
}

/** Known reasons for a browser not to start on Linux. The sandbox is never turned off to get around them. */
const advice = (output: string) => {
  if (/root without --no-sandbox/.test(output))
    return "Browsers do not run as root with their sandbox on, and look keeps it on: run BanyanCode as a normal user. "
  if (/No usable sandbox/.test(output))
    return "This system does not let this browser use its sandbox. Install Google Chrome or Chromium as a system package, or set BANYANCODE_BROWSER to a browser that starts normally. "
  return ""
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
