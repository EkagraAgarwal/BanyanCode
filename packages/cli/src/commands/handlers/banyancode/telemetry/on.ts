import { Effect } from "effect"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { onError } from "../client"
import { println, Style } from "../ui"
import { readTelemetry, writeTelemetrySetting } from "./shared"

const handler = Effect.fn("cli.telemetry.on")(function* () {
  yield* Effect.promise(() => writeTelemetrySetting("on"))
  const telemetry = yield* Effect.promise(() => readTelemetry())
  if (telemetry.enabled) return println(Style.TEXT_SUCCESS + "Telemetry enabled" + Style.TEXT_NORMAL)
  println(
    Style.TEXT_WARNING +
      `Telemetry is on in the global config, but still off here: ${telemetry.source} turns it off` +
      Style.TEXT_NORMAL,
  )
})

export default Runtime.handler(Commands.commands.telemetry.commands.on, () =>
  handler().pipe(Effect.catch(onError())),
)
