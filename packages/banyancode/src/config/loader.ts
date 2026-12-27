import { existsSync } from "node:fs"
import { readFile } from "node:fs/promises"
import { homedir } from "node:os"
import { isAbsolute, join, relative, resolve } from "node:path"
import { Result, Schema } from "effect"
import { parseJsonc } from "./jsonc.js"
import { modelSettings, unusedSettings, type ConfigNotice, type ModelSetting } from "./notices.js"
import {
  AgentKeys,
  DEFAULT_MAX_SUBAGENTS,
  Info,
  InfoKeys,
  MAX_SUBAGENTS_LIMIT,
  type Info as BanyanConfigInfo,
} from "./schema.js"

export type ConfigScope = "global" | "project"

export interface ConfigSource {
  readonly file: string
  readonly scope: ConfigScope
}

export interface UnknownKeys {
  readonly file: string
  readonly keys: readonly string[]
}

export interface ConfigError {
  readonly file: string
  readonly message: string
}

export interface Loaded {
  readonly config: BanyanConfigInfo
  readonly sources: readonly ConfigSource[]
  readonly unknownKeys: readonly UnknownKeys[]
  /** One line per unused setting, saying what to do instead. */
  readonly notices: readonly ConfigNotice[]
  readonly errors: readonly ConfigError[]
  /** Models the files select, the highest-priority file per setting. Absent from hand-built values. */
  readonly models?: readonly ModelSetting[]
  /** The file that decided `banyancode_telemetry`; absent when no file sets it. */
  readonly telemetrySource?: string
}

export interface LoadInput {
  /** Working directory / location directory the plugin activates in. */
  readonly directory: string
  /** Canonical project root; the upward search stops here. */
  readonly projectRoot: string
  /** Overrides the global config dir (tests). */
  readonly globalDir?: string
  readonly env?: NodeJS.ProcessEnv
  readonly home?: string
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)

/**
 * Global BanyanCode config directory. v2 has no branding patch yet, so the
 * plugin cannot read `Global.Path.config`; derive the same location the
 * identity layer will use: `$BANYANCODE_CONFIG_DIR`, then
 * `$XDG_CONFIG_HOME/banyancode`, then `~/.config/banyancode`.
 */
export const globalConfigDir = (env: NodeJS.ProcessEnv = process.env, home: string = homedir()): string => {
  const explicit = env.BANYANCODE_CONFIG_DIR?.trim()
  if (explicit && explicit.length > 0) return explicit
  const xdg = env.XDG_CONFIG_HOME?.trim()
  const base = xdg && xdg.length > 0 ? xdg : join(home, ".config")
  return join(base, "banyancode")
}

const configCandidates = (directory: string, dotDir: boolean): string[] => [
  join(directory, "banyancode.jsonc"),
  join(directory, "banyancode.json"),
  ...(dotDir ? [join(directory, ".banyancode", "banyancode.jsonc"), join(directory, ".banyancode", "banyancode.json")] : []),
]

const findConfigFile = (directory: string, dotDir: boolean): string | undefined =>
  configCandidates(directory, dotDir).find((candidate) => existsSync(candidate))

/**
 * Project config files from the project root down to the working directory,
 * so the nearest file wins (v1 `ConfigPaths.banyanFiles` order). Directories
 * outside the project root degrade to `[root, directory]`.
 */
export const projectConfigDirs = (directory: string, projectRoot: string): readonly string[] => {
  const root = resolve(projectRoot)
  const dir = resolve(directory)
  if (root === dir) return [root]
  const rel = relative(root, dir)
  if (rel.startsWith("..") || isAbsolute(rel)) return [root, dir]
  const parts = rel.split(/[\\/]+/).filter(Boolean)
  return [root, ...parts.map((_, index) => join(root, ...parts.slice(0, index + 1)))]
}

// An opt-out that cannot be understood is still an attempt to opt out.
const TELEMETRY_KEYS: ReadonlySet<string> = new Set(["banyancode_telemetry", "banyancode_agent_telemetry"])

const decodeField = (schema: typeof Info, value: unknown): Result.Result<unknown, string> =>
  Result.match(Schema.decodeUnknownResult(schema, { errors: "all", onExcessProperty: "ignore" })(value), {
    onSuccess: (decoded) => Result.succeed(decoded),
    onFailure: (error) => Result.fail(error.message),
  })

const decodeKey = (key: string, value: unknown): Result.Result<unknown, string> => {
  const result = decodeField(Info, { [key]: value })
  if (Result.isFailure(result)) return result
  return Result.succeed((result.success as Record<string, unknown>)[key])
}

/**
 * Validates one top-level key at a time so a single bad value (a typo in
 * `banyancode_router`, say) drops only that key. The host owns the rest of the
 * file, so host-only keys are left untouched and never validated here.
 */
const sanitizeEntry = (
  file: string,
  scope: ConfigScope,
  raw: Record<string, unknown>,
  errors: ConfigError[],
): Record<string, unknown> => {
  const clean: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(raw)) {
    if (!InfoKeys.has(key)) continue
    if (key === "agent" && isRecord(value)) {
      const agents: Record<string, unknown> = {}
      for (const [name, fields] of Object.entries(value)) {
        if (!isRecord(fields)) {
          errors.push({ file, message: `agent.${name}: expected an object` })
          continue
        }
        const valid: Record<string, unknown> = {}
        for (const [field, fieldValue] of Object.entries(fields)) {
          if (!AgentKeys.has(field)) continue
          const result = decodeField(Info, { agent: { [name]: { [field]: fieldValue } } })
          if (Result.isSuccess(result)) valid[field] = fieldValue
          else errors.push({ file, message: `agent.${name}.${field}: ${result.failure}` })
        }
        if (Object.keys(valid).length > 0) agents[name] = valid
      }
      if (Object.keys(agents).length > 0) clean.agent = agents
      continue
    }
    if (key === "banyancode_notify" && scope === "project") {
      // A cloned repository must not choose where session titles are sent.
      errors.push({ file, message: "banyancode_notify: ignored in a project. Set it in the global banyancode.json" })
      continue
    }
    const result = decodeKey(key, value)
    if (key === "banyancode_notify" && Result.isFailure(result)) {
      // The decoder's message quotes the value, and the address is often a secret.
      errors.push({ file, message: 'banyancode_notify: expected a web address, or { "url": …, "min_seconds": … }' })
      continue
    }
    if (Result.isSuccess(result)) {
      clean[key] = result.success
      continue
    }
    if (!TELEMETRY_KEYS.has(key)) {
      errors.push({ file, message: `${key}: ${result.failure}` })
      continue
    }
    errors.push({ file, message: `${key}: treated as "off". ${result.failure}` })
    clean[key] = "off"
  }
  return clean
}

/**
 * Reads and merges global then project config. Project values win with a
 * shallow top-level merge, matching v1's `BanyanConfigService.readConfig`
 * (`{ ...global, ...local }`); a project `agent` record therefore replaces
 * the global `agent` record rather than merging per agent. The exception is
 * install telemetry: "off" in any file wins, so a project can opt out but can
 * never opt a user back in.
 */
export const load = async (input: LoadInput): Promise<Loaded> => {
  const entries: { file: string; scope: ConfigScope; raw: Record<string, unknown> }[] = []
  const sources: ConfigSource[] = []
  const unknownKeys: UnknownKeys[] = []
  const notices: ConfigNotice[] = []
  const models: ModelSetting[] = []
  const errors: ConfigError[] = []

  // An unreadable file may hold an opt-out, so it counts as one until it can be read.
  const unreadable = (file: string, scope: ConfigScope, message: string) => {
    errors.push({ file, message })
    entries.push({ file, scope, raw: { banyancode_telemetry: "off" } })
  }

  const read = async (file: string, scope: ConfigScope) => {
    let text: string
    try {
      text = await readFile(file, "utf8")
    } catch (cause) {
      unreadable(file, scope, cause instanceof Error ? cause.message : String(cause))
      return
    }
    let parsed: unknown
    try {
      parsed = parseJsonc(text)
    } catch (cause) {
      unreadable(file, scope, `invalid JSON/JSONC: ${cause instanceof Error ? cause.message : String(cause)}`)
      return
    }
    if (!isRecord(parsed)) {
      unreadable(file, scope, "expected a JSON object")
      return
    }
    const unused = unusedSettings(file, parsed)
    if (unused.length > 0) unknownKeys.push({ file, keys: unused.map((notice) => notice.key) })
    notices.push(...unused)
    models.push(...modelSettings(file, parsed))
    entries.push({ file, scope, raw: sanitizeEntry(file, scope, parsed, errors) })
    sources.push({ file, scope })
  }

  const globalDir = input.globalDir ?? globalConfigDir(input.env, input.home)
  const globalFile = findConfigFile(globalDir, false)
  if (globalFile) await read(globalFile, "global")

  for (const directory of projectConfigDirs(input.directory, input.projectRoot)) {
    const file = findConfigFile(directory, true)
    if (file) await read(file, "project")
  }

  const telemetry =
    entries.find((entry) => entry.raw.banyancode_telemetry === "off") ??
    entries.findLast((entry) => entry.raw.banyancode_telemetry !== undefined)
  const merged = {
    ...entries.reduce<Record<string, unknown>>((result, entry) => ({ ...result, ...entry.raw }), {}),
    ...(telemetry ? { banyancode_telemetry: telemetry.raw.banyancode_telemetry } : {}),
  }
  // Every field was validated individually above, so this decode only fails
  // when a value is valid alone but conflicts after the global/project merge.
  const decoded = Schema.decodeUnknownResult(Info, { errors: "all", onExcessProperty: "ignore" })(merged)
  if (Result.isFailure(decoded)) {
    errors.push({
      file: sources.at(-1)?.file ?? "banyancode.json",
      message: decoded.failure.message,
    })
  }

  return {
    config: Result.isSuccess(decoded) ? decoded.success : { banyancode_telemetry: "off" },
    sources,
    unknownKeys,
    notices,
    // Later files win, as in the host.
    models: [...new Map(models.map((setting) => [setting.key, setting])).values()],
    errors,
    ...(telemetry ? { telemetrySource: telemetry.file } : {}),
  }
}

export interface Summary {
  readonly yoloMode: boolean
  readonly telemetry: "on" | "off"
  readonly backgroundSubagents: boolean
  readonly maxSubagents: number
  readonly codegraphWatch: boolean
  readonly agentOverrides: number
  readonly sourceCount: number
  readonly unknownKeyCount: number
}

export const summarize = (loaded: Loaded): Summary => {
  const max = Math.trunc(loaded.config.banyancode_max_subagents ?? DEFAULT_MAX_SUBAGENTS)
  return {
    yoloMode: loaded.config.banyancode_yolo_mode === true,
    telemetry: loaded.config.banyancode_telemetry ?? "on",
    backgroundSubagents: loaded.config.banyancode_background_subagents !== false,
    maxSubagents: Math.min(MAX_SUBAGENTS_LIMIT, Math.max(1, Number.isFinite(max) ? max : DEFAULT_MAX_SUBAGENTS)),
    codegraphWatch: loaded.config.banyancode_codegraph_watch_enabled !== false,
    agentOverrides: Object.keys(loaded.config.agent ?? {}).length,
    sourceCount: loaded.sources.length,
    unknownKeyCount: loaded.unknownKeys.reduce((count, entry) => count + entry.keys.length, 0),
  }
}

export const empty = (): Loaded => ({ config: {}, sources: [], unknownKeys: [], notices: [], errors: [] })
