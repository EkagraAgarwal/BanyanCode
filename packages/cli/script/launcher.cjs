#!/usr/bin/env node
// BanyanCode npm launcher, shipped as the umbrella package's bin/banyancode.
//
// npm on Windows writes its .cmd/.ps1 shims from this file's shebang when it
// links bins, which happens before postinstall runs, so the shebang must name
// a program Windows has: a `#!/bin/sh` launcher left every Windows shim calling
// /bin/sh even after postinstall installed the real executable.
//
// On POSIX, postinstall replaces this file with the platform binary, so it
// only runs when install scripts were skipped (npm 11 without an allow-list,
// Bun and pnpm by default). On Windows it always runs: postinstall puts the
// executable beside it as bin/banyancode.exe.
const childProcess = require("node:child_process")
const fs = require("node:fs")
const path = require("node:path")
const url = require("node:url")

main().catch((error) => {
  console.error(error instanceof Error ? error.message : String(error))
  process.exit(1)
})

async function main() {
  const child = childProcess.spawn(await resolveBinary(), process.argv.slice(2), { stdio: "inherit" })
  // The terminal sends Ctrl+C to the whole process group; the binary decides what it means.
  process.on("SIGINT", () => {})
  for (const signal of ["SIGTERM", "SIGHUP"]) process.on(signal, () => child.kill(signal))
  child.on("error", (error) => {
    console.error(`BanyanCode: could not start ${child.spawnfile}: ${error.message}`)
    process.exit(1)
  })
  child.on("exit", (code, signal) => {
    if (!signal) process.exit(code ?? 1)
    process.removeAllListeners(signal)
    process.kill(process.pid, signal)
  })
}

async function resolveBinary() {
  const installed = path.join(__dirname, "banyancode.exe")
  if (process.platform === "win32" && fs.existsSync(installed)) return installed
  const postinstall = path.join(__dirname, "..", "postinstall.mjs")
  if (!fs.existsSync(postinstall)) throw new Error(`BanyanCode: ${postinstall} is missing; reinstall the banyancode package.`)
  // Resolving writes nothing, so a root-owned global prefix is fine.
  const resolver = await import(url.pathToFileURL(postinstall).href)
  return resolver.resolveInstalledBinary()
}
