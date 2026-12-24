import { Effect } from "effect"
import { Commands } from "../../../commands"
import { Runtime } from "../../../../framework/runtime"
import { onError } from "../client"
import { dim, println, Style } from "../ui"
import { readInstallId, readTelemetry } from "./shared"

const handler = Effect.fn("cli.telemetry.status")(function* () {
  const telemetry = yield* Effect.promise(() => readTelemetry())
  const installId = yield* Effect.promise(readInstallId)
  for (const error of telemetry.errors) println(`Warning: ${error.file}: ${error.message}`)
  println(Style.TEXT_HIGHLIGHT + `Telemetry: ${telemetry.enabled ? "enabled" : "disabled"}` + Style.TEXT_NORMAL)
  println(`  install_id: ${installId ?? "(none — first run pending)"}`)
  println(`  config: banyancode_telemetry = ${telemetry.setting ?? "on (default)"}`)
  println(`  decided by: ${telemetry.source}`)
  if (!telemetry.enabled) println(dim("  re-enable with: banyancode telemetry on"))
})

export default Runtime.handler(Commands.commands.telemetry.commands.status, () =>
  handler().pipe(Effect.catch(onError())),
)
