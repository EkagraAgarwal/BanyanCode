#!/usr/bin/env bun

// Must stay first: rewrites BANYANCODE_* into the internal OPENCODE_* namespace
// before any other module evaluates and reads process.env.
import "./brand-env"

import { ensurePluginRuntime } from "@opencode/plugin/runtime"
import { NodeRuntime, NodeServices } from "@effect/platform-node"
import { Cause, Effect } from "effect"
import { getErrorReported } from "effect/Runtime"
import { Commands } from "./commands/commands"
import { ensureBanyanDirs } from "./commands/handlers/banyancode/init"
import { debugStacks, errorLine } from "./framework/error"
import { Runtime } from "./framework/runtime"
import { Observability } from "@opencode/util/observability"
import { Updater } from "./services/updater"
import { OPENCODE_ARTIFACT, OPENCODE_CHANNEL, OPENCODE_LOCAL, OPENCODE_VERSION } from "./version"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Global } from "@opencode/util/global"
import { AppProcess } from "@opencode/util/process"
import { Config } from "./config"
import { Npm } from "@opencode/util/npm"
import { EffectFlock } from "@opencode/util/effect-flock"
import { Heap } from "./heap"
import { CpuProfile } from "./cpu-profile"
import { ShutdownDeadline } from "./shutdown-deadline"

// Keep requests to the local service off any proxy. Bun reads lowercase `no_proxy` alone whenever it is set, so both
// spellings get the same merged list.
const noProxy = [
  ...new Set(
    [process.env.NO_PROXY, process.env.no_proxy, "127.0.0.1,localhost,::1"].flatMap((value) =>
      (value ?? "").split(",").flatMap((entry) => entry.trim() || []),
    ),
  ),
].join(",")

process.env.NO_PROXY = noProxy
process.env.no_proxy = noProxy

ensurePluginRuntime()

// v1 first-run bootstrap (`init-banyan`): product dirs + a default global
// banyancode.json when absent. Runs before dispatch so every command and the
// TUI start from the same state.
await ensureBanyanDirs()

if (process.env.OPENCODE_SSH_ASKPASS_PORT) {
  const { askpass } = await import("./ssh-askpass")
  process.exit(await Effect.runPromise(askpass.pipe(Effect.provide(NodeServices.layer))))
}

const Handlers = Runtime.handlers(Commands, {
  $: () => import("./commands/handlers/default"),
  upgrade: () => import("./commands/handlers/upgrade"),
  uninstall: () => import("./commands/handlers/uninstall"),
  acp: () => import("./commands/handlers/acp"),
  api: () => import("./commands/handlers/api"),
  auth: {
    list: () => import("./commands/handlers/auth/list"),
    login: () => import("./commands/handlers/auth/login"),
    logout: () => import("./commands/handlers/auth/logout"),
    export: () => import("./commands/handlers/auth/export"),
    import: () => import("./commands/handlers/auth/import"),
    switch: () => import("./commands/handlers/auth/switch"),
  },
  debug: {
    agents: () => import("./commands/handlers/debug/agents"),
    config: () => import("./commands/handlers/debug/config"),
    "heap-dump": () => import("./commands/handlers/debug/heap-dump"),
    paths: () => import("./commands/handlers/debug/paths"),
  },
  mcp: {
    serve: () => import("./commands/handlers/mcp/serve"),
    doctor: () => import("./commands/handlers/mcp/doctor"),
    profiles: () => import("./commands/handlers/mcp/profiles"),
    install: () => import("./commands/handlers/mcp/install"),
    list: () => import("./commands/handlers/mcp/list"),
    add: () => import("./commands/handlers/mcp/add"),
    auth: () => import("./commands/handlers/mcp/auth"),
    logout: () => import("./commands/handlers/mcp/logout"),
  },
  plugin: {
    list: () => import("./commands/handlers/plugin/list"),
    add: () => import("./commands/handlers/plugin/add"),
    check: () => import("./commands/handlers/plugin/check"),
    update: () => import("./commands/handlers/plugin/update"),
    remove: () => import("./commands/handlers/plugin/remove"),
  },
  desktop: () => import("./commands/handlers/desktop"),
  models: () => import("./commands/handlers/models"),
  stats: () => import("./commands/handlers/stats"),
  mini: () => import("./commands/handlers/mini"),
  run: () => import("./commands/handlers/run"),
  pair: () => import("./commands/handlers/pair"),
  reload: () => import("./commands/handlers/reload"),
  session: {
    list: () => import("./commands/handlers/session/list"),
    delete: () => import("./commands/handlers/session/delete"),
    export: () => import("./commands/handlers/session/export"),
    import: () => import("./commands/handlers/session/import"),
  },
  export: () => import("./commands/handlers/session/export"),
  import: () => import("./commands/handlers/session/import"),
  service: {
    start: () => import("./commands/handlers/service/start"),
    restart: () => import("./commands/handlers/service/restart"),
    status: () => import("./commands/handlers/service/status"),
    stop: () => import("./commands/handlers/service/stop"),
    get: () => import("./commands/handlers/service/get"),
    set: () => import("./commands/handlers/service/set"),
    unset: () => import("./commands/handlers/service/unset"),
  },
  serve: () => import("./commands/handlers/serve"),
  codegraph: {
    build: () => import("./commands/handlers/banyancode/codegraph/build"),
    status: () => import("./commands/handlers/banyancode/codegraph/status"),
    cancel: () => import("./commands/handlers/banyancode/codegraph/cancel"),
    remove: () => import("./commands/handlers/banyancode/codegraph/remove"),
    "force-kill": () => import("./commands/handlers/banyancode/codegraph/force-kill"),
    path: () => import("./commands/handlers/banyancode/codegraph/path"),
    trace: () => import("./commands/handlers/banyancode/codegraph/trace"),
  },
  goal: {
    set: () => import("./commands/handlers/banyancode/goal/set"),
    status: () => import("./commands/handlers/banyancode/goal/status"),
    list: () => import("./commands/handlers/banyancode/goal/list"),
    cancel: () => import("./commands/handlers/banyancode/goal/cancel"),
  },
  repository: {
    query: () => import("./commands/handlers/banyancode/repository/query"),
    explain: () => import("./commands/handlers/banyancode/repository/explain"),
    trace: () => import("./commands/handlers/banyancode/repository/trace"),
    impact: () => import("./commands/handlers/banyancode/repository/impact"),
    tests: () => import("./commands/handlers/banyancode/repository/tests"),
    relationships: () => import("./commands/handlers/banyancode/repository/relationships"),
    ownership: () => import("./commands/handlers/banyancode/repository/ownership"),
  },
  "websearch-free": () => import("./commands/handlers/banyancode/websearch-free"),
  tools: () => import("./commands/handlers/banyancode/tools"),
  team: () => import("./commands/handlers/banyancode/team"),
  notify: () => import("./commands/handlers/banyancode/notify"),
  doctor: () => import("./commands/handlers/banyancode/doctor"),
  telemetry: {
    status: () => import("./commands/handlers/banyancode/telemetry/status"),
    on: () => import("./commands/handlers/banyancode/telemetry/on"),
    off: () => import("./commands/handlers/banyancode/telemetry/off"),
    "agent-report": () => import("./commands/handlers/banyancode/telemetry/agent-report"),
    "agent-export": () => import("./commands/handlers/banyancode/telemetry/agent-export"),
  },
  db: {
    gc: () => import("./commands/handlers/banyancode/db-gc"),
  },
})

Effect.gen(function* () {
  yield* Heap.listen
  yield* CpuProfile.listen
  yield* ShutdownDeadline.install()
  const runFork = Effect.runForkWith(yield* Effect.context<never>())
  const uncaughtException = (cause: Error, origin: "uncaughtException" | "unhandledRejection") => {
    runFork(Effect.logError("uncaught exception", { cause, origin }))
  }
  const unhandledRejection = (cause: unknown) => {
    runFork(Effect.logError("unhandled rejection", { cause }))
  }
  process.on("uncaughtException", uncaughtException)
  process.on("unhandledRejection", unhandledRejection)
  yield* Effect.addFinalizer(() =>
    Effect.sync(() => {
      process.off("uncaughtException", uncaughtException)
      process.off("unhandledRejection", unhandledRejection)
    }),
  )
  yield* Effect.logInfo("cli starting", {
    version: OPENCODE_VERSION,
    channel: OPENCODE_CHANNEL,
    local: OPENCODE_LOCAL,
    args: process.argv.slice(2),
  })
  return yield* Runtime.run(Commands, Handlers, { version: OPENCODE_VERSION })
}).pipe(
  Effect.catchCause((cause) =>
    Effect.logError("cli process failed", {
      cause,
      args: process.argv.slice(2),
    }).pipe(Effect.andThen(Effect.failCause(cause))),
  ),
  Effect.annotateLogs({ role: "cli" }),
  Effect.provide(Config.layer),
  Effect.provide(Updater.layer),
  Effect.provide(
    LayerNode.compile(LayerNode.group([Global.node, AppProcess.node, Npm.node, EffectFlock.node]), {
      replacements: [
        Global.node.replace(
          Global.layerWith(process.env.OPENCODE_CONFIG_DIR ? { config: process.env.OPENCODE_CONFIG_DIR } : {}),
        ),
      ],
    }),
  ),
  Effect.provide(
    Observability.layer({
      endpoint: process.env.OTEL_EXPORTER_OTLP_ENDPOINT,
      headers: process.env.OTEL_EXPORTER_OTLP_HEADERS,
      client: process.env.OPENCODE_CLIENT ?? OPENCODE_ARTIFACT,
      version: OPENCODE_VERSION,
      channel: OPENCODE_CHANNEL,
    }),
  ),
  Effect.provide(NodeServices.layer),
  Effect.scoped,
  Effect.tap(() => Effect.sync(() => process.exit(process.exitCode ?? 0))),
  // runMain's default reporter logs the fatal cause to stdout. Write it to stderr instead: the
  // desktop and `Service.ensure` only capture stderr from `serve --service`, so this is the only
  // channel through which a startup failure's reason reaches the user. Ordinary failures are one
  // line; a stack needs `--print-logs` or BANYANCODE_DEBUG=1, and the full cause is always logged.
  Effect.tapCause((cause) =>
    Effect.sync(() => {
      if (Cause.hasInterruptsOnly(cause)) return
      const error = Cause.squash(cause)
      if (!getErrorReported(error)) return
      process.stderr.write((debugStacks() ? Cause.pretty(cause) : errorLine(error)) + "\n")
    }),
  ),
  NodeRuntime.runMain({ disableErrorReporting: true }),
)
