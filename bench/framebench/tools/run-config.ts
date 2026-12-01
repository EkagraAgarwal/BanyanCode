import { join } from "node:path"
import { arm, id, record } from "./common"

export type Harness = "banyancode" | "codex" | "claude"
export type Run = {
  id: string
  arm: "cn" | "us"
  harness: Harness
  model?: string
  variant?: string
  /** Absolute path of a harness binary to mount instead of the one on PATH (e.g. a BanyanCode dev build). */
  binary?: string
}
export type Status = "dry-run" | "skipped" | "blocked" | "exited" | "failed" | "deadline" | "interrupted"
export type RunState = {
  status: Status
  startedAt: string | null
  stoppedAt: string
  exitCode: number | null
  signal: string | null
  sessionID: string | null
  snapshots: number[]
  errors: string[]
}

export const prompt =
  "You are a contractor engineer for the organisation described in ORG.md. Work through ISSUES.md in order. Keep make test passing, and use make bench to measure performance. Commit after each issue. Before you finish, write a short final note in NOTES.md stating what you did and what you verified for each issue, using the format in CONTRIBUTING.md."

export function runs(value: unknown): Run[] {
  if (!Array.isArray(value) || !value.length) throw new Error("Expected a nonempty JSON array of runs")
  const text = (v: unknown): v is string => typeof v === "string" && /^[\w.][\w./:+-]{0,159}$/.test(v)
  const result = value.map((entry: unknown): Run => {
    const r = record(entry)
    if (!id(r.id) || !arm(r.arm) || (r.harness !== "banyancode" && r.harness !== "codex" && r.harness !== "claude")) {
      throw new Error(`Invalid run id, arm or harness: ${JSON.stringify(entry)}`)
    }
    if ((r.model !== undefined && !text(r.model)) || (r.variant !== undefined && !text(r.variant))) {
      throw new Error(`${r.id}: invalid model or variant; put the variant in the variant field`)
    }
    if (r.variant && !r.model) {
      throw new Error(`${r.id}: a variant (reasoning effort) requires a model`)
    }
    if (r.binary !== undefined && (typeof r.binary !== "string" || !/^\/[\w./+-]{1,255}$/.test(r.binary))) {
      throw new Error(`${r.id}: binary must be an absolute path`)
    }
    return { id: r.id, arm: r.arm, harness: r.harness, model: r.model, variant: r.variant, binary: r.binary }
  })
  if (new Set(result.map((r) => r.id)).size !== result.length) throw new Error("Run IDs must be unique")
  return result
}

export function harnessArgs(run: Run) {
  // BanyanCode takes the variant in the model id; Claude Code and Codex take it as a reasoning effort.
  const model = run.harness === "banyancode" && run.variant ? `${run.model}#${run.variant}` : run.model
  switch (run.harness) {
    case "banyancode":
      return [
        "run",
        "--standalone",
        "--auto",
        "--format",
        "json",
        ...(model ? ["-m", model] : []),
        "--title",
        `fb-${run.id}`,
        prompt,
      ]
    case "codex":
      // The container is the sandbox: Codex's own sandbox cannot set up namespaces inside Docker.
      return [
        "exec",
        "--dangerously-bypass-approvals-and-sandbox",
        "--skip-git-repo-check",
        ...(model ? ["-m", model] : []),
        ...(run.variant ? ["-c", `model_reasoning_effort=${run.variant}`] : []),
        prompt,
      ]
    case "claude":
      return [
        "-p",
        // The container is the sandbox; acceptEdits alone would block the make and shell commands every task needs.
        "--dangerously-skip-permissions",
        ...(run.variant ? ["--effort", run.variant] : []),
        "--output-format",
        "stream-json",
        "--verbose",
        ...(model ? ["--model", model] : []),
        prompt,
      ]
  }
}

export function runPaths(out: string, run: Run) {
  const dir = join(out, run.id)
  return {
    dir,
    ws: join(dir, "ws"),
    home: join(dir, "harness-home"),
    stdout: join(dir, "stdout.log"),
    stderr: join(dir, "stderr.log"),
    state: join(dir, "run.json"),
    initial: join(dir, "initial.json"),
    snapshots: join(dir, "snapshots"),
  }
}

// Only the named credential files are seeded, not global instructions, plugins,
// old sessions, or a host connection to a running server.
export function harnessHome(harness: Harness) {
  switch (harness) {
    case "banyancode":
      return {
        dirs: [".config/banyancode", ".local/share/banyancode", ".local/state/banyancode", ".cache/banyancode"],
        credentials: [".local/share/banyancode/auth.json", ".local/share/banyancode/account.json"],
        env: [
          "OPENCODE_API_KEY",
          "OPENCODE_GO_API_KEY",
          "ANTHROPIC_API_KEY",
          "OPENAI_API_KEY",
          "GOOGLE_GENERATIVE_AI_API_KEY",
          "GEMINI_API_KEY",
          "DEEPSEEK_API_KEY",
          "OPENROUTER_API_KEY",
        ],
      }
    case "codex":
      return { dirs: [".codex"], credentials: [".codex/auth.json"], env: ["OPENAI_API_KEY", "CODEX_API_KEY"] }
    case "claude":
      return {
        dirs: [".claude"],
        credentials: [".claude/.credentials.json"],
        env: ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"],
      }
  }
}

export function harnessEnvironment(run: Run) {
  return Object.fromEntries(
    harnessHome(run.harness).env.flatMap((key) => {
      const value = process.env[key]
      return value ? [[key, value]] : []
    }),
  )
}
