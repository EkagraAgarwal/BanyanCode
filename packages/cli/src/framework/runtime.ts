import { Cause, Console, Effect, Exit, FileSystem, Scope } from "effect"
import { CliError, CliOutput, Command, Param } from "effect/cli"
import { PrintLogs } from "../commands/commands"
import { Spec } from "./spec"
import { Global } from "@opencode/util/global"
import { Updater } from "../services/updater"
import { Config } from "../config"
import { Npm } from "@opencode/util/npm"

export type Input<Value> =
  Value extends Spec.Node<infer _Name, infer Command, infer _Commands>
    ? Input<Command>
    : Value extends Command.Command<infer _Name, infer Input, infer _Context, infer _Error, infer _Requirements>
      ? Input
      : never

type RuntimeHandler = (
  input: unknown,
) => Effect.Effect<
  void,
  unknown,
  FileSystem.FileSystem | Global.Service | Npm.Service | Updater.Service | Config.Service | Scope.Scope
>
type Loader<Node extends Spec.Any> = () => Promise<{
  default: (
    input: Input<Node>,
  ) => Effect.Effect<
    void,
    any,
    FileSystem.FileSystem | Global.Service | Npm.Service | Updater.Service | Config.Service | Scope.Scope
  >
}>
type ProvidedCommand = Command.Command<
  string,
  unknown,
  unknown,
  unknown,
  FileSystem.FileSystem | Global.Service | Npm.Service | Updater.Service | Config.Service | Scope.Scope
>

export type Handlers<Node extends Spec.Any> = keyof Node["commands"] extends never
  ? Loader<Node>
  : { readonly $?: Loader<Node> } & { readonly [Key in keyof Node["commands"]]: Handlers<Node["commands"][Key]> }

interface LazyHandler {
  readonly spec: Command.Command.Any
  readonly load: () => Promise<{ default: RuntimeHandler }>
}

type RuntimeHandlers =
  | (() => Promise<{ default: RuntimeHandler }>)
  | {
      readonly $?: () => Promise<{ default: RuntimeHandler }>
      readonly [key: string]: RuntimeHandlers | (() => Promise<{ default: RuntimeHandler }>) | undefined
    }

export function handler<const Node extends Spec.Any, Error, Requirements>(
  _node: Node,
  run: (input: Input<Node>) => Effect.Effect<void, Error, Requirements>,
) {
  return run
}

export function handlers<const Root extends Spec.Any>(root: Root, handlers: Handlers<Root>) {
  const result: LazyHandler[] = []

  function add(node: Spec.Any, value: RuntimeHandlers) {
    if (typeof value === "function") {
      result.push({ spec: node.spec, load: value as () => Promise<{ default: RuntimeHandler }> })
      for (const alias of node.aliases) result.push({ spec: alias.spec, load: value as () => Promise<{ default: RuntimeHandler }> })
      return
    }
    if (value.$) {
      result.push({ spec: node.spec, load: value.$ as () => Promise<{ default: RuntimeHandler }> })
      for (const alias of node.aliases) result.push({ spec: alias.spec, load: value.$ as () => Promise<{ default: RuntimeHandler }> })
    }
    for (const [name, child] of Object.entries(node.commands)) add(child, value[name] as RuntimeHandlers)
  }

  add(root, handlers as RuntimeHandlers)
  return result
}

export function run(commands: Spec.Any, handlers: ReadonlyArray<LazyHandler>, options: { readonly version: string }) {
  const command = provide(commands, handlers).pipe(Command.withGlobalFlags([PrintLogs]))
  // v1 exposed `banyancode completion [shell]`; map it onto the built-in
  // `--completions` action so both spellings generate the same script.
  const completion = completionArgs(process.argv.slice(2))
  return errorsWithoutHelp(
    commands,
    completion === undefined ? Command.run(command, options) : Command.runWith(command, options)(completion),
  ) as Effect.Effect<void, unknown, Command.Environment>
}

// Effect's CLI prints the whole help page before a parse error, so a one-line "Unrecognized
// flag" ends below ~50 lines of help. Hold the help page back until the run ends and drop it
// when parsing failed; `--help` and a bare command group still print it. Help is formatted
// right before it is logged, so a formatted page is always a held one.
function errorsWithoutHelp<E, R>(commands: Spec.Any, program: Effect.Effect<void, E, R>) {
  return Effect.gen(function* () {
    const console = yield* Console.Console
    const formatter = yield* CliOutput.Formatter
    let help: string | undefined
    return yield* program.pipe(
      Effect.provideService(CliOutput.Formatter, {
        ...formatter,
        formatHelpDoc: (doc) => (help = formatter.formatHelpDoc(doc)),
        formatErrors: (errors) => formatter.formatErrors(errors.map((error) => withOwners(commands, error))),
      }),
      Effect.provideService(Console.Console, {
        ...console,
        log: (...args) => {
          if (args.length === 1 && args[0] === help) return
          console.log(...args)
        },
      }),
      Effect.onExit((exit) =>
        Effect.sync(() => {
          const error = Exit.isFailure(exit) ? Cause.squash(exit.cause) : undefined
          if (CliError.isCliError(error) && error._tag === "ShowHelp" && error.errors.length > 0) {
            console.error(`\nRun \`${error.commandPath.join(" ")} --help\` for usage.`)
            return
          }
          if (help !== undefined) console.log(help)
        }),
      ),
    )
  })
}

// An unknown flag that a direct subcommand accepts (`banyancode --model x`) gets that
// subcommand as the suggestion when the parser found no close match.
function withOwners(commands: Spec.Any, error: CliError.CliError) {
  if (error._tag !== "UnrecognizedOption" || error.suggestions.length > 0 || !error.command) return error
  const path = error.command
  const node = path.slice(1).reduce<Spec.Any | undefined>((node, name) => node?.commands[name], commands)
  const name = error.option.replace(/^-+/, "")
  const owners = Object.values(node?.commands ?? {})
    .filter((child) =>
      Object.values(child.params).some((param) => Param.isParam(param) && flagNames(param).includes(name)),
    )
    .map((child) => `${path.join(" ")} ${child.name} ${error.option}`)
  if (!owners.length) return error
  return new CliError.UnrecognizedOption({ option: error.option, command: path, suggestions: owners })
}

function flagNames(param: Param.Any): ReadonlyArray<string> {
  if (Param.isSingle(param)) return param.kind === Param.flagKind ? [param.name, ...param.aliases] : []
  return "param" in param && Param.isParam(param.param) ? flagNames(param.param) : []
}

function completionArgs(args: ReadonlyArray<string>) {
  if (args[0] !== "completion") return undefined
  if (args.slice(1).some((arg) => arg === "-h" || arg === "--help")) return undefined
  const shell = args[1] !== undefined && !args[1].startsWith("-") ? args[1] : "bash"
  return ["--completions", shell]
}

function provide(node: Spec.Any, handlers: ReadonlyArray<LazyHandler>): ProvidedCommand {
  const handler = handlers.find((handler) => handler.spec === node.spec)
  const spec = handler
    ? node.spec.pipe(
        Command.withHandler((input) =>
          Effect.gen(function* () {
            if (yield* PrintLogs) process.env.OPENCODE_PRINT_LOGS = "1"
            const module = yield* Effect.promise(handler.load)
            return yield* module.default(input)
          }),
        ),
      )
    : node.spec
  if (!Object.keys(node.commands).length) return spec as ProvidedCommand
  const children = Object.values(node.commands)
  return spec.pipe(
    Command.withSubcommands([
      ...children.map((child) => provide(child, handlers)),
      ...children.flatMap((child) => child.aliases.map((alias) => provide(alias, handlers))),
    ]),
  ) as ProvidedCommand
}

export * as Runtime from "./runtime"
