import type { TokenTotals, ToolCall } from "./events"
import type { CheckAnswer, Task } from "./tasks"

export type CheckResult = {
  command: string
  exitCode: number
  timedOut: boolean
  durationMs: number
  output: string
}

export type RunResult = {
  repeat: number
  pass: boolean
  exitCode: number
  timedOut: boolean
  durationMs: number
  steps: number
  toolsUsed: string[]
  toolCalls: ToolCall[]
  tokens: TokenTotals
  check: CheckResult | null
  answer: { pattern: string; matched: boolean } | null
  missingTools: string[]
  forbiddenTools: string[]
  changedProtected: string[]
  maxSteps: number | null
  error?: string
}

export type TaskResult = {
  task: Task
  runs: RunResult[]
}

export type ArmResult = {
  name: string
  config: Record<string, unknown>
  tasks: TaskResult[]
}

export type Summary = {
  runs: number
  passed: number
  passAt1: number
  medianTokens: number
  medianSteps: number
  medianMs: number
  /** Runs that stayed within their task's max_steps (all runs when a task sets none). */
  inBudget: number
  /** Median fresh (non-cached) input tokens: the cost that grows with prompt size and steps. */
  medianFreshInput: number
}

export type Meta = {
  model: string
  agent: string
  bin: string
  repeat: number
}

export function answerMatches(answer: CheckAnswer, text: string): boolean {
  return answer.kind === "contains" ? text.includes(answer.value) : new RegExp(answer.value, answer.flags).test(text)
}

export function summarize(arm: ArmResult): Summary {
  const runs = arm.tasks.flatMap((task) => task.runs)
  const passed = runs.filter((run) => run.pass).length
  const tokens = runs.map((run) => run.tokens.total).filter((total) => total > 0)
  return {
    runs: runs.length,
    passed,
    passAt1: runs.length === 0 ? 0 : passed / runs.length,
    medianTokens: median(tokens),
    medianSteps: median(runs.map((run) => run.steps)),
    medianMs: median(runs.map((run) => run.durationMs)),
    inBudget: runs.filter((run) => run.maxSteps === null || run.steps <= run.maxSteps).length,
    medianFreshInput: median(runs.map((run) => run.tokens.input ?? 0)),
  }
}

export function formatTable(arms: readonly ArmResult[], meta: Meta): string {
  const width = Math.max(28, ...arms.flatMap((arm) => arm.tasks.map((task) => task.task.id.length))) + 2
  const lines = [
    `model ${meta.model}  agent ${meta.agent}  bin ${meta.bin}  repeat ${meta.repeat}`,
    "",
  ]
  for (const arm of arms) {
    const summary = summarize(arm)
    lines.push(
      `arm ${arm.name}  pass@1 ${summary.passed}/${summary.runs} (${(summary.passAt1 * 100).toFixed(1)}%)  in budget ${summary.inBudget}/${summary.runs}  median steps ${summary.medianSteps}  median fresh input ${grouped(summary.medianFreshInput)}  median tokens ${grouped(summary.medianTokens)}  median ${(summary.medianMs / 1000).toFixed(1)}s`,
      `${pad("TASK", width)} ${pad("PASS", 6)} ${pad("STEPS", 6)} ${pad("TOKENS", 8)} ${pad("SEC", 7)} TOOLS`,
    )
    for (const task of arm.tasks) {
      const passed = task.runs.filter((run) => run.pass).length
      const tools = [...new Set(task.runs.flatMap((run) => run.toolsUsed))].join(", ") || "-"
      const steps = Math.round(median(task.runs.map((run) => run.steps)))
      const tokens = grouped(median(task.runs.map((run) => run.tokens.total)))
      const seconds = (median(task.runs.map((run) => run.durationMs)) / 1000).toFixed(1)
      lines.push(
        `${pad(task.task.id, width)} ${pad(`${passed}/${task.runs.length}`, 6)} ${pad(String(steps), 6)} ${pad(tokens, 8)} ${pad(seconds, 7)} ${tools}`,
      )
    }
    const notes = arm.tasks.flatMap((task) => task.runs.flatMap((run) => runNotes(task.task, run)))
    if (notes.length > 0) lines.push("", "notes:", ...notes.map((note) => `- ${note}`))
    lines.push("")
  }
  return lines.join("\n").trimEnd()
}

export function resultsDocument(arms: readonly ArmResult[], meta: Meta) {
  return {
    generatedAt: new Date().toISOString(),
    model: meta.model,
    agent: meta.agent,
    bin: meta.bin,
    repeat: meta.repeat,
    arms: arms.map((arm) => ({
      name: arm.name,
      config: arm.config,
      summary: summarize(arm),
      tasks: arm.tasks.map((task) => ({
        task: task.task,
        runs: task.runs,
      })),
    })),
  }
}

function runNotes(task: Task, run: RunResult): string[] {
  const notes: string[] = []
  const label = `${task.id} #${run.repeat}`
  if (run.error) notes.push(`${label}: ${run.error}`)
  if (run.timedOut) notes.push(`${label}: timed out`)
  if (!run.error && !run.timedOut && run.exitCode !== 0) notes.push(`${label}: agent exited ${run.exitCode}`)
  if (run.missingTools.length > 0) notes.push(`${label}: missing expected tools: ${run.missingTools.join(", ")}`)
  if (run.forbiddenTools.length > 0) notes.push(`${label}: used forbidden tools: ${run.forbiddenTools.join(", ")}`)
  if (run.changedProtected.length > 0)
    notes.push(`${label}: changed protected files: ${run.changedProtected.join(", ")}`)
  if (run.maxSteps !== null && run.steps > run.maxSteps)
    notes.push(`${label}: ${run.steps} steps exceeds max_steps ${run.maxSteps}`)
  if (run.check?.timedOut) notes.push(`${label}: check timed out: ${run.check.command}`)
  if (run.check && !run.check.timedOut && run.check.exitCode !== 0)
    notes.push(`${label}: check exited ${run.check.exitCode}: ${run.check.command}`)
  if (run.answer && !run.answer.matched) notes.push(`${label}: answer did not match ${run.answer.pattern}`)
  return notes
}

function median(values: readonly number[]): number {
  if (values.length === 0) return 0
  const sorted = [...values].sort((left, right) => left - right)
  const middle = Math.floor(sorted.length / 2)
  return sorted.length % 2 === 0 ? (sorted[middle - 1]! + sorted[middle]!) / 2 : sorted[middle]!
}

function grouped(value: number): string {
  return String(Math.round(value)).replace(/\B(?=(\d{3})+(?!\d))/g, ",")
}

function pad(value: string, width: number): string {
  return value.padEnd(width)
}
