/**
 * Build targets for `script/banyancode/dev-build.ts`.
 *
 * `--target` takes the same suffix as `OPENCODE_TARGET` in
 * packages/cli/script/build.ts (`linux-arm64`, `linux-x64-baseline-musl`, ...).
 * PLATFORMS mirrors build.ts's `allTargets` list, so validating a target here
 * validates it against the targets build.ts knows.
 */
import { existsSync } from "node:fs"
import { createRequire } from "node:module"
import { PLATFORMS, type Platform } from "./platforms"

export type BuildTarget = {
  /** Canonical suffix build.ts understands, e.g. `linux-x64-musl`. */
  readonly name: string
  readonly os: Platform["os"]
  readonly cpu: Platform["cpu"]
  /** Only Linux has a libc variant; an absent `abi` is glibc. */
  readonly abi?: "musl"
  /** The no-AVX2 variant Bun compiles into a `-baseline` target. */
  readonly baseline: boolean
}

const fromPlatform = (entry: Platform): BuildTarget => ({
  name: entry.target,
  os: entry.os,
  cpu: entry.cpu,
  ...(entry.target.includes("-musl") ? { abi: "musl" as const } : {}),
  baseline: entry.target.includes("-baseline"),
})

export const BUILD_TARGETS: readonly BuildTarget[] = PLATFORMS.map(fromPlatform)

export const TARGET_NAMES: readonly string[] = BUILD_TARGETS.map((entry) => entry.name)

/** Parse a `--target` value; `undefined` when build.ts does not know it. */
export const parseBuildTarget = (value: string): BuildTarget | undefined =>
  BUILD_TARGETS.find((entry) => entry.name === value.trim())

const muslHost = (platform: NodeJS.Platform): boolean =>
  platform === "linux" && existsSync("/etc/alpine-release")

/** The build-target spelling (`windows`, not `win32`). */
const osName = (target: BuildTarget): string => (target.os === "win32" ? "windows" : target.os)

/** The target this machine builds natively. */
export const hostTarget = (
  platform: NodeJS.Platform = process.platform,
  arch: string = process.arch,
  musl: boolean = muslHost(platform),
): BuildTarget => {
  const os =
    platform === "win32" ? "windows" : platform === "linux" ? "linux" : platform === "darwin" ? "darwin" : undefined
  if (!os) throw new Error(`unsupported host platform: ${platform}`)
  const cpu = arch === "arm64" ? "arm64" : arch === "x64" ? "x64" : undefined
  if (!cpu) throw new Error(`unsupported host architecture: ${arch}`)
  const target = parseBuildTarget(`${os}-${cpu}${os === "linux" && musl ? "-musl" : ""}`)
  if (!target) throw new Error(`no build target for the host: ${os}-${cpu}`)
  return target
}

/** `--baseline` on a target: x64 only, with the suffix before the libc (`linux-x64-baseline-musl`). */
export const withBaseline = (target: BuildTarget): BuildTarget => {
  if (target.cpu !== "x64") throw new Error(`--baseline only applies to x64 targets (${target.name})`)
  if (target.baseline) return target
  const name = `${osName(target)}-${target.cpu}-baseline${target.abi === undefined ? "" : `-${target.abi}`}`
  const baseline = parseBuildTarget(name)
  if (!baseline) throw new Error(`no baseline target for ${target.name}`)
  return baseline
}

/**
 * Why `target` cannot be built with this host's native packages, or `undefined`
 * for a host build. libc counts as cross: a musl target needs the musl native
 * packages even on a Linux host with the same CPU.
 */
export const crossReason = (target: BuildTarget, host: BuildTarget): string | undefined => {
  if (target.os !== host.os) return `target ${osName(target)} differs from the host ${osName(host)}`
  if (target.cpu !== host.cpu) return `target ${target.cpu} differs from the host ${host.cpu}`
  const libc = target.abi ?? "glibc"
  const hostLibc = host.abi ?? "glibc"
  if (target.os === "linux" && libc !== hostLibc) return `target libc ${libc} differs from the host ${hostLibc}`
  return undefined
}

export type NativePackage = {
  /** npm package whose absence fails the build (or the shipped binary) for the target. */
  readonly name: string
  /** Direct dependency that owns the optional package's install tree. */
  readonly parent: string
}

/**
 * The per-platform native packages build.ts needs for a target:
 * - pty: `resolveOpencodePty` reads and hashes the binary (`...-gnu`/`-musl` on Linux)
 * - opentui: the core package's own optional platform binding (`-musl` on musl Linux)
 * - parcel: the watcher binding build.ts injects into the artifact (`-glibc`/`-musl` on Linux)
 */
export const targetNativePackages = (target: BuildTarget): readonly NativePackage[] => {
  const libc = target.abi === "musl" ? "musl" : "glibc"
  return [
    {
      name: `@opencode/pty-${target.os}-${target.cpu}${target.os === "linux" ? `-${libc === "musl" ? "musl" : "gnu"}` : ""}`,
      parent: "@opencode/pty",
    },
    {
      name: `@opentui/core-${target.os}-${target.cpu}${target.os === "linux" && libc === "musl" ? "-musl" : ""}`,
      parent: "@opentui/core",
    },
    {
      name: `@parcel/watcher-${target.os}-${target.cpu}${target.os === "linux" ? `-${libc}` : ""}`,
      parent: "@parcel/watcher",
    },
  ]
}

export const missingNativePackages = (
  packages: readonly NativePackage[],
  installed: (item: NativePackage) => boolean,
): NativePackage[] => packages.filter((item) => !installed(item))

/** Resolve `specifier` from a package (its `package.json` path); `undefined` when it is not installed. */
export const resolveFrom = (from: string, specifier: string): string | undefined => {
  try {
    return createRequire(from).resolve(specifier)
  } catch {
    return undefined
  }
}

/**
 * Whether a target native package is installed, resolved beside the dependency
 * that owns it, exactly as build.ts resolves it (`@opencode/pty` from core,
 * `@opentui/core` and `@parcel/watcher` from cli). `roots` are the `package.json`
 * paths of the workspaces that depend on those parents.
 */
export const nativeInstalled = (item: NativePackage, roots: readonly string[]): boolean =>
  roots.some((root) => {
    const owner = resolveFrom(root, `${item.parent}/package.json`)
    if (owner === undefined) return false
    return resolveFrom(owner, `${item.name}/package.json`) !== undefined
  })

/**
 * Bun widens its optional-dependency platform filter instead of replacing it,
 * so `--os=* --cpu=* --libc=*` ADDS the target's native packages and keeps the
 * host's. `--no-save` leaves package.json and bun.lock untouched: the extra
 * packages are only needed on this machine, for this build.
 */
export const TARGET_INSTALL_FLAGS = ["--os=*", "--cpu=*", "--libc=*", "--no-save"] as const

/** The command to print when the automatic install is disabled. */
export const targetInstallCommand = (bun = "bun"): string =>
  [bun, "install", '--os="*"', '--cpu="*"', '--libc="*"', "--no-save"].join(" ")

/** The executable build.ts writes into `cli-<target>/bin`. */
export const builtExecutable = (target: BuildTarget): string => (target.os === "win32" ? "opencode.exe" : "opencode")

/** The staged dev artifact name; only a Windows target gets the `.exe`. */
export const stagedExecutable = (target: BuildTarget): string =>
  target.os === "win32" ? "banyancode.exe" : "banyancode"
