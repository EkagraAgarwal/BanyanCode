import { Effect } from "effect"
import { mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { DEFAULT_PROTECTED_GLOBS } from "../config/schema.js"

/**
 * Git plumbing for guard mode. Every operation leaves the user's branch, index
 * and working tree untouched: the candidate is frozen through a throwaway index
 * into a commit object held by a private ref, and verification runs in a
 * detached worktree of that commit.
 */

export class GitError extends Error {
  constructor(
    readonly args: readonly string[],
    readonly code: number,
    readonly stderr: string,
  ) {
    super(`git ${args.join(" ")} exited ${code}: ${stderr.trim().slice(0, 500)}`)
  }
}

export const git = (cwd: string, args: readonly string[], env?: Record<string, string>) =>
  Effect.tryPromise({
    try: async () => {
      const proc = Bun.spawn(["git", ...args], {
        cwd,
        env: { ...process.env, ...env, GIT_TERMINAL_PROMPT: "0" },
        stdout: "pipe",
        stderr: "pipe",
      })
      const [stdout, stderr, code] = await Promise.all([
        new Response(proc.stdout).text(),
        new Response(proc.stderr).text(),
        proc.exited,
      ])
      if (code !== 0) throw new GitError(args, code, stderr)
      return stdout
    },
    catch: (error) => (error instanceof GitError ? error : new GitError(args, -1, String(error))),
  })

export const revParse = (cwd: string, rev: string) =>
  git(cwd, ["rev-parse", "--verify", `${rev}^{commit}`]).pipe(Effect.map((out) => out.trim()))

/**
 * Snapshot tracked and untracked (non-ignored) files as a commit whose parent is
 * HEAD, without touching the real index. The private ref keeps the object alive
 * for later inspection and for binding the verdict to the exact revision.
 */
export const freeze = (root: string, guardID: string) =>
  Effect.acquireUseRelease(
    Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "banyancode-guard-index-"))),
    (dir) =>
      Effect.gen(function* () {
        const env = { GIT_INDEX_FILE: path.join(dir, "index") }
        const head = yield* revParse(root, "HEAD")
        yield* git(root, ["read-tree", head], env)
        yield* git(root, ["add", "-A", "--", "."], env)
        const tree = (yield* git(root, ["write-tree"], env)).trim()
        const commit = (yield* git(
          root,
          ["-c", "user.name=BanyanCode guard", "-c", "user.email=guard@banyancode.invalid", "commit-tree", tree, "-p", head, "-m", `guard candidate ${guardID}`],
          env,
        )).trim()
        yield* git(root, ["update-ref", `refs/banyancode/guard/${guardID}`, commit])
        return { head, tree, commit }
      }),
    (dir) => Effect.promise(() => rm(dir, { recursive: true, force: true })),
  )

export interface ChangedFile {
  readonly status: string
  readonly path: string
}

export const changedFiles = (root: string, base: string, candidate: string) =>
  git(root, ["diff", "--name-status", "--no-renames", "-z", base, candidate]).pipe(
    Effect.map((out) => {
      const fields = out.split("\0").filter((field) => field.length > 0)
      return Array.from({ length: Math.floor(fields.length / 2) }, (_, index) => ({
        status: fields[index * 2]!,
        path: fields[index * 2 + 1]!,
      }))
    }),
  )

export const diffText = (root: string, base: string, candidate: string, maxChars: number) =>
  git(root, ["diff", "--no-color", "--stat", "--patch", base, candidate]).pipe(
    Effect.map((out) => (out.length <= maxChars ? out : `${out.slice(0, maxChars)}\n… diff truncated at ${maxChars} characters; inspect it with git in the worktree.`)),
  )

export const matchesAny = (file: string, globs: readonly string[]) =>
  globs.some((glob) => new Bun.Glob(glob).match(file))

/** The configured globs, or the test-protecting defaults when the setting is unset. `[]` means protect nothing. */
export const protectedGlobs = (globs: readonly string[] | undefined): readonly string[] =>
  globs ?? DEFAULT_PROTECTED_GLOBS

/**
 * Existing protected files the candidate modified or deleted. Added files are
 * allowed (new tests are welcome); only editing or removing a trusted file is
 * tampering.
 */
export const tamperedProtected = (files: readonly ChangedFile[], globs: readonly string[]) =>
  files.filter((file) => file.status !== "A" && matchesAny(file.path, globs)).map((file) => file.path)

export const addWorktree = (root: string, directory: string, commit: string) =>
  git(root, ["worktree", "add", "--detach", "--force", directory, commit]).pipe(Effect.asVoid)

/**
 * Restore the trusted base version of every tampered protected file inside the
 * verifier worktree, so checks run against the checks the user approved.
 */
export const restoreProtected = (worktree: string, base: string, paths: readonly string[]) =>
  paths.length === 0 ? Effect.void : git(worktree, ["checkout", base, "--", ...paths]).pipe(Effect.asVoid)

/** Tracked files the verifier changed after the candidate was checked out (restored protected paths excluded). */
export const verifierEdits = (worktree: string, restored: readonly string[]) =>
  git(worktree, ["diff", "--name-only", "-z", "HEAD"]).pipe(
    Effect.map((out) => out.split("\0").filter((file) => file.length > 0 && !restored.includes(file))),
  )

export const removeWorktree = (root: string, directory: string) =>
  git(root, ["worktree", "remove", "--force", directory]).pipe(
    Effect.catch(() => Effect.promise(() => rm(directory, { recursive: true, force: true }))),
    Effect.andThen(git(root, ["worktree", "prune"]).pipe(Effect.ignore)),
  )
