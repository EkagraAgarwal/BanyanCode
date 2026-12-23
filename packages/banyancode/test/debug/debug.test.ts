import { chmod, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Tool } from "@opencode/schema/tool"
import { Effect } from "effect"
import { parse } from "../../src/debug/command.js"
import { executable, interpreter } from "../../src/debug/process.js"
import { make } from "../../src/debug/tool.js"

/** Real processes against small programs in a temporary project; only the plugin host is stubbed. */

const FILES = {
  "node/cart.mjs": `export function total(items) {
  let sum = 0
  for (const item of items) {
    const line = item.price * item.qty
    sum += line
  }
  return sum
}

export function unused() {
  return 1
}
`,
  "node/main.mjs": `import { total } from "./cart.mjs"
console.log("total", total(Array.from({ length: 8 }, (_, index) => ({ price: index, qty: 2 }))))
`,
  "node/common.js": `function fail(order) {
  const big = { text: "x".repeat(500), list: Array.from({ length: 300 }, () => 1), get secret() { throw new Error("no") } }
  big.self = big
  throw new TypeError("bad order " + order.id)
}
fail({ id: 7 })
`,
  "bun/shapes.ts": `interface Size {
  width: number
}

// a comment that the runtime drops
export class Box {
  grow(size: Size, by: number): number {
    // and another
    const next = size.width + by
    return next
  }
}
`,
  "bun/main.ts": `import { Box } from "./shapes"

async function main() {
  await new Promise((resolve) => setTimeout(resolve, 50))
  console.log("size", new Box().grow({ width: 2 }, 3))
}
main()
`,
  "bun/legacy.cjs": `

// comment
function double(value) {
  const result = value * 2
  return result
}
console.log(double(21))
`,
  "bun/box.test.ts": `import { expect, test } from "bun:test"
import { Box } from "./shapes"

test("grows", () => {
  expect(new Box().grow({ width: 1 }, 1)).toBe(2)
})

test("throws", () => {
  const wanted = 10
  throw new Error("wanted " + wanted)
})
`,
  "py/cart.py": `def total(items):
    result = 0
    for price in items:
        # comment
        result += price
    return result


def explode(order):
    state = {"order": order}
    raise ValueError("bad " + str(state["order"]))
`,
  "py/app.py": `from cart import explode, total

print(total(list(range(10))))
explode(3)
`,
  "py/test_cart.py": `from cart import total


def test_total():
    seen = total([1, 2])
    assert seen == 4
`,
  "loop.mjs": `import { spawn } from "node:child_process"
import { writeFileSync } from "node:fs"
const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "inherit" })
writeFileSync(process.argv[2], String(child.pid))
setInterval(() => {}, 1000)
`,
  "orphan.mjs": `import { spawn } from "node:child_process"
import { writeFileSync } from "node:fs"
const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" })
writeFileSync(process.argv[2], String(child.pid))
child.unref()
`,
  "fork.mjs": `import { fork } from "node:child_process"
if (process.argv[2] === "child") console.log("child ran")
else fork(process.argv[1], ["child"]).on("exit", (code) => console.log("child exit", code))
`,
  "touch.mjs": `import { writeFileSync } from "node:fs"
writeFileSync(process.argv[2], "ran")
`,
}

const python = ["python3", "python"].find((name) => {
  const found = executable(name, process.cwd())
  return found !== undefined && Bun.spawnSync([found, "-c", "import sys; sys.exit(sys.version_info[0] != 3)"]).success
})
const pytest = python !== undefined && Bun.spawnSync([executable(python, process.cwd())!, "-c", "import pytest"]).success

let project: string
beforeAll(async () => {
  project = await mkdtemp(path.join(tmpdir(), "banyancode-debug-test-"))
  await Promise.all(Object.entries(FILES).map(([file, text]) => Bun.write(path.join(project, file), text)))
})
// Windows can hold a file for longer than the default 5 seconds.
afterAll(() => rm(project, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }), 30_000)

interface Asked {
  readonly action: string
  readonly resources: readonly string[]
  readonly metadata: Record<string, unknown>
}

const debug = (input: Parameters<ReturnType<typeof make>["execute"]>[0], deny = false, signal?: AbortSignal) => {
  const asked: Asked[] = []
  const ctx = {
    location: { directory: project, project: { directory: project, canonical: project } },
    permission: {
      assert: (request: Asked) =>
        Effect.suspend(() => {
          asked.push(request)
          return deny ? Effect.fail(new Tool.Error({ message: "denied by rule" })) : Effect.void
        }),
    },
  } as unknown as Context
  return Effect.runPromise(
    make(ctx)
      .execute(input, { sessionID: "s", agent: "coder", messageID: "m", id: "c" } as never)
      .pipe(
        Effect.map((result) => String(result.content)),
        Effect.catch((error) => Effect.succeed(`refused: ${error.message}`)),
      ),
    { signal },
  ).then((text) => ({ text, asked }))
}

const alive = (pid: number) => {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

const gone = async (file: string) => {
  const pid = Number(await Bun.file(file).text())
  expect(pid).toBeGreaterThan(0)
  const deadline = Date.now() + 5000
  while (alive(pid) && Date.now() < deadline) await Bun.sleep(20)
  return !alive(pid)
}

describe("debug: node", () => {
  test(
    "locals, expressions, a condition, more hits than maxHits and a point never reached",
    async () => {
      const { text, asked } = await debug({
        command: "node node/main.mjs",
        points: [
          { file: "node/cart.mjs", line: 5, expressions: ["sum + line", "item"] },
          { file: "node/cart.mjs", line: 5, condition: "item.price === 6" },
          { file: "node/cart.mjs", line: 11 },
        ],
        maxHits: 2,
      })
      expect(text).toContain("[1] node/cart.mjs:5: hit 8 time(s), showing 2")
      expect(text).toContain("sum + line => 2")
      expect(text).toContain("item => {price: 1, qty: 2}")
      expect(text).toMatch(/#2 total at node\/cart\.mjs:5 < node\/main\.mjs:2/)
      expect(text).toMatch(/locals: .*line=2/)
      expect(text).toContain("[2] node/cart.mjs:5: hit 1 time(s), showing 1")
      expect(text).toMatch(/line=12/)
      expect(text).toContain("[3] node/cart.mjs:11: never reached")
      expect(text).toContain("total 56")
      expect(text).toContain("Exit code 0")
      expect(asked).toEqual([
        expect.objectContaining({
          action: "shell",
          resources: ["node node/main.mjs"],
          metadata: expect.objectContaining({
            expressions: ["sum + line", "item"],
            conditions: ["item.price === 6"],
          }),
        }),
      ])
    },
    30_000,
  )

  test(
    "an uncaught exception reports the throwing frame with bounded values",
    async () => {
      const { text } = await debug({ command: "node node/common.js", points: [{ file: "node/common.js", line: 4 }] })
      expect(text).toContain("Uncaught TypeError: bad order 7")
      expect(text).toContain("order={id: 7}")
      expect(text).toContain("(500 chars)")
      expect(text).toContain("300 items total")
      expect(text).toContain("[getter]")
      expect(text).toContain("[circular]")
      expect(text).toContain("Exit code 1")
      expect(text.length).toBeLessThanOrEqual(12_000)
    },
    30_000,
  )
})

describe("debug: bun", () => {
  test(
    "original TypeScript lines in an async script",
    async () => {
      const { text } = await debug({
        command: "bun bun/main.ts",
        points: [{ file: "bun/shapes.ts", line: 10, expressions: ["next * 2", "size"] }],
      })
      expect(text).toContain("[1] bun/shapes.ts:10: hit 1 time(s)")
      expect(text).toContain("next * 2 => 10")
      expect(text).toContain("size => {width: 2}")
      expect(text).toMatch(/at bun\/shapes\.ts:10 < bun\/main\.ts:5/)
      expect(text).toMatch(/locals: .*next=5/)
      expect(text).toContain("size 5")
      expect(text).toContain("Exit code 0")
    },
    30_000,
  )

  test(
    "CommonJS lines survive the dropped comments",
    async () => {
      const { text } = await debug({
        command: "bun run bun/legacy.cjs",
        points: [{ file: "bun/legacy.cjs", line: 6, expressions: ["result"] }],
      })
      expect(text).toContain("result => 42")
      expect(text).toContain("Exit code 0")
    },
    30_000,
  )

  test(
    "bun test: a point, a comment line moved to code, and the failing test's locals",
    async () => {
      const { text } = await debug({
        command: "bun test ./bun/box.test.ts",
        points: [
          { file: "bun/shapes.ts", line: 8, expressions: ["typeof by"] },
          { file: "bun/shapes.ts", line: 10 },
        ],
      })
      expect(text).toContain("[1] bun/shapes.ts:8 (no code on that line, used line 9)")
      expect(text).toContain("[2] bun/shapes.ts:10: hit 1 time(s)")
      expect(text).toMatch(/locals: .*next=2/)
      expect(text).toContain("Uncaught Error: wanted 10")
      expect(text).toMatch(/at bun\/box\.test\.ts:10/)
      expect(text).toMatch(/locals: wanted=10/)
      expect(text).toContain("1 fail")
      expect(text).toContain("Exit code 1")
    },
    30_000,
  )
})

describe("debug: fork", () => {
  test.each(["node", "bun"])(
    "a %s program that forks is not stuck on an inherited inspector",
    async (runtime) => {
      const { text } = await debug({
        command: `${runtime} fork.mjs`,
        points: [{ file: "fork.mjs", line: 3 }],
        timeoutMs: 15_000,
      })
      expect(text).toContain("child ran")
      expect(text).toContain("child exit 0")
      expect(text).toContain("Exit code 0")
    },
    30_000,
  )
})

describe("debug: python", () => {
  test.skipIf(!python)(
    "loop hits, a condition and the uncaught exception",
    async () => {
      const { text } = await debug({
        command: `${python} py/app.py`,
        points: [
          { file: "py/cart.py", line: 4, expressions: ["result + price", "nope"] },
          { file: "py/cart.py", line: 5, condition: "price == 7" },
        ],
        maxHits: 2,
      })
      expect(text).toContain("[1] py/cart.py:4 (no code on that line, used line 5): hit 10 time(s), showing 2")
      expect(text).toContain("result + price => 1")
      expect(text).toContain("nope => threw NameError")
      expect(text).toContain("[2] py/cart.py:5: hit 1 time(s)")
      expect(text).toMatch(/locals: .*result=21/)
      expect(text).toContain("Uncaught ValueError: bad 3")
      expect(text).toContain("state={'order': 3}")
      expect(text).toMatch(/at py\/cart\.py:11 < py\/app\.py:4\n/)
      expect(text).not.toContain("<frozen")
      expect(text).toContain("Exit code 1")
    },
    30_000,
  )

  test.skipIf(!pytest)(
    "pytest reports the failing assertion's locals",
    async () => {
      const { text } = await debug({
        command: `${python} -m pytest py/test_cart.py -q -p no:cacheprovider`,
        points: [{ file: "py/cart.py", line: 6 }],
      })
      expect(text).toContain("[1] py/cart.py:6: hit 1 time(s)")
      expect(text).toContain("Uncaught AssertionError")
      expect(text).toContain("seen=3")
      expect(text).toContain("Exit code 1")
    },
    30_000,
  )
})

test.skipIf(process.platform === "win32")("pytest runs in the environment its script belongs to", async () => {
  const write = async (file: string, text: string) => {
    await Bun.write(path.join(project, file), text)
    await chmod(path.join(project, file), 0o755)
    return path.join(project, file)
  }
  const python = await write("venv/bin/python", "#!/bin/sh\n")
  await write("elsewhere/pytest", `#!${python} -s\n# -*- coding: utf-8 -*-\n`)
  // Installers use a shell trampoline when the interpreter's path is too long for a first line.
  await write("venv/bin/pytest", "#!/bin/sh\nexec some/long/python script\n")
  expect(interpreter("elsewhere/pytest", project)).toBe(python)
  expect(interpreter("venv/bin/pytest", project)).toBe(python)
  expect(parse("venv/bin/pytest -q", project)).toMatchObject({ program: "venv/bin/pytest", mode: "pytest" })
  expect(parse("python -W ignore -X dev py/app.py", project)).toMatchObject({
    flags: ["-W", "ignore", "-X", "dev"],
    target: "py/app.py",
  })
})

describe("debug: safety", () => {
  test(
    "a timeout kills the whole tree",
    async () => {
      const file = path.join(project, "timeout.pid")
      const { text } = await debug({
        command: `node loop.mjs "${file}"`,
        points: [{ file: "loop.mjs", line: 5 }],
        timeoutMs: 1500,
      })
      expect(text).toContain("Timed out after 1500 ms")
      expect(text).toContain("[1] loop.mjs:5: hit 1 time(s)")
      expect(await gone(file)).toBe(true)
    },
    30_000,
  )

  test(
    "interrupting the call kills the whole tree",
    async () => {
      const file = path.join(project, "interrupt.pid")
      const controller = new AbortController()
      const call = debug(
        { command: `node loop.mjs "${file}"`, points: [{ file: "loop.mjs", line: 5 }] },
        false,
        controller.signal,
      ).then(
        () => "finished",
        () => "interrupted",
      )
      const deadline = Date.now() + 15_000
      while ((!(await Bun.file(file).exists()) || (await Bun.file(file).text()) === "") && Date.now() < deadline)
        await Bun.sleep(20)
      controller.abort()
      expect(await call).toBe("interrupted")
      expect(await gone(file)).toBe(true)
    },
    30_000,
  )

  test(
    "a child left running after a normal exit is killed",
    async () => {
      const file = path.join(project, "orphan.pid")
      const { text } = await debug({ command: `node orphan.mjs "${file}"`, points: [{ file: "orphan.mjs", line: 5 }] })
      expect(text).toContain("Exit code 0")
      expect(await gone(file)).toBe(true)
    },
    30_000,
  )

  test("denied permission spawns nothing", async () => {
    const file = path.join(project, "denied")
    const { text } = await debug({ command: `node touch.mjs "${file}"`, points: [{ file: "touch.mjs", line: 2 }] }, true)
    expect(text).toContain("denied by rule")
    expect(await Bun.file(file).exists()).toBe(false)
  })

  test("asks for an expression that can act apart from the command, and normalises the command", async () => {
    const { asked } = await debug(
      {
        command: `node   "touch.mjs"  x`,
        points: [{ file: "touch.mjs", line: 2, expressions: ["a.b >= 1 && c === 2", "run()", "a = 1"], condition: "del(1)" }],
      },
      true,
    )
    expect(asked.map((request) => request.resources)).toEqual([
      ["node touch.mjs x", "debug: run()", "debug: a = 1", "debug: del(1)"],
    ])
  })

  test("asks for assignments and iteration that need neither a call nor a plain equals sign", async () => {
    const acting = ["a <<= 1", "a >>>= 1", "[...rows]", "[*rows]", "[0 for a.limit in [1]]"]
    const reading = ["a << 1", "a >> 1", "a * 2", "[a, b]", "a <= b", "format"]
    const { asked } = await debug(
      { command: "node touch.mjs x", points: [{ file: "touch.mjs", line: 2, expressions: [...acting, ...reading] }] },
      true,
    )
    expect(asked[0]!.resources).toEqual(["node touch.mjs x", ...acting.map((expression) => `debug: ${expression}`)])
  })

  test("refuses outside paths, shell operators and unsupported commands before asking", async () => {
    const points = [{ file: "touch.mjs", line: 1 }]
    const results = await Promise.all(
      [
        { command: "node touch.mjs", points: [{ file: import.meta.path, line: 1 }] },
        { command: "node touch.mjs", cwd: "..", points },
        { command: "node touch.mjs && echo done", points },
        { command: "node touch.mjs | cat", points },
        { command: "npm test", points },
        { command: "bun run build", points },
      ].map((input) => debug(input)),
    )
    expect(results.map((result) => result.text.startsWith("refused: debug:"))).toEqual(Array(6).fill(true))
    expect(results[0].text).toContain("outside the project")
    expect(results[1].text).toContain("not a directory inside the project")
    expect(results[2].text).toContain("Shell operators")
    expect(results[4].text).toContain("Supported forms")
    expect(results.flatMap((result) => result.asked)).toEqual([])
  })
})
