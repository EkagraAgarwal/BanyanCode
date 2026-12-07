#!/usr/bin/env bun
// Print, as JSON, the target's native packages that are not installed.
//
//   bun script/banyancode/native-check.ts <target> <workspace package.json>...
//
// This runs as its own process on purpose: Bun caches failed module
// resolutions for the lifetime of a process, so the process that just ran
// `bun install` cannot resolve what the install added. dev-build.ts calls this
// before and after installing a cross target's native packages.
import { missingNativePackages, nativeInstalled, parseBuildTarget, targetNativePackages } from "./build-target"

const [name, ...roots] = process.argv.slice(2)
const target = name === undefined ? undefined : parseBuildTarget(name)
if (!target || roots.length === 0) {
  console.error("usage: bun script/banyancode/native-check.ts <target> <workspace package.json>...")
  process.exit(2)
}

console.log(
  JSON.stringify(
    missingNativePackages(targetNativePackages(target), (item) => nativeInstalled(item, roots)).map((item) => item.name),
  ),
)
