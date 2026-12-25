type Model = {
  providerID: string
  id: string
  name: string
  cost: ReadonlyArray<{ input: number }>
  enabled: boolean
  status: string
}

export function isFreeModel(model: { cost: ReadonlyArray<{ input: number }> }) {
  return model.cost.length > 0 && model.cost.every((cost) => cost.input === 0)
}

/**
 * One line for a rate-limited or out-of-quota model that names it and says what to do, or undefined for any other
 * error. `command` is how this client switches model: `/models` in the TUI, `--model` in `run`.
 */
export function rateLimitMessage(input: {
  error: { type: string; message: string; retryAfterMs?: number }
  model: { providerID: string; id: string }
  models: readonly Model[]
  command: "/models" | "--model"
}) {
  if (input.error.type !== "provider.rate-limit" && input.error.type !== "provider.quota") return undefined
  const label = (model: { providerID: string; id: string; name?: string }) =>
    input.command === "/models" && model.name ? model.name : `${model.providerID}/${model.id}`
  const current = input.models.find(
    (model) => model.providerID === input.model.providerID && model.id === input.model.id,
  )
  const alternative = current && freeAlternative(current, input.models)
  const name = label(current ?? input.model)
  const next =
    input.command === "--model"
      ? `rerun with --model ${alternative ? label(alternative) : "<provider/model>"}`
      : alternative
        ? `switch to ${label(alternative)} with /models`
        : "switch model with /models"
  // Waiting does not refill a quota, so that case keeps the provider's own words (plan, billing, reset time).
  if (input.error.type === "provider.quota")
    return `${name} is out of quota: ${input.error.message.replace(/[.\s]*$/, ".")} ${next.charAt(0).toUpperCase()}${next.slice(1)}.`
  return `${name} is rate limited. ${wait(input.error.retryAfterMs)} and retry, or ${next}.`
}

// Another OpenCode free model keeps a user without a connected provider going.
function freeAlternative(current: Model, models: readonly Model[]) {
  if (current.providerID !== "opencode" || !isFreeModel(current)) return undefined
  return models.find(
    (model) =>
      model.providerID === "opencode" &&
      model.id !== current.id &&
      model.enabled &&
      model.status !== "deprecated" &&
      isFreeModel(model),
  )
}

function wait(retryAfterMs: number | undefined) {
  if (retryAfterMs === undefined || retryAfterMs <= 0) return "Wait a minute"
  if (retryAfterMs < 90_000) return `Wait ${Math.ceil(retryAfterMs / 1000)}s`
  return `Wait ${Math.ceil(retryAfterMs / 60_000)} min`
}
