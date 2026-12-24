import { Config } from "@opencode/schema/config"
import { AgentKeys, InfoKeys } from "./schema.js"

/** One setting in a config file that nothing reads, and what the user can do instead. */
export interface ConfigNotice {
  readonly file: string
  readonly key: string
  readonly message: string
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)

// `banyancode.json` is shared with the host: the product reads the same file
// the host config schema describes. Derive the host-owned top-level keys from
// that schema instead of hand-maintaining a list, so `model`, `permissions`,
// `agents`, `mcp`, … are never reported as unknown Banyan keys.
let hostKeysCache: ReadonlySet<string> | undefined
const hostKeys = (): ReadonlySet<string> => {
  hostKeysCache ??= new Set(Object.keys(Config.Info.fields))
  return hostKeysCache
}

// Older names the host still reads and converts (`ConfigNormalize.normalize` in
// core). They work, so they are not reported. Core depends on this plugin, so
// the list cannot be imported from there: keep it in step with the normalizer.
export const HOST_LEGACY_KEYS: ReadonlySet<string> = new Set([
  "agent",
  "attachment",
  "autoshare",
  "autoupdate",
  "command",
  "disabled_providers",
  "enabled_providers",
  "mode",
  "permission",
  "plugin",
  "provider",
  "reference",
  "small_model",
  "snapshot",
  "tools",
])

// Older settings the host reads no longer (`unsupportedTopLevel` in core's normalizer) and other well-known
// keys from older configs, with what to do instead.
const RETIRED: Readonly<Record<string, string>> = {
  logLevel: "is no longer supported and is ignored. Use --print-logs to see logs.",
  server: "is no longer supported and is ignored.",
  subagent_depth: "is no longer supported and is ignored.",
  layout: "is no longer supported and is ignored.",
  theme: "is a terminal UI setting and is ignored here. Set it in cli.json in the global config folder.",
  keybinds: "is a terminal UI setting and is ignored here. Set it in cli.json in the global config folder.",
}

const modelList = (provider: string) =>
  `is no longer supported and is ignored. To hide a model, set "providers.${provider}.models.<model>.disabled": true.`

/**
 * Settings in one config file that neither BanyanCode nor the host uses. Keys
 * the host still converts from an older name are not reported: they work.
 */
export const unusedSettings = (file: string, raw: Record<string, unknown>) => {
  const known = [...InfoKeys, ...hostKeys(), ...HOST_LEGACY_KEYS]
  const topLevel = Object.keys(raw)
    .filter((key) => !InfoKeys.has(key) && !hostKeys().has(key) && !HOST_LEGACY_KEYS.has(key))
    .map((key) => ({ key, message: RETIRED[key] ?? unknown(key, known) }))
  const agents = Object.entries(isRecord(raw.agent) ? raw.agent : {}).flatMap(([name, value]) =>
    Object.keys(isRecord(value) ? value : {})
      .filter((key) => !AgentKeys.has(key))
      .map((key) => ({ key: `agent.${name}.${key}`, message: unknown(key, [...AgentKeys]) })),
  )
  // v1 allow and deny lists of models. The host drops them without a word.
  const modelLists = ["provider", "providers"].flatMap((section) =>
    Object.entries(isRecord(raw[section]) ? raw[section] : {}).flatMap(([id, value]) =>
      ["whitelist", "blacklist"]
        .filter((key) => isRecord(value) && key in value)
        .map((key) => ({ key: `${section}.${id}.${key}`, message: modelList(id) })),
    ),
  )
  return [...topLevel, ...agents, ...modelLists].map((entry): ConfigNotice => ({ file, ...entry }))
}

const unknown = (key: string, known: readonly string[]) => {
  const suggestion = closest(key, known)
  return suggestion
    ? `is not a known setting and is ignored. Did you mean "${suggestion}"?`
    : "is not a known setting and is ignored."
}

/** The known key a typo most likely meant: within a third of its length in edits, or extending it. */
const closest = (key: string, known: readonly string[]) =>
  known
    .map((candidate) => ({
      candidate,
      distance: candidate.startsWith(key) && key.length >= 6 ? 0.5 : distance(key, candidate),
    }))
    .filter((entry) => entry.distance <= Math.max(1, Math.floor(key.length / 3)))
    .toSorted((a, b) => a.distance - b.distance)
    .at(0)?.candidate

const distance = (a: string, b: string) => {
  const row = Array.from({ length: b.length + 1 }, (_, index) => index)
  for (let i = 1; i <= a.length; i++) {
    let previous = row[0]!
    row[0] = i
    for (let j = 1; j <= b.length; j++) {
      const current = row[j]!
      row[j] = Math.min(row[j]! + 1, row[j - 1]! + 1, previous + (a[i - 1] === b[j - 1] ? 0 : 1))
      previous = current
    }
  }
  return row[b.length]!
}
