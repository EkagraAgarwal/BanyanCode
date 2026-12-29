#!/usr/bin/env bun
// Build BanyanCode Native in release mode and pack it for download:
//
//   bun packages/native/script/package.ts [--target=<triple>] [--skip-build]
//                                         [--outdir=<dir>] [--jobs=<n>]
//                                         [--version=<version>]
//
// Targets are Rust triples (`x86_64-pc-windows-msvc`) or the short names
// used elsewhere in this repository (`windows-x64`, `linux-x64`,
// `darwin-arm64`). The default is the host target.
//
// Output (default `packages/native/dist/`):
//   banyancode-native-windows-<arch>.zip           exe, LICENSE, README.txt
//   banyancode-native-linux-<arch>.tar.gz          binary, LICENSE, README.txt,
//                                                  .desktop file and icon
//   banyancode-native-darwin-<arch>.zip            unsigned .app bundle, LICENSE,
//                                                  README.txt
//   Every archive also holds THIRD-PARTY-LICENSES.txt for the bundled crates.
//   <archive>.sha256                               sha256sum-format checksum
//
// `CARGO_TARGET_DIR` is honoured when locating the built binary, as cargo
// itself honours it. `--jobs` defaults to `CARGO_BUILD_JOBS`, then 4: the
// GPUI build is memory hungry, so err on the side of fewer parallel jobs.
import { existsSync } from "node:fs"
import { chmod, copyFile, mkdir, readdir, rm } from "node:fs/promises"
import path from "node:path"

type Target = {
  triple: string
  os: "win32" | "linux" | "darwin"
  arch: "x64" | "arm64"
  archive: "zip" | "tar.gz"
  exe: string
}

const TARGETS: Target[] = [
  { triple: "x86_64-pc-windows-msvc", os: "win32", arch: "x64", archive: "zip", exe: "banyancode-desktop.exe" },
  { triple: "aarch64-pc-windows-msvc", os: "win32", arch: "arm64", archive: "zip", exe: "banyancode-desktop.exe" },
  { triple: "x86_64-unknown-linux-gnu", os: "linux", arch: "x64", archive: "tar.gz", exe: "banyancode-desktop" },
  { triple: "aarch64-unknown-linux-gnu", os: "linux", arch: "arm64", archive: "tar.gz", exe: "banyancode-desktop" },
  { triple: "x86_64-apple-darwin", os: "darwin", arch: "x64", archive: "zip", exe: "banyancode-desktop" },
  { triple: "aarch64-apple-darwin", os: "darwin", arch: "arm64", archive: "zip", exe: "banyancode-desktop" },
]

const HOST_TRIPLES: Record<string, string> = {
  "win32-x64": "x86_64-pc-windows-msvc",
  "win32-arm64": "aarch64-pc-windows-msvc",
  "linux-x64": "x86_64-unknown-linux-gnu",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
}

const FRIENDLY: Record<string, string> = {
  "windows-x64": "x86_64-pc-windows-msvc",
  "windows-arm64": "aarch64-pc-windows-msvc",
  "linux-x64": "x86_64-unknown-linux-gnu",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
}

const README = `BanyanCode Native (preview)

BanyanCode Native is a desktop window for the BanyanCode service.

Start it:
  Windows: run banyancode-desktop.exe. It is unsigned, so if SmartScreen
           blocks it, choose More info, then Run anyway.
  Linux: run ./banyancode-desktop. For a menu entry, put the binary on your
         PATH, banyancode-native.desktop in ~/.local/share/applications and
         banyancode-native.png in ~/.local/share/icons.
  macOS: open BanyanCode Native.app. It is unsigned, so if Gatekeeper
         blocks it, open it from System Settings, Privacy and Security.

The app talks to the BanyanCode service already installed on this
machine. It does not start a model by itself.

No service running? Try the scripted demo, which needs no server:
  banyancode-desktop --demo

You can also pass a project directory:
  banyancode-desktop <path-to-project>
`

const DESKTOP = `[Desktop Entry]
Type=Application
Name=BanyanCode Native
GenericName=BanyanCode Native (preview)
Comment=Desktop window for the BanyanCode service
Exec=banyancode-desktop %f
Icon=banyancode-native
Terminal=false
Categories=Development;
StartupWMClass=banyancode-desktop
`

const args = process.argv.slice(2)
const flag = (name: string): string | undefined => {
  const inline = args.find((arg) => arg.startsWith(`--${name}=`))
  if (inline) return inline.slice(`--${name}=`.length)
  const index = args.indexOf(`--${name}`)
  if (index === -1) return undefined
  const next = args[index + 1]
  return next !== undefined && !next.startsWith("--") ? next : undefined
}

if (args.includes("--help") || args.includes("-h")) {
  console.log(
    [
      "usage: bun packages/native/script/package.ts [options]",
      "",
      "  --target <triple>    Rust target triple or short name (windows-x64,",
      "                       linux-x64, darwin-arm64, ...). Default: host.",
      "  --skip-build         pack the binary already in the cargo target dir",
      "  --outdir <dir>       output directory (default: packages/native/dist)",
      "  --jobs <n>           cargo parallel jobs (default: $CARGO_BUILD_JOBS, then 4)",
      "  --version <version>  BanyanCode version for the build (default: dev)",
      "  -h, --help           show this help",
    ].join("\n"),
  )
  process.exit(0)
}

const skipBuild = args.includes("--skip-build")
const appVersion = flag("version")?.trim().replace(/^v/, "")
if (appVersion !== undefined && !appVersion) {
  console.error(`--version must not be empty`)
  process.exit(2)
}
const jobs = flag("jobs") ?? process.env.CARGO_BUILD_JOBS ?? "4"
if (!/^\d+$/.test(jobs)) {
  console.error(`--jobs must be a number, got ${jobs}`)
  process.exit(2)
}

const hostTriple = HOST_TRIPLES[`${process.platform}-${process.arch}`]
const requested = flag("target") ?? hostTriple
const triple = requested ? (FRIENDLY[requested] ?? requested) : undefined
const target = TARGETS.find((entry) => entry.triple === triple)
if (!target) {
  console.error(
    `unknown --target ${requested ?? "(none)"}; expected a Rust triple or short name: ` +
      `${[...TARGETS.map((entry) => entry.triple), ...Object.keys(FRIENDLY)].join(", ")}`,
  )
  process.exit(2)
}

const native = path.resolve(import.meta.dir, "..")
const repo = path.resolve(native, "../..")
const outdir = path.resolve(native, flag("outdir") ?? "dist")
const targetDir = process.env.CARGO_TARGET_DIR ? path.resolve(native, process.env.CARGO_TARGET_DIR) : path.join(native, "target")
const built = path.join(targetDir, target.triple, "release", target.exe)
const archiveName = `banyancode-native-${target.os === "win32" ? "windows" : target.os}-${target.arch}.${target.archive}`
const output = path.join(outdir, archiveName)
const stage = path.join(outdir, "staging")

console.log(
  `banyancode-native package: target=${target.triple} jobs=${jobs} skipBuild=${skipBuild} version=${appVersion ?? "(dev)"}`,
)

if (!skipBuild) {
  const build = Bun.spawn(
    ["cargo", "build", "--release", "--locked", "-p", "banyan-app", "--target", target.triple, "-j", jobs],
    {
      cwd: native,
      stdio: ["inherit", "inherit", "inherit"],
      env: { ...process.env, ...staticRuntime(target), ...(appVersion ? { BANYANCODE_VERSION: appVersion } : {}) },
    },
  )
  const code = await build.exited
  if (code !== 0) {
    console.error(`cargo build exited ${code}`)
    process.exit(code)
  }
}

if (!existsSync(built)) {
  console.error(
    `no release binary at ${built}; run without --skip-build, or check CARGO_TARGET_DIR ` +
      `(the binary for ${target.triple} is built under <target-dir>/${target.triple}/release)`,
  )
  process.exit(2)
}

await rm(stage, { recursive: true, force: true })
await mkdir(stage, { recursive: true })
await mkdir(outdir, { recursive: true })
await Bun.write(path.join(stage, "README.txt"), README)
await copyFile(path.join(repo, "LICENSE"), path.join(stage, "LICENSE"))
await Bun.write(path.join(stage, "THIRD-PARTY-LICENSES.txt"), await thirdPartyLicenses(target))

if (target.os === "darwin") {
  await stageMacOS()
} else {
  const stagedExe = path.join(stage, target.exe)
  await copyFile(built, stagedExe)
  if (target.os === "linux") {
    await stageLinux(stagedExe)
  }
}

await rm(output, { force: true })
if (target.archive === "tar.gz") {
  await run(["tar", "-czf", output, "-C", stage, "."], stage)
} else if (process.platform === "win32") {
  await zipOnWindows(output)
} else {
  if (!Bun.which("zip")) {
    console.error("`zip` not found on PATH; install it or run this script on Windows (PowerShell Compress-Archive)")
    process.exit(2)
  }
  await run(["zip", "-X", "-q", "-r", output, "."], stage)
}

const hasher = new Bun.CryptoHasher("sha256")
hasher.update(await Bun.file(output).arrayBuffer())
const checksum = `${hasher.digest("hex")}  ${archiveName}\n`
await Bun.write(`${output}.sha256`, checksum)

const bytes = Bun.file(output).size
console.log(`  archive  ${output} (${bytes} bytes)`)
console.log(`  checksum ${output}.sha256`)
console.log(output)

type Metadata = {
  packages: {
    id: string
    name: string
    version: string
    license: string | null
    repository: string | null
    authors: string[]
    source: string | null
    manifest_path: string
  }[]
  resolve: { nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[] }
}

async function thirdPartyLicenses(target: Target): Promise<string> {
  const child = Bun.spawn(["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target.triple], {
    cwd: native,
    stdio: ["ignore", "pipe", "inherit"],
    env: process.env,
  })
  const metadata: Metadata = await new Response(child.stdout).json()
  const packages = new Map(metadata.packages.map((entry) => [entry.id, entry]))
  const nodes = new Map(metadata.resolve.nodes.map((entry) => [entry.id, entry]))
  const bundled = new Set(metadata.packages.filter((entry) => entry.name === "banyan-app").map((entry) => entry.id))
  for (const id of bundled) {
    for (const dependency of nodes.get(id)?.deps ?? []) {
      if (dependency.dep_kinds.some((entry) => entry.kind === null)) bundled.add(dependency.pkg)
    }
  }

  const crates = [...bundled]
    .flatMap((id) => packages.get(id) ?? [])
    .filter((entry) => entry.source !== null)
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))
  const list: string[] = []
  const texts = new Map<string, string[]>()
  for (const crate of crates) {
    const title = `${crate.name} ${crate.version}`
    list.push(
      [title, crate.license ?? "see its license file", crate.authors.join(", "), crate.repository ?? ""]
        .filter(Boolean)
        .join(" | "),
    )
    const directory = path.dirname(crate.manifest_path)
    const files = (await readdir(directory, { withFileTypes: true }))
      .filter((entry) => entry.isFile() && /^(licen[cs]e|copying|notice|unlicense)/i.test(entry.name))
      .map((entry) => entry.name)
      .sort()
    for (const file of files) {
      const text = (await Bun.file(path.join(directory, file)).text()).replaceAll("\r\n", "\n").trim()
      texts.set(text, [...(texts.get(text) ?? []), `${title} (${file})`])
    }
  }
  const rule = "=".repeat(78)
  return [
    "BanyanCode Native contains the crates below.",
    list.join("\n"),
    ...[...texts].map(([text, users]) => `${rule}\n${users.join("\n")}\n${rule}\n\n${text}`),
    "",
  ].join("\n\n")
}

function staticRuntime(target: Target): Record<string, string> {
  if (target.os !== "win32") return {}
  const variable = `CARGO_TARGET_${target.triple.toUpperCase().replaceAll("-", "_")}_RUSTFLAGS`
  return { [variable]: `${process.env[variable] ?? ""} -C target-feature=+crt-static`.trim() }
}

async function stageLinux(stagedExe: string) {
  await chmod(stagedExe, 0o755)
  await Bun.write(path.join(stage, "banyancode-native.desktop"), DESKTOP)
  const icon = path.join(repo, "packages", "desktop", "icons", "prod", "icon.png")
  if (!existsSync(icon)) throw new Error(`icon not found at ${icon}; a full checkout carries packages/desktop/icons/prod`)
  await copyFile(icon, path.join(stage, "banyancode-native.png"))
}

async function stageMacOS() {
  const app = path.join(stage, "BanyanCode Native.app")
  const macos = path.join(app, "Contents", "MacOS")
  const resources = path.join(app, "Contents", "Resources")
  await mkdir(macos, { recursive: true })
  await mkdir(resources, { recursive: true })
  const exe = path.join(macos, target.exe)
  await copyFile(built, exe)
  await chmod(exe, 0o755)
  const icon = path.join(repo, "packages", "desktop", "icons", "prod", "icon.icns")
  if (!existsSync(icon)) throw new Error(`icon not found at ${icon}; a full checkout carries packages/desktop/icons/prod`)
  await copyFile(icon, path.join(resources, "icon.icns"))

  const cargoToml = await Bun.file(path.join(native, "Cargo.toml")).text()
  const version = /^\s*version\s*=\s*"([^"]+)"/m.exec(cargoToml)?.[1] ?? "0.1.0"
  await Bun.write(
    path.join(app, "Contents", "Info.plist"),
    `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>BanyanCode Native</string>
  <key>CFBundleDisplayName</key>
  <string>BanyanCode Native</string>
  <key>CFBundleExecutable</key>
  <string>banyancode-desktop</string>
  <key>CFBundleIdentifier</key>
  <string>com.banyancode.native</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true />
</dict>
</plist>
`,
  )
}

async function zipOnWindows(destination: string) {
  const quote = (value: string) => `'${value.replaceAll("'", "''")}'`
  await run(
    ["powershell", "-NoProfile", "-Command", `Compress-Archive -Path ${quote(path.join(stage, "*"))} -DestinationPath ${quote(destination)} -Force`],
    stage,
  )
}

async function run(command: string[], cwd: string) {
  const child = Bun.spawn(command, { cwd, stdio: ["inherit", "inherit", "inherit"], env: process.env })
  const code = await child.exited
  if (code !== 0) throw new Error(`${command[0]} exited ${code}: ${command.join(" ")}`)
}
