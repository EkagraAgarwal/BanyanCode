export * as ServiceLauncher from "./service-launcher"

import { Service } from "@opencode/client/effect/service"
import { Effect, Option, Schedule, Schema } from "effect"
import { spawn } from "node:child_process"
import { readFile } from "node:fs/promises"
import { selfCommand } from "../util/process"
import { ServiceConfig } from "./service-config"

const decodeInfo = Schema.decodeUnknownOption(Schema.fromJsonString(Service.Info))

/**
 * Starts the background service and exits once it is registered, or with its exit code if it fails.
 *
 * Agent tools on Windows stop a command by killing its process tree, and a detached process still
 * belongs to the tree. Without a living parent the service is in nobody's tree, so a stopped
 * `banyancode run` no longer takes down the service it started and every session in it.
 */
export const launch = Effect.fn("cli.service-launcher.launch")(function* () {
  const { file } = yield* ServiceConfig.options()
  const [command = process.execPath, ...args] = selfCommand()
  const child = spawn(command, [...args, "serve", "--service"], {
    detached: true,
    windowsHide: true,
    // Whoever started the launcher reads startup errors of the service from the same pipe.
    stdio: ["ignore", "ignore", "inherit"],
  })
  child.unref()
  const stopped = Effect.callback<number>((resume) => {
    child.once("error", () => resume(Effect.succeed(1)))
    child.once("exit", (code) => resume(Effect.succeed(code ?? 1)))
  })
  const registered = Effect.promise(() => readFile(file, "utf8").catch(() => "")).pipe(
    Effect.map((text) => Option.getOrUndefined(decodeInfo(text))?.pid === child.pid),
    Effect.repeat({ until: (done) => done, schedule: Schedule.spaced("50 millis") }),
    Effect.as(0),
  )
  process.exitCode = yield* Effect.raceFirst(stopped, registered)
})
