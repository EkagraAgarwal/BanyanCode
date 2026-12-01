import { expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, symlink } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fingerprint } from "./common"
import { harnessArgs, prompt, runs } from "./run-config"
import { exportUsage, sessionLog } from "./usage"

test("paired cells send the same prompt and model selection", () => {
  const base = { harness: "banyancode", model: "provider/model", variant: "max" }
  const cells = runs([
    { ...base, id: "one", arm: "cn" },
    { ...base, id: "two", arm: "us" },
  ])
  for (const cell of cells) {
    const args = harnessArgs(cell)
    expect(args.at(-1)).toBe(prompt)
    expect(args[args.indexOf("-m") + 1]).toBe("provider/model#max")
  }
  expect(() => runs([{ ...base, arm: "cn", id: "../other" }])).toThrow("Invalid run")
  expect(() => runs([cells[0], cells[0]])).toThrow("unique")
})

test("manifest excludes generated outputs, includes links without following them", async () => {
  const dir = await mkdtemp(join(tmpdir(), "fb-manifest-"))
  try {
    await mkdir(join(dir, "build"))
    await Bun.write(join(dir, "build", "output"), "data")
    await Bun.write(join(dir, "source.c"), "source")
    await symlink("/etc", join(dir, "link"))
    const manifest = await fingerprint(dir)
    expect(Object.keys(manifest)).toEqual(["link", "source.c"])
    expect(manifest.link).toBe("link:/etc")
    await Bun.write(join(dir, "source.c"), "changed")
    expect((await fingerprint(dir))["source.c"]).not.toBe(manifest["source.c"])
  } finally {
    await rm(dir, { recursive: true })
  }
})

test("NDJSON effort ignores other sessions, replays and a partial last line", async () => {
  const dir = await mkdtemp(join(tmpdir(), "fb-ndjson-"))
  try {
    const path = join(dir, "log")
    const tokens = { input: 11, output: 3, reasoning: 1, cache: { read: 2, write: 1 } }
    const event = { sessionID: "ses_active", type: "step_finish", part: { messageID: "step1", tokens, cost: 0.01 } }
    await Bun.write(
      path,
      [
        "a non-JSON diagnostic",
        JSON.stringify(event),
        JSON.stringify(event),
        JSON.stringify({ ...event, sessionID: "ses_peer", part: { ...event.part, messageID: "other" } }),
        '{"type":',
      ].join("\n"),
    )
    expect(await sessionLog(path)).toEqual({
      sessionID: "ses_active",
      streamError: false,
      effort: { source: "stream", steps: 1, tokens: 18, costUSD: 0.01 },
    })
    expect(
      exportUsage(
        JSON.stringify({
          info: { id: "ses_active" },
          messages: [{ type: "user" }, { type: "assistant", tokens, cost: 0.01 }],
        }),
        "ses_active",
      ),
    ).toEqual({ source: "export", steps: 1, tokens: 18, costUSD: 0.01 })
  } finally {
    await rm(dir, { recursive: true })
  }
})
