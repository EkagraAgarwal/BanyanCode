import { globalConfigDir, load } from "@banyancode/plugin/config"
import { address, send } from "@banyancode/plugin/notify"
import { Effect } from "effect"
import { EOL } from "node:os"
import path from "node:path"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"

const fail = (message: string) =>
  Effect.sync(() => {
    process.stderr.write(message + EOL)
    process.exitCode = 1
  })

// `banyancode notify`: finds out now, not after a long run, whether messages arrive.
export default Runtime.handler(
  Commands.commands.notify,
  Effect.fn("cli.notify")(function* () {
    const loaded = yield* Effect.promise(() => load({ directory: process.cwd(), projectRoot: process.cwd() }))
    const setting = loaded.config.banyancode_notify
    if (setting === undefined) {
      const error = loaded.errors.find((item) => item.message.startsWith("banyancode_notify"))
      if (error) return yield* fail(`${error.file}: ${error.message}`)
      return yield* fail(
        [
          `No address is set. Add one to ${path.join(globalConfigDir(), "banyancode.json")}, for example an ntfy topic:`,
          `  "banyancode_notify": "https://ntfy.sh/<a name nobody can guess>"`,
        ].join(EOL),
      )
    }
    const failure = yield* Effect.promise(() =>
      send(setting, { title: "BanyanCode test message", body: "Messages about long runs will arrive here." }),
    )
    if (failure) return yield* fail(`Not sent: ${failure}.`)
    process.stdout.write(`Sent to ${address(setting).hostname}.${EOL}`)
  }),
)
