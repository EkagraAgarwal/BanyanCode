import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { Board } from "../../src/board/board.js"
import { Team } from "../../src/board/team.js"

// A bare "remote" on disk plus one clone per teammate, all real git: the team view is only as
// right as the git commands behind it.
const temp = mkdtempSync(path.join(tmpdir(), "banyancode-team-"))
const remote = path.join(temp, "remote.git")
afterAll(() => rmSync(temp, { recursive: true, force: true }))

function git(cwd: string, args: ReadonlyArray<string>, who = "Seed", date?: string) {
  const result = Bun.spawnSync(["git", "-c", "commit.gpgsign=false", ...args], {
    cwd,
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: who,
      GIT_AUTHOR_EMAIL: `${who.toLowerCase()}@example.com`,
      GIT_COMMITTER_NAME: who,
      GIT_COMMITTER_EMAIL: `${who.toLowerCase()}@example.com`,
      ...(date === undefined ? {} : { GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date }),
    },
  })
  if (result.exitCode !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr.toString()}`)
  return result.stdout.toString()
}

function clone(name: string) {
  git(temp, ["clone", "--quiet", remote, name])
  return path.join(temp, name)
}

/** Commits `files` on a new branch and pushes it. */
function push(dir: string, who: string, branch: string, files: Record<string, string>, date?: string) {
  git(dir, ["checkout", "--quiet", "-b", branch, "origin/main"])
  Object.entries(files).forEach(([file, text]) => {
    mkdirSync(path.dirname(path.join(dir, file)), { recursive: true })
    writeFileSync(path.join(dir, file), text)
  })
  git(dir, ["add", "-A"])
  git(dir, ["commit", "--quiet", "-m", `${who} work`], who, date)
  git(dir, ["push", "--quiet", "origin", branch])
}

let me = ""
let alice = ""

beforeAll(() => {
  git(temp, ["init", "--quiet", "--bare", "-b", "main", remote])
  const seed = path.join(temp, "seed")
  git(temp, ["init", "--quiet", "-b", "main", seed])
  mkdirSync(path.join(seed, "src"))
  writeFileSync(path.join(seed, "src", "api.ts"), "export const api = 1\n")
  writeFileSync(path.join(seed, "src", "db.ts"), "export const db = 1\n")
  git(seed, ["add", "-A"])
  git(seed, ["commit", "--quiet", "-m", "seed"])
  git(seed, ["remote", "add", "origin", remote])
  git(seed, ["push", "--quiet", "origin", "main"])
  // "me" clones before the teammates push, so only a fetch can show their work.
  me = clone("me")
  alice = clone("alice")
  // Distinct commit times fix the newest-first branch order; same-second commits tie.
  push(
    alice,
    "Alice",
    "alice-login",
    { "src/api.ts": "export const api = 2\n", "src/login.ts": "login\n" },
    new Date(Date.now() - 120_000).toISOString(),
  )
  const bob = clone("bob")
  push(bob, "Bob", "bob-db", { "src/db.ts": "export const db = 2\n" }, new Date(Date.now() - 60_000).toISOString())
  // Old work and branches with nothing left to merge are noise.
  push(bob, "Bob", "bob-old", { "src/api.ts": "old\n" }, "2020-01-01T00:00:00Z")
  git(bob, ["push", "--quiet", "origin", "origin/main:refs/heads/bob-merged"])
})

describe("team view", () => {
  test("a fetch shows recent teammate branches with their files, and skips my own branch", async () => {
    git(me, ["checkout", "--quiet", "-b", "me-api"])
    writeFileSync(path.join(me, "src", "api.ts"), "export const api = 3\n")
    git(me, ["commit", "--quiet", "-am", "mine"], "Me")
    git(me, ["push", "--quiet", "origin", "me-api"])
    const where = Board.locate(me)!
    const snapshot = (await Team.refresh(where))!
    expect(snapshot.remote).toBe("origin")
    expect(snapshot.base).toBe("main")
    expect(snapshot.error).toBeUndefined()
    expect(snapshot.fetched).toBeNumber()
    const shown = Team.others(snapshot, where)
    expect(shown.map((branch) => branch.name).toSorted()).toEqual(["alice-login", "bob-db"])
    expect(shown.find((branch) => branch.name === "alice-login")).toMatchObject({
      author: "Alice",
      files: ["src/api.ts", "src/login.ts"],
      total: 2,
    })
    // Fetched into private refs: the user's own view of the remote stays exactly where it was.
    expect(git(me, ["branch", "-r"])).not.toContain("alice-login")
    // The snapshot itself keeps my pushed branch; only the reader on that branch hides it.
    expect(Team.others(snapshot, { branch: "other" }).map((branch) => branch.name)).toContain("me-api")
  })

  test("my committed, uncommitted and untracked changes are compared with theirs", async () => {
    writeFileSync(path.join(me, "src", "db.ts"), "export const db = 3\n")
    writeFileSync(path.join(me, "notes.md"), "draft\n")
    const where = Board.locate(me)!
    const snapshot = Team.cached(where)!
    const mine = await Team.mine(where, snapshot)
    expect([...mine].toSorted()).toEqual(["notes.md", "src/api.ts", "src/db.ts"])
    const found = Team.overlaps(Team.others(snapshot, where), mine)
    expect(found.map((overlap) => `${overlap.branch.name}:${overlap.path}`).toSorted()).toEqual([
      "alice-login:src/api.ts",
      "bob-db:src/db.ts",
    ])
    const text = Team.render({ snapshot, branch: where.branch, mine })
    expect(text).toContain("- alice-login (Alice, ")
    expect(text).toContain("    ! src/api.ts")
    expect(text).toContain("Overlap with your changes on me-api: src/api.ts (alice-login), src/db.ts (bob-db)")
    expect(
      Team.warning(
        found.filter((overlap) => overlap.path === "src/api.ts"),
        snapshot,
      ),
    ).toContain("- src/api.ts: branch alice-login (Alice, ")
    git(me, ["checkout", "--quiet", "--", "src/db.ts"])
    rmSync(path.join(me, "notes.md"))
  })

  test("says which teammate branch would conflict with my committed, uncommitted and untracked work", async () => {
    const where = Board.locate(me)!
    const snapshot = Team.cached(where)!
    const others = Team.others(snapshot, where)
    const predict = async () => {
      const mine = await Team.mine(where, snapshot)
      const conflicts = await Team.conflicts(where, others, mine)
      return { conflicts: Object.fromEntries(conflicts), text: Team.render({ snapshot, mine, conflicts }) }
    }
    // me-api committed another value for the line alice-login changed.
    const committed = await predict()
    expect(committed.conflicts).toEqual({ "alice-login": ["src/api.ts"] })
    expect(committed.text).toContain("Merging alice-login into your work now would conflict in src/api.ts.")

    // The same change Bob pushed merges cleanly although both touch the file; a new file of ours in Alice's way does not.
    writeFileSync(path.join(me, "src", "db.ts"), "export const db = 2\n")
    writeFileSync(path.join(me, "src", "login.ts"), "my login\n")
    const before = git(me, ["status", "--porcelain"])
    const dirty = await predict()
    expect(dirty.conflicts).toEqual({ "alice-login": ["src/api.ts", "src/login.ts"], "bob-db": [] })
    expect(dirty.text).toContain("Merging bob-db into your work now would be clean.")
    expect(git(me, ["status", "--porcelain"])).toBe(before)
    expect(git(me, ["stash", "list"])).toBe("")

    writeFileSync(path.join(me, "src", "db.ts"), "export const db = 9\n")
    expect((await predict()).conflicts["bob-db"]).toEqual(["src/db.ts"])
    git(me, ["checkout", "--quiet", "--", "src/db.ts"])
    rmSync(path.join(me, "src", "login.ts"))
  })

  test("the overlap line lists files in path order, whatever the branch order", () => {
    const now = Date.UTC(2026, 0, 2)
    const branch = (name: string, file: string, at: number) => ({
      name,
      tip: name,
      author: "Teammate",
      at,
      files: [file],
      total: 1,
    })
    const text = Team.render({
      // Newest first, as a scan orders them: the later path comes first here.
      snapshot: {
        remote: "origin",
        base: "main",
        baseTip: "base",
        scanned: now,
        fetched: now,
        branches: [branch("bob-db", "src/db.ts", now - 1_000), branch("alice-login", "src/api.ts", now - 2_000)],
      },
      branch: "me-api",
      mine: new Set(["src/api.ts", "src/db.ts"]),
      now,
    })
    expect(text).toContain("Overlap with your changes on me-api: src/api.ts (alice-login), src/db.ts (bob-db)")
  })

  test("the remote is fetched at most once per interval, and a cached scan is reused", async () => {
    const where = Board.locate(me)!
    const first = Team.cached(where)!
    expect(await Team.refresh(where)).toEqual(first)
    git(alice, ["checkout", "--quiet", "-b", "alice-form", "origin/main"])
    writeFileSync(path.join(alice, "form.ts"), "form\n")
    git(alice, ["add", "-A"])
    git(alice, ["commit", "--quiet", "-m", "form"], "Alice")
    git(alice, ["push", "--quiet", "origin", "alice-form"])
    // Rescanned, but the last fetch is too recent to fetch again: the new branch stays unseen.
    const rescanned = (await Team.refresh(where, { scanEvery: 0 }))!
    expect(rescanned.attempted).toBe(first.attempted!)
    expect(rescanned.branches.map((branch) => branch.name)).not.toContain("alice-form")
    const fetched = (await Team.refresh(where, { scanEvery: 0, fetchEvery: 0 }))!
    expect(fetched.branches.map((branch) => branch.name)).toContain("alice-form")
  })

  test("a background fetch leaves --force-with-lease able to refuse overwriting a teammate", async () => {
    const mine = clone("lease-me")
    push(mine, "Me", "shared", { "shared.ts": "mine\n" })
    const theirs = clone("lease-them")
    git(theirs, ["checkout", "--quiet", "shared"])
    writeFileSync(path.join(theirs, "theirs.ts"), "theirs\n")
    git(theirs, ["add", "-A"])
    git(theirs, ["commit", "--quiet", "-m", "theirs"], "Alice")
    git(theirs, ["push", "--quiet", "origin", "shared"])
    const snapshot = (await Team.refresh(Board.locate(mine)!, { scanEvery: 0, fetchEvery: 0 }))!
    expect(snapshot.error).toBeUndefined()
    expect(snapshot.branches.find((branch) => branch.name === "shared")?.files).toContain("theirs.ts")
    git(mine, ["commit", "--quiet", "--amend", "-m", "amended"], "Me")
    expect(() => git(mine, ["push", "--force-with-lease", "origin", "shared"])).toThrow("stale info")
    // The hint in the warning works although origin/shared is out of date here.
    const found = Team.overlaps(Team.others(snapshot, { branch: "elsewhere" }), ["theirs.ts"])
    const text = Team.warning(found, snapshot)
    const commit = /branch shared .*, commit (\w+)/.exec(text)![1]!
    const range = /git diff (\w+)\.\.\.<commit>/.exec(text)![1]!
    expect(git(mine, ["diff", `${range}...${commit}`, "--", "theirs.ts"])).toContain("+theirs")
  })

  test("my own other branches and squash-merged ones are not teammates' work", async () => {
    const dir = clone("own")
    git(dir, ["config", "user.email", "Own@example.com"])
    push(dir, "Own", "own-first", { "own-first.ts": "1\n" })
    push(dir, "Own", "own-shared", { "own-shared.ts": "1\n" })
    writeFileSync(path.join(dir, "from-bob.ts"), "bob\n")
    git(dir, ["add", "-A"])
    git(dir, ["commit", "--quiet", "-m", "bob helps"], "Bob")
    git(dir, ["push", "--quiet", "origin", "own-shared"])
    push(dir, "Bob", "bob-squashed", { "squashed.ts": "1\n" })
    git(dir, ["checkout", "--quiet", "main"])
    git(dir, ["merge", "--quiet", "--squash", "bob-squashed"])
    git(dir, ["commit", "--quiet", "-m", "squash (#1)"], "Bob")
    git(dir, ["push", "--quiet", "origin", "main"])
    const where = Board.locate(dir)!
    const snapshot = (await Team.refresh(where, { scanEvery: 0, fetchEvery: 0 }))!
    const names = Team.others(snapshot, where).map((branch) => branch.name)
    expect(names).not.toContain("own-first")
    // A branch someone else also commits to stays visible.
    expect(names).toContain("own-shared")
    expect(names).toContain("alice-login")
    expect(names).not.toContain("bob-squashed")
    expect(Team.render({ snapshot, branch: where.branch })).toContain("1 branch with only your own commits not shown.")
    // More of my own newer branches than the scan keeps must not crowd out a teammate's.
    git(dir, ["push", "--quiet", "origin", ...Array.from({ length: 25 }, (_, i) => `own-first:refs/heads/own-${i}`)])
    const crowded = (await Team.refresh(where, { scanEvery: 0, fetchEvery: 0 }))!
    expect(Team.others(crowded, where).map((branch) => branch.name)).toContain("alice-login")
    git(dir, ["push", "--quiet", "origin", "--delete", ...Array.from({ length: 25 }, (_, i) => `own-${i}`)])
  }, 20_000)

  test("a deleted remote branch disappears", async () => {
    const dir = clone("prune")
    push(dir, "Bob", "bob-gone", { "gone.ts": "1\n" })
    const where = Board.locate(dir)!
    const seen = (await Team.refresh(where, { scanEvery: 0, fetchEvery: 0 }))!
    expect(seen.branches.map((branch) => branch.name)).toContain("bob-gone")
    git(alice, ["push", "--quiet", "origin", "--delete", "bob-gone"])
    const after = (await Team.refresh(where, { scanEvery: 0, fetchEvery: 0 }))!
    expect(after.branches.map((branch) => branch.name)).not.toContain("bob-gone")
  })

  test("a single-branch clone fetches only its branch", async () => {
    git(temp, ["clone", "--quiet", "--single-branch", remote, "narrow"])
    const narrow = (await Team.refresh(Board.locate(path.join(temp, "narrow"))!))!
    expect(narrow.error).toBeUndefined()
    expect(narrow.branches).toEqual([])
  })

  test("an unreachable remote is recorded and the branches fetched before are still shown", async () => {
    const offline = clone("offline")
    git(offline, ["fetch", "--quiet", "origin"])
    git(offline, ["remote", "set-url", "origin", path.join(temp, "gone.git")])
    const where = Board.locate(offline)!
    const snapshot = (await Team.refresh(where))!
    expect(snapshot.error).toBeString()
    expect(snapshot.fetched).toBeUndefined()
    expect(Team.others(snapshot, where).map((branch) => branch.name)).toContain("alice-login")
    expect(Team.render({ snapshot, branch: where.branch })).toContain(
      "not fetched by BanyanCode yet; last fetch failed:",
    )
  })

  test("a repository without a remote has no team view", async () => {
    const lonely = path.join(temp, "lonely")
    git(temp, ["init", "--quiet", "-b", "main", lonely])
    const where = Board.locate(lonely)!
    expect(await Team.refresh(where)).toBeUndefined()
    expect(Team.cached(where)).toBeUndefined()
    expect(Team.render({ snapshot: undefined })).toStartWith("No team view")
  })
})
