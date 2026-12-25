/**
 * Install-telemetry helpers shared by the `telemetry` subcommands.
 *
 * The setting comes from the plugin's own config loader, so these commands
 * report what the server will do. They stay local (no server boot: the point of
 * `telemetry off` is to stop the next server from pinging).
 */
import { execFile } from "node:child_process"
import { readFile } from "node:fs/promises"
import path from "node:path"
import { promisify } from "node:util"
import { load, updateConfig } from "@banyancode/plugin/config"
import { Global } from "@opencode/util/global"

export type TelemetrySetting = "on" | "off"

export const installFile = () => path.join(Global.Path.state, "install.json")

/**
 * The root the server searches project config from. A linked worktree is
 * searched from its main checkout, like every other folder of the project.
 */
export const projectRoot = async (directory: string) => {
  const output = await promisify(execFile)(
    "git",
    ["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"],
    { cwd: directory },
  ).then(
    (result) => result.stdout.trim().split(/\r?\n/),
    () => [],
  )
  if (!output[0] || !output[2]) return directory
  return output[1] === output[2] ? output[0] : path.dirname(output[2])
}

/** Whether install telemetry is on for this folder, and which setting decided it. */
export const readTelemetry = async (env: NodeJS.ProcessEnv = process.env) => {
  const directory = process.cwd()
  const loaded = await load({
    directory,
    projectRoot: await projectRoot(directory),
    env,
  })
  const setting = loaded.config.banyancode_telemetry
  const variable =
    env.BANYANCODE_TELEMETRY === "off"
      ? "BANYANCODE_TELEMETRY=off"
      : env.DO_NOT_TRACK === "1"
        ? "DO_NOT_TRACK=1"
        : undefined
  return {
    enabled: variable === undefined && setting !== "off",
    setting,
    source: variable ? `${variable} in the environment` : (loaded.telemetrySource ?? "the default"),
    errors: loaded.errors,
  }
}

export const readInstallId = async (): Promise<string | undefined> => {
  const content = await readFile(installFile(), "utf8").catch(() => undefined)
  if (content === undefined) return undefined
  try {
    const parsed: unknown = JSON.parse(content)
    if (typeof parsed !== "object" || parsed === null) return undefined
    const id = (parsed as Record<string, unknown>).install_id
    return typeof id === "string" ? id : undefined
  } catch {
    return undefined
  }
}

/**
 * Edits the global config the server reads (banyancode.jsonc before .json,
 * BANYANCODE_CONFIG_DIR honoured) in place, keeping comments and other keys.
 */
export const writeTelemetrySetting = (setting: TelemetrySetting) =>
  updateConfig({ scope: "global" }, { banyancode_telemetry: setting })
