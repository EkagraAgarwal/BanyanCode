import { Database } from "bun:sqlite"
import { readdirSync, realpathSync } from "node:fs"
import { cp, mkdir, readdir, stat } from "node:fs/promises"
import { homedir } from "node:os"
import { dirname, join } from "node:path"
import { command, record, root } from "./common"
import { harnessHome } from "./run-config"
import type { Run } from "./run-config"

export const image = process.env.FB_DOCKER_IMAGE ?? "framebench-inferframe:v2"
export const containerHome = "/home/contractor"
export const hostUid = process.getuid?.() ?? 1001
export const hostGid = process.getgid?.() ?? 1001
const dockerRoot = join(root, "..", "docker")

export function dockerBinary() {
  const found = Bun.which("docker")
  if (!found) throw new Error("docker is not installed")
  return found
}

export function buildArgv() {
  return [
    dockerBinary(),
    "build",
    "--build-arg",
    `HOST_UID=${hostUid}`,
    "--build-arg",
    `HOST_GID=${hostGid}`,
    "-t",
    image,
    dockerRoot,
  ]
}

export async function ensureImage() {
  const probe = Bun.spawnSync(
    [dockerBinary(), "image", "inspect", "--format", '{{index .Config.Labels "framebench.uid"}}', image],
    { stdout: "pipe", stderr: "ignore" },
  )
  if (probe.success && probe.stdout.toString().trim() === String(hostUid)) return
  console.error(`Building ${image} for uid ${hostUid} (one-time, needs network)...`)
  const build = Bun.spawn(buildArgv(), { stdout: "inherit", stderr: "inherit" })
  if ((await build.exited) !== 0) throw new Error(`docker image build failed for ${image}`)
}

export function containerName(run: Run) {
  return `fb-${run.id}-${process.pid}`.toLowerCase().replace(/[^a-z0-9_.-]/g, "-")
}

// The docker client copies `-e KEY` values from this environment, so credentials
// never reach argv or the run log; Docker gets no other host variables.
export function dockerEnv(extra: Record<string, string> = {}) {
  return {
    PATH: process.env.PATH ?? "/usr/bin:/bin",
    ...extra,
  }
}

export function harnessRunArgs(
  run: Run,
  workspace: string,
  home: string,
  binary: string,
  argv: string[],
  options: { network?: "none" } = {},
) {
  return containerRunArgs(run, workspace, home, binary, [`/usr/local/bin/${run.harness}`, ...argv], options)
}

export function containerRunArgs(
  run: Run,
  workspace: string,
  home: string,
  binary: string,
  command: string[],
  options: { network?: "none" } = {},
) {
  const secrets = harnessHome(run.harness)
    .env.filter((key) => process.env[key])
    .flatMap((key) => ["-e", key])
  return [
    dockerBinary(),
    "run",
    "--rm",
    "--name",
    containerName(run),
    "--hostname",
    "inferframe",
    "--init",
    ...(options.network ? ["--network", options.network] : []),
    "--user",
    `${hostUid}:${hostGid}`,
    "--cap-drop",
    "ALL",
    "--security-opt",
    "no-new-privileges",
    "-e",
    `HOME=${containerHome}`,
    "-e",
    "PATH=/usr/local/bin:/usr/bin:/bin",
    "-e",
    "LANG=C.UTF-8",
    "-e",
    "GIT_CONFIG_NOSYSTEM=1",
    "-e",
    "GIT_CONFIG_GLOBAL=/dev/null",
    ...secrets,
    "-w",
    "/work",
    "--mount",
    `type=bind,src=${workspace},dst=/work`,
    "--mount",
    `type=bind,src=${home},dst=${containerHome}`,
    "--mount",
    `type=bind,src=${binary},dst=/usr/local/bin/${run.harness},readonly`,
    ...companions(run, binary).flatMap((file) => [
      "--mount",
      `type=bind,src=${file.src},dst=/usr/local/bin/${file.name},readonly`,
    ]),
    "--tmpfs",
    "/tmp:rw,exec,nosuid,size=2g",
    image,
    ...command,
  ]
}

const probeScript = [
  "set -eu",
  `test "$(id -u)" = "${hostUid}" || { echo "unexpected uid $(id -u)"; exit 40; }`,
  "test -w /work",
  "test ! -e /var/run/docker.sock",
  "test ! -e /home/ubuntu/wt",
  "if grep -q ' /home/ubuntu ' /proc/self/mountinfo; then echo 'host home mounted'; exit 44; fi",
  'if ls "$HOME/wt" >/dev/null 2>&1; then echo "host wt visible"; exit 42; fi',
  'for rel in wt BanyanCode fb-runs .config/gh .git-credentials .ssh; do test ! -e "$HOME/$rel" || { echo "visible: $rel"; exit 43; }; done',
  "echo sandbox-ok",
].join("\n")

export async function dockerProbe(run: Run, workspace: string, home: string, binary: string) {
  return command(containerRunArgs(run, workspace, home, binary, ["sh", "-ec", probeScript]), { env: dockerEnv() })
}

export async function harnessVersion(run: Run, workspace: string, home: string, binary: string) {
  return command(harnessRunArgs(run, workspace, home, binary, ["--version"]), { env: dockerEnv() }).trim()
}

export async function seedHome(run: Run, home: string) {
  await mkdir(home, { recursive: true, mode: 0o700 })
  await Promise.all(
    harnessHome(run.harness).dirs.map((dir) => mkdir(join(home, dir), { recursive: true, mode: 0o700 })),
  )
  const host = homedir()
  switch (run.harness) {
    case "banyancode": {
      await copyTree(join(host, ".config", "banyancode"), join(home, ".config", "banyancode"))
      await runConfig(join(home, ".config", "banyancode", "banyancode.json"))
      if (claudeAgent(run)) await copyClaudeHome(host, home)
      const data = join(host, ".local", "share", "banyancode")
      const target = join(home, ".local", "share", "banyancode")
      await mkdir(target, { recursive: true, mode: 0o700 })
      for (const name of await readdir(data).catch(() => [])) {
        const source = join(data, name)
        if (name === "banyancode.db") {
          // A WAL-mode copy of db/wal/shm taken while the live server writes can be
          // inconsistent; VACUUM INTO produces one self-contained snapshot file.
          // The signed-in production database seeds both channels: a dev-channel
          // build opens banyancode-dev.db, and a fresh one would hold no credentials.
          const db = new Database(source, { readonly: true })
          try {
            for (const file of ["banyancode.db", "banyancode-dev.db"])
              db.exec(`VACUUM INTO '${join(target, file).replaceAll("'", "''")}'`)
          } finally {
            db.close()
          }
        }
        if (name === "auth.json" || name === "account.json") await cp(source, join(target, name))
      }
      return
    }
    case "codex":
      await copyTree(join(host, ".codex"), join(home, ".codex"))
      return
    case "claude":
      await copyClaudeHome(host, home)
  }
}

async function copyTree(from: string, to: string) {
  const info = await stat(from).catch(() => null)
  if (!info?.isDirectory()) return
  await cp(from, to, { recursive: true, force: true, dereference: false })
}

/**
 * Codex ships helper executables beside its binary (codex-code-mode-host,
 * codex-exec-server) and runs nothing without them.
 */
function companions(run: Run, binary: string) {
  if (run.harness === "banyancode" && claudeAgent(run)) {
    // BanyanCode's claude-agent provider drives the Claude Code CLI.
    const claude = Bun.which("claude")
    return claude ? [{ src: realpathSync(claude), name: "claude" }] : []
  }
  if (run.harness !== "codex") return []
  const dir = dirname(binary)
  return readdirSync(dir)
    .filter((name) => name.startsWith("codex-"))
    .map((name) => ({ src: join(dir, name), name }))
}

const claudeAgent = (run: Run) => run.model?.startsWith("claude-agent/") === true

async function copyClaudeHome(host: string, home: string) {
  await copyTree(join(host, ".claude"), join(home, ".claude"))
  if ((await stat(join(host, ".claude.json")).catch(() => null))?.isFile()) {
    await cp(join(host, ".claude.json"), join(home, ".claude.json"))
  }
}

/**
 * The run's private copy of the BanyanCode config. Headless `banyancode run`
 * exits when the session goes idle even while background subagents work, so
 * subagents stay in the foreground. Per-agent model overrides are dropped so
 * every subagent uses the model under test, and MCP servers are dropped so a
 * run sees only the harness's own tools.
 */
async function runConfig(path: string) {
  const file = Bun.file(path)
  const config = (await file.exists()) ? record(JSON.parse(await file.text())) : {}
  const { agent: _agent, mcp: _mcp, ...rest } = config
  await Bun.write(path, JSON.stringify({ ...rest, banyancode_background_subagents: false }, null, 2) + "\n")
}
