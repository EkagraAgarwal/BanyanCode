import { afterAll, describe, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { pathToFileURL } from "node:url"

const repo = path.resolve(import.meta.dir, "../..")
const postinstallScript = path.join(repo, "packages", "cli", "script", "postinstall.mjs")
const launcherScript = path.join(repo, "packages", "cli", "script", "launcher.cjs")
const npmDir = path.join(repo, "dist", "npm")
const umbrella = "banyancode"

const platform =
  ({ darwin: "darwin", linux: "linux", win32: "windows" } as Record<string, string>)[os.platform()] ?? os.platform()
const arch =
  platform === "windows" && os.arch() === "x64" && process.env.PROCESSOR_IDENTIFIER?.startsWith("ARM")
    ? "arm64"
    : os.arch()
const sourceBinary = platform === "windows" ? `${umbrella}.exe` : umbrella

const targets = [
  "linux-x64",
  "linux-x64-baseline",
  "linux-x64-musl",
  "linux-x64-baseline-musl",
  "linux-arm64",
  "linux-arm64-musl",
  "darwin-x64",
  "darwin-x64-baseline",
  "darwin-arm64",
  "windows-x64",
  "windows-x64-baseline",
  "windows-arm64",
]
const allDependencies = Object.fromEntries(targets.map((target) => [`${umbrella}-${target}`, "1.0.0"]))

const temporary: string[] = []
async function temporaryDirectory(prefix: string): Promise<string> {
  const directory = await mkdtemp(path.join(os.tmpdir(), prefix))
  temporary.push(directory)
  return directory
}

afterAll(async () => {
  await Promise.all(temporary.map((directory) => rm(directory, { recursive: true, force: true })))
})

type PostinstallModule = {
  readonly packageNames: () => string[]
  readonly packageNamesFor: (input: {
    platform: string
    arch: string
    musl: boolean
    avx2: boolean
    dependencies: Record<string, string>
  }) => string[]
}

/**
 * A copy of the shipped script with an umbrella manifest, so importing it (and
 * running it) sees the same `node_modules` layout npm installs.
 */
async function postinstallFixture(): Promise<{ directory: string; module: PostinstallModule }> {
  const directory = await temporaryDirectory("banyancode-postinstall-")
  await writeFile(
    path.join(directory, "package.json"),
    `${JSON.stringify(
      {
        name: umbrella,
        version: "1.0.0",
        bin: { [umbrella]: `./bin/${umbrella}` },
        optionalDependencies: allDependencies,
      },
      null,
      2,
    )}\n`,
  )
  await mkdir(path.join(directory, "bin"), { recursive: true })
  await copyFile(postinstallScript, path.join(directory, "postinstall.mjs"))
  const module = (await import(pathToFileURL(path.join(directory, "postinstall.mjs")).href)) as PostinstallModule
  return { directory, module }
}

/** One installed optional dependency, with a fake executable in its own bin/. */
async function installFakePackage(directory: string, name: string): Promise<string> {
  const packageDirectory = path.join(directory, "node_modules", name)
  await mkdir(path.join(packageDirectory, "bin"), { recursive: true })
  await writeFile(
    path.join(packageDirectory, "package.json"),
    `${JSON.stringify({ name, version: allDependencies[name], bin: { [umbrella]: `./bin/${sourceBinary}` } }, null, 2)}\n`,
  )
  await writeFile(path.join(packageDirectory, "bin", sourceBinary), "#!/bin/sh\nexit 0\n")
  await writeFile(
    path.join(packageDirectory, "bin", platform === "windows" ? "banyan-indexer.exe" : "banyan-indexer"),
    "",
  )
  return path.join(packageDirectory, "bin", sourceBinary)
}

function runPostinstall(directory: string, ...args: string[]) {
  const runtime = Bun.which("node") ?? process.execPath
  return Bun.spawnSync({
    cmd: [runtime, path.join(directory, "postinstall.mjs"), ...args],
    cwd: directory,
    stdout: "pipe",
    stderr: "pipe",
  })
}

async function listTree(directory: string): Promise<string[]> {
  const files = await Array.fromAsync(new Bun.Glob("**/*").scan({ cwd: directory, onlyFiles: false }))
  return files.sort()
}

const noBinary = (osName: string, cpu: string) =>
  `BanyanCode does not provide a binary for ${osName}-${cpu}. ` +
  `Expected a banyancode-${osName}-${cpu} optional dependency; ` +
  `reinstall with optional dependencies enabled: npm install -g banyancode`

describe("postinstall platform package selection", () => {
  const cases: Array<{
    name: string
    platform: string
    arch: string
    musl: boolean
    avx2: boolean
    expected: string[]
  }> = [
    {
      name: "glibc x64 with AVX2 prefers the plain package",
      platform: "linux",
      arch: "x64",
      musl: false,
      avx2: true,
      expected: ["linux-x64", "linux-x64-baseline", "linux-x64-musl", "linux-x64-baseline-musl"],
    },
    {
      name: "glibc x64 without AVX2 prefers the baseline package",
      platform: "linux",
      arch: "x64",
      musl: false,
      avx2: false,
      expected: ["linux-x64-baseline", "linux-x64", "linux-x64-baseline-musl", "linux-x64-musl"],
    },
    {
      name: "musl x64 with AVX2 prefers the musl package",
      platform: "linux",
      arch: "x64",
      musl: true,
      avx2: true,
      expected: ["linux-x64-musl", "linux-x64-baseline-musl", "linux-x64", "linux-x64-baseline"],
    },
    {
      name: "musl x64 without AVX2 prefers the baseline musl package",
      platform: "linux",
      arch: "x64",
      musl: true,
      avx2: false,
      expected: ["linux-x64-baseline-musl", "linux-x64-musl", "linux-x64-baseline", "linux-x64"],
    },
    {
      name: "glibc arm64 has no baseline variant",
      platform: "linux",
      arch: "arm64",
      musl: false,
      avx2: false,
      expected: ["linux-arm64", "linux-arm64-musl"],
    },
    {
      name: "musl arm64 prefers the musl package",
      platform: "linux",
      arch: "arm64",
      musl: true,
      avx2: false,
      expected: ["linux-arm64-musl", "linux-arm64"],
    },
    {
      name: "macOS x64 with AVX2 prefers the plain package",
      platform: "darwin",
      arch: "x64",
      musl: false,
      avx2: true,
      expected: ["darwin-x64", "darwin-x64-baseline"],
    },
    {
      name: "macOS x64 without AVX2 prefers the baseline package",
      platform: "darwin",
      arch: "x64",
      musl: false,
      avx2: false,
      expected: ["darwin-x64-baseline", "darwin-x64"],
    },
    {
      name: "macOS arm64 has a single package",
      platform: "darwin",
      arch: "arm64",
      musl: false,
      avx2: false,
      expected: ["darwin-arm64"],
    },
    {
      name: "Windows x64 with AVX2 prefers the plain package",
      platform: "windows",
      arch: "x64",
      musl: false,
      avx2: true,
      expected: ["windows-x64", "windows-x64-baseline"],
    },
    {
      name: "Windows ARM64 falls back to emulated x64",
      platform: "windows",
      arch: "arm64",
      musl: false,
      avx2: false,
      expected: ["windows-arm64", "windows-x64-baseline", "windows-x64"],
    },
  ]

  test("only packages the manifest declares are considered", async () => {
    const { module } = await postinstallFixture()
    expect(
      module.packageNamesFor({
        platform: "linux",
        arch: "x64",
        musl: false,
        avx2: false,
        dependencies: { [`${umbrella}-linux-x64`]: "1.0.0", [`${umbrella}-linux-x64-musl`]: "1.0.0" },
      }),
    ).toEqual([`${umbrella}-linux-x64`, `${umbrella}-linux-x64-musl`])
  })

  test("a platform with no package reports the expected name and the fix", async () => {
    const { module } = await postinstallFixture()
    const expected = noBinary("linux", "riscv64")
    expect(() =>
      module.packageNamesFor({
        platform: "linux",
        arch: "riscv64",
        musl: false,
        avx2: false,
        dependencies: allDependencies,
      }),
    ).toThrow(expected)
  })

  for (const entry of cases) {
    test(entry.name, async () => {
      const { module } = await postinstallFixture()
      expect(
        module.packageNamesFor({
          platform: entry.platform,
          arch: entry.arch,
          musl: entry.musl,
          avx2: entry.avx2,
          dependencies: allDependencies,
        }),
      ).toEqual(entry.expected.map((target) => `${umbrella}-${target}`))
    })
  }
})

describe("postinstall --print-binary", () => {
  test("prints the first installed candidate and writes nothing", async () => {
    const { directory, module } = await postinstallFixture()
    const names = module.packageNames()
    expect(names.length).toBeGreaterThan(0)
    for (const name of names) await installFakePackage(directory, name)
    const before = await listTree(directory)

    const result = runPostinstall(directory, "--print-binary")

    expect(result.stderr.toString()).toBe("")
    expect(result.exitCode).toBe(0)
    expect(result.stdout.toString().trim()).toBe(path.join(directory, "node_modules", names[0]!, "bin", sourceBinary))
    expect(await listTree(directory)).toEqual(before)
  })

  test("names every expected package when no optional dependency is installed", async () => {
    const { directory, module } = await postinstallFixture()
    const names = module.packageNames()

    const result = runPostinstall(directory, "--print-binary")

    expect(result.exitCode).toBe(1)
    expect(result.stdout.toString()).toBe("")
    const stderr = result.stderr.toString()
    expect(stderr).toContain(`BanyanCode has no installed binary for ${platform}-${arch}`)
    for (const name of names) expect(stderr).toContain(name)
    expect(stderr).toContain(`Reinstall with optional dependencies enabled: npm install -g ${umbrella}`)
  })
})

/**
 * Make `binary` a runnable stand-in for the platform executable: the Node
 * runtime itself, so the same fake works on Windows, where a shell script
 * cannot be spawned.
 */
async function nodeAsBinary(binary: string) {
  await rm(binary, { force: true })
  await copyFile(nodeRuntime(), binary)
  await chmod(binary, 0o755)
}

function nodeRuntime() {
  const runtime = Bun.which("node")
  if (!runtime) throw new Error("these tests need Node.js on PATH")
  return runtime
}

describe("postinstall install", () => {
  test("installs the platform binary and sidecar where the launcher finds them", async () => {
    const { directory, module } = await postinstallFixture()
    const name = module.packageNames()[0]!
    const binary = await installFakePackage(directory, name)
    await nodeAsBinary(binary)
    await writeFile(path.join(directory, "bin", umbrella), "launcher placeholder\n")

    const result = runPostinstall(directory)

    expect(result.stderr.toString()).toBe("")
    expect(result.exitCode).toBe(0)
    const sidecar = platform === "windows" ? "banyan-indexer.exe" : "banyan-indexer"
    expect(await readFile(path.join(directory, "bin", sidecar), "utf8")).toBe("")
    const size = Bun.file(binary).size
    if (platform === "windows") {
      // npm's shim runs the launcher through node, so it stays and the executable goes beside it.
      expect(await readFile(path.join(directory, "bin", umbrella), "utf8")).toBe("launcher placeholder\n")
      expect(Bun.file(path.join(directory, "bin", `${umbrella}.exe`)).size).toBe(size)
      return
    }
    expect(Bun.file(path.join(directory, "bin", umbrella)).size).toBe(size)
  }, 30_000)

  test("an .exe bin entry is still replaced in place", async () => {
    const { directory, module } = await postinstallFixture()
    const manifest = JSON.parse(await readFile(path.join(directory, "package.json"), "utf8"))
    manifest.bin = { [umbrella]: `./bin/${umbrella}.exe` }
    await writeFile(path.join(directory, "package.json"), `${JSON.stringify(manifest, null, 2)}\n`)
    const binary = await installFakePackage(directory, module.packageNames()[0]!)
    await nodeAsBinary(binary)
    await writeFile(path.join(directory, "bin", `${umbrella}.exe`), "placeholder\n")

    const result = runPostinstall(directory)

    expect(result.stderr.toString()).toBe("")
    expect(result.exitCode).toBe(0)
    expect(Bun.file(path.join(directory, "bin", `${umbrella}.exe`)).size).toBe(Bun.file(binary).size)
    expect(existsSync(path.join(directory, "bin", `${umbrella}.exe.exe`))).toBe(false)
  }, 30_000)
})

describe("packed umbrella launcher", () => {
  const version = "0.0.0-launcher-test"
  const tarballs = async () => {
    if (!existsSync(npmDir)) return []
    return Array.fromAsync(new Bun.Glob("*.tgz").scan({ cwd: npmDir }))
  }

  test("pack.ts stages the Node launcher as bin/banyancode and declares the bin entry", async () => {
    const dist = await temporaryDirectory("banyancode-pack-")
    const build = path.join(dist, "cli-linux-x64")
    await mkdir(path.join(build, "bin"), { recursive: true })
    await writeFile(path.join(build, "bin", "opencode"), "#!/bin/sh\nexit 0\n")
    await writeFile(
      path.join(build, "package.json"),
      `${JSON.stringify({ name: "@opencode/cli-linux-x64", version })}\n`,
    )

    const before = new Set(await tarballs())
    const result = Bun.spawnSync({
      cmd: [
        process.execPath,
        path.join(repo, "script", "banyancode", "pack.ts"),
        "--dist",
        dist,
        "--no-archives",
        "--version",
        version,
      ],
      cwd: repo,
      stdout: "pipe",
      stderr: "pipe",
    })
    try {
      if (result.exitCode !== 0) throw new Error(`pack.ts failed (${result.exitCode}):\n${result.stderr.toString()}`)

      const staged = path.join(dist, "npm-staging", umbrella)
      const manifest = JSON.parse(await readFile(path.join(staged, "package.json"), "utf8")) as {
        bin: Record<string, string>
        files: string[]
        scripts: Record<string, string>
      }
      expect(manifest.bin).toEqual({ [umbrella]: `./bin/${umbrella}` })
      expect(manifest.files).toContain("postinstall.mjs")
      expect(manifest.scripts.postinstall).toBe("node ./postinstall.mjs")

      const launcher = await readFile(path.join(staged, "bin", umbrella), "utf8")
      expect(launcher).toBe((await readFile(launcherScript, "utf8")).replaceAll("\r\n", "\n"))
      // npm builds the Windows .cmd/.ps1 shims from this line before postinstall runs.
      expect(launcher.startsWith("#!/usr/bin/env node\n")).toBe(true)

      expect(await readFile(path.join(staged, "postinstall.mjs"), "utf8")).toBe(
        await readFile(postinstallScript, "utf8"),
      )
    } finally {
      for (const file of await tarballs()) {
        if (!before.has(file)) await rm(path.join(npmDir, file), { force: true })
      }
    }
  }, 20_000) // Spawns Bun and runs two `bun pm pack` invocations.

  // The fake platform binary is Node, so the first argument is the script it runs.
  const echo = [
    "const args = process.argv.slice(2)",
    'console.log("argc=" + args.length)',
    'args.forEach((arg, index) => console.log("arg" + (index + 1) + "=" + arg))',
    'process.stdin.on("data", (chunk) => process.stdout.write(chunk))',
    'process.stdin.on("end", () => process.exit(7))',
  ].join("\n")
  const expected = ["argc=3", "arg1=one", "arg2=two words", "arg3=*", "stdin-payload", ""].join("\n")

  async function launcherFixture() {
    const { directory, module } = await postinstallFixture()
    const names = module.packageNames()
    for (const name of names) await installFakePackage(directory, name)
    await nodeAsBinary(path.join(directory, "node_modules", names[0]!, "bin", sourceBinary))
    await copyFile(launcherScript, path.join(directory, "bin", umbrella))
    await chmod(path.join(directory, "bin", umbrella), 0o755)
    await writeFile(path.join(directory, "echo.js"), echo)
    return directory
  }

  function runLauncher(cmd: string[], directory: string) {
    return Bun.spawnSync({
      cmd: [...cmd, path.join(directory, "echo.js"), "one", "two words", "*"],
      stdin: Buffer.from("stdin-payload\n"),
      stdout: "pipe",
      stderr: "pipe",
    })
  }

  test("runs the installed platform binary when install scripts were skipped", async () => {
    const directory = await launcherFixture()

    const result = runLauncher([nodeRuntime(), path.join(directory, "bin", umbrella)], directory)

    expect(result.stderr.toString()).toBe("")
    expect(result.exitCode).toBe(7)
    expect(result.stdout.toString().replaceAll("\r\n", "\n")).toBe(expected)
  }, 30_000)

  test.skipIf(process.platform !== "win32")("prefers the executable postinstall put beside it", async () => {
    const directory = await launcherFixture()
    // Remove the package's copy so only the sibling can satisfy the launch.
    await rm(path.join(directory, "node_modules"), { recursive: true, force: true })
    await nodeAsBinary(path.join(directory, "bin", `${umbrella}.exe`))

    const result = runLauncher([nodeRuntime(), path.join(directory, "bin", umbrella)], directory)

    expect(result.stderr.toString()).toBe("")
    expect(result.exitCode).toBe(7)
    expect(result.stdout.toString().replaceAll("\r\n", "\n")).toBe(expected)
  }, 30_000)

  // npm links the command from the global bin directory on POSIX and the kernel runs its shebang.
  test.skipIf(process.platform === "win32")("runs through its shebang from an npm-style symlink", async () => {
    const directory = await launcherFixture()
    const link = path.join(directory, umbrella)
    await symlink(path.join(directory, "bin", umbrella), link)

    const result = runLauncher([link], directory)

    expect(result.stderr.toString()).toBe("")
    expect(result.exitCode).toBe(7)
    expect(result.stdout.toString()).toBe(expected)
  }, 30_000)

  test("names the fix when no platform binary is installed", async () => {
    const { directory } = await postinstallFixture()
    await copyFile(launcherScript, path.join(directory, "bin", umbrella))

    const result = Bun.spawnSync({
      cmd: [nodeRuntime(), path.join(directory, "bin", umbrella), "--version"],
      stdout: "pipe",
      stderr: "pipe",
    })

    expect(result.exitCode).toBe(1)
    expect(result.stderr.toString()).toContain("BanyanCode has no installed binary")
    expect(result.stderr.toString()).toContain(`npm install -g ${umbrella}`)
  })
})
