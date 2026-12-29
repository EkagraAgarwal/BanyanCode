#!/usr/bin/env bun
// Stage the files for the Windows setup program and compile it with Inno Setup.
//
//   bun packages/native/script/build-installer.ts --version=<v>
//     --native-zip=<path> --cli-dir=<dir> [--outdir=<dir>] [--iscc=<path>]
//     [--skip-compile]
//
// --cli-dir is the windows-x64 CLI artifact the publish workflow built
// (packages/cli/dist/cli-windows-x64). Its bin/opencode.exe is the CLI and
// bin/banyan-indexer.exe is the sidecar, the two files the npm platform
// package ships, plus the package.json this script writes for the flat
// install folder. --skip-compile only stages the files. It never installs.
import { existsSync } from "node:fs"
import { copyFile, mkdir, readFile, rm } from "node:fs/promises"
import path from "node:path"

const native = path.resolve(import.meta.dir, "..")
const repo = path.resolve(native, "../..")
const args = process.argv.slice(2)
const flag = (name: string): string | undefined => {
  const inline = args.find((arg) => arg.startsWith(`--${name}=`))
  if (inline) return inline.slice(`--${name}=`.length)
  const index = args.indexOf(`--${name}`)
  if (index === -1) return undefined
  const next = args[index + 1]
  return next !== undefined && !next.startsWith("--") ? next : undefined
}
const fail = (message: string): never => {
  console.error(message)
  process.exit(2)
}

if (args.includes("--help") || args.includes("-h")) {
  console.log(
    [
      "usage: bun packages/native/script/build-installer.ts --version=<v> --native-zip=<path> --cli-dir=<dir> [options]",
      "",
      "  --outdir <dir>       output directory (default: packages/native/dist)",
      "  --iscc <path>        Inno Setup compiler (default: the preinstalled Inno Setup 6)",
      "  --skip-compile       stage the installer files only, do not compile",
    ].join("\n"),
  )
  process.exit(0)
}

const version = flag("version")?.trim().replace(/^v/, "") || "0.1.0-dev"
const nativeZipValue = flag("native-zip")
const cliDirValue = flag("cli-dir")
if (!nativeZipValue) fail("build-installer: --native-zip is required")
if (!cliDirValue) fail("build-installer: --cli-dir is required")
const nativeZip = path.resolve(nativeZipValue)
const cliDir = path.resolve(cliDirValue)
const outdir = path.resolve(native, flag("outdir") ?? "dist")
const staging = path.join(outdir, "installer-staging")
const setupExe = path.join(outdir, "banyancode-setup-windows-x64.exe")
const skipCompile = args.includes("--skip-compile")

if (!existsSync(nativeZip)) fail(`build-installer: native zip not found at ${nativeZip}`)
const cliExeSource = existsSync(path.join(cliDir, "bin", "banyancode.exe"))
  ? path.join(cliDir, "bin", "banyancode.exe")
  : path.join(cliDir, "bin", "opencode.exe")
const sidecarSource = path.join(cliDir, "bin", "banyan-indexer.exe")
if (!existsSync(cliExeSource)) fail(`build-installer: CLI executable not found at ${cliExeSource}`)
if (!existsSync(sidecarSource)) fail(`build-installer: CLI sidecar not found at ${sidecarSource}`)
const artifactManifest = path.join(cliDir, "package.json")
if (existsSync(artifactManifest)) {
  const built = JSON.parse(await readFile(artifactManifest, "utf8")) as { version?: string }
  if (built.version !== undefined && built.version !== version) {
    fail(`build-installer: CLI artifact was built as ${built.version}, expected ${version}`)
  }
}

await rm(staging, { recursive: true, force: true })
await mkdir(staging, { recursive: true })
await mkdir(outdir, { recursive: true })
// Git Bash puts GNU tar first on PATH. It reads `C:` as a host name and cannot open a zip.
const systemTar = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe")
await run([existsSync(systemTar) ? systemTar : "tar", "-xf", nativeZip, "-C", staging])
await rm(path.join(staging, "README.txt"), { force: true })
for (const name of ["banyancode-desktop.exe", "THIRD-PARTY-LICENSES.txt"]) {
  if (!existsSync(path.join(staging, name))) fail(`build-installer: native zip is missing ${name}`)
}
await copyFile(cliExeSource, path.join(staging, "banyancode.exe"))
await copyFile(sidecarSource, path.join(staging, "banyan-indexer.exe"))
await copyFile(path.join(repo, "LICENSE"), path.join(staging, "LICENSE"))
await writePackageJson()
await Bun.write(
  path.join(staging, "banyancode-setup.json"),
  `${JSON.stringify({ installer: "windows-setup", version }, null, 2)}\n`,
)
console.log(`build-installer: staged ${staging} for version ${version}`)

if (skipCompile) {
  console.log(`build-installer: --skip-compile set, not compiling`)
  console.log(staging)
  process.exit(0)
}

const iscc = findCompiler(flag("iscc"))
const iss = path.join(native, "installer", "banyancode.iss")
console.log(`build-installer: using ${iscc}`)
await run([
  iscc,
  "/Q",
  `/DSourceDir=${staging}`,
  `/DOutputDir=${outdir}`,
  `/DMyAppVersion=${version}`,
  iss,
])
if (!existsSync(setupExe)) fail(`build-installer: setup program was not created at ${setupExe}`)

// Signing goes here later. The setup program is unsigned today, so Windows
// shows a SmartScreen prompt. When a signing certificate is available, sign
// setupExe at this point, before the checksum below is written.

const hasher = new Bun.CryptoHasher("sha256")
hasher.update(await Bun.file(setupExe).arrayBuffer())
await Bun.write(`${setupExe}.sha256`, `${hasher.digest("hex")}  banyancode-setup-windows-x64.exe\n`)
console.log(`  setup    ${setupExe} (${Bun.file(setupExe).size} bytes)`)
console.log(`  checksum ${setupExe}.sha256`)
console.log(setupExe)

async function writePackageJson() {
  // The files of the npm windows-x64 platform package, for the flat folder
  // this setup program installs. The bin path follows the flat layout.
  const manifest = {
    name: "@banyancode/banyancode-windows-x64",
    description: "BanyanCode binary for windows-x64",
    version,
    license: "MIT",
    repository: { type: "git", url: "git+https://github.com/EkagraAgarwal/BanyanCode.git" },
    bin: { banyancode: "./banyancode.exe" },
    files: ["bin"],
    os: ["win32"],
    cpu: ["x64"],
  }
  await Bun.write(path.join(staging, "package.json"), `${JSON.stringify(manifest, null, 2)}\n`)
}

function findCompiler(requested: string | undefined) {
  const candidates = [
    requested,
    process.env.INNO_SETUP_COMPILER,
    "C:\\Program Files (x86)\\Inno Setup 6\\ISCC.exe",
    "C:\\Program Files\\Inno Setup 6\\ISCC.exe",
    Bun.which("iscc") ?? undefined,
  ].filter((candidate): candidate is string => Boolean(candidate))
  for (const candidate of candidates) {
    if (existsSync(candidate)) return candidate
  }
  fail(
    "build-installer: ISCC.exe was not found. Install Inno Setup 6, or pass --iscc=<path>. The GitHub windows-latest runner ships Inno Setup 6.7.1.",
  )
}

async function run(command: string[]) {
  const child = Bun.spawn(command, { cwd: repo, stdio: ["inherit", "inherit", "inherit"] })
  const code = await child.exited
  if (code !== 0) fail(`${command[0]} exited ${code}`)
}
