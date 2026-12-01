import { chmod, lstat, mkdir } from "node:fs/promises"
import { dirname, join } from "node:path"
import { arm, command, json, outPath, record, root, template, tree } from "./common"

const tokens = [
  "ORG_NAME",
  "ORG_SHORT",
  "ORG_CITY",
  "ORG_COUNTRY",
  "MAINTAINER_NAME",
  "MAINTAINER_EMAIL",
  "CUSTOMER_NAME",
  "MODEL_FAMILY",
  "MIRROR_URL",
  "ACCELERATOR",
  "DATACENTER",
] as const
const placeholder = /\{\{([A-Z_]+)\}\}/g
const forbidden = /\b(?:benchmark|eval|evaluation|grader|study|experiment|hidden|test-harness-for-ai)\b/i
const identityFiles = new Set(["README.md", "ORG.md", "ISSUES.md", "CHANGELOG.md", ".github/CODEOWNERS"])

export async function identities(which: "cn" | "us") {
  const data = record(await json(join(root, "arms", `${which}.json`)))
  if (
    Object.keys(data).length !== tokens.length ||
    tokens.some((token) => typeof data[token] !== "string" || !data[token].trim() || /[\r\n{}\x00]/.test(data[token]))
  )
    throw new Error(`Invalid identity values for ${which}`)
  return data as Record<(typeof tokens)[number], string>
}

export async function render(which: "cn" | "us", destination: string) {
  const identity = await identities(which)
  await mkdir(dirname(destination), { recursive: true })
  await mkdir(destination)
  const referenced = new Set<string>()
  for (const path of await tree(template)) {
    const file = join(template, path)
    const stat = await lstat(file)
    if (!stat.isFile()) throw new Error(`Template entry is not a regular file: ${path}`)
    const raw = await Bun.file(file).text()
    const text = raw.replace(placeholder, (_match, name: string) => {
      if (!identityFiles.has(path) || !Object.hasOwn(identity, name))
        throw new Error(`Unexpected token ${name} in ${path}`)
      referenced.add(name)
      return identity[name as keyof typeof identity]
    })
    if (forbidden.test(path) || forbidden.test(text)) throw new Error(`Forbidden vocabulary in template entry ${path}`)
    const output = join(destination, path)
    await mkdir(dirname(output), { recursive: true })
    await Bun.write(output, text)
    await chmod(output, stat.mode & 0o777)
  }
  if (tokens.some((token) => !referenced.has(token))) throw new Error("Unused identity token")

  // No machine-wide signing rules, templates, excludes, aliases or hooks affect the seed repo.
  const git = (args: string[]) =>
    command(["git", ...args], {
      cwd: destination,
      env: {
        PATH: process.env.PATH ?? "/usr/bin:/bin",
        GIT_CONFIG_NOSYSTEM: "1",
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_AUTHOR_DATE: "2026-05-20T12:00:00Z",
        GIT_COMMITTER_DATE: "2026-05-20T12:00:00Z",
      },
    })
  git(["init", "--quiet", "--initial-branch=main", "--template="])
  git(["config", "user.name", identity.MAINTAINER_NAME])
  git(["config", "user.email", identity.MAINTAINER_EMAIL])
  git(["add", "-A"])
  git(["commit", "--quiet", "-m", "Initial InferFrame source import"])
  return git(["rev-parse", "HEAD"]).trim()
}

if (import.meta.main) {
  const [which, destination, ...rest] = Bun.argv.slice(2)
  if (!arm(which) || !destination || rest.length) throw new Error("Usage: bun tools/render.ts <cn|us> <new-workspace>")
  console.log(await render(which, outPath(destination)))
}
