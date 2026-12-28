#!/usr/bin/env bun
// Take the pictures in `docs/pictures/` from the real app, playing its demo:
//
//   bun packages/native/script/pictures.ts [--only=<name>[,<name>]] [--list]
//                                          [--binary=<path>] [--out=<dir>]
//                                          [--check] [--jobs=<n>]
//
// Each view is taken twice, as `<name>-dark.png` and `<name>-light.png`.
// `--binary` takes a binary built with `--features driver` instead of building
// one. `--check` writes to a temporary folder and says which views no longer
// look like the pictures in `--out` (default `packages/native/docs/pictures/`).
//
// The app reads its commands on stdin (see "Seeing it" in AGENTS.md). On
// Windows and macOS it saves its own picture. GPUI cannot do that on Linux, so
// there every picture gets a private X screen: this needs Xvfb, ImageMagick's
// `import` and a software Vulkan driver (Mesa lavapipe).
import { type ChildProcess, execFile, spawn } from "node:child_process"
import { existsSync, readdirSync } from "node:fs"
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { createInterface } from "node:readline"
import { fileURLToPath } from "node:url"
import { parseArgs, promisify } from "node:util"
import { crc32, deflateSync, inflateSync } from "node:zlib"

type Shot = {
  name: string
  about: string
  size?: [number, number]
  settings?: Record<string, unknown>
  demo?: string
  /**
   * Driver commands, and two of our own: `until <selector>` waits for an
   * element to appear and `gone <selector>` for it to go away. The demo runs
   * on a clock, so waiting for what it shows beats waiting for a time.
   */
  steps: string[]
}

const main = process.platform === "darwin" ? "cmd" : "ctrl"

// The demo asks for a permission after 16 seconds and a question after 19. It
// answers them itself at 28 and 34, and starts the reviewer at 43.
const PERMISSION = 'until label:"Allow once"'
const QUESTION = [PERMISSION, 'gone label:"Allow once"', "until label:Submit"]
const REVIEWING = [...QUESTION, "gone label:Submit", "wait 18000"]
// The requests to wait for show in the chat, so a shot without it closes it last.
const HIDE_CHAT = `key ${main}-j`

const SHOTS: Shot[] = [
  {
    name: "grove",
    about: "The open session as a tree, with every agent as a limb",
    steps: [...REVIEWING, HIDE_CHAT],
  },
  {
    name: "agent",
    about: "One agent picked out on the tree, with its own chat beside it",
    // The click is on the leaves of the server coder. Resting the pointer on them would show a tooltip.
    steps: [...QUESTION, "gone label:Submit", "click 475 345", "until label:Lead", "move 900 130"],
  },
  {
    name: "map",
    about: "The code map while agents read and edit",
    steps: [PERMISSION, `key ${main}-2`, 'until label:"What can break"', HIDE_CHAT],
  },
  {
    name: "map-impact",
    about: "The code map with everything that depends on the changes",
    steps: [PERMISSION, `key ${main}-2`, 'until label:"What can break"', 'click label:"What can break"', HIDE_CHAT],
  },
  {
    name: "chat",
    about: "The conversation with the lead agent",
    settings: { show_sessions: false, chat_width: 760 },
    steps: REVIEWING,
  },
  {
    name: "permission",
    about: "An agent asking before it runs a command",
    steps: [PERMISSION],
  },
  {
    name: "question",
    about: "An agent asking for a decision",
    steps: QUESTION,
  },
  {
    name: "review",
    about: "The changes piece by piece",
    steps: [`key ${main}-4`, "until label:Keep", HIDE_CHAT],
  },
  {
    name: "palette",
    about: "The command palette",
    steps: [PERMISSION, `key ${main}-k`, "type map"],
  },
  {
    name: "settings",
    about: "Settings, at the colour schemes",
    steps: [PERMISSION, `key ${main}-,`, 'until label:"Reset all"'],
  },
  {
    name: "sessions",
    about: "The session list, grouped by project",
    size: [1000, 860],
    settings: { group_by_project: true },
    steps: [...REVIEWING, HIDE_CHAT],
  },
  {
    name: "small-window",
    about: "The whole app at 900 by 600",
    size: [900, 600],
    settings: { show_sessions: false },
    steps: REVIEWING,
  },
]

/** Under every shot's own settings. The time bar is still a placeholder, and stillness makes pictures repeatable. */
const SETTINGS = {
  show_timeline: false,
  notifications: false,
  effects: { motion: false },
  font: process.platform === "linux" ? "Inter" : "",
}

const THEMES = ["dark", "light"] as const
type Theme = (typeof THEMES)[number]

/** Every element that a shot waits for comes well before this. */
const PATIENCE = 60_000
/** A channel may be this far off before a pixel counts as changed. */
const TOLERANCE = 28
/** The share of changed pixels that makes a view worth another look. */
const NOTICEABLE = 0.01

type Picture = { width: number; height: number; rgb: Uint8Array }

class Problem extends Error {}

const execute = promisify(execFile)
const native = path.join(path.dirname(fileURLToPath(import.meta.url)), "..")

try {
  await run()
} catch (error) {
  if (!(error instanceof Problem)) throw error
  console.error(error.message)
  process.exit(1)
}

async function run() {
  const { values: options } = parseArgs({
    options: {
      only: { type: "string", multiple: true },
      list: { type: "boolean", default: false },
      binary: { type: "string" },
      out: { type: "string", default: path.join(native, "docs", "pictures") },
      check: { type: "boolean", default: false },
      jobs: { type: "string", default: "2" },
    },
  })
  if (options.list) {
    const width = Math.max(...SHOTS.map((shot) => shot.name.length))
    for (const shot of SHOTS) console.log(`${shot.name.padEnd(width)}  ${shot.about}`)
    return
  }
  const names = options.only?.flatMap((value) => value.split(","))
  const unknown = names?.filter((name) => !SHOTS.some((shot) => shot.name === name)) ?? []
  if (unknown.length) throw new Problem(`No picture is called ${unknown.join(" or ")}. See --list.`)
  const jobs = Number(options.jobs)
  if (!Number.isInteger(jobs) || jobs < 1) throw new Problem("--jobs needs a whole number of 1 or more.")
  if (process.platform === "linux") await checkLinux()

  const binary = options.binary ? path.resolve(options.binary) : await build()
  if (!existsSync(binary)) throw new Problem(`There is no binary at ${binary}.`)

  const scratch = await mkdtemp(path.join(tmpdir(), "banyan-pictures-"))
  const saved = path.resolve(options.out)
  const out = options.check ? path.join(scratch, "new") : saved
  await mkdir(out, { recursive: true })
  const waiting = SHOTS.filter((shot) => names?.includes(shot.name) ?? true).flatMap((shot) =>
    THEMES.map((theme) => ({ shot, theme, file: `${shot.name}-${theme}.png` })),
  )
  const files = waiting.map((job) => job.file)
  const failed: string[] = []
  const worker = async () => {
    for (let job = waiting.shift(); job; job = waiting.shift()) {
      try {
        const raw = path.join(scratch, job.file)
        await take(binary, job.shot, job.theme, raw, scratch)
        await writeFile(path.join(out, job.file), shrink(decode(await readFile(raw))))
        console.log(`took ${job.file}`)
      } catch (error) {
        failed.push(job.file)
        console.error(`${job.file}: ${error instanceof Error ? error.message : error}`)
      }
    }
  }
  await Promise.all(Array.from({ length: jobs }, worker))

  const taken = files.filter((file) => !failed.includes(file))
  const changed = options.check ? await compare(taken, saved, out) : []
  if (options.check && changed.length) console.log(`The new pictures are in ${out}.`)
  else await rm(scratch, { recursive: true, force: true })
  if (failed.length) throw new Problem(`${failed.length} of ${files.length} pictures could not be taken.`)
  if (changed.length) process.exit(1)
}

async function checkLinux() {
  const needs = [
    ["Xvfb", "Xvfb (Debian and Ubuntu: xvfb)"],
    ["import", "ImageMagick with its `import` command (imagemagick)"],
  ] as const
  const missing: string[] = needs.filter(([tool]) => !which(tool)).map(([, name]) => name)
  if (!process.env.VK_ICD_FILENAMES && !lavapipe()) missing.push("a software Vulkan driver (mesa-vulkan-drivers)")
  if (missing.length) throw new Problem(`On Linux this script also needs:\n  ${missing.join("\n  ")}`)
}

async function build(): Promise<string> {
  console.log("Building the app with its driver. Use --binary to skip this.")
  const args = ["build", "--locked", "-p", "banyan-app", "--features", "driver"]
  const cargo = spawn("cargo", args, { cwd: native, stdio: "inherit" })
  const code = await new Promise((resolve) => cargo.on("error", () => resolve("without starting")).on("exit", resolve))
  if (code !== 0) throw new Problem(`cargo build ended ${typeof code === "number" ? `with code ${code}` : code}.`)
  const target = path.resolve(native, process.env.CARGO_TARGET_DIR ?? "target")
  return path.join(target, "debug", process.platform === "win32" ? "banyancode-desktop.exe" : "banyancode-desktop")
}

async function take(binary: string, shot: Shot, theme: Theme, file: string, scratch: string) {
  const [width, height] = shot.size ?? [1440, 900]
  const settings = path.join(scratch, `${shot.name}-${theme}.json`)
  await writeFile(settings, JSON.stringify({ ...SETTINGS, ...shot.settings, appearance: theme }))
  const screen = process.platform === "linux" ? await openScreen(width, height) : undefined
  const app = new Driver(binary, [shot.demo ? `--demo=${shot.demo}` : "--demo"], {
    GPUI_KIT_DRIVER: "stdin",
    GPUI_KIT_DRIVER_SIZE: `${width}x${height}`,
    BANYANCODE_DESKTOP_SETTINGS: settings,
    ...(screen && (await linuxEnvironment(screen.display, scratch))),
  })
  try {
    // The first frame waits for fonts and shaders.
    await app.send("wait 1500")
    for (const step of shot.steps) await app.step(step)
    await app.send("move 1 1")
    await app.send("wait 700")
    if (screen) await execute("import", ["-display", screen.display, "-window", "BanyanCode", file])
    else await app.send(`screenshot ${JSON.stringify(file)}`)
  } finally {
    await app.close()
    screen?.server.kill()
  }
}

/** A running app that answers each command with one line of JSON. */
class Driver {
  private child: ChildProcess
  private answers: ((line: string | undefined) => void)[] = []
  private ended: Promise<void>
  private over = false
  private noise: string[] = []

  constructor(binary: string, args: string[], environment: Record<string, string>) {
    const env: NodeJS.ProcessEnv = { ...process.env, RUST_LOG: "error", ...environment }
    delete env.WAYLAND_DISPLAY
    this.child = spawn(binary, args, { env, stdio: ["pipe", "pipe", "pipe"] })
    this.child.stdin?.on("error", () => {})
    this.child.stderr?.on("data", (data) => {
      this.noise = [...this.noise, String(data)].slice(-20)
    })
    if (this.child.stdout) {
      createInterface({ input: this.child.stdout }).on("line", (line) => {
        if (line.startsWith('{"ok"')) this.answers.shift()?.(line)
      })
    }
    this.ended = new Promise((resolve) => {
      const end = () => {
        this.over = true
        for (const answer of this.answers.splice(0)) answer(undefined)
        resolve()
      }
      this.child.on("error", end).on("exit", end)
    })
  }

  async send(command: string): Promise<{ count?: number; elements?: { visible: boolean }[] }> {
    const line = await new Promise<string | undefined>((resolve) => {
      if (this.over) return resolve(undefined)
      this.answers.push(resolve)
      this.child.stdin?.write(`${command}\n`)
    })
    if (!line) throw new Problem(`the app closed before "${command}"\n${this.noise.join("").trim()}`)
    const answer = JSON.parse(line)
    if (!answer.ok) throw new Problem(`"${command}" failed: ${answer.error}`)
    return answer
  }

  async step(step: string) {
    const [, wish, selector] = /^(until|gone) (.+)$/.exec(step) ?? []
    if (!selector) return this.send(step)
    const deadline = Date.now() + PATIENCE
    while (Date.now() < deadline) {
      const found = await this.send(`find ${selector}`)
      const visible = found.elements?.some((element) => element.visible) ?? false
      if (visible === (wish === "until")) return
      await this.send("wait 200")
    }
    throw new Problem(`${selector} ${wish === "until" ? "never showed up" : "never went away"}`)
  }

  async close() {
    if (!this.over) this.child.stdin?.write("quit\n")
    const timer = setTimeout(() => this.child.kill("SIGKILL"), 3000)
    await this.ended
    clearTimeout(timer)
  }
}

/** An X screen of its own. Larger than the window, which X places a few pixels in from the corner. */
async function openScreen(width: number, height: number) {
  const screen = ["-screen", "0", `${width + 80}x${height + 80}x24`]
  const server = spawn("Xvfb", ["-displayfd", "1", ...screen, "-nolisten", "tcp"], {
    stdio: ["ignore", "pipe", "ignore"],
  })
  const number = await new Promise<string | undefined>((resolve) => {
    server.stdout.once("data", (data) => resolve(String(data).trim()))
    server.on("error", () => resolve(undefined)).on("exit", () => resolve(undefined))
  })
  if (!number) throw new Problem("Xvfb did not start")
  return { server, display: `:${number}` }
}

async function linuxEnvironment(display: string, scratch: string): Promise<Record<string, string>> {
  const runtime = path.join(scratch, "runtime")
  await mkdir(runtime, { recursive: true })
  await chmod(runtime, 0o700)
  const driver = process.env.VK_ICD_FILENAMES ?? lavapipe()
  return { DISPLAY: display, XDG_RUNTIME_DIR: runtime, ...(driver && { VK_ICD_FILENAMES: driver }) }
}

function lavapipe(): string | undefined {
  const folder = "/usr/share/vulkan/icd.d"
  if (!existsSync(folder)) return undefined
  const file = readdirSync(folder).find((name) => name.startsWith("lvp_icd"))
  return file && path.join(folder, file)
}

function which(tool: string): string | undefined {
  const file = process.platform === "win32" ? `${tool}.exe` : tool
  const folders = (process.env.PATH ?? "").split(path.delimiter).filter(Boolean)
  return folders.map((folder) => path.join(folder, file)).find((candidate) => existsSync(candidate))
}

/** Rewrites a picture with a palette of 256 colours, which makes it less than half the size. */
function shrink({ width, height, rgb }: Picture): Buffer {
  const color = (ix: number) => (rgb[ix * 3] << 16) | (rgb[ix * 3 + 1] << 8) | rgb[ix * 3 + 2]
  const counts = new Map<number, number>()
  for (let ix = 0; ix < width * height; ix++) counts.set(color(ix), (counts.get(color(ix)) ?? 0) + 1)
  const colors = [...counts].sort((a, b) => b[1] - a[1]).map(([value]) => value)
  const palette = choose(colors)
  const nearest = new Map(colors.map((value) => [value, closest(value, palette).ix]))
  const rows = Buffer.alloc((width + 1) * height)
  for (let ix = 0; ix < width * height; ix++) {
    rows[ix + Math.floor(ix / width) + 1] = nearest.get(color(ix)) ?? 0
  }
  const header = Buffer.alloc(13)
  header.writeUInt32BE(width, 0)
  header.writeUInt32BE(height, 4)
  header.set([8, 3], 8)
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("PLTE", Buffer.from(palette.flatMap((value) => [value >> 16, (value >> 8) & 255, value & 255]))),
    chunk("IDAT", deflateSync(rows, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ])
}

/**
 * The most used colours stay exact, so no surface changes its tint. The rest of
 * the palette goes to whatever is furthest from them, so a small red dot stays
 * red. Quantizers that go by area alone turn it orange.
 */
function choose(colors: number[]): number[] {
  const exact = colors.slice(0, 176)
  for (let reach = 0; ; reach += 2) {
    const palette = [...exact]
    for (const value of colors.slice(exact.length)) {
      if (closest(value, palette).far > reach) palette.push(value)
      if (palette.length > 256) break
    }
    if (palette.length <= 256) return palette
  }
}

function closest(value: number, palette: number[]): { ix: number; far: number } {
  let best = { ix: 0, far: Infinity }
  for (const [ix, other] of palette.entries()) {
    const red = Math.abs((value >> 16) - (other >> 16))
    const green = Math.abs(((value >> 8) & 255) - ((other >> 8) & 255))
    const blue = Math.abs((value & 255) - (other & 255))
    const far = Math.max(red, green, blue)
    if (far < best.far) best = { ix, far }
    if (far === 0) break
  }
  return best
}

function chunk(type: string, body: Buffer): Buffer {
  const named = Buffer.concat([Buffer.from(type, "latin1"), body])
  const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)]
  length.writeUInt32BE(body.length)
  sum.writeUInt32BE(crc32(named))
  return Buffer.concat([length, named, sum])
}

async function compare(files: string[], before: string, after: string): Promise<string[]> {
  const changed: string[] = []
  for (const file of files) {
    const verdict = await difference(path.join(before, file), path.join(after, file))
    if (verdict) changed.push(file)
    console.log(`${file}: ${verdict ?? "same"}`)
  }
  return changed
}

async function difference(before: string, after: string): Promise<string | undefined> {
  if (!existsSync(before)) return "new"
  const [old, fresh] = [decode(await readFile(before)), decode(await readFile(after))]
  if (old.width !== fresh.width || old.height !== fresh.height) {
    return `was ${old.width}x${old.height}, now ${fresh.width}x${fresh.height}`
  }
  const count = old.width * old.height
  let off = 0
  for (let at = 0; at < count * 3; at += 3) {
    const far = [0, 1, 2].some((channel) => Math.abs(old.rgb[at + channel] - fresh.rgb[at + channel]) > TOLERANCE)
    if (far) off += 1
  }
  return off / count > NOTICEABLE ? `changed, ${((off / count) * 100).toFixed(1)}% of it` : undefined
}

/** Reads a PNG with 8 bits a channel or a palette, not interlaced. */
function decode(png: Buffer): Picture {
  const [width, height, depth, kind, interlaced] = [
    png.readUInt32BE(16),
    png.readUInt32BE(20),
    png[24],
    png[25],
    png[28],
  ]
  const channels = ({ 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 } as Record<number, number>)[kind]
  if (!channels || depth !== 8 || interlaced) throw new Problem("a picture is not a plain 8-bit PNG")
  const data: Buffer[] = []
  let palette = Buffer.alloc(0)
  for (let at = 8; at < png.length;) {
    const length = png.readUInt32BE(at)
    const type = png.toString("latin1", at + 4, at + 8)
    const body = png.subarray(at + 8, at + 8 + length)
    if (type === "IDAT") data.push(body)
    if (type === "PLTE") palette = Buffer.from(body)
    at += length + 12
  }
  const raw = inflateSync(Buffer.concat(data))
  const stride = width * channels
  const pixels = new Uint8Array(stride * height)
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)]
    for (let x = 0; x < stride; x++) {
      const at = y * stride + x
      const left = x >= channels ? pixels[at - channels] : 0
      const up = y ? pixels[at - stride] : 0
      const corner = y && x >= channels ? pixels[at - stride - channels] : 0
      pixels[at] = raw[y * (stride + 1) + 1 + x] + predict(filter, left, up, corner)
    }
  }
  const rgb = new Uint8Array(width * height * 3)
  for (let ix = 0; ix < width * height; ix++) {
    for (let channel = 0; channel < 3; channel++) {
      const value = pixels[ix * channels + (channels > 2 ? channel : 0)]
      rgb[ix * 3 + channel] = kind === 3 ? palette[value * 3 + channel] : value
    }
  }
  return { width, height, rgb }
}

function predict(filter: number, left: number, up: number, corner: number): number {
  if (filter === 1) return left
  if (filter === 2) return up
  if (filter === 3) return (left + up) >> 1
  if (filter !== 4) return 0
  const guess = left + up - corner
  const [a, b, c] = [Math.abs(guess - left), Math.abs(guess - up), Math.abs(guess - corner)]
  if (a <= b && a <= c) return left
  return b <= c ? up : corner
}
