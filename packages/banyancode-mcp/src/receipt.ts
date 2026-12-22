// What the calling agent sees. The engine keeps full counters; the wire carries
// just enough to know a task finished, what it did and whether to look closer.
// The report, patches and transcript are opt-in through banyan_task_result.

import { taskDoneWithFailures, taskTitle, type CheckupReport, type TaskRecord, type TaskResult } from "./engine"

export const SUMMARY_CHARS = 500
export const RECEIPT_FILES = 15

/** Appended to every delegated prompt so the start of the final message works as the receipt. */
export const REPORT_REQUEST =
  "When you finish, start your final message with a summary of at most three sentences: what changed, " +
  "whether the checks you ran passed, and anything unfinished or uncertain. Details can follow after a blank line."

/** The opening of a message, cut at a paragraph, line or sentence end when it is too long. */
export const opening = (message: string, max = SUMMARY_CHARS): string => {
  const text = message.trim()
  if (text.length <= max) return text
  const head = text.slice(0, max)
  const cut = ["\n\n", "\n", ". "]
    .map((mark) => head.lastIndexOf(mark) + (mark === ". " ? 1 : 0))
    .find((index) => index >= max / 4)
  return `${head.slice(0, cut ?? max - 1).trimEnd()} …`
}

/** Whether a worker's own report says that checks still fail. A hint to read the report, not a verdict. */
export const admitsFailure = (message: string): boolean =>
  message
    .replace(/[*`_]/g, "")
    .split(/\r?\n/)
    .filter((line) => !/\b(?:before|previously)\b/i.test(line))
    .some((line) =>
      [
        /\b(\d+)\s+(?:(?!no\b|without\b|zero\b)[a-z][a-z-]*\s+){0,2}(?:fail(?:ed|ing|ures?)?|errors?)\b/gi,
        /\bexit(?:ed)?\s*(?:(?:with|code|status)\s*){0,2}[:=]?\s*(\d+)\b/gi,
      ].some((pattern) => [...line.matchAll(pattern)].some((match) => Number(match[1]) > 0)),
    )

const reportedFailures = (record: TaskRecord) =>
  record.status === "done" && record.digest.lastText !== undefined && admitsFailure(record.digest.lastText)

export const receipt = (record: TaskRecord, result: TaskResult) => {
  const files = result.summary.files ?? []
  return {
    task_id: result.task_id,
    title: taskTitle(record.prompt),
    status: result.status,
    ...(result.summary.done_with_failures === true ? { done_with_failures: true } : {}),
    ...(reportedFailures(record) ? { reported_failures: true } : {}),
    ...(result.summary.error !== undefined ? { error: result.summary.error } : {}),
    ...(result.summary.error_code !== undefined ? { error_code: result.summary.error_code } : {}),
    // The full report replaces its own opening.
    ...(record.digest.lastText !== undefined && result.report === undefined
      ? { summary: opening(record.digest.lastText) }
      : {}),
    files_changed: result.summary.files_changed,
    additions: result.summary.additions,
    deletions: result.summary.deletions,
    // detail=diff already names every file.
    ...(files.length > 0 && result.diff === undefined
      ? { files: files.slice(0, RECEIPT_FILES).map((file) => `${file.file} +${file.additions} -${file.deletions}`) }
      : {}),
    ...(files.length > RECEIPT_FILES && result.diff === undefined ? { files_omitted: files.length - RECEIPT_FILES } : {}),
    ...(result.summary.worktree !== undefined ? { worktree: result.summary.worktree } : {}),
    ...(result.summary.cost > 0 ? { cost: result.summary.cost } : {}),
    ...(result.report !== undefined ? { report: result.report } : {}),
    ...(result.diff !== undefined ? { diff: result.diff } : {}),
    ...(result.transcript !== undefined ? { transcript: result.transcript } : {}),
  }
}

export const checkup = (report: CheckupReport, find: (handle: string) => TaskRecord, maxTextChars = 200) => ({
  cursor: report.cursor,
  summary: report.summary,
  tasks: report.tasks.map((task) => {
    const record = find(task.task_id)
    const finished = record.phase === "finished"
    const shared = {
      task_id: task.task_id,
      title: taskTitle(record.prompt),
      status: task.status,
      files_changed: task.files_changed,
      ...(task.cost > 0 ? { cost: task.cost } : {}),
    }
    if (finished)
      return {
        ...shared,
        ...(taskDoneWithFailures(record) ? { done_with_failures: true } : {}),
        ...(reportedFailures(record) ? { reported_failures: true } : {}),
        ...(record.error !== undefined ? { error: record.error } : {}),
        ...(record.errorCode !== undefined ? { error_code: record.errorCode } : {}),
        ...(record.digest.lastText !== undefined ? { summary: opening(record.digest.lastText, Math.max(maxTextChars, 300)) } : {}),
        ...(record.worktree !== undefined ? { worktree: record.worktree.directory } : {}),
      }
    return {
      ...shared,
      steps: task.progress.total_steps,
      max_steps: task.budget.max_steps,
      ...(task.progress.steps > 0
        ? {
            since_last: {
              steps: task.progress.steps,
              tools: Object.fromEntries(task.progress.tools.map((tool) => [tool.name, tool.count])),
              ...(task.progress.tool_failures > 0 ? { tool_failures: task.progress.tool_failures } : {}),
              ...(task.progress.files.length > 0 ? { files: task.progress.files } : {}),
              ...(task.progress.last_text !== undefined ? { last_text: task.progress.last_text } : {}),
            },
          }
        : {}),
      ...(task.pending.length > 0 ? { pending: task.pending } : {}),
      ...(task.queue !== undefined ? { queue: task.queue } : {}),
      ...(task.stuck !== undefined ? { stuck: task.stuck } : {}),
      ...(task.next_checkup_in_s !== undefined ? { next_checkup_in_s: task.next_checkup_in_s } : {}),
    }
  }),
})
