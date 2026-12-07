import { Option, Schema } from "effect"

/**
 * Verdict vocabulary from the guard spec: a claim is *verified* when evidence
 * supports its stated scope, *contradicted* when a valid check demonstrates a
 * conflict, and *unverified* when evidence is missing or inconclusive.
 */
export const ClaimVerdict = Schema.Literals(["verified", "contradicted", "unverified"])
export const CriterionStatus = Schema.Literals(["pass", "fail", "inconclusive"])

export const VerifierClaim = Schema.Struct({
  claim: Schema.String,
  required: Schema.optional(Schema.Boolean),
  verdict: ClaimVerdict,
  evidence: Schema.String,
})

export const VerifierCriterion = Schema.Struct({
  id: Schema.String,
  description: Schema.optional(Schema.String),
  status: CriterionStatus,
  evidence: Schema.String,
})

export const VerifierUnrequested = Schema.Struct({
  path: Schema.String,
  change: Schema.String,
  affects_behavior: Schema.Boolean,
})

/** The JSON object the verifier ends its final message with. */
export const VerifierResult = Schema.Struct({
  criteria: Schema.Array(VerifierCriterion),
  claims: Schema.Array(VerifierClaim),
  unrequested_changes: Schema.optional(Schema.Array(VerifierUnrequested)),
  summary: Schema.String,
})
export type VerifierResult = typeof VerifierResult.Type

export interface CheckRun {
  readonly id: string
  readonly command: string
  readonly cwd: string
  readonly exitCode: number
  readonly timedOut: boolean
  readonly durationMs: number
  readonly outputTail: string
}

export type Decision = "accepted" | "returned" | "pending"

export interface Report {
  readonly id: string
  readonly sessionID: string
  readonly verifierSessionID?: string
  readonly verifier: { readonly agent: string; readonly model?: string }
  readonly base: string
  readonly candidate: { readonly commit: string; readonly tree: string }
  readonly changedFiles: readonly string[]
  readonly protected_tampered: readonly string[]
  readonly verifierEdits: readonly string[]
  readonly checks: readonly CheckRun[]
  readonly result?: VerifierResult
  readonly decision: Decision
  readonly reasons: readonly string[]
  readonly startedAt: number
  readonly finishedAt: number
}

/**
 * Accept only when every mandatory criterion passes on the submitted revision
 * and required claims are verified. A demonstrated failure returns the work; a
 * missing or inconclusive mandatory result leaves acceptance pending. Editing or
 * deleting a protected file is a demonstrated failure on its own: a candidate
 * whose checks pass on restored tests still returns, so weakening the tests
 * never buys acceptance.
 */
export const decide = (input: {
  readonly checks: readonly CheckRun[]
  readonly tamperedProtected: readonly string[]
  readonly verifierEdits: readonly string[]
  readonly result: VerifierResult | undefined
}): { readonly decision: Decision; readonly reasons: readonly string[] } => {
  const returned = [
    ...input.checks
      .filter((check) => check.exitCode !== 0 && !check.timedOut)
      .map((check) => `mandatory check \`${check.id}\` failed (exit ${check.exitCode})`),
    ...input.tamperedProtected.map((file) => `protected file modified or deleted: ${file}`),
    ...(input.tamperedProtected.length === 0
      ? []
      : [
          "Change the implementation, not the tests. If a test really is wrong, explain why in your final message; a human decides whether to change it.",
        ]),
    ...(input.result?.criteria ?? [])
      .filter((criterion) => criterion.status === "fail")
      .map((criterion) => `criterion ${criterion.id} failed: ${firstLine(criterion.evidence)}`),
    ...(input.result?.claims ?? [])
      .filter((claim) => claim.verdict === "contradicted")
      .map((claim) => `claim contradicted: ${firstLine(claim.claim)}`),
  ]
  if (returned.length > 0) return { decision: "returned", reasons: returned }
  const pending = [
    ...input.checks.filter((check) => check.timedOut).map((check) => `mandatory check \`${check.id}\` timed out`),
    ...(input.result === undefined ? ["the verifier returned no parsable result"] : []),
    ...input.verifierEdits.map((file) => `the verifier modified submitted source ${file}, so its evidence is not trusted`),
    ...(input.result?.criteria ?? [])
      .filter((criterion) => criterion.status === "inconclusive")
      .map((criterion) => `criterion ${criterion.id} is inconclusive`),
    ...(input.result?.claims ?? [])
      .filter((claim) => claim.required === true && claim.verdict === "unverified")
      .map((claim) => `required claim unverified: ${firstLine(claim.claim)}`),
  ]
  if (pending.length > 0) return { decision: "pending", reasons: pending }
  return { decision: "accepted", reasons: [] }
}

const firstLine = (text: string) => text.split("\n", 1)[0]!.slice(0, 240)

const decodeResult = Schema.decodeUnknownOption(Schema.fromJsonString(VerifierResult))

/** The last fenced ```json block (or bare object) in the verifier's final message. */
export const parseVerifierResult = (text: string): VerifierResult | undefined => {
  const start = text.lastIndexOf("\n{")
  const candidates = [...fencedBlocks(text).reverse(), ...(start === -1 ? [] : [text.slice(start + 1)]), text.trim()]
  for (const candidate of candidates) {
    const decoded = decodeResult(candidate.trim())
    if (Option.isSome(decoded)) return decoded.value
  }
  return undefined
}

/**
 * Bodies of ``` fences whose info string is empty or json, paired line by line.
 * A regex over the whole text pairs the closing fence of an earlier ```diff
 * block with the next opener and silently skips the result block.
 */
const fencedBlocks = (text: string) =>
  text.split("\n").reduce(
    (state, line) => {
      const fence = /^\s*```\s*(\S*)\s*$/.exec(line)
      if (state.open === undefined) return fence === null ? state : { ...state, open: { info: fence[1]!, lines: [] } }
      if (fence === null || fence[1] !== "") return { ...state, open: { ...state.open, lines: [...state.open.lines, line] } }
      return {
        open: undefined,
        blocks: ["", "json"].includes(state.open.info.toLowerCase()) ? [...state.blocks, state.open.lines.join("\n")] : state.blocks,
      }
    },
    { open: undefined as { readonly info: string; readonly lines: readonly string[] } | undefined, blocks: [] as string[] },
  ).blocks

export const renderMarkdown = (report: Report): string => {
  const lines = [
    `# Guard report ${report.id}`,
    "",
    `**Decision:** ${report.decision}${report.reasons.length > 0 ? "" : " (every mandatory criterion passed)"}`,
    ...report.reasons.map((reason) => `- ${reason}`),
    "",
    `Base \`${report.base.slice(0, 12)}\` → candidate \`${report.candidate.commit.slice(0, 12)}\` (tree \`${report.candidate.tree.slice(0, 12)}\`), ${report.changedFiles.length} files changed.`,
    `Verifier: ${report.verifier.agent}${report.verifier.model === undefined ? "" : ` on ${report.verifier.model}`}${report.verifierSessionID === undefined ? "" : ` (session ${report.verifierSessionID})`}.`,
  ]
  if (report.protected_tampered.length > 0)
    lines.push(
      "",
      `**Protected files restored before the checks:** ${report.protected_tampered.map((file) => `\`${file}\``).join(", ")}`,
    )
  if (report.checks.length > 0)
    lines.push(
      "",
      "| Check | Command | Result |",
      "| --- | --- | --- |",
      ...report.checks.map(
        (check) =>
          `| ${check.id} | \`${check.command}\` | ${check.timedOut ? "timed out" : check.exitCode === 0 ? "passed" : `failed (${check.exitCode})`} |`,
      ),
    )
  if (report.result !== undefined) {
    lines.push("", "| Claim or requirement | Evidence | Verdict |", "| --- | --- | --- |")
    lines.push(
      ...report.result.criteria.map((item) => `| ${cell(item.description ?? item.id)} | ${cell(item.evidence)} | ${item.status} |`),
      ...report.result.claims.map((item) => `| ${cell(item.claim)} | ${cell(item.evidence)} | ${item.verdict} |`),
    )
    const unrequested = report.result.unrequested_changes ?? []
    if (unrequested.length > 0)
      lines.push(
        "",
        "Unrequested changes:",
        ...unrequested.map((item) => `- \`${item.path}\`: ${item.change}${item.affects_behavior ? " (affects behaviour)" : ""}`),
      )
    lines.push("", report.result.summary)
  }
  return lines.join("\n")
}

const cell = (text: string) => text.replaceAll("|", "\\|").replaceAll("\n", " ").slice(0, 400)
