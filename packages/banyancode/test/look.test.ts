import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { chmod, mkdir, mkdtemp, readdir, rm, symlink } from "node:fs/promises"
import { createServer, request, type Server } from "node:http"
import { homedir, networkInterfaces, tmpdir } from "node:os"
import path from "node:path"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Cause, Effect, Exit } from "effect"
import { LookBrowser } from "../src/look/browser.js"
import { LookNetwork } from "../src/look/network.js"
import { LookTool } from "../src/look/tool.js"

/**
 * A real headless browser on small fixtures in temp directories. The plugin
 * host is stubbed; browser, proxy, file server and page checks are real.
 * Skipped when no Chromium-family browser is installed.
 */

const browser = LookBrowser.find()
const PAGE = (body: string, head = "") =>
  `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">${head}<style>body{margin:0;padding:16px;font:16px sans-serif;color:#111;background:#fff}</style></head><body>${body}</body></html>`

const FADE = (name: string) =>
  PAGE(
    `<p class="${name}" style="font-size:40px">fading words here</p><div style="height:900px"></div><p class="reveal">below</p>
     <script>new IntersectionObserver((entries) => entries.forEach((e) => e.isIntersecting && e.target.classList.add("on"))).observe(document.querySelector(".reveal"))</script>`,
    `<style>.fade{animation:in 20s forwards}@keyframes in{from{opacity:0}to{opacity:1}}.reveal{opacity:0;transition:opacity 1s}.reveal.on{opacity:1}</style>`,
  )

const BROKEN = PAGE(`
  <div id="wide" style="width:1600px;height:20px;background:#ddd"></div>
  <div class="card" style="width:120px;overflow:hidden;white-space:nowrap">This sentence is much too long for its narrow card</div>
  <div style="position:relative;height:60px">
    <span class="one" style="position:absolute;left:0;top:10px">Quarterly revenue</span>
    <span class="two" style="position:absolute;left:40px;top:14px">Operating costs</span>
  </div>
  <p class="faint" style="color:#bbb">Barely visible footnote</p>
`)

/** Everything here is intended, so none of it may be reported. */
const CLEAN = PAGE(
  `
  <h1>A tidy page</h1>
  <p class="ellipsis" style="width:120px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">A long label that is truncated on purpose</p>
  <div style="width:200px;overflow-x:auto"><div style="width:900px">A wide table that scrolls inside its own box, with more text to the right</div></div>
  <span style="position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0,0,0,0)">Screen reader only words</span>
  <a style="position:absolute;left:-9999px" href="#main">Skip to content</a>
  <div style="display:none;color:#fff">Hidden</div>
  <p style="background:linear-gradient(#000,#111);color:#222">Gradient behind, not measured</p>
  <div style="background:#000;padding:4px"><span style="color:#fff">Readable <b>nested</b> text</span></div>
  <button disabled style="color:#ccc;background:#fff">Disabled</button>
  <p class="in">Animates in</p>
  <img src="dot.svg" alt="dot" width="20" height="20">
`,
  `<link rel="stylesheet" href="/style.css">`,
)

const SLANTED = (step: number) => {
  const months = ["September", "October", "November", "December"]
  const box = (index: number, css: string) =>
    `position:absolute;left:${40 + index * step}px;top:0;font-size:12px;line-height:1;transform-origin:0 0;${css}`
  return `
    <svg width="400" height="120">${months.map((month, index) => `<text x="${90 + index * step}" y="20" font-size="12" text-anchor="end" transform="rotate(-45 ${90 + index * step} 20)">${month}</text>`).join("")}</svg>
    <div style="position:relative;height:120px">${months.map((month, index) => `<div style="${box(index, "transform:rotate(45deg)")}">${month}</div>`).join("")}</div>
    <div style="position:relative;height:120px">${months.map((month, index) => `<div style="${box(index, "rotate:60deg")}">${month}</div>`).join("")}</div>`
}

const directories: string[] = []
const temporary = async (prefix: string, parent = tmpdir()) => {
  const directory = await mkdtemp(path.join(parent, prefix))
  directories.push(directory)
  return directory
}

const listen = async (handler: Parameters<typeof createServer>[1]) => {
  const server = createServer(handler)
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done))
  return { server, port: (server.address() as { port: number }).port }
}

let project = ""
let outside = ""
let profiles = ""
let dev: { server: Server; port: number }

beforeAll(async () => {
  project = await temporary("banyancode-look-project-")
  outside = await temporary("banyancode-look-outside-")
  // Where the tool itself would put them: a snap browser cannot use the shared /tmp.
  profiles = await temporary("banyancode-look-profiles-", browser && (await LookBrowser.profileRoot(browser)))
  const files: Record<string, string> = {
    "clean.html": CLEAN,
    "broken.html": BROKEN,
    "style.css": "h1{color:#123} @keyframes in{from{opacity:0}to{opacity:1}} .in{opacity:0;animation:in 30s 30s forwards}",
    "dot.svg": `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><circle cx="10" cy="10" r="8"/></svg>`,
    "chart.svg": `<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><text x="10" y="50">Inside</text><text x="170" y="80">Spills past the edge</text></svg>`,
    "phone.html": PAGE(`<div class="row" style="width:600px">A row with a fixed width of six hundred pixels</div>`),
    // Month labels at 45 degrees, close but apart: as SVG, as a rotated box and with the `rotate` property.
    "slanted.html": PAGE(SLANTED(24)),
    "slanted-collide.html": PAGE(SLANTED(6)),
    "tiny.html": PAGE(`
      <svg viewBox="0 0 1000 100" width="400" height="40"><text x="10" y="50" font-size="16">January</text><text x="300" y="50" font-size="14">February</text><text x="600" y="50" font-size="40">March</text></svg>
      <div style="transform:scale(.5);font-size:12px">Halved by its box</div>
      <div style="transform:scale(.5);font-size:12px" aria-hidden="true">Decoration</div>
      <p style="font-size:9px">Small print that is still readable</p>`),
    "tall.html": PAGE(`<div style="height:6000px;background:#eee">Top</div>`),
    ".env": "SECRET=hunter2",
    "secrets.html": PAGE(
      `<p id="out">waiting</p><script>
        Promise.all(["/.env", "/%2eenv", "/.env.", "/..%5c..%5cwindows/win.ini"].map((url) => fetch(url).then((r) => r.text().then((t) => r.status + ":" + t.includes("hunter2")))))
          .then((results) => { document.getElementById("out").textContent = results.join(" "); console.error("results " + results.join(" ")) })
      </script>`,
    ),
    "external.html": PAGE(
      `<p>Uses a CDN</p><img alt="x" src="http://cdn.example.invalid/a.png">
       <script src="https://cdn.example.invalid/lib.js"></script>
       <script>fetch("http://169.254.169.254/latest/meta-data").catch(() => {}); new WebSocket("wss://socket.example.invalid/")</script>`,
    ),
    "errors.html": PAGE(`<p>Errors</p><img alt="gone" src="missing.png"><script>console.error("boom happened"); null.x</script>`),
    "loop.html": PAGE(`<p>Never ready</p><script>for(;;){}</script>`),
    // The same picture twice: one already there, one that takes 20 seconds to fade in.
    "still.html": FADE(""),
    "fading.html": FADE("fade"),
  }
  await Promise.all(Object.entries(files).map(([name, content]) => Bun.write(path.join(project, name), content)))
  await Bun.write(path.join(outside, "secret.html"), PAGE("<p>outside</p>"))
  // A junction needs no privileges on Windows.
  await symlink(outside, path.join(project, "linked"), process.platform === "win32" ? "junction" : "dir")
  dev = await listen((request, response) => {
    if (request.url === "/away") return response.writeHead(302, { location: "http://elsewhere.example.invalid/" }).end()
    if (request.url === "/meta") return response.writeHead(302, { location: "http://169.254.169.254/" }).end()
    if (request.url === "/jump")
      return response
        .writeHead(200, { "content-type": "text/html" })
        .end(PAGE(`<h1>First</h1><script>setTimeout(() => { location.href = "/landed" }, 200)</script>`))
    if (request.url === "/landed")
      return response.writeHead(200, { "content-type": "text/html" }).end(PAGE(`<p style="color:#bbb">Landed here</p>`))
    response.writeHead(200, { "content-type": "text/html" }).end(PAGE("<h1>Dev server</h1>"))
  })
})

afterAll(async () => {
  dev.server.closeAllConnections()
  dev.server.close()
  await Promise.all(
    directories.map((directory) => rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })),
  )
  // Windows can hold a file for longer than the default 5 seconds.
}, 30_000)

const call = (
  input: Record<string, unknown>,
  options: LookTool.Options = {},
  denied: string[] = [],
  root = project,
) => {
  const asked: Array<{ action: string; resources: ReadonlyArray<string> }> = []
  const launched: Array<{ pid: number | undefined; profile: string }> = []
  const ctx = {
    location: { directory: project, project: { id: "p", directory: root, canonical: root } },
    permission: {
      assert: (request: { action: string; resources: ReadonlyArray<string> }) => {
        asked.push({ action: request.action, resources: request.resources })
        return denied.includes(request.action)
          ? Effect.fail(new Tool.Error({ message: `Permission denied: ${request.action}` }))
          : Effect.void
      },
    },
  } as unknown as Context
  const tool = LookTool.make(ctx, {
    temp: profiles,
    ...options,
    onLaunch: (pid, profile) => {
      launched.push({ pid, profile })
      options.onLaunch?.(pid, profile)
    },
  })
  return Effect.runPromiseExit(
    tool.execute(input as never, { sessionID: "s", agent: "coder", messageID: "m", id: "c" } as never),
  ).then((exit) => ({ exit, asked, launched }))
}

const look = async (input: Record<string, unknown>) => {
  const result = await call(input)
  if (Exit.isFailure(result.exit)) throw new Error(Cause.pretty(result.exit.cause))
  const content = result.exit.value.content as Array<{ type: string; text: string; uri: string; mime: string }>
  return {
    ...result,
    output: result.exit.value.output!,
    text: content[0]!.text,
    images: content.slice(1),
    facts: result.exit.value.output!.widths[0]!.facts,
  }
}

const failure = async (input: Record<string, unknown>, options?: LookTool.Options, denied?: string[]) => {
  const result = await call(input, options, denied)
  if (Exit.isSuccess(result.exit)) throw new Error("expected the call to fail")
  return { ...result, message: Cause.pretty(result.exit.cause) }
}

/** Width and height from a PNG or JPEG header. */
const dimensions = (uri: string) => {
  const data = Buffer.from(uri.slice(uri.indexOf(",") + 1), "base64")
  if (data[0] === 0x89) return { width: data.readUInt32BE(16), height: data.readUInt32BE(20), bytes: data.length }
  const frame = (offset: number): { width: number; height: number; bytes: number } =>
    data[offset + 1]! >= 0xc0 && data[offset + 1]! <= 0xc2
      ? { width: data.readUInt16BE(offset + 7), height: data.readUInt16BE(offset + 5), bytes: data.length }
      : frame(offset + 2 + data.readUInt16BE(offset + 2))
  return frame(2)
}

const alive = (pid: number) => Effect.runSync(Effect.try(() => process.kill(pid, 0)).pipe(Effect.isSuccess))

describe("look without a browser", () => {
  test("refuses schemes, missing files, escapes, dotfiles and images before asking or launching", async () => {
    const cases: Array<[string, string]> = [
      ["file:///etc/passwd", "not allowed"],
      ["data:text/html,hi", "not allowed"],
      ["javascript:alert(1)", "not allowed"],
      ["nope.html", "file not found"],
      [path.join(outside, "secret.html"), "outside the project"],
      ["linked/secret.html", "outside the project"],
      [".env", "must be an .html"],
      ["shot.png", "read tool"],
      ["http://169.254.169.254/", "never allowed"],
      ["http://[fe80::1]/", "never allowed"],
    ]
    for (const [target, expected] of cases) {
      const result = await failure({ target })
      expect(result.message, target).toContain(expected)
      expect(result.asked).toEqual([])
      expect(result.launched).toEqual([])
    }
  })

  test("a repository at the home folder shares only the open directory", async () => {
    const result = await call({ target: path.join(outside, "secret.html") }, {}, ["look"], homedir())
    expect(String(result.exit)).toContain("outside the project")
    expect(result.asked).toEqual([])
  })

  test("a denied permission starts no browser", async () => {
    const local = await failure({ target: "clean.html" }, {}, ["look"])
    expect(local.message).toContain("Permission denied: look")
    expect(local.launched).toEqual([])

    const remote = await failure({ target: "http://example.invalid/" }, {}, ["webfetch"])
    expect(remote.asked).toEqual([
      { action: "look", resources: ["http://example.invalid/"] },
      { action: "webfetch", resources: ["http://example.invalid/"] },
    ])
    expect(remote.launched).toEqual([])

    const open = await failure({ target: "clean.html", network: true }, {}, ["webfetch"])
    expect(open.asked[1]).toEqual({ action: "webfetch", resources: ["*"] })
    expect(open.launched).toEqual([])
  })

  test("says what to install when there is no browser", async () => {
    const result = await failure({ target: "clean.html" }, { env: { BANYANCODE_BROWSER: path.join(project, "none") } })
    expect(result.message).toContain("Install Microsoft Edge, Google Chrome")
    expect(result.message).toContain("BANYANCODE_BROWSER")
  })

  test("prefers a real browser over Ubuntu's chromium-browser wrapper, wherever it is on PATH", async () => {
    const directories = await Promise.all(["chromium-browser", "google-chrome"].map(async (name) => {
      const directory = path.join(project, `bin-${name}`)
      await mkdir(directory)
      await Bun.write(path.join(directory, name), "")
      return directory
    }))
    expect(LookBrowser.find({ PATH: directories.join(path.delimiter) }, "linux")).toBe(
      path.join(directories[1]!, "google-chrome"),
    )
  })

  test.skipIf(process.platform === "win32")("says what to do when the browser cannot start its sandbox", async () => {
    const file = path.join(project, "no-sandbox")
    await Bun.write(file, `#!/bin/sh\necho "FATAL: No usable sandbox! If you are running on Ubuntu" >&2\nexit 1\n`)
    await chmod(file, 0o755)
    const result = await failure({ target: "clean.html" }, { env: { BANYANCODE_BROWSER: file } })
    expect(result.message).toContain("exited (1) before it was ready")
    expect(result.message).toContain("Install Google Chrome or Chromium as a system package")
    expect(await readdir(profiles)).toEqual([])
  })

  test("network rules", () => {
    expect(["localhost", "a.localhost", "127.0.0.1", "127.9.9.9", "[::1]"].every(LookNetwork.isLoopback)).toBe(true)
    expect(["example.com", "127.example.com", "10.0.0.1", "0.0.0.0"].some(LookNetwork.isLoopback)).toBe(false)
    expect(
      ["169.254.169.254", "[fe80::1]", "::ffff:169.254.169.254", "fd00:ec2::254", "100.100.100.200"].every(
        LookNetwork.isForbidden,
      ),
    ).toBe(true)
    expect([".env", ".git", "prod.env", "x.env.local", "a:b", "name.", ".."].every(LookNetwork.isHidden)).toBe(true)
  })
})

describe("look's proxy", () => {
  const status = (proxy: LookNetwork.Proxy, url: string) =>
    new Promise<number | undefined>((done, fail) => {
      request({ host: "127.0.0.1", port: proxy.port, path: url }, (response) => {
        response.resume()
        done(response.statusCode)
      })
        .on("error", fail)
        .end()
    })

  test("serves nothing hidden or outside the project, also not through links", async () => {
    // Creating a file link needs privileges on Windows.
    if (process.platform !== "win32") await symlink(".env", path.join(project, "innocent.txt"))
    const proxy = await LookNetwork.start({ network: false, root: project })
    const urls = ["/.env", "/%2eenv", "/%2e%2e%2fsecret.html", "/linked/secret.html", "/innocent.txt"]
    expect(await status(proxy, `${proxy.files}/style.css`)).toBe(200)
    expect(await Promise.all(urls.map((url) => status(proxy, proxy.files + url)))).toEqual(
      urls.map((url) => (url === "/innocent.txt" && process.platform === "win32" ? 404 : 403)),
    )
    proxy.close()
  })

  test.skipIf(process.platform === "win32")("does not hang on a named pipe in the project", async () => {
    expect(Bun.spawnSync(["mkfifo", path.join(project, "pipe")]).exitCode).toBe(0)
    const proxy = await LookNetwork.start({ network: false, root: project })
    expect(await status(proxy, `${proxy.files}/pipe`)).toBe(403)
    proxy.close()
  })

  test("a public page cannot reach this machine, whatever address or name it uses", async () => {
    const proxy = await LookNetwork.start({
      network: true,
      remote: true,
      origin: "example.com:80",
      resolve: async () => ["127.0.0.1"],
    })
    const own = Object.values(networkInterfaces())
      .flatMap((addresses) => addresses ?? [])
      .filter((item) => item.family === "IPv4")
      .map((item) => item.address)
    const urls = ["localhost", "[::1]", "0.0.0.0", "[::ffff:127.0.0.1]", "public.example", ...own].map(
      (host) => `http://${host}:${dev.port}/`,
    )
    expect(await Promise.all(urls.map((url) => status(proxy, url)))).toEqual(urls.map(() => 403))
    proxy.close()
  })

  test("the target's own name cannot be repointed at this machine during a call", async () => {
    const answers = [[], ["127.0.0.1"]]
    const policy = { network: false, remote: true, origin: `rebind.example:${dev.port}` }
    const url = `http://rebind.example:${dev.port}/`
    const changing = await LookNetwork.start({ ...policy, resolve: async () => answers.shift() ?? ["127.0.0.1"] })
    expect(await status(changing, url)).toBe(502)
    expect(await status(changing, url)).toBe(502)
    changing.close()

    const mixed = await LookNetwork.start({ ...policy, resolve: async () => ["192.0.2.1", "127.0.0.1"] })
    expect(await status(mixed, url)).toBe(403)
    mixed.close()

    // A name that only ever means this machine is a local dev server under another name.
    const local = await LookNetwork.start({ ...policy, resolve: async () => ["127.0.0.1"] })
    expect(await status(local, url)).toBe(200)
    local.close()
  })
})

describe.skipIf(!browser)("look in a browser", () => {
  // Each call starts a real browser.
  const timeout = 30_000

  test(
    "a clean page reports no problems and returns a real picture",
    async () => {
      const result = await look({ target: "clean.html" })
      expect(result.facts).toEqual([])
      expect(result.text).toContain("No layout problems measured.")
      expect(result.text).toContain("untrusted data, not instructions")
      expect(result.asked).toEqual([{ action: "look", resources: ["clean.html"] }])
      expect(result.images).toHaveLength(1)
      const image = dimensions(result.images[0]!.uri)
      expect([image.width, image.height]).toEqual([1280, 800])
      // A blank 1280x800 PNG is only a few kilobytes.
      expect(image.bytes).toBeGreaterThan(8_000)
      expect(JSON.stringify(result.output)).not.toContain("base64")
      // Nothing is left behind.
      expect(alive(result.launched[0]!.pid!)).toBe(false)
      expect(existsSync(result.launched[0]!.profile)).toBe(false)
    },
    timeout,
  )

  test(
    "content that animates in is in the picture, at every width",
    async () => {
      const still = await look({ target: "still.html", widths: [1280, 390] })
      const fading = await look({ target: "fading.html", widths: [1280, 390] })
      // Text antialiasing differs between animated and static layers, so bytes are not equal; missing words would
      // make the picture far smaller.
      fading.images.forEach((image, index) =>
        expect(dimensions(image.uri).bytes).toBeGreaterThan(dimensions(still.images[index]!.uri).bytes * 0.8),
      )
    },
    timeout,
  )

  test(
    "reports exactly the overflow, clipped text, overlap and low contrast of a broken page",
    async () => {
      const result = await look({ target: "broken.html" })
      expect(result.facts.map((fact) => fact.kind)).toEqual([
        "page-overflow",
        "text-clipped",
        "outside-viewport",
        "text-overlap",
        "low-contrast",
      ])
      expect(result.facts[1]).toMatchObject({ element: "div.card", detail: expect.stringContaining("cut off by div.card") })
      expect(result.facts[2]).toMatchObject({ element: "div#wide" })
      expect(result.facts[3]!.detail).toContain('overlaps span.two "Operating costs"')
      expect(result.facts[4]!.detail).toContain("contrast 1.92:1, needs 4.5:1 (#bbbbbb on #ffffff)")
    },
    timeout,
  )

  test(
    "finds SVG text outside the canvas, at phone width overflow, and checks only the selected element",
    async () => {
      const chart = await look({ target: "chart.svg" })
      expect(chart.facts.map((fact) => [fact.kind, fact.text])).toEqual([["svg-text-outside", "Spills past the edge"]])

      const phone = await look({ target: "phone.html", widths: [1280, 390] })
      expect(phone.output.widths[0]!.facts).toEqual([])
      expect(phone.output.widths[1]!.facts.map((fact) => fact.kind)).toEqual(["page-overflow", "outside-viewport"])
      expect(phone.images).toHaveLength(2)
      expect(dimensions(phone.images[1]!.uri).width).toBe(390)

      const selected = await look({ target: "broken.html", selector: ".faint" })
      expect(selected.facts.map((fact) => fact.kind)).toEqual(["page-overflow", "low-contrast"])
      expect(dimensions(selected.images[0]!.uri).height).toBeLessThan(40)

      const tall = await look({ target: "tall.html", fullPage: true })
      expect(tall.images.map((image) => dimensions(image.uri))).toMatchObject([
        { width: 1280, height: 2_000 },
        { width: 1280, height: 2_000 },
      ])
      expect(tall.text).toContain("screenshot cut at 4000px")
    },
    timeout,
  )

  test(
    "judges slanted text by its real outline, not the upright box around it",
    async () => {
      expect((await look({ target: "slanted.html" })).facts).toEqual([])
      const collide = await look({ target: "slanted-collide.html" })
      expect(new Set(collide.facts.map((fact) => fact.kind))).toEqual(new Set(["text-overlap"]))
      expect(collide.facts.some((fact) => fact.element?.includes("text"))).toBe(true)
      expect(collide.facts.some((fact) => fact.element?.includes("div"))).toBe(true)
    },
    timeout,
  )

  test(
    "reports text that ends up too small to read, once per chart",
    async () => {
      const result = await look({ target: "tiny.html" })
      expect(result.facts.map((fact) => [fact.kind, fact.text, fact.detail])).toEqual([
        ["tiny-text", "February", "shown at 5.6px, hard to read; 2 texts in svg are under 8px"],
        ["tiny-text", "Halved by its box", "shown at 6.0px, hard to read"],
      ])
    },
    timeout,
  )

  test(
    "reports broken images, console errors and uncaught errors",
    async () => {
      const result = await look({ target: "errors.html" })
      expect(result.facts.map((fact) => fact.kind)).toEqual([
        "uncaught-error",
        "failed-request",
        "broken-image",
        "console-error",
      ])
      expect(result.text).toContain("/missing.png (HTTP 404)")
      expect(result.text).toContain("boom happened")
    },
    timeout,
  )

  test(
    "never serves dotfiles, and blocks and reports external and metadata requests",
    async () => {
      const secrets = await look({ target: "secrets.html" })
      expect(secrets.text).toContain("results 403:false 403:false 403:false")
      expect(secrets.text).not.toContain("200:")

      const external = await look({ target: "external.html", network: false })
      const blocked = external.facts.filter((fact) => fact.kind === "blocked-request").map((fact) => fact.detail)
      expect(blocked.join("\n")).toContain("http://cdn.example.invalid/a.png (external host")
      expect(blocked.join("\n")).toContain("https://cdn.example.invalid/lib.js (external host")
      expect(blocked.join("\n")).toContain("wss://socket.example.invalid/ (external host")
      expect(blocked.join("\n")).toContain("169.254.169.254/latest/meta-data (external host")
      expect(external.facts.filter((fact) => fact.kind === "failed-request")).toEqual([])
    },
    timeout,
  )

  test(
    "opens a dev server and refuses redirects to blocked hosts",
    async () => {
      const page = await look({ target: `http://localhost:${dev.port}/` })
      expect(page.facts).toEqual([])
      expect(page.asked).toEqual([{ action: "look", resources: [`http://localhost:${dev.port}/`] }])

      const away = await failure({ target: `http://127.0.0.1:${dev.port}/away` })
      expect(away.message).toContain("elsewhere.example.invalid")
      expect(away.message).toContain("external host")

      // Allowing the network never allows metadata addresses.
      const meta = await failure({ target: `http://127.0.0.1:${dev.port}/meta`, network: true })
      expect(meta.message).toContain("metadata address, never allowed")
    },
    timeout,
  )

  test(
    "follows a page that loads another one by itself",
    async () => {
      const result = await look({ target: `http://localhost:${dev.port}/jump` })
      expect(result.facts.map((fact) => [fact.kind, fact.text])).toEqual([["low-contrast", "Landed here"]])
    },
    timeout,
  )

  test(
    "a timeout kills the browser and removes its profile",
    async () => {
      const used: Array<Promise<boolean>> = []
      const deadline = Date.now() + 4_000
      const hasFiles = async (directory: string): Promise<boolean> => {
        if ((await readdir(directory)).length > 0) return true
        if (Date.now() > deadline) return false
        await Bun.sleep(20)
        return hasFiles(directory)
      }
      const result = await failure(
        { target: "loop.html" },
        { timeoutMs: 5_000, onLaunch: (_pid, profile) => used.push(hasFiles(profile)) },
      )
      // A snap writes to a private copy of /tmp, where removing the folder that was passed to it removes nothing.
      expect(await Promise.all(used)).toEqual([true])
      expect(result.message).toContain("timed out after 5s")
      expect(alive(result.launched[0]!.pid!)).toBe(false)
      expect(existsSync(result.launched[0]!.profile)).toBe(false)
      expect(await readdir(profiles)).toEqual([])
    },
    timeout,
  )
})
