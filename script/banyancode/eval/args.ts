export type Arm = {
  name: string
  config: Record<string, unknown>
}

export type Options = {
  model: string
  agent: string
  bin: string
  tasks?: string
  repeat: number
  arms: Arm[]
  out: string
  timeoutMs: number
  checkTimeoutMs: number
}

const FLAGS = new Set([
  "--model",
  "--agent",
  "--bin",
  "--tasks",
  "--repeat",
  "--config-json",
  "--out",
  "--arm",
  "--timeout-ms",
  "--check-timeout-ms",
])

const ARM_NAME = /^[a-zA-Z0-9][a-zA-Z0-9._-]*$/

export function parseArgs(argv: readonly string[]): Options {
  const values = new Map<string, string>()
  const arms: string[] = []
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index]!
    const equals = arg.indexOf("=")
    const flag = equals === -1 ? arg : arg.slice(0, equals)
    if (!FLAGS.has(flag)) throw new Error(`unknown flag: ${flag}`)
    const value = equals === -1 ? argv[++index] : arg.slice(equals + 1)
    if (value === undefined) throw new Error(`${flag} needs a value`)
    if (flag === "--arm") {
      arms.push(value)
      continue
    }
    if (values.has(flag)) throw new Error(`duplicate flag: ${flag}`)
    values.set(flag, value)
  }

  const model = values.get("--model")
  if (!model) throw new Error("--model is required (provider/model#variant)")

  const configText = values.get("--config-json")
  const baseConfig = configText === undefined ? {} : parseObject("--config-json", configText)
  const parsedArms = arms.length === 0 ? [{ name: "default", config: baseConfig }] : arms.map(parseArm)
  const seen = new Set<string>()
  for (const arm of parsedArms) {
    if (seen.has(arm.name)) throw new Error(`duplicate arm name: ${arm.name}`)
    seen.add(arm.name)
  }
  if (arms.length > 0 && configText !== undefined) {
    for (const arm of parsedArms) arm.config = mergeConfig(baseConfig, arm.config)
  }

  return {
    model,
    agent: values.get("--agent") ?? "build",
    bin: values.get("--bin") ?? "banyancode",
    tasks: values.get("--tasks"),
    repeat: integer("--repeat", values.get("--repeat") ?? "1", 1),
    arms: parsedArms,
    out: values.get("--out") ?? "eval-results",
    timeoutMs: integer("--timeout-ms", values.get("--timeout-ms") ?? "600000", 1),
    checkTimeoutMs: integer("--check-timeout-ms", values.get("--check-timeout-ms") ?? "300000", 1),
  }
}

function parseArm(spec: string): Arm {
  const equals = spec.indexOf("=")
  if (equals <= 0) throw new Error(`--arm needs name=<json>; got ${spec}`)
  const name = spec.slice(0, equals)
  if (!ARM_NAME.test(name)) throw new Error(`invalid arm name: ${name}`)
  return { name, config: parseObject(`--arm ${name}`, spec.slice(equals + 1) || "{}") }
}

function parseObject(flag: string, text: string): Record<string, unknown> {
  let value: unknown
  try {
    value = JSON.parse(text)
  } catch (error) {
    throw new Error(`${flag} is not valid JSON: ${error instanceof Error ? error.message : String(error)}`)
  }
  if (value === null || typeof value !== "object" || Array.isArray(value))
    throw new Error(`${flag} must be a JSON object`)
  return value as Record<string, unknown>
}

function integer(flag: string, text: string, minimum: number): number {
  const value = Number(text)
  if (!Number.isInteger(value) || value < minimum) throw new Error(`${flag} must be an integer >= ${minimum}`)
  return value
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
}

function mergeConfig(base: Record<string, unknown>, override: Record<string, unknown>): Record<string, unknown> {
  const merged: Record<string, unknown> = { ...base }
  for (const [key, value] of Object.entries(override))
    merged[key] = isRecord(merged[key]) && isRecord(value) ? mergeConfig(merged[key], value) : value
  return merged
}
