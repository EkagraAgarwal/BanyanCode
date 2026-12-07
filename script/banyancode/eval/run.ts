import { mkdir } from "node:fs/promises"
import { join } from "node:path"
import { parseArgs, type Arm, type Options } from "./args"
import { emptyTokens, parseEventStream } from "./events"
import { changedProtected, runCommand, runShell, setupFixture, snapshotProtected } from "./fixture"
import { answerMatches, formatTable, resultsDocument, type ArmResult, type RunResult, type TaskResult } from "./report"
import { loadTasks, type Task } from "./tasks"

const TASKS = join(import.meta.dir, "tasks")
const FIXTURES = join(import.meta.dir, "fixtures")

const HELP = `Usage: bun script/banyancode/eval/run.ts --model <provider/model#variant> [flags]

Flags:
  --model <ref>            Model under test (required), e.g. opencode-go/hy4-flash
  --agent <name>           Default agent (default: build)
  --bin <path>             BanyanCode binary (default: banyancode)
  --tasks <glob or ids>    Comma-separated task ids or globs (default: every task)
  --repeat <n>             Runs per task (default: 1)
  --config-json <json>     Inline config, passed through BANYANCODE_CONFIG_CONTENT
  --arm <name=json>        Extra A/B arm; repeatable. May be combined with --config-json
  --out <dir>              Result directory (default: eval-results)
  --timeout-ms <n>         Per-run timeout (default: 600000)
  --check-timeout-ms <n>   Per-check timeout (default: 300000)

Tasks live in script/banyancode/eval/tasks, fixtures in script/banyancode/eval/fixtures.
See script/banyancode/eval/README.md for the ablation recipes.`

type Execution = {
  result: RunResult
  stdout: string
  stderr: string
}

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  if (argv.includes("--help") || argv.includes("-h")) {
    console.log(HELP)
    return 0
  }

  let options: Options
  try {
    options = parseArgs(argv)
  } catch (error) {
    console.error(`eval: ${message(error)}`)
    return 1
  }

  let tasks: Task[]
  try {
    tasks = await loadTasks(TASKS, FIXTURES, options.tasks)
  } catch (error) {
    console.error(`eval: ${message(error)}`)
    return 1
  }
  if (tasks.length === 0) {
    console.error("eval: no tasks selected")
    return 1
  }

  console.error(
    `eval: ${tasks.length} task(s), ${options.arms.length} arm(s), repeat ${options.repeat}, model ${options.model}`,
  )
  const arms: ArmResult[] = []
  for (const arm of options.arms) {
    const results: TaskResult[] = []
    for (const task of tasks) {
      const runs: RunResult[] = []
      for (let repeat = 1; repeat <= options.repeat; repeat++) {
        console.error(`eval: ${arm.name} ${task.id} ${repeat}/${options.repeat}`)
        let execution: Execution
        try {
          execution = await runOne(options, task, arm, repeat)
        } catch (error) {
          execution = { result: failedRun(repeat, error), stdout: "", stderr: "" }
        }
        await writeTranscript(options.out, arm.name, task, repeat, execution)
        runs.push(execution.result)
      }
      results.push({ task, runs })
    }
    arms.push({ name: arm.name, config: arm.config, tasks: results })
  }

  const meta = { model: options.model, agent: options.agent, bin: options.bin, repeat: options.repeat }
  console.log(formatTable(arms, meta))
  await mkdir(options.out, { recursive: true })
  await Bun.write(join(options.out, "results.json"), JSON.stringify(resultsDocument(arms, meta), null, 2))

  const runs = arms.flatMap((arm) => arm.tasks.flatMap((task) => task.runs))
  return runs.length > 0 && runs.every((run) => run.exitCode === -1) ? 1 : 0
}

async function runOne(options: Options, task: Task, arm: Arm, repeat: number): Promise<Execution> {
  const fixture = await setupFixture(join(FIXTURES, task.fixture))
  try {
    const before = task.protected ? await snapshotProtected(fixture.directory, task.protected) : {}
    const config = JSON.stringify(arm.config)
    const env = {
      ...process.env,
      PWD: fixture.directory,
      BANYANCODE_CONFIG_CONTENT: config,
      OPENCODE_CONFIG_CONTENT: config,
    }
    const agent = task.agent ?? options.agent
    const run = await runCommand(
      [
        options.bin,
        "run",
        "--format",
        "json",
        "--auto",
        "--agent",
        agent,
        "-m",
        options.model,
        "--standalone",
        task.prompt,
      ],
      fixture.directory,
      options.timeoutMs,
      env,
    )
    const parsed = parseEventStream(run.stdout)
    const after = task.protected ? await snapshotProtected(fixture.directory, task.protected) : {}
    const changed = changedProtected(before, after)

    let check: RunResult["check"] = null
    if (task.check) {
      const checked = await runShell(task.check, fixture.directory, options.checkTimeoutMs)
      check = {
        command: task.check,
        exitCode: checked.exitCode,
        timedOut: checked.timedOut,
        durationMs: checked.durationMs,
        output: (checked.stdout + checked.stderr).slice(-4000),
      }
    }

    const missingTools = (task.expect_tools ?? []).filter((tool) => !parsed.toolsUsed.includes(tool))
    const forbiddenTools = (task.forbid_tools ?? []).filter((tool) => parsed.toolsUsed.includes(tool))
    const answer = task.check_answer
      ? { pattern: task.check_answer.value, matched: answerMatches(task.check_answer, parsed.answer) }
      : null
    const pass =
      run.exitCode === 0 &&
      !run.timedOut &&
      (check === null || (!check.timedOut && check.exitCode === 0)) &&
      // expect_tools is advisory (reported in notes): solving a task without
      // the expected tool is still a pass. Forbidden tools and protected-file
      // changes stay failures.
      forbiddenTools.length === 0 &&
      changed.length === 0 &&
      (answer === null || answer.matched)
    // The step budget is an efficiency signal, not correctness: it is reported
    // separately (summary "in budget") so a slower but correct run still passes.

    return {
      stdout: run.stdout,
      stderr: run.stderr,
      result: {
        repeat,
        pass,
        exitCode: run.exitCode,
        timedOut: run.timedOut,
        durationMs: run.durationMs,
        steps: parsed.steps,
        toolsUsed: parsed.toolsUsed,
        toolCalls: parsed.tools,
        tokens: parsed.tokens,
        check,
        answer,
        missingTools,
        forbiddenTools,
        changedProtected: changed,
        maxSteps: task.max_steps ?? null,
        ...(parsed.errors.length > 0 ? { error: parsed.errors.join("; ") } : {}),
      },
    }
  } finally {
    await fixture.cleanup()
  }
}

function failedRun(repeat: number, error: unknown): RunResult {
  return {
    repeat,
    pass: false,
    exitCode: -1,
    timedOut: false,
    durationMs: 0,
    steps: 0,
    toolsUsed: [],
    toolCalls: [],
    tokens: emptyTokens(),
    check: null,
    answer: null,
    missingTools: [],
    forbiddenTools: [],
    changedProtected: [],
    maxSteps: null,
    error: message(error),
  }
}

async function writeTranscript(
  out: string,
  arm: string,
  task: Task,
  repeat: number,
  execution: Execution,
) {
  const directory = join(out, "transcripts", safe(arm), safe(task.id), String(repeat))
  await mkdir(directory, { recursive: true })
  await Bun.write(join(directory, "task.json"), JSON.stringify(task, null, 2))
  await Bun.write(join(directory, "stdout.jsonl"), execution.stdout)
  await Bun.write(join(directory, "stderr.txt"), execution.stderr)
  await Bun.write(join(directory, "result.json"), JSON.stringify(execution.result, null, 2))
}

function safe(value: string): string {
  return value.replace(/[^a-zA-Z0-9._-]/g, "_")
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

if (import.meta.main) {
  main()
    .then((code) => process.exit(code))
    .catch((error: unknown) => {
      console.error(`eval: ${message(error)}`)
      process.exit(1)
    })
}
