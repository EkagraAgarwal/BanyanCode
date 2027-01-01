#!/usr/bin/env bun
// Build a BanyanCode dev binary (channel `dev`), for the host or a cross target.
//
//   bun script/banyancode/dev-build.ts [--target=<os-arch[-musl][-baseline]>] [--baseline]
//                                      [--outdir=<dir>] [--skip-build] [--sha=<sha>]
//                                      [--no-install-target-deps]
//
// The heavy lifting is packages/cli/script/build.ts (the upstream build
// pipeline). This wrapper contributes only what upstream does not know about:
// the BanyanCode CalVer version, the `dev` channel (which bakes a
// channel-isolated build), the `banyancode(.exe)` artifact name and the
// cross-target native-package preflight (`--os=* --cpu=* --libc=*` install, as
// CI does per runner).
//
// Output: <outdir>/dev/banyancode(.exe); the path is printed on the last line.
// `dev` builds intentionally skip the web UI bundle (`--skip-web-ui`): a smoke
// run only needs the API surface, and the Vite bundle adds minutes per build.
import { existsSync } from "node:fs"
import { copyFile, mkdir } from "node:fs/promises"
import path from "node:path"
import {
  builtExecutable,
  crossReason,
  hostTarget,
  parseBuildTarget,
  stagedExecutable,
  targetInstallCommand,
  TARGET_INSTALL_FLAGS,
  TARGET_NAMES,
  withBaseline,
  type BuildTarget,
} from "./build-target"
import { channelForVersion, readBaseVersion, resolveVersion, shortSha } from "./version"

const args = process.argv.slice(2)
const help = args.includes("--help") || args.includes("-h")
const baseline = args.includes("--baseline")
const skipBuild = args.includes("--skip-build")
const installTargetDeps = !args.includes("--no-install-target-deps")
const flag = (name: string): string | undefined => {
  const inline = args.find((arg) => arg.startsWith(`--${name}=`))
  if (inline) return inline.slice(`--${name}=`.length)
  const index = args.indexOf(`--${name}`)
  if (index === -1) return undefined
  const next = args[index + 1]
  return next !== undefined && !next.startsWith("--") ? next : undefined
}

if (help) {
  console.log(
    [
      "usage: bun script/banyancode/dev-build.ts [options]",
      "",
      "  --target <name>            build target, default the host",
      `                             (${TARGET_NAMES.join(", ")})`,
      "  --baseline                 build the no-AVX2 baseline variant (x64 only)",
      "  --outdir=<dir>             build outdir, relative to packages/cli (default: dist)",
      "  --skip-build               reuse the existing build, only restage the binary",
      "  --sha=<sha>                commit sha for the -dev.<sha7> suffix (default: git HEAD)",
      "  --no-install-target-deps   skip the automatic bun install for a cross target (on by default: install)",
      "  -h, --help                 show this help",
    ].join("\n"),
  )
  process.exit(0)
}

const repo = path.resolve(import.meta.dir, "../..")
const cli = path.join(repo, "packages", "cli")
const outdir = flag("outdir") ?? "dist"
const base = await readBaseVersion()
const workspaceManifests = [path.join(cli, "package.json"), path.join(repo, "packages", "core", "package.json")]

const host = hostTarget()
const requested = flag("target")
const parsed = requested === undefined ? host : parseBuildTarget(requested)
if (!parsed) {
  console.error(`unknown --target ${requested}; expected one of: ${TARGET_NAMES.join(", ")}`)
  process.exit(2)
}
if (baseline && !parsed.name.includes("-x64")) {
  console.error(`--baseline only applies to x64 targets (target: ${parsed.name})`)
  process.exit(2)
}
const target = baseline ? withBaseline(parsed) : parsed
const cross = crossReason(target, host)
const executable = builtExecutable(target)
const built = path.join(cli, outdir, `cli-${target.name}`, "bin", executable)
const staging = path.join(cli, outdir, "dev")
const output = path.join(staging, stagedExecutable(target))

if (cross && skipBuild) {
  console.error(`--skip-build can only restage a binary this host can run (${target.name} is ${cross})`)
  process.exit(2)
}

// `--skip-build` restages the binary that is already there. Its version is the
// one baked into that binary, not the (possibly newer) working-tree HEAD: other
// commits moving HEAD must not relabel a build that was compiled earlier.
const baked = skipBuild ? await bakedVersion(built) : undefined
const version = baked?.version ?? resolveVersion({ channel: "dev", base, sha: flag("sha") })
const sha = baked?.sha ?? shortSha(flag("sha"))
const channel = channelForVersion(version)

console.log(`banyancode dev build`)
console.log(`  version: ${version}`)
console.log(`  channel: ${channel}`)
console.log(`  target:  ${target.name}`)
console.log(`  host:    ${host.name}`)
if (cross) console.log(`  cross:   ${cross}`)
console.log(`  outdir:  ${path.join(cli, outdir)}`)

if (!skipBuild && cross) await ensureTargetNatives(target)

if (!skipBuild) {
  // process.execPath keeps the pinned Bun (1.4.4) instead of whatever `bun`
  // resolves to on PATH.
  const build = Bun.spawn(
    [
      process.execPath,
      path.join(cli, "script", "build.ts"),
      "--single",
      "--skip-install",
      "--skip-web-ui",
      `--outdir=${outdir}`,
    ],
    {
      cwd: cli,
      stdio: ["inherit", "inherit", "inherit"],
      env: {
        ...process.env,
        OPENCODE_VERSION: version,
        OPENCODE_CHANNEL: channel,
        OPENCODE_TARGET: target.name,
        // Never let a shell-level release flag leak into a dev build.
        OPENCODE_RELEASE: "false",
      },
    },
  )
  const code = await build.exited
  if (code !== 0) {
    console.error(`build.ts exited ${code}`)
    process.exit(code)
  }
} else if (!existsSync(built)) {
  console.error(`--skip-build but no build at ${built}`)
  process.exit(2)
}

await mkdir(staging, { recursive: true })
await copyFile(built, output)
const stat = await Bun.file(output).stat()
await Bun.write(
  path.join(staging, "build.json"),
  `${JSON.stringify({ version, channel, target: target.name, sha, bytes: stat?.size ?? 0 }, null, 2)}\n`,
)

console.log(`  binary:  ${output}`)
console.log(output)

/**
 * The version and dev sha baked into an existing build (`--skip-build`), read
 * from the binary itself.
 */
async function bakedVersion(file: string): Promise<{ version: string; sha?: string }> {
  if (!existsSync(file)) throw new Error(`--skip-build but no build at ${file}`)
  const proc = Bun.spawn([file, "--version"], { stdout: "pipe", stderr: "pipe" })
  const text = `${await new Response(proc.stdout).text()}${await new Response(proc.stderr).text()}`
  await proc.exited
  const version = /\d{2}\.\d{1,2}\.\d+(?:-[0-9a-z.]+)?/.exec(text)?.[0]
  if (!version) throw new Error(`cannot read the version from ${file}: ${text.trim()}`)
  const sha = /-dev\.([0-9a-z]{7})/.exec(version)?.[1]
  return sha === undefined ? { version } : { version, sha }
}

/**
 * A cross target needs native optional packages bun install skipped for this
 * platform (`@opencode/pty-linux-arm64-gnu`, `@opentui/core-linux-arm64`, ...).
 * Install them with a widened platform filter, or print the command and stop.
 */
async function ensureTargetNatives(target: BuildTarget): Promise<void> {
  const missing = missingNatives(target)
  if (missing.length === 0) return

  const command = targetInstallCommand()
  console.log(`[dev-build] missing native packages for ${target.name}: ${missing.join(", ")}`)
  if (!installTargetDeps) {
    console.error(`[dev-build] --no-install-target-deps: run this from the repository root, then build again:\n  ${command}`)
    process.exit(2)
  }

  console.log(`[dev-build] installing every platform's optional native packages (adds ${target.name}'s, keeps the host's)`)
  const install = Bun.spawn([process.execPath, "install", ...TARGET_INSTALL_FLAGS], {
    cwd: repo,
    stdio: ["inherit", "inherit", "inherit"],
    env: process.env,
  })
  const code = await install.exited
  if (code !== 0) {
    console.error(`[dev-build] bun install exited ${code}; run this from the repository root instead:\n  ${command}`)
    process.exit(code)
  }

  const still = missingNatives(target)
  if (still.length > 0) {
    console.error(`[dev-build] bun install did not provide: ${still.join(", ")}`)
    console.error(`[dev-build] install them by hand, then build again:\n  ${command}`)
    process.exit(2)
  }
}

/**
 * Missing target native packages, resolved in a fresh process: Bun caches
 * failed module resolutions for the lifetime of a process, so this one cannot
 * see packages a `bun install` child just added.
 */
function missingNatives(target: BuildTarget): string[] {
  const check = Bun.spawnSync(
    [process.execPath, path.join(import.meta.dir, "native-check.ts"), target.name, ...workspaceManifests],
    { stdout: "pipe", stderr: "pipe" },
  )
  if (check.exitCode !== 0) {
    console.error(`[dev-build] cannot check the target native packages: ${check.stderr.toString().trim()}`)
    process.exit(2)
  }
  return JSON.parse(check.stdout.toString()) as string[]
}
