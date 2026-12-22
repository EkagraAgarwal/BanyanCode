import { Effect, Schedule, type Scope } from "effect"
import type { Interface as CodegraphRepo } from "../codegraph/codegraph-repo.js"
import type { Interface as NameSearch } from "../codegraph/search/search.js"
import type { Interface as Config } from "../config/service.js"
import type { Interface as Storage } from "../storage/service.js"
import { choose, decisionModels, embed, embeddingModels, rank, SmartSearchError, type Host } from "./models.js"
import { nearest, pack, shorten, unpack, type Packed } from "./vectors.js"
import { make as makeWordIndex, type Hit } from "./word-index.js"

export type { Hit } from "./word-index.js"

/**
 * Plain-language code search.
 *
 * Keyword ranking always runs and stays on this machine. With
 * `banyancode_smart_search` on, an embedding model adds matches by meaning and
 * a decision model puts the best candidates first. Either call failing, being
 * rate limited or taking too long leaves the ranking from the step before.
 */

const CANDIDATES = 15
const KEYWORD_FILES = 60
/** Above this many changed files the word index is filled in the background instead of holding up a search. */
const MAX_WAIT_FILES = 300
const DECISION_TIMEOUT = "4 seconds"
const QUERY_TIMEOUT = "3 seconds"
const EMBED_BATCH = 96
const EMBED_CONCURRENCY = 4
const EMBED_TIMEOUT = "60 seconds"
/** A repository above this many symbols would be slow and costly to embed. */
const MAX_EMBEDDED = 60_000
const NAME_MODES = ["BM25", "Fuzzy", "Prefix", "CamelCase", "snake_case", "Qualified"] as const
/** How long to leave embedding alone after it failed. */
const RETRY_AFTER_MS = 10 * 60_000

export interface Found {
  readonly hits: readonly Hit[]
  readonly ranking: string
}

export interface Interface {
  readonly search: (query: string, limit: number) => Effect.Effect<Found>
  readonly status: () => Effect.Effect<Status>
}

export interface Status {
  readonly enabled: boolean
  readonly source: "setting" | "login" | "off"
  readonly decisionModel?: string
  readonly embeddingModel?: string
  readonly decisionModels: readonly string[]
  readonly embeddingModels: readonly string[]
  readonly embedded: number
  readonly total: number
  readonly problem?: string
}

export interface Deps {
  readonly host: Host
  readonly storage: Storage
  readonly repo: Pick<CodegraphRepo, "transaction" | "getMeta">
  readonly config: Pick<Config, "get">
  /** The substring and identifier search. It finds other files than whole words do, so both are combined. */
  readonly names: Pick<NameSearch, "search">
  readonly fetch?: typeof fetch
}

export const make = (deps: Deps): Effect.Effect<Interface, never, Scope.Scope> =>
  Effect.gen(function* () {
    const scope = yield* Effect.scope
    const index = makeWordIndex(deps.storage, deps.repo)
    const state: {
      embedding: boolean
      syncing: boolean
      problem?: string
      retryAt: number
      cache?: { readonly key: string; readonly vectors: readonly Packed[] }
    } = { embedding: false, syncing: false, retryAt: 0 }

    const current = Effect.gen(function* () {
      const loaded = yield* deps.config.get()
      const available = yield* decisionModels(deps.host)
      return { available, choice: choose(loaded.config.banyancode_smart_search, available) }
    })

    const embedAll = (model: string) =>
      Effect.gen(function* () {
        while (true) {
          const pending = yield* index.pending(model, EMBED_BATCH * EMBED_CONCURRENCY)
          if (pending.length === 0) break
          const batches = Array.from({ length: Math.ceil(pending.length / EMBED_BATCH) }, (_, position) =>
            pending.slice(position * EMBED_BATCH, (position + 1) * EMBED_BATCH),
          )
          yield* Effect.forEach(
            batches,
            (batch) =>
              embed(deps.host, model, batch.map((item) => item.text), deps.fetch).pipe(
                Effect.timeout(EMBED_TIMEOUT),
                Effect.retry({
                  times: 3,
                  schedule: Schedule.exponential("2 seconds"),
                  while: (error) => !(error instanceof SmartSearchError) || error.retryable === true,
                }),
                Effect.flatMap((vectors) =>
                  index.saveVectors(
                    model,
                    vectors.map((vector, position) => ({
                      hash: batch[position]!.hash,
                      vector: pack(shorten(model, vector)),
                    })),
                  ),
                ),
              ),
            { concurrency: EMBED_CONCURRENCY, discard: true },
          )
        }
        yield* index.pruneVectors
      })

    /** Embeds new and changed code in the background; the current search does not wait for it. */
    const refresh = (model: string) =>
      Effect.gen(function* () {
        if (state.embedding || Date.now() < state.retryAt) return
        state.embedding = true
        yield* embedAll(model).pipe(
          Effect.tap(() => Effect.sync(() => (state.problem = undefined))),
          Effect.catch((error) =>
            Effect.gen(function* () {
              const message = error instanceof Error ? error.message : String(error)
              state.retryAt = Date.now() + RETRY_AFTER_MS
              state.problem = message
              yield* Effect.logWarning("banyancode: embedding the code index stopped; it will be tried again later", {
                cause: message,
              })
            }),
          ),
          Effect.ensuring(Effect.sync(() => (state.embedding = false))),
          Effect.forkIn(scope),
        )
      })

    const vectors = (model: string) =>
      Effect.gen(function* () {
        const key = `${model}|${yield* index.vectorStamp(model)}`
        if (state.cache?.key === key) return state.cache.vectors
        const rows = yield* index.vectors(model)
        const loaded = rows.map((row) => unpack(row.node_id, row.vector))
        state.cache = { key, vectors: loaded }
        return loaded
      })

    const similar = (model: string, query: string) =>
      Effect.gen(function* () {
        const progress = yield* index.progress(model)
        if (progress.total === 0 || progress.total > MAX_EMBEDDED) return []
        if (progress.ready < progress.total) yield* refresh(model)
        // A half-built set would favour whichever files happened to be first.
        if (progress.ready < progress.total * 0.9) return []
        const [vector] = yield* embed(deps.host, model, [query], deps.fetch).pipe(Effect.timeout(QUERY_TIMEOUT))
        return yield* index.hits(nearest(shorten(model, vector!), yield* vectors(model), 300), CANDIDATES)
      }).pipe(Effect.catch(() => Effect.succeed([] as readonly Hit[])))

    const decide = (model: string, query: string, candidates: readonly Hit[]) =>
      Effect.gen(function* () {
        const names = yield* index.symbolNames(candidates.map((hit) => hit.node.fileID))
        const scores = yield* rank(
          deps.host,
          model,
          {
            text: `Looking for: ${query}`,
            instructions: "Which source file is the most relevant place in the codebase for this?",
            choices: candidates.map((hit) => ({
              value: hit.path,
              description: `defines ${[...new Set(names.get(hit.node.fileID)?.map((row) => row.name))].join(", ").slice(0, 300)}`,
            })),
          },
        ).pipe(Effect.timeout(DECISION_TIMEOUT))
        return candidates.toSorted((left, right) => (scores.get(right.path) ?? 0) - (scores.get(left.path) ?? 0))
      }).pipe(Effect.catch(() => Effect.succeed(undefined)))

    /** Starts embedding as soon as the first word index is built, so the next search can use it. */
    const prepare = Effect.gen(function* () {
      const { choice } = yield* current
      if (choice.embedding === undefined) return
      const progress = yield* index.progress(choice.embedding)
      if (progress.ready < progress.total && progress.total <= MAX_EMBEDDED) yield* refresh(choice.embedding)
    })

    const words = (query: string, limit: number) =>
      Effect.gen(function* () {
        if (state.syncing) return []
        if ((yield* index.behind) <= MAX_WAIT_FILES) {
          yield* index.sync
          return yield* index.keywords(query, limit)
        }
        state.syncing = true
        yield* index.sync.pipe(
          Effect.andThen(prepare),
          Effect.ensuring(Effect.sync(() => (state.syncing = false))),
          Effect.forkIn(scope),
        )
        return []
      }).pipe(
        Effect.catchCause((cause) =>
          Effect.logWarning("banyancode: the word index is unavailable; searching names only", { cause }).pipe(
            Effect.as([] as readonly Hit[]),
          ),
        ),
      )

    const local = (query: string, limit: number) =>
      Effect.gen(function* () {
        const names = yield* deps.names.search(query, { modes: [...NAME_MODES], limit: 100 })
        return fuse(yield* index.hits(names.map((result) => result.node.id), limit), yield* words(query, limit))
      })

    const search: Interface["search"] = (query, limit) =>
      Effect.gen(function* () {
        const keywords = yield* local(query, Math.max(limit, KEYWORD_FILES))
        const { choice } = yield* current
        const meaning = choice.embedding === undefined ? [] : yield* similar(choice.embedding, query)
        const mixed = merge(keywords, meaning)
        const base = meaning.length > 0 ? "keywords+embeddings" : "keywords"
        const candidates = mixed.slice(0, CANDIDATES * 2)
        const decided =
          choice.decision === undefined || candidates.length < 2
            ? undefined
            : yield* decide(choice.decision, query, candidates)
        if (decided === undefined) return { hits: mixed.slice(0, limit), ranking: base }
        return { hits: [...decided, ...mixed.slice(candidates.length)].slice(0, limit), ranking: `${base}+decision` }
      })

    const status: Interface["status"] = () =>
      Effect.gen(function* () {
        const { available, choice } = yield* current
        const progress =
          choice.embedding === undefined ? { total: 0, ready: 0 } : yield* index.progress(choice.embedding)
        return {
          enabled: choice.enabled,
          source: choice.source,
          ...(choice.decision === undefined ? {} : { decisionModel: choice.decision }),
          ...(choice.embedding === undefined ? {} : { embeddingModel: choice.embedding }),
          decisionModels: available,
          embeddingModels: yield* embeddingModels(deps.host),
          embedded: progress.ready,
          total: progress.total,
          ...(state.problem === undefined ? {} : { problem: state.problem }),
        }
      })

    return { search, status }
  })

/** Reciprocal rank fusion: a file both searches rank well comes before one that only a single search found. */
const fuse = (names: readonly Hit[], words: readonly Hit[]): Hit[] => {
  const scores = new Map<string, { readonly hit: Hit; readonly score: number }>()
  for (const list of [words, names])
    list.forEach((hit, position) => {
      const known = scores.get(hit.path)
      scores.set(hit.path, { hit: known?.hit ?? hit, score: (known?.score ?? 0) + 1 / (20 + position) })
    })
  return [...scores.values()].toSorted((left, right) => right.score - left.score).map((item) => item.hit)
}

/** Alternates the first candidates of both lists, then appends what is left. */
const merge = (keywords: readonly Hit[], meaning: readonly Hit[]): Hit[] => {
  if (meaning.length === 0) return [...keywords]
  const first = keywords.slice(0, CANDIDATES)
  const mixed = Array.from({ length: CANDIDATES }, (_, position) => [first[position], meaning[position]]).flat()
  const seen = new Set<string>()
  return [...mixed, ...keywords.slice(CANDIDATES)].filter((hit): hit is Hit => {
    if (hit === undefined || seen.has(hit.path)) return false
    seen.add(hit.path)
    return true
  })
}
