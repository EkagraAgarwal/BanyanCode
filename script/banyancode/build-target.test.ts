import { describe, expect, test } from "bun:test"
import path from "node:path"
import {
  BUILD_TARGETS,
  builtExecutable,
  crossReason,
  hostTarget,
  missingNativePackages,
  parseBuildTarget,
  stagedExecutable,
  targetInstallCommand,
  targetNativePackages,
  TARGET_INSTALL_FLAGS,
  TARGET_NAMES,
  withBaseline,
  type BuildTarget,
} from "./build-target"
import { PLATFORMS } from "./platforms"

const known = (name: string): BuildTarget => {
  const target = parseBuildTarget(name)
  if (!target) throw new Error(`test target is not buildable: ${name}`)
  return target
}

describe("target parsing", () => {
  test("accepts every target build.ts knows", () => {
    for (const entry of PLATFORMS) {
      expect(parseBuildTarget(entry.target)?.name, entry.target).toBe(entry.target)
    }
    expect(BUILD_TARGETS).toHaveLength(PLATFORMS.length)
    expect(TARGET_NAMES).toEqual(PLATFORMS.map((entry) => entry.target))
  })

  test("covers the same target list as build.ts's allTargets", async () => {
    const source = await Bun.file(path.resolve(import.meta.dir, "../../packages/cli/script/build.ts")).text()
    const block = source.slice(source.indexOf("const allTargets"), source.indexOf("const targets ="))
    const names = [...block.matchAll(/\{ os: "(\w+)", arch: "(\w+)"(?:, abi: "(\w+)")?(?:, avx2: (false))? \}/g)].map(
      ([, os, arch, abi, avx2]) =>
        `${os === "win32" ? "windows" : os}-${arch}${avx2 ? "-baseline" : ""}${abi ? `-${abi}` : ""}`,
    )
    expect(names.sort()).toEqual([...TARGET_NAMES].sort())
  })

  test("rejects names build.ts does not build", () => {
    for (const value of ["linux-x86", "opencode-linux-x64", "windows-x64-msvc", "linux-x64-gnu", ""]) {
      expect(parseBuildTarget(value), value).toBeUndefined()
    }
  })

  test("trims surrounding whitespace", () => {
    expect(parseBuildTarget(" linux-arm64 ")?.name).toBe("linux-arm64")
  })

  test("keeps os, cpu, libc and baseline apart", () => {
    expect(known("linux-x64-baseline-musl")).toEqual({
      name: "linux-x64-baseline-musl",
      os: "linux",
      cpu: "x64",
      abi: "musl",
      baseline: true,
    })
    expect(known("windows-arm64")).toEqual({ name: "windows-arm64", os: "win32", cpu: "arm64", baseline: false })
    expect(known("darwin-x64-baseline")).toEqual({
      name: "darwin-x64-baseline",
      os: "darwin",
      cpu: "x64",
      baseline: true,
    })
  })
})

describe("host target", () => {
  test("maps the running platform to a build target", () => {
    expect(hostTarget("win32", "x64", false).name).toBe("windows-x64")
    expect(hostTarget("linux", "arm64", false).name).toBe("linux-arm64")
    expect(hostTarget("linux", "x64", true).name).toBe("linux-x64-musl")
    expect(hostTarget("darwin", "arm64", false).name).toBe("darwin-arm64")
  })

  test("rejects platforms and architectures build.ts cannot build", () => {
    expect(() => hostTarget("freebsd", "x64", false)).toThrow("unsupported host platform")
    expect(() => hostTarget("win32", "ia32", false)).toThrow("unsupported host architecture")
  })
})

describe("baseline", () => {
  test("inserts the suffix before the libc", () => {
    expect(withBaseline(known("linux-x64-musl")).name).toBe("linux-x64-baseline-musl")
    expect(withBaseline(known("windows-x64")).name).toBe("windows-x64-baseline")
    expect(withBaseline(known("darwin-x64")).name).toBe("darwin-x64-baseline")
  })

  test("is a no-op on an existing baseline and x64 only", () => {
    expect(withBaseline(known("linux-x64-baseline")).name).toBe("linux-x64-baseline")
    expect(() => withBaseline(known("linux-arm64"))).toThrow("only applies to x64")
  })
})

describe("cross detection", () => {
  test("the host target is not cross, baseline included", () => {
    const host = known("windows-x64")
    expect(crossReason(host, host)).toBeUndefined()
    expect(crossReason(known("windows-x64-baseline"), host)).toBeUndefined()
  })

  test("reports a different OS", () => {
    expect(crossReason(known("linux-arm64"), known("windows-x64"))).toContain("target linux differs from the host windows")
  })

  test("reports a different CPU", () => {
    expect(crossReason(known("windows-arm64"), known("windows-x64"))).toContain("target arm64 differs")
  })

  test("reports a different libc on Linux", () => {
    expect(crossReason(known("linux-x64-musl"), known("linux-x64"))).toContain("target libc musl differs")
    expect(crossReason(known("linux-x64"), known("linux-x64-musl"))).toContain("target libc glibc differs")
  })
})

describe("target native packages", () => {
  test("names the native optional packages per platform", () => {
    expect(targetNativePackages(known("linux-arm64"))).toEqual([
      { name: "@opencode/pty-linux-arm64-gnu", parent: "@opencode/pty" },
      { name: "@opentui/core-linux-arm64", parent: "@opentui/core" },
      { name: "@parcel/watcher-linux-arm64-glibc", parent: "@parcel/watcher" },
    ])
    expect(targetNativePackages(known("linux-x64-musl")).map((item) => item.name)).toEqual([
      "@opencode/pty-linux-x64-musl",
      "@opentui/core-linux-x64-musl",
      "@parcel/watcher-linux-x64-musl",
    ])
    expect(targetNativePackages(known("windows-arm64")).map((item) => item.name)).toEqual([
      "@opencode/pty-win32-arm64",
      "@opentui/core-win32-arm64",
      "@parcel/watcher-win32-arm64",
    ])
    expect(targetNativePackages(known("darwin-x64")).map((item) => item.name)).toEqual([
      "@opencode/pty-darwin-x64",
      "@opentui/core-darwin-x64",
      "@parcel/watcher-darwin-x64",
    ])
  })

  test("reports exactly the packages that are not installed", () => {
    const natives = targetNativePackages(known("linux-arm64-musl"))
    const [pty, opentui, watcher] = natives
    if (!pty || !opentui || !watcher) throw new Error("expected three native packages")
    const present = new Set([opentui.name])
    expect(missingNativePackages(natives, (item) => present.has(item.name))).toEqual([pty, watcher])
    expect(missingNativePackages(natives, () => true)).toEqual([])
  })
})

describe("target install", () => {
  test("widens the platform filter without saving the extra packages", () => {
    expect(TARGET_INSTALL_FLAGS).toEqual(["--os=*", "--cpu=*", "--libc=*", "--no-save"])
    expect(targetInstallCommand()).toBe('bun install --os="*" --cpu="*" --libc="*" --no-save')
  })
})

describe("artifact names", () => {
  test("only a Windows target gets .exe", () => {
    expect(builtExecutable(known("windows-arm64"))).toBe("opencode.exe")
    expect(builtExecutable(known("linux-arm64"))).toBe("opencode")
    expect(stagedExecutable(known("windows-x64"))).toBe("banyancode.exe")
    expect(stagedExecutable(known("linux-arm64"))).toBe("banyancode")
    expect(stagedExecutable(known("darwin-arm64"))).toBe("banyancode")
  })
})
