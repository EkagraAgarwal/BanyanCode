import { mkdir, mkdtemp, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"

/**
 * Real-git fixtures for the guard tests. Every helper spawns the installed
 * `git`, so the tests exercise the same plumbing the product uses.
 */

export interface CommandResult {
  readonly stdout: string
  readonly stderr: string
  readonly code: number
}

export const runCommand = async (
  cwd: string,
  command: readonly string[],
  env?: Record<string, string>,
): Promise<CommandResult> => {
  const proc = Bun.spawn([...command], {
    cwd,
    env: { ...process.env, ...env },
    stdout: "pipe",
    stderr: "pipe",
  })
  const [stdout, stderr, code] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ])
  return { stdout, stderr, code }
}

export const runGit = async (cwd: string, args: readonly string[], env?: Record<string, string>) => {
  const result = await runCommand(cwd, ["git", ...args], env)
  if (result.code !== 0) throw new Error(`git ${args.join(" ")} exited ${result.code}: ${result.stderr.trim()}`)
  return result.stdout
}

export const writeFiles = async (root: string, files: Record<string, string>) => {
  await Promise.all(
    Object.entries(files).map(async ([file, content]) => {
      const target = join(root, file)
      await mkdir(dirname(target), { recursive: true })
      await writeFile(target, content, "utf8")
    }),
  )
}

/** A temp git repo whose single commit contains `files`. */
export const makeRepo = async (files: Record<string, string>) => {
  const root = await mkdtemp(join(tmpdir(), "banyancode-guard-repo-"))
  await runGit(root, ["init", "-q"])
  // A global core.autocrlf=true (common on Windows) would rewrite worktree checkouts to CRLF.
  await runGit(root, ["config", "core.autocrlf", "false"])
  await writeFiles(root, files)
  await runGit(root, ["add", "-A"])
  await runGit(root, [
    "-c",
    "user.name=Guard Test",
    "-c",
    "user.email=guard@test.invalid",
    "commit",
    "-q",
    "-m",
    "fixture commit",
  ])
  return root
}

export const head = async (root: string) => (await runGit(root, ["rev-parse", "HEAD"])).trim()

export const tempDir = (prefix: string) => mkdtemp(join(tmpdir(), prefix))
