import { afterAll, describe, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { pathToFileURL } from "node:url"

const repo = path.resolve(import.meta.dir, "../..")
const postinstallScript = path.join(repo, "packages", "cli", "script", "postinstall.mjs")
const launcherScript = path.join(repo, "packages", "cli", "script", "launcher.sh")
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
        bin: { [umbrella]: `./bin/${umbrella}.exe` },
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

describe("postinstall install", () => {
  // The fake platform binary is a POSIX shell script; Windows cannot execute it
  // through `verifyBinary()`.
  test.skipIf(process.platform === "win32")(
    "still replaces the placeholder with the platform binary and sidecar",
    async () => {
      const { directory, module } = await postinstallFixture()
      const name = module.packageNames()[0]!
      const binary = await installFakePackage(directory, name)
      await writeFile(binary, "#!/bin/sh\nexit 0\n")
      await chmod(binary, 0o755)
      await writeFile(path.join(directory, "bin", `${umbrella}.exe`), "launcher placeholder\n")

      const result = runPostinstall(directory)

      expect(result.stderr.toString()).toBe("")
      expect(result.exitCode).toBe(0)
      expect(await readFile(path.join(directory, "bin", `${umbrella}.exe`), "utf8")).toBe("#!/bin/sh\nexit 0\n")
      expect(await readFile(path.join(directory, "bin", "banyan-indexer"), "utf8")).toBe("")
    },
  )
})

describe("packed umbrella launcher", () => {
  const version = "0.0.0-launcher-test"
  const tarballs = async () => {
    if (!existsSync(npmDir)) return []
    return Array.fromAsync(new Bun.Glob("*.tgz").scan({ cwd: npmDir }))
  }

  test("pack.ts stages the launcher as bin/banyancode.exe and declares the bin entry", async () => {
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
      expect(manifest.bin).toEqual({ [umbrella]: `./bin/${umbrella}.exe` })
      expect(manifest.files).toContain("postinstall.mjs")
      expect(manifest.scripts.postinstall).toBe("node ./postinstall.mjs")

      const launcher = await readFile(path.join(staged, "bin", `${umbrella}.exe`), "utf8")
      expect(launcher).toBe((await readFile(launcherScript, "utf8")).replaceAll("\r\n", "\n"))
      expect(launcher.startsWith("#!/bin/sh\n")).toBe(true)
      expect(launcher).toContain('"$runtime" "$package/postinstall.mjs" --print-binary')
      expect(launcher).toContain('exec "$binary" "$@"')

      expect(await readFile(path.join(staged, "postinstall.mjs"), "utf8")).toBe(
        await readFile(postinstallScript, "utf8"),
      )
    } finally {
      for (const file of await tarballs()) {
        if (!before.has(file)) await rm(path.join(npmDir, file), { force: true })
      }
    }
  }, 20_000) // Spawns Bun and runs two `bun pm pack` invocations.

  // Windows npm runs bin/banyancode.exe through its cmd shim, so the POSIX
  // launcher has no meaning there (and no `sh` is guaranteed).
  test.skipIf(process.platform === "win32")(
    "forwards arguments, stdin and the exit code, including through an npm-style symlink",
    async () => {
      const { directory, module } = await postinstallFixture()
      const names = module.packageNames()
      for (const name of names) await installFakePackage(directory, name)
      // The launcher execs the package's own binary; its fake reports whether
      // the sidecar beside it is visible and mirrors the rest of the argv/stdio.
      const binary = path.join(directory, "node_modules", names[0]!, "bin", sourceBinary)
      await writeFile(
        binary,
        '#!/bin/sh\necho "argc=$#"\necho "arg1=$1"\necho "arg2=$2"\necho "arg3=$3"\n' +
          'echo "sidecar=$(test -f "$(dirname "$0")/banyan-indexer" && echo present || echo missing)"\n' +
          'echo "binary=$(basename "$0")"\ncat\nexit 7\n',
      )
      await chmod(binary, 0o755)
      await copyFile(launcherScript, path.join(directory, "bin", `${umbrella}.exe`))
      await chmod(path.join(directory, "bin", `${umbrella}.exe`), 0o755)

      const expected = [
        "argc=3",
        "arg1=one",
        "arg2=two words",
        "arg3=*",
        "sidecar=present",
        `binary=${sourceBinary}`,
        "stdin-payload",
        "",
      ].join("\n")

      const direct = Bun.spawnSync({
        cmd: [path.join(directory, "bin", `${umbrella}.exe`), "one", "two words", "*"],
        stdin: Buffer.from("stdin-payload\n"),
        stdout: "pipe",
        stderr: "pipe",
      })
      expect(direct.stderr.toString()).toBe("")
      expect(direct.exitCode).toBe(7)
      expect(direct.stdout.toString()).toBe(expected)

      const link = path.join(directory, umbrella)
      await symlink(path.join(directory, "bin", `${umbrella}.exe`), link)
      const linked = Bun.spawnSync({
        cmd: [link, "one", "two words", "*"],
        stdin: Buffer.from("stdin-payload\n"),
        stdout: "pipe",
        stderr: "pipe",
      })
      expect(linked.stderr.toString()).toBe("")
      expect(linked.exitCode).toBe(7)
      expect(linked.stdout.toString()).toBe(expected)
    },
    20_000,
  )
})
