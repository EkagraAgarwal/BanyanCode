import { Config } from "@opencode/schema/config"
import { ConfigModel } from "@opencode/schema/config/model"
import { Option, Schema } from "effect"
import { AgentKeys, InfoKeys } from "./schema.js"

/** One setting in a config file that nothing reads, and what the user can do instead. */
export interface ConfigNotice {
  readonly file: string
  readonly key: string
  readonly message: string
  readonly kind?: "model"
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
  // The host drops unknown keys in a model's price without a word, so that part of the spend is not counted.
  const costs = ["provider", "providers"].flatMap((section) =>
    Object.entries(isRecord(raw[section]) ? raw[section] : {}).flatMap(([id, provider]) =>
      Object.entries(isRecord(provider) && isRecord(provider.models) ? provider.models : {}).flatMap(([model, value]) =>
        unknownCostKeys(
          `${section}.${id}.models.${model}.cost`,
          isRecord(value) ? value.cost : undefined,
          section === "provider" ? V1_COST : COST,
        ),
      ),
    ),
  )
  return [...topLevel, ...agents, ...modelLists, ...costs].map((entry): ConfigNotice => ({ file, ...entry }))
}

interface CostShape {
  readonly keys: readonly string[]
  readonly nested: Readonly<Record<string, CostShape>>
  // Keys from the other config format, with the key this format uses instead.
  readonly moved: Readonly<Record<string, readonly string[]>>
}

// `providers.*.models.*.cost` (`ConfigProvider` in schema); a list of these prices context tiers.
const COST: CostShape = {
  keys: ["tier", "input", "output", "cache"],
  nested: {
    tier: { keys: ["type", "size"], nested: {}, moved: {} },
    cache: { keys: ["read", "write"], nested: {}, moved: {} },
  },
  moved: { cache_read: ["cache.read"], cache_write: ["cache.write"] },
}

// v1 `provider.*.models.*.cost` (`ConfigProviderV1` in core), which the host converts; keep in step.
const V1_PRICE: CostShape = {
  keys: ["input", "output", "cache_read", "cache_write"],
  nested: {},
  moved: { cache: ["cache_read", "cache_write"] },
}
const V1_COST: CostShape = {
  ...V1_PRICE,
  keys: [...V1_PRICE.keys, "context_over_200k"],
  nested: { context_over_200k: V1_PRICE },
}

const unknownCostKeys = (path: string, cost: unknown, shape: CostShape): { key: string; message: string }[] => {
  if (Array.isArray(cost)) return cost.flatMap((tier, index) => unknownCostKeys(`${path}[${index}]`, tier, shape))
  return Object.entries(isRecord(cost) ? cost : {}).flatMap(([key, value]) => {
    if (shape.nested[key]) return unknownCostKeys(`${path}.${key}`, value, shape.nested[key])
    if (shape.keys.includes(key)) return []
    const suggestion = (shape.moved[key] ?? [closest(key, shape.keys)].filter((entry) => entry !== undefined))
      .map((entry) => `"${entry}"`)
      .join(" and ")
    return [
      {
        key: `${path}.${key}`,
        message: `is not a known cost setting and is ignored, so spend is counted without it.${suggestion ? ` Did you mean ${suggestion}?` : ""}`,
      },
    ]
  })
}

/** A model a config file selects, as `provider/model`. */
export interface ModelSetting {
  readonly file: string
  readonly key: string
  readonly model: string
}

// v1 provider names the host still reads and renames (`ConfigMigrateV1.providerID` in core); keep in step.
const RENAMED_PROVIDERS: Readonly<Record<string, string>> = {
  "azure-cognitive-services": "azure",
  "google-vertex-anthropic": "google-vertex",
}

/** The default model and per-agent models one config file selects. Values the host cannot read are skipped. */
export const modelSettings = (file: string, raw: Record<string, unknown>) =>
  [
    { key: "model", value: raw.model },
    ...(Array.isArray(raw.banyancode_fallback_models) ? raw.banyancode_fallback_models : []).map((value) => ({
      key: "banyancode_fallback_models",
      value: value as unknown,
    })),
    ...["agent", "agents"].flatMap((section) =>
      Object.entries(isRecord(raw[section]) ? raw[section] : {}).map(([name, value]) => ({
        key: `${section}.${name}.model`,
        value: isRecord(value) ? value.model : undefined,
      })),
    ),
  ].flatMap((entry): ModelSetting[] => {
    const selection = Schema.decodeUnknownOption(ConfigModel.Selection)(entry.value)
    if (Option.isNone(selection)) return []
    const provider = RENAMED_PROVIDERS[selection.value.providerID] ?? selection.value.providerID
    return [{ file, key: entry.key, model: `${provider}/${selection.value.model}` }]
  })

/**
 * Configured models that are not available. The host then quietly runs its default model instead, which changes
 * cost and where code is sent, so each one is named with the model used in its place.
 */
export const modelNotices = (
  settings: readonly ModelSetting[],
  available: readonly string[],
  fallback: string | undefined,
) =>
  settings
    .filter((setting) => !available.includes(setting.model))
    .map((setting): ConfigNotice => {
      const suggestion = closest(setting.model, available)
      return {
        file: setting.file,
        key: setting.key,
        kind: "model",
        // Short sentences: the TUI shows this in a 60-column toast, where long clauses split model ids.
        message: [
          `is "${setting.model}", which is not available.`,
          suggestion ? `Did you mean "${suggestion}"?` : "Unknown model, or its provider is not connected.",
          setting.key === "banyancode_fallback_models"
            ? "It is skipped for now."
            : fallback
              ? `BanyanCode uses ${fallback === suggestion ? "it" : fallback} for now.`
              : "No other model is available.",
          ...(suggestion ? [] : ["Run `banyancode models` to list the available models."]),
        ].join(" "),
      }
    })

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
