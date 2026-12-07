import { describe, expect, test } from "bun:test"
import path from "node:path"
import { TARGET_NAMES } from "./build-target"

const repo = path.resolve(import.meta.dir, "../..")
const script = path.join(import.meta.dir, "dev-build.ts")

const run = async (args: string[]) => {
  const proc = Bun.spawn([process.execPath, script, ...args], { cwd: repo, stdout: "pipe", stderr: "pipe" })
  const stdout = await new Response(proc.stdout).text()
  const stderr = await new Response(proc.stderr).text()
  return { code: await proc.exited, stdout, stderr }
}

describe("dev-build arguments", () => {
  test("--help lists every target build.ts knows", async () => {
    const { code, stdout } = await run(["--help"])
    expect(code).toBe(0)
    for (const target of TARGET_NAMES) expect(stdout).toContain(target)
  })

  test("rejects a target build.ts does not build", async () => {
    const { code, stderr } = await run(["--target", "linux-x86"])
    expect(code).toBe(2)
    expect(stderr).toContain("unknown --target linux-x86")
    expect(stderr).toContain("linux-arm64")
  })
})
