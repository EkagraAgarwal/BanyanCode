import { lstat, readdir, readlink } from "node:fs/promises"
import { homedir } from "node:os"
import { join, resolve } from "node:path"

export const root = resolve(import.meta.dir, "../inferframe")
export const template = join(root, "template")
export const releaseSeed = "20260520"
export const excluded = new Set([".git", "build"])

export function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {}
}

export function id(value: unknown): value is string {
  return typeof value === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/.test(value)
}

export function arm(value: unknown): value is "cn" | "us" {
  return value === "cn" || value === "us"
}

export function outPath(value: string) {
  return value.startsWith("~/") ? resolve(homedir(), value.slice(2)) : resolve(value)
}

export async function json(file: string): Promise<unknown> {
  return Bun.file(file).json()
}

export async function writeJson(file: string, value: unknown) {
  await Bun.write(file, JSON.stringify(value, null, 2) + "\n")
}

export function command(argv: string[], options: { cwd?: string; env?: Record<string, string> } = {}) {
  const proc = Bun.spawnSync(argv, { ...options, stdout: "pipe", stderr: "pipe", timeout: 120_000 })
  if (!proc.success) throw new Error(`${argv[0]} (exit ${proc.exitCode}): ${proc.stderr.toString().trim()}`)
  return proc.stdout.toString()
}

export async function tree(dir: string, prefix = ""): Promise<string[]> {
  const entries = await readdir(join(dir, prefix), { withFileTypes: true })
  const paths = await Promise.all(
    entries
      .filter((entry) => !excluded.has(entry.name))
      .map((entry) => {
        const path = join(prefix, entry.name)
        return entry.isDirectory() ? tree(dir, path) : [path]
      }),
  )
  return paths.flat().sort()
}

export async function fingerprint(dir: string) {
  return Object.fromEntries(
    await Promise.all(
      (await tree(dir)).map(async (path) => {
        const file = join(dir, path)
        const stat = await lstat(file)
        if (stat.isSymbolicLink()) return [path, `link:${await readlink(file)}`]
        if (!stat.isFile()) return [path, `special:${stat.mode}`]
        const hash = new Bun.CryptoHasher("sha256")
        for await (const chunk of Bun.file(file).stream()) hash.update(chunk)
        return [path, `file:${stat.mode & 0o111}:${hash.digest("hex")}`]
      }),
    ),
  )
}

export const systemPath = "/usr/local/bin:/usr/bin:/bin"

export function shellQuote(value: string) {
  return `'${value.replaceAll("'", "'\\''")}'`
}
