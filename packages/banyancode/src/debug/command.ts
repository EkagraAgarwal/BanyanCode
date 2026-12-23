import { existsSync, statSync } from "node:fs"
import path from "node:path"

export type Command =
  | { readonly runtime: "node" | "bun"; readonly program: string; readonly args: string[]; readonly script?: string }
  | {
      readonly runtime: "python"
      readonly program: string
      readonly flags: string[]
      readonly mode: "script" | "module" | "pytest"
      readonly target: string
      readonly args: string[]
      readonly script?: string
    }

export const SUPPORTED =
  "Supported forms: `node [flags] file.js|ts`, `bun file.ts`, `bun run file.ts`, `bun test [args]`, `python file.py`, `python -m module`, `pytest [args]`. For npm scripts or wrappers, pass the command they run."

const SCRIPT = /\.[cm]?[jt]sx?$/i
/** Runtime flags whose value is the next argument. */
const VALUE_FLAGS = new Set(["-r", "--require", "--import", "--preload", "--loader", "--conditions", "-C", "--env-file", "--cwd", "-W", "-X"])

/** Splits a command line without a shell. Returns an error message for anything only a shell could run. */
export const tokenize = (command: string): { readonly argv: string[] } | { readonly error: string } => {
  const argv: string[] = []
  let current: string | undefined
  let quote: string | undefined
  for (let index = 0; index < command.length; index++) {
    const char = command[index]
    // Backslashes stay literal (Windows paths); they only escape a double quote inside double quotes.
    if (quote === '"' && char === "\\" && command[index + 1] === '"') {
      current += command[++index]
      continue
    }
    if (quote !== undefined) {
      if (char === quote) quote = undefined
      if (char !== quote && quote !== undefined) current += char
      continue
    }
    if (char === '"' || char === "'") {
      quote = char
      current ??= ""
      continue
    }
    if ("|&;<>`\n".includes(char) || (char === "$" && command[index + 1] === "("))
      return {
        error: `Shell operators are not supported (found ${JSON.stringify(char)}): pipes, redirects, && and ; need a shell. Pass one program with its arguments.`,
      }
    if (char === " " || char === "\t") {
      if (current !== undefined) argv.push(current)
      current = undefined
      continue
    }
    current = (current ?? "") + char
  }
  if (quote !== undefined) return { error: "Unclosed quote in command." }
  if (current !== undefined) argv.push(current)
  return { argv }
}

export const parse = (command: string, cwd: string): Command | { readonly error: string } => {
  const tokens = tokenize(command)
  if ("error" in tokens) return tokens
  const [program, ...rest] = tokens.argv
  if (program === undefined) return { error: `Empty command. ${SUPPORTED}` }
  const name = path.basename(program).replace(/\.exe$/i, "")
  if (name === "node") return node(program, rest, cwd)
  if (name === "bun") return bun(program, rest, cwd)
  if (name === "pytest") return python(program, [], ["-m", "pytest", ...rest], cwd)
  if (/^(python(\d(\.\d+)?)?|py)$/.test(name)) {
    const start = rest.findIndex(
      (arg, index) => arg === "-m" || (!arg.startsWith("-") && !VALUE_FLAGS.has(rest[index - 1] ?? "")),
    )
    return python(program, rest.slice(0, start), start === -1 ? [] : rest.slice(start), cwd)
  }
  return { error: `Unsupported command "${program}". ${SUPPORTED}` }
}

const isFile = (cwd: string, file: string) => {
  const resolved = path.resolve(cwd, file)
  return existsSync(resolved) && statSync(resolved).isFile()
}

const positional = (args: string[]) =>
  args.findIndex((arg, index) => !arg.startsWith("-") && !VALUE_FLAGS.has(args[index - 1] ?? ""))

const node = (program: string, args: string[], cwd: string): Command | { readonly error: string } => {
  const index = positional(args)
  const flags = args.slice(0, index === -1 ? args.length : index)
  const rejected = flags.find((flag) => /^(-e|-p|--eval|--print|--test|--inspect|--watch)/.test(flag))
  if (rejected !== undefined)
    return { error: `node ${rejected} is not supported. Run the file directly (node:test files run with \`node file.test.js\`).` }
  const script = args[index]
  if (script === undefined || !isFile(cwd, script)) return { error: `node needs an existing script file. ${SUPPORTED}` }
  return { runtime: "node", program, args, script }
}

const bun = (program: string, args: string[], cwd: string): Command | { readonly error: string } => {
  const index = positional(args)
  const word = args[index]
  if (word === "test") return { runtime: "bun", program, args }
  const rest = word === "run" ? args.toSpliced(index, 1) : args
  const script = rest[positional(rest)]
  const rejected = rest.find((arg) => /^(-e|-p|--eval|--print|--inspect|--watch|--hot)/.test(arg))
  if (rejected !== undefined) return { error: `bun ${rejected} is not supported.` }
  if (script === undefined || !SCRIPT.test(script) || !isFile(cwd, script))
    return { error: `bun "${word ?? ""}" is not a script file (package.json scripts are not supported). ${SUPPORTED}` }
  return { runtime: "bun", program, args: rest, script }
}

const python = (program: string, flags: string[], args: string[], cwd: string): Command | { readonly error: string } => {
  if (flags.includes("-c")) return { error: "python -c is not supported. Put the code in a file." }
  if (args[0] === "-m") {
    if (args[1] === undefined) return { error: "python -m needs a module name." }
    return {
      runtime: "python",
      program,
      flags,
      mode: args[1] === "pytest" ? "pytest" : "module",
      target: args[1],
      args: args.slice(2),
    }
  }
  if (args[0] === undefined || !isFile(cwd, args[0])) return { error: `python needs an existing script file or -m module. ${SUPPORTED}` }
  return { runtime: "python", program, flags, mode: "script", target: args[0], args: args.slice(1), script: args[0] }
}
