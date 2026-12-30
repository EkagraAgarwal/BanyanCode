import { Effect, Option } from "effect"
import { EOL } from "node:os"
import path from "node:path"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { Desktop } from "../../services/desktop"
import { DesktopSetup } from "../../services/desktop-setup"
import { Updater } from "../../services/updater"

// One conversion for every step: a rejection becomes a typed failure the
// chain below can handle. A try/catch around `yield*` cannot be trusted
// for that, and wrapping each step in its own DesktopError (the old code)
// repeated the same handling three times.
function attempt<A>(run: () => Promise<A>) {
  return Effect.tryPromise({ try: run, catch: (cause) => cause })
}

export default Runtime.handler(
  Commands.commands.desktop,
  Effect.fn("cli.desktop")(
    function* (input) {
      if (Option.isSome(input.update)) {
        const updater = yield* Updater.Service
        const target = input.update.value === "latest" ? yield* updater.latest("npm") : input.update.value
        const result = yield* attempt(() => DesktopSetup.update({ target, checkOnly: input.check }))
        // One line of JSON: the desktop app reads it.
        process.stdout.write(JSON.stringify(result) + EOL)
        return
      }
      const directory = path.resolve(Option.getOrUndefined(input.directory) ?? process.cwd())
      if (!input.path) {
        yield* attempt(() => Desktop.ensureDirectory(directory))
      }
      const binary = yield* attempt(() => Desktop.resolve())
      if (input.path) {
        process.stdout.write(binary + EOL)
        return
      }
      yield* attempt(() => Desktop.launch(binary, directory, input.demo))
      process.stdout.write("Opening the desktop app." + EOL)
    },
    (effect) =>
      effect.pipe(
        Effect.catch((error) =>
          Effect.sync(() => {
            const message =
              error instanceof Desktop.DesktopError ? error.message : "The desktop app could not be opened."
            process.stderr.write(message + EOL)
            process.exitCode = 1
          }),
        ),
      ),
  ),
)
