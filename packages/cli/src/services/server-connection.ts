import { Service, type Endpoint, type EnsureOptions } from "@opencode/client/effect/service"
import { ClientError, isUnauthorizedError, OpenCode } from "@opencode/client/promise"
import { OPENCODE_VERSION } from "../version"
import { Effect, Option, Redacted } from "effect"
import { Server as ServerFlag, Standalone as StandaloneFlag } from "../commands/commands"
import { Env } from "../env"
import { ServiceConfig } from "./service-config"
import { Standalone } from "./standalone"
import { errorMessage } from "../util/error"
import { cliName, displayName, envPrefix } from "../brand"
import { EOL } from "node:os"

export type Args = {
  readonly server?: string
  readonly standalone?: boolean
  // "replace-idle" replaces a stale service only when it has no session running; otherwise it keeps using it and warns.
  readonly mismatch?: "replace" | "replace-idle" | "error"
  readonly onStart?: EnsureOptions["onStart"]
}

export type Resolved = {
  readonly endpoint: Endpoint
  readonly service?: ReturnType<typeof managedService>
}

export const resolve = Effect.fn("cli.server-connection.resolve")(function* (args: Args = {}) {
  const serverFlag = yield* Effect.serviceOption(ServerFlag).pipe(Effect.map(Option.flatten))
  const standaloneFlag = yield* Effect.serviceOption(StandaloneFlag)
  const server = args.server ?? Option.getOrUndefined(serverFlag)
  const standalone = args.standalone ?? Option.getOrElse(standaloneFlag, () => false)
  if (server !== undefined && standalone)
    return yield* Effect.fail(new Error("--server and --standalone cannot be combined"))
  if (server !== undefined) {
    const password = yield* Env.password
    const endpoint = {
      url: server,
      auth: password ? { type: "basic" as const, username: "opencode", password: Redacted.value(password) } : undefined,
    } satisfies Endpoint
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const health = yield* Effect.tryPromise({
      try: () => client.server.info({ signal: AbortSignal.timeout(5_000) }),
      catch: (cause) => connectError(endpoint, cause),
    })
    if (health.version !== OPENCODE_VERSION)
      process.stderr.write(
        `Warning: Server at ${endpoint.url} has version ${health.version}; this client is ${OPENCODE_VERSION}. Continuing anyway.\n`,
      )
    return { endpoint } satisfies Resolved
  }
  if (standalone || (yield* ServiceConfig.read()).disabled === true) {
    return { endpoint: yield* Standalone.start() } satisfies Resolved
  }

  const options = yield* ServiceConfig.options({ checkVersion: true })
  return {
    endpoint: yield* resolveManaged({ ...options, onStart: args.onStart }, args.mismatch ?? "replace-idle"),
    service: managedService(options),
  } satisfies Resolved
})

function managedService(options: EnsureOptions) {
  const reconnectOptions = { ...options, version: undefined }
  return {
    reconnect: () => Service.ensure(reconnectOptions),
    restart: () =>
      Effect.gen(function* () {
        yield* Service.stop({ file: options.file, pty: "handoff" })
        yield* Service.ensure(reconnectOptions)
      }),
  }
}

export const shutdownPersistentPty = Effect.fn("cli.server-connection.shutdown-persistent-pty")(function* (
  options: EnsureOptions,
) {
  const endpoint = yield* Service.discover({ ...options, version: undefined })
  if (!endpoint) return
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  yield* Effect.tryPromise(() => client.experimental.persistentPty.shutdown())
})

const resolveManaged = Effect.fnUntraced(function* (options: EnsureOptions, mismatch: NonNullable<Args["mismatch"]>) {
  if (mismatch === "replace") return yield* Service.ensure(options)

  const compatible = yield* Service.discover(options)
  if (compatible !== undefined) return compatible
  const existing = yield* Service.discover({ ...options, version: undefined })
  if (existing === undefined) return yield* Service.ensure(options)
  if (mismatch === "error") return yield* Effect.fail(new Error("Background server version does not match this client"))

  const stale = yield* inspect(existing)
  if (stale.active !== 0) {
    process.stderr.write(
      `Warning: the background service is ${displayName} ${stale.version ?? "(unknown version)"}, not ${OPENCODE_VERSION}. ${stale.active === undefined ? "It did not report its sessions" : "It has a session running"}, so this command uses it as it is. Run \`${cliName} service restart\` when it is idle.${EOL}`,
    )
    return existing
  }
  return yield* Service.ensure({
    ...options,
    onStart:
      options.onStart ??
      ((reason, previousVersion) => {
        if (reason === "version-mismatch")
          process.stderr.write(
            `Restarting the background service (${previousVersion ?? "unknown version"} -> ${OPENCODE_VERSION})...${EOL}`,
          )
      }),
  })
})

// Undefined `active` means the service could not say whether a session is running; the caller must not replace it.
export const inspect = Effect.fnUntraced(function* (endpoint: Endpoint) {
  const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  const request = { signal: AbortSignal.timeout(5_000) }
  const [info, active] = yield* Effect.all(
    [
      Effect.tryPromise(() => client.server.info(request)).pipe(Effect.option),
      Effect.tryPromise(() => client.session.active(request)).pipe(Effect.option),
    ],
    { concurrency: "unbounded" },
  )
  return {
    version: Option.getOrUndefined(info)?.version,
    active: Option.map(active, (value) => Object.keys(value).length).pipe(Option.getOrUndefined),
  }
})

function connectError(endpoint: Endpoint, cause: unknown) {
  if (isUnauthorizedError(cause)) {
    return new Error(
      endpoint.auth === undefined
        ? `Server at ${endpoint.url} requires a password; set ${envPrefix}PASSWORD`
        : `Server at ${endpoint.url} rejected the password`,
      { cause },
    )
  }
  if (cause instanceof ClientError && cause.reason === "Transport")
    return new Error(`Could not reach server at ${endpoint.url}: ${errorMessage(cause.cause ?? cause)}`, { cause })
  return new Error(
    `Server at ${endpoint.url} did not provide a compatible V2 health response: ${errorMessage(cause)}`,
    { cause },
  )
}

export * as ServerConnection from "./server-connection"
