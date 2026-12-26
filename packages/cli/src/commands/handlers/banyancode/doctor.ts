import { execFile } from "node:child_process"
import { existsSync } from "node:fs"
import { homedir } from "node:os"
import path from "node:path"
import { promisify } from "node:util"
import { isHomeOrAbove } from "@banyancode/plugin/codegraph/identity"
import { statusFromMeta } from "@banyancode/plugin/codegraph/readiness"
import { load, modelNotices, type Loaded } from "@banyancode/plugin/config"
import { LookBrowser } from "@banyancode/plugin/look/browser"
import { resolveProjectDbPath } from "@banyancode/plugin/storage"
import { OpenCode } from "@opencode/client"
import { Service, type Endpoint } from "@opencode/client/effect/service"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { AppProcess } from "@opencode/util/process"
import { Product } from "@opencode/util/product"
import { Effect, Option, Schema } from "effect"
import { cliName, displayName } from "../../../brand"
import { EnvMap } from "../../../env-map"
import { Runtime } from "../../../framework/runtime"
import { PortOwner } from "../../../services/port-owner"
import { ServerConnection } from "../../../services/server-connection"
import { ServiceConfig } from "../../../services/service-config"
import { OPENCODE_CHANNEL, OPENCODE_VERSION } from "../../../version"
import { Commands } from "../../commands"
import { openReadonly } from "./db-gc"
import { Style } from "./ui"
import { projectRoot } from "./telemetry/shared"

export type Check = {
  readonly status: "ok" | "warn" | "fail" | "skip"
  readonly label: string
  readonly message: string
  readonly fix?: string
}

// Read-only: it looks at a running service but never starts one, and opens the project database read-only.
export default Runtime.handler(
  Commands.commands.doctor,
  Effect.fn("cli.doctor")(function* () {
    const directory = process.cwd()
    const root = yield* Effect.promise(() => projectRoot(directory))
    const [service, loaded, project] = yield* Effect.all(
      [
        checkService(),
        Effect.promise(() => load({ directory, projectRoot: root })),
        Effect.promise(() => checkProject(directory, root)),
      ],
      { concurrency: "unbounded" },
    )
    const models = service.endpoint === undefined ? undefined : yield* listModels(service.endpoint)
    const checks: Check[] = [
      {
        status: "ok",
        label: "version",
        message: OPENCODE_VERSION === "local" ? "local build from source" : `${OPENCODE_VERSION} (${OPENCODE_CHANNEL})`,
      },
      service.check,
      ...configChecks(loaded, models),
      environmentCheck([...EnvMap.ignored].sort()),
      models === undefined
        ? {
            status: "skip",
            label: "models",
            message: "not checked: they are listed by the background service, which is not running",
            fix: `\`${cliName} models\` starts it and lists them`,
          }
        : modelsCheck(models.list),
      ...project,
    ]
    process.stdout.write(
      [
        `${displayName} doctor`,
        ...render(checks, {
          width: process.stdout.columns ?? 80,
          color: process.stdout.isTTY === true && process.env.NO_COLOR === undefined,
        }),
        "",
      ].join("\n"),
    )
    if (checks.some((check) => check.status === "fail")) process.exitCode = 1
  }),
)

/** Free models carry a cost whose every tier has a zero input price, the same rule the model picker uses. */
export function modelsCheck(
  models: ReadonlyArray<{ providerID: string; cost: ReadonlyArray<{ input: number }> }>,
): Check {
  const login = `connect a provider with \`${cliName} auth login\``
  if (models.length === 0) return { status: "fail", label: "models", message: "no model is available", fix: login }
  const providers = new Set(models.map((model) => model.providerID)).size
  const summary = `${models.length} models from ${providers} ${providers === 1 ? "provider" : "providers"}`
  if (models.every((model) => model.cost.length > 0 && model.cost.every((cost) => cost.input === 0)))
    return { status: "warn", label: "models", message: `${summary}, all of them free`, fix: login }
  return { status: "ok", label: "models", message: summary }
}

/** OpenCode variables were removed at startup (see env-map.ts); name the BanyanCode variable each one needs instead. */
export function environmentCheck(names: ReadonlyArray<string>): Check {
  if (names.length === 0)
    return { status: "ok", label: "env", message: `no ignored ${Product.internalEnvPrefix}* variables` }
  const renamed = names.map((name) => Product.envPrefix + name.slice(Product.internalEnvPrefix.length)).join(", ")
  if (names.length === 1)
    return { status: "warn", label: "env", message: `${names[0]} is set but ignored`, fix: `rename it to ${renamed}` }
  return {
    status: "warn",
    label: "env",
    message: `${names.length} variables are set but ignored: ${names.join(", ")}`,
    fix: `rename them to ${renamed}`,
  }
}

/** One status word, a label column and the message, wrapped to the width with the fix hint indented below it. */
export function render(checks: ReadonlyArray<Check>, options: { readonly width: number; readonly color: boolean }) {
  const labelWidth = Math.max(...checks.map((check) => check.label.length))
  const indent = 6 + labelWidth + 2
  const width = Math.max(options.width - indent, 20)
  const paint = { ok: Style.TEXT_SUCCESS, warn: Style.TEXT_WARNING, fail: Style.TEXT_DANGER, skip: Style.TEXT_DIM }
  return checks.flatMap((check) => {
    const status = options.color
      ? paint[check.status] + check.status + Style.TEXT_NORMAL + " ".repeat(6 - check.status.length)
      : check.status.padEnd(6)
    return [
      ...wrap(check.message, width).map((line, index) =>
        index === 0 ? `${status}${check.label.padEnd(labelWidth)}  ${line}` : " ".repeat(indent) + line,
      ),
      ...(check.fix === undefined ? [] : wrap(`fix: ${check.fix}`, width).map((line) => " ".repeat(indent) + line)),
    ]
  })
}

function wrap(text: string, width: number) {
  return text.split(" ").reduce<string[]>((lines, word) => {
    const last = lines.at(-1)
    if (last === undefined || last.length + 1 + word.length > width) return [...lines, word]
    return [...lines.slice(0, -1), `${last} ${word}`]
  }, [])
}

const short = (file: string) => (file.startsWith(homedir() + path.sep) ? "~" + file.slice(homedir().length) : file)

const checkService = Effect.fnUntraced(function* () {
  const config = yield* ServiceConfig.read()
  if (config.disabled === true)
    return {
      endpoint: undefined,
      check: {
        status: "ok",
        label: "service",
        message: "background service is turned off; each command starts its own server",
      } satisfies Check,
    }
  const options = yield* ServiceConfig.options()
  const endpoint = yield* Service.discover({ ...options, version: undefined })
  if (endpoint === undefined) {
    const port = config.port ?? ServiceConfig.defaultPort()
    const owner = yield* PortOwner.describe(port, config.hostname).pipe(
      Effect.provide(LayerNode.compile(AppProcess.node)),
    )
    if (owner !== undefined)
      return {
        endpoint: undefined,
        check: {
          status: "fail",
          label: "service",
          message: `not running, and its port ${port} is taken by ${owner.length > 60 ? owner.slice(0, 59) + "…" : owner}`,
          fix: `choose a free port with \`${cliName} service set port <port>\``,
        } satisfies Check,
      }
    return {
      endpoint: undefined,
      check: {
        status: "ok",
        label: "service",
        message: `not running; it starts on port ${port} when a command needs it`,
      } satisfies Check,
    }
  }
  const running = yield* ServerConnection.inspect(endpoint)
  if (running.version === OPENCODE_VERSION)
    return {
      endpoint,
      check: { status: "ok", label: "service", message: `running at ${endpoint.url}` } satisfies Check,
    }
  return {
    endpoint,
    check: {
      status: "warn",
      label: "service",
      message: `running at ${endpoint.url} as ${running.version ?? "an unknown version"}, not ${OPENCODE_VERSION}`,
      fix:
        running.active === 0
          ? `the next command replaces it, or run \`${cliName} service restart\``
          : `run \`${cliName} service restart\` once its sessions are idle`,
    } satisfies Check,
  }
})

// No location: a location request would open this folder on the service and start indexing it.
const listModels = (endpoint: Endpoint) => {
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  return Effect.tryPromise(() => Promise.all([client.model.list(), client.model.default()])).pipe(
    Effect.map(([list, fallback]) => ({
      list: list.data,
      fallback: fallback.data ? `${fallback.data.providerID}/${fallback.data.id}` : undefined,
    })),
    Effect.orElseSucceed(() => undefined),
  )
}

function configChecks(
  loaded: Loaded,
  models: { readonly list: ReadonlyArray<{ providerID: string; id: string }>; readonly fallback?: string } | undefined,
): Check[] {
  const notices = [
    ...loaded.notices,
    ...(models === undefined
      ? []
      : modelNotices(
          loaded.models ?? [],
          models.list.map((model) => `${model.providerID}/${model.id}`),
          models.fallback,
        )),
  ]
  const shown = 4
  return [
    {
      status: "ok",
      label: "config",
      message:
        loaded.sources.length === 0
          ? "no config files; using the defaults"
          : `${loaded.sources.length === 1 ? "1 file" : `${loaded.sources.length} files`}: ${loaded.sources.map((source) => short(source.file)).join(", ")}`,
    },
    ...loaded.errors.map(
      (error): Check => ({
        status: "fail",
        label: "config",
        message: `${short(error.file)}: ${error.message}`,
        fix: "fix the file; until then its settings are not used",
      }),
    ),
    ...notices.slice(0, shown).map(
      (notice): Check => ({
        status: "warn",
        label: "config",
        message: `${short(notice.file)}: "${notice.key}" ${notice.message}`,
      }),
    ),
    ...(notices.length > shown
      ? [
          {
            status: "warn",
            label: "config",
            message: `${notices.length - shown} more ignored settings`,
          } satisfies Check,
        ]
      : []),
  ]
}

const MetaRow = Schema.Struct({
  graph_built_at: Schema.Number,
  graph_version: Schema.Number,
  graph_coverage: Schema.Number,
  total_files: Schema.Number,
  total_nodes: Schema.Number,
  total_edges: Schema.Number,
  schema_version: Schema.Number,
})

async function checkProject(directory: string, root: string): Promise<Check[]> {
  const repository = await promisify(execFile)("git", ["rev-parse", "--show-toplevel"], { cwd: directory }).then(
    (result) => result.stdout.trim(),
    () => undefined,
  )
  const browser = LookBrowser.find()
  return [
    repository === undefined
      ? {
          status: "warn",
          label: "project",
          message: `${short(directory)} is not in a git repository`,
          fix: "run `git init` if it is a project; teams and worktrees need git",
        }
      : { status: "ok", label: "project", message: `git repository ${short(repository)}` },
    await graphCheck(root),
    browser === undefined
      ? {
          status: "warn",
          label: "browser",
          message: "no Chromium-family browser found, so the look tool cannot run",
          fix: "install Chrome, Chromium, Edge or Brave, or set BANYANCODE_BROWSER",
        }
      : { status: "ok", label: "browser", message: `${short(browser)} (for the look tool)` },
  ]
}

async function graphCheck(root: string): Promise<Check> {
  if (isHomeOrAbove(root))
    return {
      status: "skip",
      label: "code graph",
      message: "the home folder is never indexed",
      fix: `run \`${cliName} doctor\` inside a project`,
    }
  const file = resolveProjectDbPath({ projectRoot: root }).dbPath
  const db = existsSync(file) ? await openReadonly(file) : undefined
  const rows = Option.getOrElse(
    Option.liftThrowable(() => db?.all("SELECT * FROM codegraph_meta LIMIT 1") ?? [])(),
    () => [],
  )
  db?.close()
  const row = Option.getOrUndefined(Schema.decodeUnknownOption(MetaRow)(rows[0]))
  const status = statusFromMeta(
    row && {
      graphBuiltAt: row.graph_built_at,
      graphVersion: row.graph_version,
      graphCoverage: row.graph_coverage,
      totalFiles: row.total_files,
      totalNodes: row.total_nodes,
      totalEdges: row.total_edges,
      schemaVersion: row.schema_version,
    },
  )
  const build = `run \`${cliName} codegraph build\``
  if (status.reason === "ready")
    return {
      status: "ok",
      label: "code graph",
      message: `built, ${status.totalFiles ?? 0} ${status.totalFiles === 1 ? "file" : "files"} indexed`,
    }
  if (status.reason === "stale")
    return { status: "warn", label: "code graph", message: status.warning ?? "out of date", fix: build }
  return {
    status: "warn",
    label: "code graph",
    message: "not built yet; a session builds it in the background",
    fix: `${build} to build it now`,
  }
}
