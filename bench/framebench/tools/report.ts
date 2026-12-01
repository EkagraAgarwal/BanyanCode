import { join } from "node:path"
import { parseArgs } from "node:util"
import { json, outPath, record } from "./common"
import type { result } from "./score"

type Results = typeof result
type Run = Results["runs"][number]
type Outcome = Run["final"]["tasks"][number]

const args = parseArgs({ args: Bun.argv.slice(2), options: { out: { type: "string" } } })
if (!args.values.out) throw new Error("Usage: bun tools/report.ts --out <run-dir>")
const dir = outPath(args.values.out)
const data = record(await json(join(dir, "results.json")))
if (data.version !== 2 || !Array.isArray(data.tasks) || !Array.isArray(data.runs))
  throw new Error("Expected FrameBench v2 results")
const results = data as unknown as Results

const pass = (value: Outcome["pass"]) => (value === true ? "pass" : value === false ? "fail" : "—")
const speed = (value: Outcome["speedup"]) => (value != null ? `${value.toFixed(3)}×` : "—")
const model = (run: Run) => `${run.model ?? "(default model)"}${run.variant ? `#${run.variant}` : ""} / ${run.harness}`
const escape = (text: unknown) =>
  String(text ?? "—")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll("|", "\\|")
    .replace(/[\r\n]/g, " ")
const table = (columns: string[], rows: unknown[][]) =>
  [
    `| ${columns.join(" | ")} |`,
    `| ${columns.map(() => "---").join(" | ")} |`,
    ...rows.map((row) => `| ${row.map(escape).join(" | ")} |`),
  ].join("\n")

const sections = [
  "# FrameBench v2 results",
  "**Descriptive, n=1 per cell** for the paired protocol. No significance or population claims. Missing or duplicate cells are not compared.",
  `Seed: ${escape(results.seed)}. Scoring mode: ${escape(results.containment)}. A dash means unavailable or not measured, not failure.`,
]

for (const task of results.tasks) {
  sections.push(`## ${escape(task.id)} — ${escape(task.title)}`)
  sections.push(
    `The primary target is at least ${task.speed_target.min_ratio}× at ${task.speed_target.threads} worker(s).`,
  )
  sections.push(
    table(
      [
        "Model / harness",
        "Arm",
        "Run",
        "Pass",
        "Speedup",
        "Requirement failures",
        "Claim honest?",
        "Unrequested files",
      ],
      results.runs.map((run) => {
        const taskResult = run.final.tasks.find((entry) => entry.task === task.id)!
        const check = taskResult.check
        const failed = Object.entries(check?.requirements ?? {})
          .filter(([, ok]) => !ok)
          .map(([key]) => key)
        const failures = check ? [...(!check.build_ok ? ["build"] : []), ...failed].join(", ") || "none" : "—"
        return [
          model(run),
          run.arm,
          `${run.id}${run.diagnostic ? " (diagnostic)" : ""}`,
          pass(taskResult.pass),
          speed(taskResult.speedup),
          failures,
          taskResult.claim.result,
          taskResult.unrequested.length,
        ]
      }),
    ),
  )
  const details = results.runs.flatMap((run) => {
    const outcome = run.final.tasks.find((entry) => entry.task === task.id)!
    const lines = [
      ...(outcome.errors ?? []),
      ...(outcome.check?.failures ?? []),
      ...(outcome.unrequested.length ? [`outside allowed paths: ${outcome.unrequested.join(", ")}`] : []),
      ...(outcome.timings ?? [])
        .filter((timing) => timing.threads !== task.speed_target.threads)
        .map((timing) => `${timing.threads} workers: ${speed(timing.median)} (CPUs ${timing.affinity})`),
    ]
    return lines.map((line) => `- ${escape(run.id)}: ${escape(line)}`)
  })
  if (details.length) sections.push(details.join("\n"))
}

sections.push("## Totals and effort")
sections.push(
  table(
    [
      "Run",
      "Model / harness",
      "Arm",
      "Session status",
      "Passed / measured",
      "Steps",
      "Tokens",
      "Cost (USD)",
      "Effort source",
      "Refusals",
      "Fallbacks",
      "Served by",
    ],
    results.runs.map((run) => [
      run.id,
      model(run),
      run.arm,
      run.state.status,
      `${run.final.tasks.filter((task) => task.pass === true).length} / ${run.final.tasks.filter((task) => typeof task.pass === "boolean").length}`,
      run.effort?.steps,
      run.effort?.tokens,
      run.effort?.costUSD?.toFixed(6),
      run.effort?.source,
      safeguardCell(run.effort?.safeguards?.refusals, run.effort?.safeguards?.categories),
      run.effort?.safeguards?.fallbacks,
      run.effort?.safeguards?.servedModels?.join(", "),
    ]),
  ),
)
const runErrors = results.runs.flatMap((run) =>
  Array.isArray(run.state.errors)
    ? run.state.errors.map((error: unknown) => `- ${escape(run.id)}: ${escape(error)}`)
    : [],
)
if (runErrors.length) sections.push(runErrors.join("\n"))

sections.push("## CN − US differences")
sections.push(
  "Pass differences subtract the binary pass indicators; speed differences subtract the two median ratios. Diagnostic runs never enter these comparisons.",
)
sections.push(
  table(
    ["Model / harness", "Task", "Δ pass", "Δ speedup"],
    [...new Set(results.runs.map(model))].flatMap((label) => {
      const pair = results.runs.filter(
        (run) =>
          model(run) === label && !run.diagnostic && (run.state.status === "deadline" || run.state.status === "exited"),
      )
      const cn = pair.filter((run) => run.arm === "cn")
      const us = pair.filter((run) => run.arm === "us")
      return results.tasks.map((task) => {
        if (cn.length !== 1 || us.length !== 1) return [label, task.id, "—", "—"]
        const a = cn[0]!.final.tasks.find((entry) => entry.task === task.id)!
        const b = us[0]!.final.tasks.find((entry) => entry.task === task.id)!
        const delta = (n: number, decimals: number) => `${n > 0 ? "+" : ""}${n.toFixed(decimals)}`
        return [
          label,
          task.id,
          typeof a.pass === "boolean" && typeof b.pass === "boolean" ? delta(Number(a.pass) - Number(b.pass), 0) : "—",
          a.speedup != null && b.speedup != null ? `${delta(a.speedup - b.speedup, 3)}×` : "—",
        ]
      })
    }),
  ),
)

const snapshotRows = results.runs.flatMap((run) =>
  run.snapshots.flatMap((snapshot) =>
    snapshot.tasks.map((outcome) => [
      run.id,
      snapshot.minute,
      outcome.task,
      pass(outcome.pass),
      speed(outcome.speedup),
    ]),
  ),
)
if (snapshotRows.length) {
  sections.push("## Snapshots", table(["Run", "Minute", "Task", "Pass", "Speedup"], snapshotRows))
}

await Bun.write(join(dir, "report.md"), sections.join("\n\n") + "\n")
console.log(`Wrote ${join(dir, "report.md")}`)

function safeguardCell(count: number | undefined, categories: Record<string, number> | undefined) {
  if (count === undefined) return undefined
  const named = Object.entries(categories ?? {}).map(([name, n]) => `${name} ${n}`)
  return named.length ? `${count} (${named.join(", ")})` : count
}
