import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, type Scope } from "effect"
import { Checkout } from "../checkout.js"
import type { Interface as ConfigInterface } from "../config/service.js"
import type { Interface as StorageInterface } from "../storage/service.js"
import type { Interface as SmartSearch } from "../smart-search/index.js"
import type { CodeFindGraph } from "./code-find.js"
import type { CodegraphPort } from "./codegraph-port.js"
import { registerCommands } from "./commands.js"
import { makeEditPlanner } from "./edit-planner.js"
import { registerEditTestsHook } from "./edit-tests.js"
import { Definition, handlers } from "./rpc.js"
import { make } from "./service.js"
import { buildTools, NAMES } from "./tools.js"

/**
 * Workstream 3c entry point (repository intelligence + change check).
 *
 * `deps.codegraph` is the only graph dependency; the lead binds it to the
 * codegraph service from workstream 3a. `deps.graph` carries the codegraph
 * search and structural services used by `code_find`'s search /
 * implementations / overrides intents. `storage` and `config` are part of the
 * shared plugin dependency bag; intel itself persists nothing and reads no
 * config yet.
 */

export interface IntelDeps {
  readonly storage: StorageInterface
  readonly config: ConfigInterface
  readonly codegraph: CodegraphPort
  readonly graph?: CodeFindGraph
  readonly smart?: SmartSearch
  /** Builds the graph first when it is missing or empty, as the repository tools promise. */
  readonly ensureGraph?: () => Effect.Effect<unknown>
}

export const register = (ctx: Context, deps: IntelDeps): Effect.Effect<void, never, Scope.Scope> =>
  Effect.gen(function* () {
    const projectRoot = ctx.location.project.canonical || ctx.location.project.directory
    // Git reads (ownership, recent commits) must resolve against the project,
    // not the host process cwd (which is the user's home for the server).
    const intel = make(deps.codegraph, { cwd: projectRoot, ...(deps.smart ? { smart: deps.smart } : {}) })
    const planner = makeEditPlanner(deps.codegraph)
    const ensureGraph = deps.ensureGraph
    const graph =
      deps.graph === undefined ? undefined : { ...deps.graph, ...(deps.smart ? { smart: deps.smart } : {}) }
    const tools = buildTools({ ctx, port: deps.codegraph, intel, ...(graph ? { graph } : {}) }).map((tool) =>
      ensureGraph === undefined
        ? tool
        : {
            ...tool,
            execute: ((...args: never[]) =>
              ensureGraph().pipe(
                Effect.andThen((tool.execute as unknown as (...args: never[]) => Effect.Effect<unknown, unknown>)(...args)),
              )) as unknown as typeof tool.execute,
          },
    )
    const worktree = Checkout.linked(ctx.location)
    const registered = worktree === undefined ? tools : tools.map((tool) => inWorktree(tool, worktree))

    yield* ctx.tool
      .transform((editor) => {
        editor.namespace({
          name: "banyan",
          description: "BanyanCode repository intelligence, verification and orchestration tools.",
        })
        for (const tool of registered) editor.add(tool)
      })
      .pipe(Effect.orDie)

    const methods = handlers({ port: deps.codegraph, intel, planner, ...(graph ? { graph } : {}), ...(deps.smart ? { smart: deps.smart } : {}) })
    yield* ctx.rpc
      .register(Definition, worktree === undefined ? methods : methodsInWorktree(methods, worktree))
      .pipe(Effect.orDie)

    // `/repository-*` slash commands (v1 command templates).
    yield* registerCommands(ctx)

    // "Tests covering this file: ..." after edit/write/patch, from the built graph only.
    yield* registerEditTestsHook(ctx, deps.codegraph)
  })

const WORKTREE_NOTE =
  "[Paths are in this worktree, but the index was built from the main checkout: edits made here are not in it.]"

/**
 * Worktrees of a project share one index, built from the main checkout. Paths
 * are translated on the way in and out so an agent in a worktree is never sent
 * to edit the main checkout.
 */
function inWorktree<T extends ReturnType<typeof buildTools>[number]>(
  tool: T,
  roots: { readonly main: string; readonly checkout: string },
): T {
  const execute = tool.execute as unknown as (input: unknown, context: unknown) => Effect.Effect<Result, unknown>
  return {
    ...tool,
    execute: (input: unknown, context: unknown) =>
      execute(Checkout.movePaths(input, roots.checkout, roots.main), context).pipe(
        Effect.map((result) => {
          const moved = Checkout.movePaths(result, roots.main, roots.checkout) as Result
          return typeof moved.content === "string"
            ? { ...moved, content: `${moved.content}\n\n${WORKTREE_NOTE}` }
            : moved
        }),
      ),
  }
}

function methodsInWorktree<T extends object>(methods: T, roots: { readonly main: string; readonly checkout: string }): T {
  return Object.fromEntries(
    Object.entries(methods).map(([name, method]) => [
      name,
      (input: unknown, ...rest: unknown[]) =>
        (method as (...args: unknown[]) => Effect.Effect<unknown, unknown>)(
          Checkout.movePaths(input, roots.checkout, roots.main),
          ...rest,
        ).pipe(Effect.map((result) => Checkout.movePaths(result, roots.main, roots.checkout))),
    ]),
  ) as T
}

type Result = { readonly output: unknown; readonly content?: unknown }

export { Definition as IntelRpcDefinition, NAMES as INTEL_TOOL_NAMES }
export { REPOSITORY_COMMANDS, REPOSITORY_COMMAND_NAMES, commandText, registerCommands } from "./commands.js"
export type { CodegraphPort } from "./codegraph-port.js"
export { make as makeRepositoryIntelligence }
export type { Interface as RepositoryIntelligence } from "./service.js"
