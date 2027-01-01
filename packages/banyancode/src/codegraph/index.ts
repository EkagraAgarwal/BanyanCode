/**
 * Codegraph workstream registration.
 *
 * `register(ctx, deps)` is the single entry point the plugin's `server.ts`
 * calls. It owns every registration the workstream needs:
 *
 *   - tools   → `ctx.tool.transform` (`codegraph`: status/build/remove/staleness)
 *   - RPC     → `ctx.rpc.register(Definition)` with id `banyancode.codegraph`
 *               (methods + `rpc.banyancode.codegraph.*` events)
 *   - commands→ `ctx.command.transform` (`/codegraph-build`, `-cancel`,
 *               `-force-kill`, `-remove`)
 *   - policy  → `ctx.session.hook("context")`, appending the v1 policy text +
 *               per-session tool guide to `event.system`
 *   - watcher → `ctx.event.subscribe({ types: ["filesystem.changed"] })` plus the
 *               host's directory watcher (`codegraph-watcher.ts`), because that
 *               event only covers files the host watches explicitly
 *   - backgrounds → `Effect.forkScoped` (plugin scope)
 *
 * Per AGENTS.md every service event queue has exactly ONE consumer, and it is
 * the RPC bridge here — no service drains its own queue.
 */
import { isHomeOrAbove, resolveProjectRoot } from "./workspace-identity"
import type { Context } from "@opencode/plugin/effect/plugin"
import type { Tool as ToolSchema } from "@opencode/schema/tool"
import { Effect, Queue, Ref, Scope, Semaphore, Stream } from "effect"
import { existsSync } from "node:fs"
import path from "node:path"
import type { BanyanConfig } from "../config/index.js"
import type { Storage } from "../storage/index.js"
import { make as makeAnalyzer } from "./codegraph-analyzer.js"
import { make as makeAutoUpdate } from "./codegraph-auto-update.js"
import { make as makeBootstrap } from "./codegraph-bootstrap.js"
import { make as makeBuildService } from "./codegraph-build-service.js"
import { make as makeIndexer } from "./codegraph-indexer.js"
import { make as makeReadiness } from "./codegraph-readiness.js"
import { make as makeWatcher } from "./codegraph-watcher.js"
import { make as makeRepo } from "./codegraph-repo.js"
import { Definition, type MapOutput } from "./rpc.js"
import { makeService } from "./search/search.js"
import { make as makeStructural } from "./structural-queries/structural-queries.js"
import { appendPolicy } from "./system-policy.js"
import { name as codegraphName, tool as codegraphTool } from "./tools/codegraph.js"

export * as CodegraphRpc from "./rpc.js"
export { Definition as CodegraphRpcDefinition } from "./rpc.js"
export type { Interface as CodegraphRepo } from "./codegraph-repo.js"
export { CODEGRAPH_SCHEMA_VERSION } from "./codegraph-repo.js"
export { POLICY_TEXT } from "./system-policy.js"

export interface RegisterDeps {
  readonly storage: Storage.Interface
  readonly config: BanyanConfig.Interface
  /** Services built once by `makeServices` and shared with the intel/gateway ports. */
  readonly services?: Services
}

/** Every tool id this workstream registers, in registration order. */
export const TOOL_IDS = [codegraphName] as const

export interface Services {
  readonly projectRoot: string
  readonly repo: ReturnType<typeof makeRepo>
  readonly indexer: Effect.Success<ReturnType<typeof makeIndexer>>
  readonly buildService: Effect.Success<ReturnType<typeof makeBuildService>>
  readonly autoUpdate: Effect.Success<ReturnType<typeof makeAutoUpdate>>
  readonly readiness: Effect.Success<ReturnType<typeof makeReadiness>>
  readonly bootstrap: Effect.Success<ReturnType<typeof makeBootstrap>>
  readonly analyzer: ReturnType<typeof makeAnalyzer>
  readonly search: ReturnType<typeof makeService>
  readonly structural: ReturnType<typeof makeStructural>
}

/**
 * Build the workstream's services exactly once. `server.ts` calls this first,
 * derives the intel `CodegraphPort` / gateway `CodegraphQuery` from the shared
 * `repo`, and hands the same object back to `register` so nothing is built
 * twice.
 */
export const makeServices = (ctx: Context, deps: RegisterDeps): Effect.Effect<Services, never, Scope.Scope> =>
  Effect.gen(function* () {
    const projectRoot = ctx.location.project.canonical || ctx.location.project.directory
    const configuredExcludes = () =>
      deps.config.get().pipe(
        Effect.map((loaded) => loaded.config.banyancode_codegraph_exclude_patterns ?? []),
        Effect.orElseSucceed(() => [] as readonly string[]),
      )
    const repo = makeRepo(deps.storage)
    const indexer = yield* makeIndexer(repo, deps.storage)
    const buildService = yield* makeBuildService({ indexer, repo, dbPath: () => deps.storage.path })
    const autoUpdate = yield* makeAutoUpdate({
      indexer,
      repo,
      buildService,
      projectDirectory: ctx.location.project.directory,
      dbPath: deps.storage.path,
      config: {
        getWatchOptions: () =>
          deps.config.get().pipe(
            Effect.map((loaded) => ({
              enabled: loaded.config.banyancode_codegraph_watch_enabled ?? true,
              debounceMs: loaded.config.banyancode_codegraph_watch_debounce_ms ?? 500,
              excludePatterns: loaded.config.banyancode_codegraph_exclude_patterns ?? [],
            })),
            Effect.orElseSucceed(() => ({
              enabled: true,
              debounceMs: 500,
              excludePatterns: [] as readonly string[],
            })),
          ),
      },
    })
    // Bootstrap/lazy builds inherit the user's exclude patterns too: the
    // config value is not limited to watcher-driven updates.
    const readiness = yield* makeReadiness({ buildService, repo, excludePatterns: configuredExcludes })
    const bootstrap = yield* makeBootstrap({
      readiness,
      watchEnabled: () =>
        deps.config.get().pipe(
          Effect.map((loaded) => loaded.config.banyancode_codegraph_watch_enabled ?? true),
          Effect.orElseSucceed(() => true),
        ),
    })
    return {
      projectRoot,
      repo,
      indexer,
      buildService,
      autoUpdate,
      readiness,
      bootstrap,
      analyzer: makeAnalyzer(repo),
      search: makeService(repo),
      structural: makeStructural(repo),
    }
  })

/**
 * Answers `map`. The last sum is kept until the graph changes, and requests
 * wait for each other, so several clients asking at once cost one sum. The
 * version carries the build time because a removed graph counts from 1 again.
 * While a build runs its rows change under an unchanged version, so nothing
 * read then is kept.
 */
export const makeMapHandler = (deps: {
  readonly repo: Services["repo"]
  readonly buildService: Services["buildService"]
}): ((input: { readonly version?: string }) => Effect.Effect<MapOutput>) => {
  const gate = Semaphore.makeUnsafe(1)
  const kept = Ref.makeUnsafe<MapOutput | undefined>(undefined)
  const current = Effect.gen(function* () {
    const meta = yield* deps.repo.getMeta()
    const build = yield* deps.buildService.status()
    return {
      version: meta ? `${meta.graphVersion}.${meta.graphBuiltAt}` : "",
      settled: meta !== undefined && build.status !== "running",
    }
  })
  return (input) =>
    gate.withPermits(1)(
      Effect.gen(function* () {
        const before = yield* current
        if (before.settled && input.version === before.version) {
          return { version: before.version, unchanged: true, files: [], kinds: [], links: [] }
        }
        const last = yield* Ref.get(kept)
        if (before.settled && last?.version === before.version) return last
        const answer = { version: before.version, unchanged: false, ...(yield* deps.repo.fileMap()) }
        const after = yield* current
        if (before.settled && after.settled && after.version === before.version) yield* Ref.set(kept, answer)
        return answer
      }),
    )
}

export const register = (
  ctx: Context,
  deps: RegisterDeps,
): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    // v1 contract: `BANYANCODE_ENABLE=0` disables the whole workstream
    // (tools, RPC, watcher, bootstrap). The plugin still loads.
    if (process.env.BANYANCODE_ENABLE === "0") return

    const { repo, buildService, autoUpdate, readiness, bootstrap, projectRoot } =
      deps.services ?? (yield* makeServices(ctx, deps))

    const excludePatterns = () =>
      deps.config.get().pipe(
        Effect.map((loaded) => loaded.config.banyancode_codegraph_exclude_patterns ?? []),
        Effect.orElseSucceed(() => [] as readonly string[]),
      )

    // Every root-taking entry point resolves against the location's project
    // root. The host service runs with its own cwd (often the user's home), so
    // falling back to process.cwd() would index a folder that is not this
    // project and replace its graph.
    const resolvedRoot = (requested?: string): string => {
      const resolution = resolveProjectRoot(projectRoot, requested)
      return resolution._tag === "Ok" ? resolution.root : projectRoot
    }

    // ── RPC ─────────────────────────────────────────────────────────────────
    const map = makeMapHandler({ repo, buildService })
    const rpc = yield* ctx.rpc
      .register(Definition, {
        build: (input) =>
          Effect.gen(function* () {
            const resolution = resolveProjectRoot(projectRoot, input.root)
            if (resolution._tag === "Refused") {
              yield* buildService.reportRefused(`codegraph build refused: ${resolution.message}`)
              return yield* buildService.status()
            }
            const configured = yield* excludePatterns()
            const excludes = [...new Set([...configured, ...(input.excludePatterns ?? [])])]
            yield* buildService.start({
              root: resolution.root,
              force: input.force ?? false,
              ...(excludes.length > 0 ? { excludePatterns: excludes } : {}),
            })
            return yield* buildService.status()
          }),
        cancel: () => buildService.cancel().pipe(Effect.andThen(buildService.status())),
        forceKill: () => buildService.forceKill(),
        remove: (input) =>
          Effect.gen(function* () {
            // A running build would keep writing rows while the tables are
            // dropped; stop it first, then wipe, then clear the last-run state
            // so status does not keep reporting the removed build as complete.
            yield* buildService.cancel()
            const [filesBefore, nodesBefore, edgesBefore] = yield* Effect.all([
              repo.countFiles(),
              repo.countNodes(),
              repo.countEdges(),
            ])
            const empty = filesBefore === 0 && nodesBefore === 0 && edgesBefore === 0
            const { sizeBefore, sizeAfter, droppedFile } = yield* repo.clearAll({
              dropFile: input.dropFile ?? false,
            })
            yield* buildService.reset()
            return {
              status: (empty ? "empty" : "removed") as "empty" | "removed",
              sizeBefore,
              sizeAfter,
              freedBytes: Math.max(0, sizeBefore - sizeAfter),
              droppedFile,
            }
          }),
        status: () =>
          Effect.gen(function* () {
            const [build, ready, auto, meta] = yield* Effect.all([
              buildService.status(),
              readiness.status(),
              autoUpdate.state(),
              repo.getMeta(),
            ])
            return {
              build,
              readiness: ready,
              autoUpdate: auto,
              ...(meta ? { meta } : {}),
              databasePath: deps.storage.path,
              schemaVersion: deps.storage.schemaVersion,
            }
          }),
        nodes: (input) => repo.listNodesPage({ ...input }),
        edges: (input) => repo.listEdgesPage({ ...input }),
        map: (input) => map(input),
        files: (input) => repo.listFilesPage({ ...input }),
        staleness: (input) =>
          Effect.gen(function* () {
            const root = resolvedRoot(input.root)
            const totalFiles = yield* repo.countFiles()
            if (totalFiles === 0) {
              return { staleFiles: 0, missingFiles: 0, totalFiles: 0, topStale: [], topMissing: [] }
            }
            const staleFiles = yield* repo.countStaleFiles()
            const topStale = yield* repo.listStaleFiles(10)
            const all = yield* repo.listAllFiles()
            const missing = all
              .filter((file) => {
                const candidate = path.isAbsolute(file.path) ? file.path : path.join(root, file.path)
                return !existsSync(candidate)
              })
              .map((file) => ({ path: file.path, indexedAt: file.indexedAt }))
            return {
              staleFiles,
              missingFiles: missing.length,
              totalFiles,
              topStale: [...topStale],
              topMissing: missing.slice(0, 10),
            }
          }),
        "autoUpdate.status": () => autoUpdate.state(),
        "autoUpdate.flush": (input) =>
          autoUpdate.flush({ ...input, ...(input.root ? { root: resolvedRoot(input.root) } : {}) }),
        "autoUpdate.reconcile": (input) =>
          autoUpdate.reconcile({ ...input, ...(input.root ? { root: resolvedRoot(input.root) } : {}) }),
      })
      // ctx.rpc.register has an `unknown` error channel (spike finding).
      .pipe(Effect.orDie)

    // Single-consumer bridges. One fiber per queue; no service drains these.
    yield* Effect.forkScoped(
      Effect.forever(
        Queue.take(buildService.events()).pipe(
          Effect.flatMap((state) => rpc.events.emit("build", state)),
          Effect.ignore,
        ),
      ),
    )
    yield* Effect.forkScoped(
      Effect.forever(
        Queue.take(autoUpdate.events()).pipe(
          Effect.flatMap((state) => rpc.events.emit("autoUpdate", state)),
          Effect.ignore,
        ),
      ),
    )
    yield* Effect.forkScoped(
      Effect.forever(
        Queue.take(autoUpdate.progressEvents()).pipe(
          Effect.flatMap((state) => rpc.events.emit("autoUpdateProgress", state)),
          Effect.ignore,
        ),
      ),
    )

    // ── filesystem watcher → incremental index ─────────────────────────────
    yield* ctx.event
      .subscribe({ types: ["filesystem.changed"] })
      .pipe(
        Stream.runForEach((event) =>
          event.type === "filesystem.changed"
            ? autoUpdate.onChange({
                file: event.data.file,
                event: event.data.event,
                ...(event.location?.directory ? { directory: event.location.directory } : {}),
              })
            : Effect.void,
        ),
        Effect.catchCause(() => Effect.void),
        Effect.forkScoped,
      )

    // The host only publishes `filesystem.changed` for files it watches
    // explicitly, so an ordinary edit never reached auto-update and the graph
    // silently went stale. Watch the project tree here; the service's
    // onChange applies the enable flag, the own-data-dir filter and the
    // debounce. Never watch the home folder or a whole drive.
    if (!isHomeOrAbove(projectRoot)) {
      yield* makeWatcher({
        root: projectRoot,
        updates: ctx.watcher.directory(projectRoot),
        onChange: autoUpdate.onChange,
      })
    }

    // ── tools ──────────────────────────────────────────────────────────────
    const registered = [
      codegraphTool({
        repo,
        buildService,
        readiness,
        autoUpdate,
        projectRoot: () => projectRoot,
        excludePatterns,
        databasePath: () => deps.storage.path,
        schemaVersion: () => deps.storage.schemaVersion,
      }),
    ] as ReadonlyArray<ToolSchema.Info>

    yield* ctx.tool
      .transform((editor) => {
        for (const tool of registered) editor.add(tool)
      })
      .pipe(Effect.orDie)

    // ── system-prompt policy (v1 `codegraph-system-source.ts`) ─────────────
    yield* ctx.session
      .hook("context", (event) => appendPolicy(event, { readiness, config: deps.config }))
      .pipe(Effect.orDie)

    // ── slash commands ─────────────────────────────────────────────────────
    const parseForce = (text: string) => /(^|\s)--force(\s|$)/.test(text)
    const parseDropFile = (text: string) => /(^|\s)--drop-file(\s|$)/.test(text)
    yield* ctx.command
      .transform((editor) => {
        editor.add({
          name: "codegraph-build",
          description: "build or rebuild the code graph [--force]",
          execute: (input) =>
            Effect.gen(function* () {
              yield* buildService.start({
                root: projectRoot,
                force: parseForce(input.prompt.text),
                excludePatterns: yield* excludePatterns(),
              })
            }).pipe(Effect.orDie),
        })
        editor.add({
          name: "codegraph-cancel",
          description: "cancel the running code graph build",
          execute: () => buildService.cancel().pipe(Effect.orDie),
        })
        editor.add({
          name: "codegraph-force-kill",
          description: "force-kill a wedged code graph build",
          execute: () => buildService.forceKill().pipe(Effect.asVoid, Effect.orDie),
        })
        editor.add({
          name: "codegraph-remove",
          description: "remove the code graph index [--drop-file]",
          execute: (input) =>
            Effect.gen(function* () {
              yield* buildService.cancel()
              yield* repo.clearAll({ dropFile: parseDropFile(input.prompt.text) })
              yield* buildService.reset()
            }).pipe(Effect.orDie),
        })
      })
      .pipe(Effect.orDie)

    // ── background bootstrap (non-blocking first build) ────────────────────
    // After ensureGraph, a ready graph means no build was kicked ("building"
    // and "missing" already have one walking with the current rules), so run
    // the once-per-process startup discovery: a single reconcile walk that
    // picks up files the previous rules excluded or that were created while
    // the server was off. The periodic reconcile below never walks.
    yield* Effect.forkScoped(
      Effect.gen(function* () {
        const boot = yield* bootstrap.ensureGraph({ root: projectRoot })
        if (boot.state !== "ready") return
        if (isHomeOrAbove(projectRoot)) return
        if (!(yield* autoUpdate.enabled())) return
        yield* autoUpdate.reconcile({ root: projectRoot, discover: true })
      }).pipe(Effect.ignore),
    )

    // Periodic reconciliation covers edits the host watcher missed.
    yield* Effect.forkScoped(
      Effect.forever(
        Effect.sleep("10 minutes").pipe(
          Effect.andThen(isHomeOrAbove(projectRoot) ? Effect.void : autoUpdate.reconcile({ root: projectRoot })),
          Effect.ignore,
        ),
      ),
    )
  })
