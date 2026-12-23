export * as LookCapture from "./capture.js"

import { mkdtemp, rm } from "node:fs/promises"
import path from "node:path"
import { Tool } from "@opencode/schema/tool"
import { Effect, Schedule } from "effect"
import { LookBrowser } from "./browser.js"
import { measure, type Kind, type Measurement, type Problem } from "./measure.js"
import { LookNetwork } from "./network.js"

export const DEFAULT_TIMEOUT_MS = 30_000
/** Starting normally takes about a second. */
const START_TIMEOUT_MS = 15_000
export const MAX_CAPTURE_HEIGHT = 4_000
export const MAX_FACTS = 15
/** Core resizes larger images (`packages/core/src/image.ts`), so taller captures are split instead. */
const MAX_IMAGE_SIDE = 2_000
/** Core re-encodes larger PNGs as JPEG (`PNG_PASSTHROUGH_MAX_BASE64_BYTES`). */
const MAX_PNG_BASE64 = 384 * 1024
const VIEWPORT_HEIGHT = 800
const RANK: ReadonlyArray<Kind> = [
  "uncaught-error",
  "blocked-request",
  "failed-request",
  "broken-image",
  "page-overflow",
  "text-clipped",
  "outside-viewport",
  "text-overlap",
  "tiny-text",
  "svg-text-outside",
  "console-error",
  "low-contrast",
]

export interface Request {
  readonly executable: string
  /** Either an http(s) URL, or a file inside `root` (both real paths). */
  readonly target: { readonly url: URL } | { readonly root: string; readonly file: string }
  readonly network: boolean
  readonly widths: ReadonlyArray<number>
  readonly fullPage: boolean
  readonly selector?: string
  readonly waitFor?: string
  readonly colorScheme?: "light" | "dark"
  readonly timeoutMs?: number
  /** Where the throwaway profile is created. */
  readonly temp?: string
  readonly onLaunch?: (pid: number | undefined, profile: string) => void
}

export interface Shot {
  readonly width: number
  readonly pageWidth: number
  readonly pageHeight: number
  readonly capturedHeight: number
  readonly imageWidth: number
  /** Top to bottom; a tall capture is split so that its text stays readable. */
  readonly images: ReadonlyArray<{ readonly mime: "image/png" | "image/jpeg"; readonly data: string }>
  readonly facts: Problem[]
  readonly omitted: number
  readonly notes: string[]
}

export const capture = (input: Request): Effect.Effect<Shot[], Tool.Error> =>
  Effect.gen(function* () {
    const proxy = yield* Effect.acquireRelease(
      Effect.promise(() =>
        LookNetwork.start({
          network: input.network,
          ...("url" in input.target
            ? {
                origin: LookNetwork.hostKey(input.target.url),
                remote: !LookNetwork.isLoopback(input.target.url.hostname),
              }
            : { root: input.target.root }),
        }),
      ),
      (server) => Effect.sync(server.close),
    )
    const profile = yield* Effect.acquireRelease(
      Effect.tryPromise({
        try: async () =>
          mkdtemp(path.join(input.temp ?? (await LookBrowser.profileRoot(input.executable)), "banyancode-look-")),
        catch: (error) => new Tool.Error({ message: `look: could not create a browser profile: ${String(error)}` }),
      }),
      // Windows keeps profile files locked for a moment after the browser exits.
      (directory) =>
        Effect.tryPromise(() => rm(directory, { recursive: true, force: true })).pipe(
          Effect.retry({ times: 50, schedule: Schedule.spaced("100 millis") }),
          Effect.ignore,
        ),
    )
    const connection: { current?: LookBrowser.Connection } = {}
    const browser = yield* Effect.acquireRelease(
      Effect.sync(() => LookBrowser.launch(input.executable, profile, proxy.port)),
      (started) =>
        Effect.promise(async () => {
          // A clean shutdown takes every helper process with it; the tree kill covers a hung browser.
          connection.current?.send("Browser.close").catch(() => {})
          if (connection.current) await within(started.exited, 2_000)
          connection.current?.close()
          await started.kill()
        }),
    )
    input.onLaunch?.(browser.pid, profile)
    return yield* Effect.tryPromise({
      try: async () => {
        const endpoint = await within(browser.endpoint, START_TIMEOUT_MS)
        if (!endpoint)
          throw new Error(
            `${input.executable} did not start within ${START_TIMEOUT_MS / 1000}s. Check that it runs outside BanyanCode, or set BANYANCODE_BROWSER to another browser.`,
          )
        proxy.reserve(Number(new URL(endpoint).port))
        connection.current = await LookBrowser.connect(endpoint)
        await connection.current.send("Browser.setDownloadBehavior", { behavior: "deny" })
        const shots: Shot[] = []
        // One page at a time: screenshots of background tabs can stall.
        for (const width of input.widths) shots.push(await shoot(connection.current, proxy, input, width))
        return shots
      },
      catch: (error) => new Tool.Error({ message: `look: ${error instanceof Error ? error.message : String(error)}` }),
    })
  }).pipe(
    Effect.scoped,
    Effect.timeoutOrElse({
      duration: input.timeoutMs ?? DEFAULT_TIMEOUT_MS,
      orElse: () =>
        Effect.fail(
          new Tool.Error({
            message: `look: timed out after ${(input.timeoutMs ?? DEFAULT_TIMEOUT_MS) / 1000}s. The page may be stuck in a script loop or never finish loading.`,
          }),
        ),
    }),
  )

/** Resolves with undefined when `promise` takes longer than `ms`. */
const within = <T>(promise: Promise<T>, ms: number) => {
  let timer: ReturnType<typeof setTimeout> | undefined
  return Promise.race([
    promise,
    new Promise<undefined>((done) => {
      timer = setTimeout(() => done(undefined), ms)
    }),
  ]).finally(() => clearTimeout(timer))
}

const until = async (condition: () => boolean | Promise<boolean>, ms: number): Promise<boolean> => {
  const deadline = Date.now() + ms
  while (!(await condition())) {
    if (Date.now() > deadline) return false
    await new Promise((done) => setTimeout(done, 50))
  }
  return true
}

/** Scrolls through the page so content revealed on scroll is present, then returns to the top. */
const REVEAL = `(async () => {
  const end = Math.min(document.documentElement.scrollHeight, ${MAX_CAPTURE_HEIGHT})
  for (let y = 0; y < end; y += innerHeight) {
    scrollTo(0, y)
    await new Promise((done) => setTimeout(done, 60))
  }
  scrollTo(0, 0)
  await new Promise((done) => setTimeout(done, 100))
})()`

/** Finite animations jump to their end, so content that animates in is shown; endless ones pause. */
const FREEZE = `(() => {
  const css = new CSSStyleSheet()
  css.replaceSync("*,*::before,*::after{scroll-behavior:auto!important;caret-color:transparent!important}")
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, css]
  for (const animation of document.getAnimations()) {
    const timing = animation.effect?.getComputedTiming()
    const finite = timing && Number.isFinite(timing.endTime) && animation.playbackRate !== 0
    finite ? animation.finish() : animation.pause()
  }
  for (const svg of document.querySelectorAll("svg")) {
    if (!svg.pauseAnimations) continue
    svg.setCurrentTime(Math.max(svg.getCurrentTime(), 10))
    svg.pauseAnimations()
  }
})()`

/** The protocol's answers when the document it was asked about is gone. */
const NAVIGATED =
  /^(Cannot find context|Execution context was destroyed|Inspected target navigated|Promise was collected|No frame)/

/** Resolves once two frames have been drawn, so the screenshot is not of the state before `FREEZE`. */
const PAINTED = `new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))`

const shoot = async (
  browser: LookBrowser.Connection,
  proxy: LookNetwork.Proxy,
  input: Request,
  width: number,
): Promise<Shot> => {
  const target = await browser.send<{ targetId: string }>("Target.createTarget", { url: "about:blank" })
  const session = (
    await browser.send<{ sessionId: string }>("Target.attachToTarget", { targetId: target.targetId, flatten: true })
  ).sessionId
  const send = <T = unknown>(method: string, params: object = {}) => browser.send<T>(method, params, session)
  const url =
    "url" in input.target
      ? input.target.url.href
      : `${proxy.files}/${path.relative(input.target.root, input.target.file).split(path.sep).map(encodeURIComponent).join("/")}`
  const label = (value: string) => value.replace(proxy.files, "").slice(0, 160)

  const requests = new Map<string, string>()
  const inflight = new Set<string>()
  const events: Problem[] = []
  /** Request id → why the proxy refused it; the main document's id is the navigation's loader id. */
  const refused = new Map<string, string>()
  const state = { loaded: false, activity: Date.now() }
  const add = (kind: Kind, detail: string) => {
    // A page can log without end; past this only the omitted count would grow.
    if (events.length >= 200 || events.some((item) => item.kind === kind && item.detail === detail)) return
    events.push({ kind, detail })
  }
  const blockedReason = (value: string) => proxy.blocked.get(LookNetwork.hostKey(new URL(value)))
  const listen = <P>(method: string, handler: (params: P) => void) =>
    browser.on(method, (params: never, id) => {
      if (id === session) handler(params as P)
    })
  const listeners = [
    listen("Page.loadEventFired", () => (state.loaded = true)),
    listen<{ frame: { parentId?: string } }>("Page.frameNavigated", (event) => {
      if (event.frame.parentId === undefined) state.loaded = false
    }),
    listen("Page.javascriptDialogOpening", () => {
      send("Page.handleJavaScriptDialog", { accept: false }).catch(() => {})
    }),
    listen<{ requestId: string; request: { url: string } }>("Network.requestWillBeSent", (event) => {
      requests.set(event.requestId, event.request.url)
      inflight.add(event.requestId)
      state.activity = Date.now()
    }),
    listen<{ requestId: string }>("Network.loadingFinished", (event) => {
      inflight.delete(event.requestId)
      state.activity = Date.now()
    }),
    listen<{ requestId: string; errorText: string; canceled?: boolean }>("Network.loadingFailed", (event) => {
      inflight.delete(event.requestId)
      state.activity = Date.now()
      const failed = requests.get(event.requestId)
      if (!failed || event.canceled) return
      const reason = blockedReason(failed)
      if (reason) return add("blocked-request", `${label(failed)} (${reason})`)
      add("failed-request", `${label(failed)} (${event.errorText})`)
    }),
    listen<{ requestId: string; response: { url: string; status: number; headers: Record<string, string> } }>(
      "Network.responseReceived",
      (event) => {
        const response = event.response
        const reason = response.headers["x-look-blocked"]
        if (reason) {
          refused.set(event.requestId, `${label(response.url)} (${reason})`)
          return add("blocked-request", `${label(response.url)} (${reason})`)
        }
        // Browsers ask for a favicon on their own; a page without one is not broken.
        if (response.status < 400 || new URL(response.url).pathname === "/favicon.ico") return
        add("failed-request", `${label(response.url)} (HTTP ${response.status})`)
      },
    ),
    listen<{ url: string }>("Network.webSocketCreated", (event) => {
      requests.set(`socket:${event.url}`, event.url)
    }),
    listen<{ exceptionDetails: { text: string; lineNumber: number; exception?: { description?: string } } }>(
      "Runtime.exceptionThrown",
      (event) => {
        const details = event.exceptionDetails
        const message = details.exception?.description?.split("\n")[0] ?? details.text
        add("uncaught-error", `${label(message)} (line ${details.lineNumber + 1})`)
      },
    ),
    listen<{ type: string; args: Array<{ value?: unknown; description?: string }> }>(
      "Runtime.consoleAPICalled",
      (event) => {
        if (event.type !== "error" && event.type !== "assert") return
        const text = event.args.map((arg) => arg.description ?? String(arg.value)).join(" ")
        add("console-error", label(text.split("\n")[0] ?? ""))
      },
    ),
    listen<{ entry: { level: string; source: string; text: string } }>("Log.entryAdded", (event) => {
      // Network entries repeat what the request events already report, and so do CORS errors about blocked requests.
      if (event.entry.level !== "error" || event.entry.source === "network") return
      const denied = event.entry.text.match(/^Access to .* at '(\w+:\/\/[^']+)' .* blocked by CORS policy/)?.[1]
      if (denied && blockedReason(denied)) return
      add("console-error", label(event.entry.text))
    }),
  ]

  await Promise.all(["Page.enable", "Runtime.enable", "Network.enable", "Log.enable"].map((method) => send(method)))
  await send("Network.setCacheDisabled", { cacheDisabled: true })
  await send("Emulation.setDeviceMetricsOverride", {
    width,
    height: VIEWPORT_HEIGHT,
    deviceScaleFactor: 1,
    mobile: false,
  })
  if (input.colorScheme)
    await send("Emulation.setEmulatedMedia", {
      features: [{ name: "prefers-color-scheme", value: input.colorScheme }],
    })
  await send("Page.bringToFront")

  const navigation = await send<{ errorText?: string; loaderId?: string }>("Page.navigate", { url })
  if (navigation.errorText) {
    const reasons = [...proxy.blocked].map(([host, reason]) => `${host}: ${reason}`).join("; ")
    throw new Error(
      `could not load the page (${navigation.errorText})${reasons ? `. Blocked: ${reasons}` : ". Is the server running?"}`,
    )
  }

  const inspect = async () => {
    const notes: string[] = []
    if (!(await until(() => state.loaded, 10_000))) notes.push("the load event did not fire within 10s")
    // A refused redirect lands on the proxy's refusal text instead of the page.
    const denied = refused.get(navigation.loaderId ?? "")
    if (denied) throw new Error(`the page was blocked: ${denied}`)

    const frames = await send<{ frameTree: { frame: { id: string } } }>("Page.getFrameTree")
    const world = await send<{ executionContextId: number }>("Page.createIsolatedWorld", {
      frameId: frames.frameTree.frame.id,
      worldName: "banyancode-look",
    })
    const evaluate = <T>(expression: string) => evaluateIn<T>(world.executionContextId, expression)
    if (input.waitFor) {
      const found = `document.querySelector(${JSON.stringify(input.waitFor)}) !== null`
      if (!(await until(() => evaluate<boolean>(found), 8_000)))
        notes.push(`waitFor selector ${JSON.stringify(input.waitFor)} never appeared (waited 8s)`)
    }
    await within(evaluate("document.fonts.ready.then(() => true)"), 3_000)
    await until(() => inflight.size === 0 && Date.now() - state.activity >= 300, 3_000)
    if (input.fullPage) await evaluate(REVEAL)
    await evaluate(FREEZE)
    await within(evaluate(PAINTED), 1_000)
    const measured = await evaluate<Measurement | null>(
      `(${measure.toString()})(${JSON.stringify(input.selector ?? null)})`,
    )
    return { measured, notes }
  }
  /** Starts over when the page loads another one by itself: a redirect to a login, a dev server's first reload. */
  const settle = async (attempts: number): ReturnType<typeof inspect> =>
    inspect().catch(async (error: Error) => {
      if (!NAVIGATED.test(error.message)) throw error
      if (attempts === 1) throw new Error("the page keeps loading another page by itself")
      await new Promise((done) => setTimeout(done, 100))
      return settle(attempts - 1)
    })
  const evaluateIn = async <T>(contextId: number, expression: string) => {
    const reply = await send<{
      result: { value: T }
      exceptionDetails?: { text: string; exception?: { description?: string } }
    }>("Runtime.evaluate", {
      expression,
      contextId,
      awaitPromise: true,
      returnByValue: true,
    })
    if (reply.exceptionDetails)
      throw new Error(reply.exceptionDetails.exception?.description?.split("\n")[0] ?? reply.exceptionDetails.text)
    return reply.result.value
  }

  const { measured, notes } = await settle(4)
  if (!measured) throw new Error(`no element matches selector ${JSON.stringify(input.selector)}`)
  if (measured.clip.width < 1 || measured.clip.height < 1)
    throw new Error(`the element matching ${JSON.stringify(input.selector)} has no size`)

  requests.forEach((value, key) => {
    const reason = key.startsWith("socket:") ? blockedReason(value) : undefined
    if (reason) add("blocked-request", `${label(value)} (${reason})`)
  })

  const whole = input.selector === undefined
  const full = whole && !input.fullPage ? VIEWPORT_HEIGHT : measured.clip.height
  const clip = {
    x: measured.clip.x,
    y: measured.clip.y,
    width: Math.min(Math.ceil(measured.clip.width), MAX_IMAGE_SIDE),
    height: Math.min(Math.ceil(full), MAX_CAPTURE_HEIGHT),
  }
  if (full > clip.height) notes.push(`screenshot cut at ${clip.height}px of ${Math.ceil(full)}px`)
  if (whole && !input.fullPage && measured.pageHeight > VIEWPORT_HEIGHT)
    notes.push(`screenshot shows the first ${VIEWPORT_HEIGHT}px; fullPage: true shows more`)

  const images: Array<Shot["images"][number]> = []
  for (let top = 0; top < clip.height; top += MAX_IMAGE_SIDE) {
    const screenshot = (format: object) =>
      send<{ data: string }>("Page.captureScreenshot", {
        ...format,
        clip: { ...clip, y: clip.y + top, height: Math.min(MAX_IMAGE_SIDE, clip.height - top), scale: 1 },
        captureBeyondViewport: input.fullPage || !whole,
      })
    const png = await screenshot({ format: "png" })
    images.push(
      png.data.length > MAX_PNG_BASE64
        ? { mime: "image/jpeg", data: (await screenshot({ format: "jpeg", quality: 80 })).data }
        : { mime: "image/png", data: png.data },
    )
  }
  if (images.length > 1) notes.push(`screenshot split into ${images.length} images, top to bottom`)

  listeners.forEach((dispose) => dispose())
  await browser.send("Target.closeTarget", { targetId: target.targetId })

  const facts = [...events, ...measured.problems].sort(
    (a, b) => RANK.indexOf(a.kind) - RANK.indexOf(b.kind) || (b.size ?? 0) - (a.size ?? 0),
  )
  return {
    width,
    pageWidth: measured.pageWidth,
    pageHeight: measured.pageHeight,
    capturedHeight: clip.height,
    imageWidth: clip.width,
    images,
    facts: facts.slice(0, MAX_FACTS),
    omitted: Math.max(0, facts.length - MAX_FACTS),
    notes,
  }
}
