import { describe, expect, test } from "bun:test"
import path from "node:path"
import { cargoEnv, discoverCargo, withCargoOnPath } from "../../packages/cli/script/native-indexer"

const absent = () => false

describe("cargo discovery", () => {
  test("prefers cargo on PATH", () => {
    const probes: string[] = []
    const cargo = discoverCargo({
      env: { CARGO_HOME: path.join("scratch", "cargo-home") },
      platform: "linux",
      onPath: (command) => {
        probes.push(command)
        return true
      },
      exists: () => true,
    })
    expect(cargo).toEqual({ command: "cargo", origin: "PATH" })
    expect(probes).toEqual(["cargo"])
  })

  test("falls back to $CARGO_HOME/bin", () => {
    const cargoHome = path.join("scratch", "cargo-home")
    const file = path.join(cargoHome, "bin", "cargo.exe")
    const cargo = discoverCargo({
      env: { CARGO_HOME: cargoHome, USERPROFILE: path.join("scratch", "user") },
      platform: "win32",
      onPath: absent,
      exists: (candidate) => candidate === file,
    })
    expect(cargo).toEqual({ command: file, origin: "CARGO_HOME", bin: path.join(cargoHome, "bin") })
  })

  test("falls back to rustup's ~/.cargo/bin", () => {
    const home = path.join("scratch", "user")
    const file = path.join(home, ".cargo", "bin", "cargo")
    const cargo = discoverCargo({
      env: { HOME: home },
      platform: "linux",
      onPath: absent,
      exists: (candidate) => candidate === file,
    })
    expect(cargo).toEqual({ command: file, origin: "rustup", bin: path.dirname(file) })
  })

  test("checks $CARGO_HOME before the rustup default", () => {
    const cargoHome = path.join("scratch", "cargo-home")
    const cargoHomeFile = path.join(cargoHome, "bin", "cargo")
    const rustupFile = path.join("scratch", "user", ".cargo", "bin", "cargo")
    const cargo = discoverCargo({
      env: { CARGO_HOME: cargoHome, HOME: path.join("scratch", "user") },
      platform: "linux",
      onPath: absent,
      exists: (candidate) => candidate === cargoHomeFile || candidate === rustupFile,
    })
    expect(cargo?.command).toBe(cargoHomeFile)
    expect(cargo?.origin).toBe("CARGO_HOME")
  })

  test("uses %USERPROFILE% for the rustup default on Windows", () => {
    const home = path.join("scratch", "user")
    const file = path.join(home, ".cargo", "bin", "cargo.exe")
    const cargo = discoverCargo({
      env: { USERPROFILE: home },
      platform: "win32",
      onPath: absent,
      exists: (candidate) => candidate === file,
    })
    expect(cargo?.command).toBe(file)
    expect(cargo?.origin).toBe("rustup")
  })

  test("returns undefined when cargo exists nowhere", () => {
    expect(
      discoverCargo({
        env: { HOME: path.join("scratch", "user") },
        platform: "linux",
        onPath: absent,
        exists: absent,
      }),
    ).toBeUndefined()
  })
})

describe("cargo PATH", () => {
  test("prepends the cargo directory and keeps the existing PATH", () => {
    expect(
      withCargoOnPath({ command: path.join("opt", "rust", "cargo"), origin: "rustup", bin: path.join("opt", "rust") }, {
        PATH: path.join("usr", "bin"),
      }),
    ).toEqual({ PATH: `${path.join("opt", "rust")}${path.delimiter}${path.join("usr", "bin")}` })
  })

  test("keeps the platform's spelling of the variable", () => {
    const env = withCargoOnPath({ command: "cargo.exe", origin: "rustup", bin: path.join("rust") }, { Path: path.join("windows") })
    expect(env).toEqual({ Path: `${path.join("rust")}${path.delimiter}${path.join("windows")}` })
  })

  test("adds nothing when cargo is already on PATH", () => {
    expect(withCargoOnPath({ command: "cargo", origin: "PATH" }, { PATH: path.join("usr", "bin") })).toEqual({})
  })
})

describe("cargo child environment", () => {
  // Bun's `$.env()` replaces the environment, so the child env must carry
  // everything: with only the override, CI's `cargo zigbuild` lost PATH and
  // failed with "Failed to find zig" (26.12.1 release build).
  test("keeps the whole environment when cargo is already on PATH", () => {
    const base = { PATH: path.join("usr", "bin"), ZIG_HOME: path.join("opt", "zig"), HOME: path.join("home", "ci") }
    expect(cargoEnv({ command: "cargo", origin: "PATH" }, base)).toEqual(base)
  })

  test("keeps the whole environment and prepends a discovered cargo directory", () => {
    const base = { PATH: path.join("usr", "bin"), ZIG_HOME: path.join("opt", "zig") }
    const env = cargoEnv({ command: path.join("opt", "rust", "cargo"), origin: "rustup", bin: path.join("opt", "rust") }, base)
    expect(env.ZIG_HOME).toBe(base.ZIG_HOME)
    expect(env.PATH).toBe(`${path.join("opt", "rust")}${path.delimiter}${path.join("usr", "bin")}`)
  })
})
