#!/usr/bin/env node

import childProcess from "node:child_process"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath, pathToFileURL } from "node:url"

const directory = path.dirname(fileURLToPath(import.meta.url))
const require = createRequire(import.meta.url)
const packageJson = JSON.parse(fs.readFileSync(path.join(directory, "package.json"), "utf8"))
const command = Object.keys(packageJson.bin ?? {})[0]
if (!command) throw new Error("BanyanCode package does not declare a binary")
const sourceCommand = packageJson.opencodeSourceBinary ?? command

const platform = { darwin: "darwin", linux: "linux", win32: "windows" }[os.platform()] ?? os.platform()
const nodeArch = { x64: "x64", arm64: "arm64", arm: "arm" }[os.arch()] ?? os.arch()
// x64 Node runs emulated on Windows ARM64, but PROCESSOR_IDENTIFIER still names the host CPU.
const arch =
  platform === "windows" && nodeArch === "x64" && process.env.PROCESSOR_IDENTIFIER?.startsWith("ARM")
    ? "arm64"
    : nodeArch
// Windows cannot spawn npm's .cmd shim directly, so reuse the npm CLI that runs this script.
const npm = process.env.npm_execpath?.endsWith("npm-cli.js") ? [process.execPath, process.env.npm_execpath] : ["npm"]
const sourceBinary = platform === "windows" ? `${sourceCommand}.exe` : sourceCommand
// The codegraph indexer prefers the native sidecar and falls back to the
// TypeScript parsers when it is missing, so this copy is best-effort: an older
// platform package without the sidecar still installs a working CLI.
const sidecarName = platform === "windows" ? "banyan-indexer.exe" : "banyan-indexer"
// A bin entry without .exe is a Node launcher (bin/banyancode): npm's Windows shim runs it through node,
// so the executable goes beside it there; on POSIX the binary replaces the launcher for a direct exec.
const binEntry = packageJson.bin[command]
const targetBinary = path.resolve(
  directory,
  platform === "windows" && !binEntry.endsWith(".exe") ? `${binEntry}.exe` : binEntry,
)
const targetSidecar = path.join(path.dirname(targetBinary), sidecarName)
const dependencies = packageJson.optionalDependencies ?? {}

function supportsAvx2() {
  if (arch !== "x64") return false
  if (platform === "linux") {
    try {
      return /(^|\s)avx2(\s|$)/i.test(fs.readFileSync("/proc/cpuinfo", "utf8"))
    } catch {
      return false
    }
  }
  if (platform === "darwin") {
    try {
      const result = childProcess.spawnSync("sysctl", ["-n", "hw.optional.avx2_0"], {
        encoding: "utf8",
        timeout: 1500,
      })
      return result.status === 0 && (result.stdout || "").trim() === "1"
    } catch {
      return false
    }
  }
  if (platform === "windows") {
    const script =
      '(Add-Type -MemberDefinition "[DllImport(""kernel32.dll"")] public static extern bool IsProcessorFeaturePresent(int ProcessorFeature);" -Name Kernel32 -Namespace Win32 -PassThru)::IsProcessorFeaturePresent(40)'
    for (const executable of ["powershell.exe", "pwsh.exe", "pwsh", "powershell"]) {
      try {
        const result = childProcess.spawnSync(executable, ["-NoProfile", "-NonInteractive", "-Command", script], {
          encoding: "utf8",
          timeout: 3000,
          windowsHide: true,
        })
        if (result.status !== 0) continue
        const output = (result.stdout || "").trim().toLowerCase()
        if (output === "true" || output === "1") return true
        if (output === "false" || output === "0") return false
      } catch {
        continue
      }
    }
  }
  return false
}

function isMusl() {
  if (platform !== "linux") return false
  try {
    if (fs.existsSync("/etc/alpine-release")) return true
    const result = childProcess.spawnSync("ldd", ["--version"], { encoding: "utf8" })
    return `${result.stdout || ""}${result.stderr || ""}`.toLowerCase().includes("musl")
  } catch {
    return false
  }
}

/**
 * Platform packages to try, best first. Exported so the test suite can pin the
 * glibc/musl and AVX2/baseline order without running an install.
 */
export function packageNamesFor(input) {
  const base = Object.keys(input.dependencies).find((name) => name.endsWith(`-${input.platform}-${input.arch}`))
  if (!base) {
    throw new Error(
      `BanyanCode does not provide a binary for ${input.platform}-${input.arch}. ` +
        `Expected a banyancode-${input.platform}-${input.arch} optional dependency; ` +
        `reinstall with optional dependencies enabled: npm install -g banyancode`,
    )
  }
  const baseline = input.arch === "x64" && !input.avx2
  const names =
    input.platform === "linux"
      ? input.musl
        ? input.arch === "x64"
          ? baseline
            ? [`${base}-baseline-musl`, `${base}-musl`, `${base}-baseline`, base]
            : [`${base}-musl`, `${base}-baseline-musl`, base, `${base}-baseline`]
          : [`${base}-musl`, base]
        : input.arch === "x64"
          ? baseline
            ? [`${base}-baseline`, base, `${base}-baseline-musl`, `${base}-musl`]
            : [base, `${base}-baseline`, `${base}-musl`, `${base}-baseline-musl`]
          : [base, `${base}-musl`]
      : input.arch === "x64"
        ? baseline
          ? [`${base}-baseline`, base]
          : [base, `${base}-baseline`]
        : [base]
  // Windows 11 on ARM64 can still run the x64 binary under emulation when the native one fails.
  const x64 = base.replace(/-arm64$/, "-x64")
  const emulated = input.platform === "windows" && input.arch === "arm64" ? [`${x64}-baseline`, x64] : []
  return [...names, ...emulated].filter((name) => input.dependencies[name])
}

export function packageNames() {
  return packageNamesFor({
    platform,
    arch,
    dependencies,
    musl: platform === "linux" && isMusl(),
    avx2: arch === "x64" && supportsAvx2(),
  })
}

/**
 * The platform binary a script-blocked install should run. Unlike `main()` this
 * writes nothing: it only resolves an already installed package, so the npm
 * launcher can use it without write access to a root-owned prefix.
 */
export function resolveInstalledBinary() {
  const names = packageNames()
  const reasons = []
  for (const name of names) {
    try {
      const binary = resolveBinary(name)
      if (fs.existsSync(binary)) return binary
      reasons.push(`${name} has no bin/${sourceBinary}`)
    } catch (error) {
      // Module resolution appends a multi-line require stack; only the reason matters.
      reasons.push((error instanceof Error ? error.message : String(error)).split("\n")[0])
    }
  }
  throw new Error(
    `BanyanCode has no installed binary for ${platform}-${arch}. ` +
      `Expected ${names.map((name) => JSON.stringify(name)).join(" or ")} as an optional dependency` +
      `${reasons.length > 0 ? ` (${reasons.join("; ")})` : ""}. ` +
      `Reinstall with optional dependencies enabled: npm install -g banyancode`,
  )
}

function linkOrCopy(source, destination) {
  fs.mkdirSync(path.dirname(destination), { recursive: true })
  if (fs.existsSync(destination)) {
    try {
      fs.unlinkSync(destination)
    } catch {}
  }
  try {
    fs.linkSync(source, destination)
  } catch {
    fs.copyFileSync(source, destination)
  }
  fs.chmodSync(destination, 0o755)
}

function copyBinary(source) {
  if (!fs.existsSync(source)) throw new Error(`Binary not found at ${source}`)
  linkOrCopy(source, targetBinary)
  // Best-effort: keep the sidecar beside the executable so the indexer finds it
  // through `dirname(process.execPath)` without an extra lookup.
  const sourceSidecar = path.join(path.dirname(source), sidecarName)
  if (fs.existsSync(sourceSidecar)) {
    linkOrCopy(sourceSidecar, targetSidecar)
    return
  }
  console.warn(`BanyanCode: no native indexer sidecar in ${path.dirname(source)}; the codegraph will use the TypeScript parsers.`)
}

function resolveBinary(name) {
  const packagePath = require.resolve(`${name}/package.json`)
  // Package managers keep an older platform package when the matching version is not yet on the registry,
  // which would silently install the previous release under the new launcher.
  const version = JSON.parse(fs.readFileSync(packagePath, "utf8")).version
  if (version !== dependencies[name]) throw new Error(`${name} is ${version}, expected ${dependencies[name]}`)
  return path.join(path.dirname(packagePath), "bin", sourceBinary)
}

function installPackage(name) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "banyancode-install-"))
  try {
    const result = childProcess.spawnSync(
      npm[0],
      [
        ...npm.slice(1),
        "install",
        "--ignore-scripts",
        "--no-save",
        "--loglevel=error",
        // npm rejects a package built for another CPU, such as arm64 under emulated x64 Node, unless forced.
        ...(name.includes(`-${platform}-${nodeArch}`) ? [] : ["--force"]),
        "--prefix",
        temp,
        `${name}@${dependencies[name]}`,
      ],
      { stdio: "inherit", windowsHide: true },
    )
    if (result.status !== 0) return false
    copyBinary(path.join(temp, "node_modules", name, "bin", sourceBinary))
    return true
  } finally {
    fs.rmSync(temp, { recursive: true, force: true })
  }
}

function verifyBinary() {
  return (
    childProcess.spawnSync(targetBinary, ["--version"], {
      stdio: "ignore",
      windowsHide: true,
    }).status === 0
  )
}

/**
 * Brings the app the Windows setup program installed to this version too. The binary does the work and
 * answers at once when there is no such app. It must never fail the npm install: the app also updates itself.
 */
function updateInstalledApp() {
  if (platform !== "windows") return
  childProcess.spawnSync(targetBinary, ["desktop", "--update", packageJson.version], {
    stdio: "ignore",
    windowsHide: true,
    timeout: 180_000,
  })
}

function main() {
  const names = packageNames()
  for (const name of names) {
    try {
      copyBinary(resolveBinary(name))
      if (verifyBinary()) return updateInstalledApp()
    } catch {
      if (installPackage(name) && verifyBinary()) return updateInstalledApp()
    }
  }

  throw new Error(
    `Failed to install BanyanCode. Try manually installing ${names.map((name) => JSON.stringify(name)).join(" or ")}.`,
  )
}

function invokedDirectly() {
  const entry = process.argv[1]
  if (entry === undefined) return false
  try {
    return import.meta.url === pathToFileURL(fs.realpathSync(entry)).href
  } catch {
    return false
  }
}

// `--print-binary` prints the platform binary's path without writing anything,
// the same resolution the packaged launcher (launcher.cjs) imports when npm,
// Bun or pnpm skipped this script.
if (invokedDirectly()) {
  try {
    if (process.argv.includes("--print-binary")) console.log(resolveInstalledBinary())
    else main()
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error))
    process.exit(1)
  }
}
