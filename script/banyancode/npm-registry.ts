export * as NpmRegistry from "./npm-registry"

import { $ } from "bun"
import path from "node:path"

export interface Package {
  readonly name: string
  readonly version: string
}

/** npm lists an accepted upload only after processing it, which took 8 minutes for 26.12.5. */
const VISIBLE_TIMEOUT_MS = 20 * 60_000
const VISIBLE_INTERVAL_MS = 10_000

export async function isVisible(entry: Package): Promise<boolean> {
  return (await $`npm view ${entry.name}@${entry.version} version`.nothrow().quiet()).exitCode === 0
}

/**
 * Uploads a tarball. npm retries an upload whose response was lost and then
 * reports its own first attempt as a conflict, so "this version already
 * exists" counts as uploaded. Callers confirm it with `waitUntilVisible`.
 */
export async function upload(entry: Package, archive: string, tag: string): Promise<"uploaded" | "already uploaded"> {
  const result = await $`npm publish ${archive} --access public --tag ${tag}`
    .cwd(path.dirname(archive))
    .nothrow()
    .quiet()
  if (result.exitCode === 0) return "uploaded"
  const output = result.stderr.toString()
  if (/cannot publish over (the )?previously (staged|published) version/i.test(output)) return "already uploaded"
  throw new Error(`npm publish ${entry.name}@${entry.version} failed:\n${output}`)
}

export async function waitUntilVisible(
  entries: readonly Package[],
  options: { readonly timeoutMs?: number; readonly intervalMs?: number } = {},
): Promise<void> {
  const deadline = Date.now() + (options.timeoutMs ?? VISIBLE_TIMEOUT_MS)
  let missing = entries
  while (true) {
    const visible = await Promise.all(missing.map(isVisible))
    missing = missing.filter((_, index) => !visible[index])
    if (missing.length === 0) return
    const names = missing.map((entry) => `${entry.name}@${entry.version}`).join(", ")
    if (Date.now() >= deadline) throw new Error(`npm accepted but does not list yet: ${names}. Re-run to continue.`)
    console.log(`  waiting for npm to list ${names}`)
    await Bun.sleep(options.intervalMs ?? VISIBLE_INTERVAL_MS)
  }
}
