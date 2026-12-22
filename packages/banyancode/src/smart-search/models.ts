import type { Context } from "@opencode/plugin/effect/plugin"
import { Model } from "@opencode/schema/model"
import { Provider } from "@opencode/schema/provider"
import { Effect, Schema } from "effect"
import type { SmartSearch } from "../config/schema.js"

export const DEFAULT_DECISION_MODEL = "opencode-go/gemini-decision-2"
export const DEFAULT_EMBEDDING_MODEL = "opencode-go/qwen3-embedding-8b"

/** The parts of the plugin host smart search uses. */
export type Host = Pick<Context, "model" | "provider" | "integration" | "experimental">

export interface Choice {
  /** Why smart search is on or off: an explicit setting, or the OpenCode Go sign-in. */
  readonly source: "setting" | "login" | "off"
  readonly enabled: boolean
  readonly decision?: string
  readonly embedding?: string
}

// The host's catalog has no embedding models, so the picker offers these. Any
// provider with an OpenAI-compatible endpoint also works when typed in.
const EMBEDDING_MODELS: Readonly<Record<string, readonly string[]>> = {
  "opencode-go": ["qwen3-embedding-8b", "gemini-embedding-2", "text-embedding-3-small"],
  opencode: ["qwen3-embedding-8b", "gemini-embedding-2", "voyage-code-4", "codestral-embed", "text-embedding-3-small"],
  openai: ["text-embedding-3-small", "text-embedding-3-large"],
}

const EMBEDDING_URLS: Readonly<Record<string, string>> = {
  "opencode-go": "https://opencode.ai/inference/go/openai/v1",
  opencode: "https://opencode.ai/inference/openai/v1",
  openai: "https://api.openai.com/v1",
  openrouter: "https://openrouter.ai/api/v1",
}

export const parseModel = (value: string): { readonly providerID: string; readonly id: string } | undefined => {
  const slash = value.indexOf("/")
  if (slash <= 0 || slash === value.length - 1) return undefined
  return { providerID: value.slice(0, slash), id: value.slice(slash + 1) }
}

export const decisionModels = (host: Host): Effect.Effect<readonly string[]> =>
  host.model.list({ types: ["decision"] }).pipe(
    Effect.map((result) => result.data.map((model) => `${model.providerID}/${model.id}`)),
    Effect.orElseSucceed(() => []),
  )

const connected = (host: Host, providerID: string) =>
  Effect.gen(function* () {
    const info = yield* host.provider.get({ providerID: Provider.ID.make(providerID) }).pipe(
      Effect.map((result) => result.data),
      Effect.orElseSucceed(() => undefined),
    )
    const connection = yield* host.integration.connection.active(info?.integrationID ?? providerID)
    return { info, connection }
  })

export const embeddingModels = (host: Host): Effect.Effect<readonly string[]> =>
  Effect.forEach(Object.entries(EMBEDDING_MODELS), ([providerID, ids]) =>
    Effect.gen(function* () {
      const { connection } = yield* connected(host, providerID)
      const credential = connection === undefined ? undefined : yield* host.integration.connection.resolve(connection)
      // A ChatGPT sign-in cannot call the embeddings API; it needs an API key.
      const usable = providerID === "openai" ? credential?.type === "key" : credential !== undefined
      return usable ? ids.map((id) => `${providerID}/${id}`) : []
    }).pipe(Effect.orElseSucceed(() => [])),
  ).pipe(Effect.map((lists) => lists.flat()))

/**
 * Settles the setting against what is signed in. Automatic mode needs the Go
 * plan: its models are part of the subscription, while the same models on a
 * plain OpenCode login are billed per request.
 */
export const choose = (setting: SmartSearch | undefined, available: readonly string[]): Choice => {
  const go = available.some((model) => model.startsWith("opencode-go/"))
  const enabled = setting?.enabled ?? go
  if (!enabled) return { enabled, source: setting?.enabled === false ? "setting" : "off" }
  const decision = setting?.decision_model ?? (available.includes(DEFAULT_DECISION_MODEL) ? DEFAULT_DECISION_MODEL : false)
  const embedding = setting?.embedding_model ?? (go ? DEFAULT_EMBEDDING_MODEL : false)
  return {
    enabled,
    source: setting?.enabled === true ? "setting" : "login",
    ...(decision === false ? {} : { decision }),
    ...(embedding === false ? {} : { embedding }),
  }
}

export class SmartSearchError extends Schema.TaggedError<SmartSearchError>()("BanyanSmartSearchError", {
  message: Schema.String,
  /** The same request may work a moment later. */
  retryable: Schema.optional(Schema.Boolean),
}) {}

/** Probability per candidate path, as judged by the decision model. */
export const rank = (
  host: Host,
  model: string,
  query: string,
  candidates: ReadonlyArray<{ readonly path: string; readonly description: string }>,
) =>
  Effect.gen(function* () {
    const ref = parseModel(model)
    if (ref === undefined) return yield* new SmartSearchError({ message: `"${model}" is not a provider/model name` })
    const result = yield* host.experimental.generate.decisions({
      model: { providerID: Provider.ID.make(ref.providerID), id: Model.ID.make(ref.id) },
      input: [{ type: "text", text: `Looking for: ${query}` }],
      questions: [
        {
          type: "choice",
          name: "file",
          instructions: "Which source file is the most relevant place in the codebase for this?",
          choices: candidates.map((candidate) => ({ value: candidate.path, description: candidate.description })),
        },
      ],
    })
    const answer = result.answers.find((answer) => answer.name === "file")
    if (answer?.type !== "choice") return yield* new SmartSearchError({ message: "The decision model gave no ranking" })
    return new Map((answer.probabilities ?? []).map((item) => [item.value, item.probability]))
  })

const EmbeddingResponse = Schema.Struct({
  data: Schema.Array(Schema.Struct({ index: Schema.Number, embedding: Schema.Array(Schema.Number) })),
})

/** Requests embeddings from the provider's OpenAI-compatible endpoint with the credential the app already holds. */
export const embed = (host: Host, model: string, input: readonly string[], fetcher: typeof fetch = fetch) =>
  Effect.gen(function* () {
    const ref = parseModel(model)
    if (ref === undefined) return yield* new SmartSearchError({ message: `"${model}" is not a provider/model name` })
    const { info, connection } = yield* connected(host, ref.providerID)
    const configured = info?.settings?.baseURL
    const base = EMBEDDING_URLS[ref.providerID] ?? (typeof configured === "string" ? configured : undefined)
    if (base === undefined)
      return yield* new SmartSearchError({ message: `No embeddings address is known for provider ${ref.providerID}` })
    const credential = connection === undefined ? undefined : yield* host.integration.connection.resolve(connection)
    const apiKey = info?.settings?.apiKey
    const token =
      credential?.type === "key"
        ? credential.key
        : credential?.type === "oauth"
          ? credential.access
          : typeof apiKey === "string"
            ? apiKey
            : undefined
    const organization = ref.providerID.startsWith("opencode") ? credential?.metadata?.orgID : undefined
    const response = yield* Effect.tryPromise({
      try: (signal) =>
        fetcher(`${base.replace(/\/+$/, "")}/embeddings`, {
          method: "POST",
          signal,
          redirect: "error",
          headers: {
            "content-type": "application/json",
            ...(token === undefined ? {} : { authorization: `Bearer ${token}` }),
            ...(typeof organization === "string" ? { "x-opencode-org-id": organization } : {}),
          },
          body: JSON.stringify({ model: ref.id, input }),
        }),
      catch: () => new SmartSearchError({ message: `${model} could not be reached`, retryable: true }),
    })
    if (!response.ok)
      return yield* new SmartSearchError({
        message: `${model} answered with HTTP ${response.status}`,
        retryable: response.status === 429 || response.status >= 500,
      })
    const body = yield* Effect.tryPromise({
      try: () => response.json(),
      catch: () => new SmartSearchError({ message: `${model} sent an unreadable answer` }),
    }).pipe(Effect.flatMap(Schema.decodeUnknownEffect(EmbeddingResponse)))
    if (body.data.length !== input.length)
      return yield* new SmartSearchError({ message: `${model} answered for ${body.data.length} of ${input.length} texts` })
    return body.data.toSorted((left, right) => left.index - right.index).map((item) => item.embedding)
  })
