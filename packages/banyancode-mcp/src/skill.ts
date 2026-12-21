// Claude Code skill installed by `banyancode mcp install claude-code`.
//
// The same text is checked in at `skills/banyancode-delegate/SKILL.md` (a test
// keeps the two in sync). Keeping the string here as well means the installer
// works from a compiled binary, where package-relative asset paths are gone.

export const SKILL_NAME = "banyancode-delegate"

export const SKILL_MD = `---
name: ${SKILL_NAME}
description: Delegate coding work to cheaper models through BanyanCode and supervise it with occasional checkups. Use when a task splits into pieces with their own files, needs wide searching, or should run in parallel or in the background.
---

# Lead with BanyanCode workers

BanyanCode runs agents on this machine, usually on models that cost a fraction of yours. You plan,
brief, review and integrate; they search and type. A task keeps running if this session disconnects.

## When to delegate

Delegate a piece that stands on its own: a change with its own files and a command that proves it, a
broad search, a mechanical sweep. Do it yourself when the change is a few lines, when you would have
to explain more than you would write, or when the hard part is judgement rather than typing.

For a question about the code, a code tool is cheaper than a task: \`banyan_code_find\` (definitions,
callers), \`banyan_repo\` (how parts connect, tests, excerpts), \`banyan_change_check\` (what an edit
affects). They read an index, so an empty caller list is a hint, not proof; grep before deleting.

## Pick an agent and a model

- \`agent\`: \`coder\` implements, \`explore\` investigates, \`scout\` answers one quick lookup, \`researcher\`
  reads the web, \`reviewer\` judges a change.
- \`model\`: \`banyan_models\` lists exact ids with prices. Leave it out to use the server default. Use a
  cheap fast model for clear, checkable work and a stronger one when a first attempt failed on
  reasoning rather than on a missing fact.

## Write the brief

Start a task with \`banyan_task_start\`, or several independent ones under it with
\`banyan_task_spawn\`. The worker sees only your \`prompt\`; its first line becomes the title. Include:

1. The goal and why it matters.
2. The files it may change and where to start reading (\`path:line\`).
3. Decisions you already made, and conventions the code does not show.
4. What is out of scope.
5. The command that proves it works.
6. What to report back, including what it could not do.

Name things exactly. Settle open design questions first, since a cheap model will guess. One outcome
per task works better than a list of unrelated ones.

## Isolate edits

Pass \`worktree: "new"\` for anything that edits files, so parallel tasks cannot collide with each other
or with your checkout. It starts from the current commit, without your uncommitted changes and
usually without installed dependencies. A directory path runs the task in a checkout you made
yourself, which is the better choice when the worker has to run a build or tests.

When a task in a new worktree finishes with changes, the worktree is kept and \`banyan_task_result\`
gives its path: review it there, then commit, merge or copy what you want and remove it with
\`git worktree remove\`. A worktree without changes is removed for you.

\`budget\` (\`max_steps\`, \`timeout_s\`, \`max_cost\`) stops a runaway task.

## Check up

Do your own work in between. \`banyan_checkup\` with the previous \`cursor\` returns only what is new for
every active task, including questions, permission asks and signs of a stuck loop. Wait about
\`next_checkup_in_s\` before the next one; \`banyan_task_status\` in a loop costs more and says less.

Answer asks with \`banyan_task_reply\`. With nothing pending, its \`message\` steers a running task, which
is cheaper than cancelling and starting over.

## Accept the work

A worker's "done" is a claim, but checking it should not cost you its whole transcript.

1. \`banyan_task_result\` returns a receipt: status, a few-sentence summary, changed files with line
   counts, and the worktree. For most tasks that is enough to know what happened.
2. Run the check yourself, for example \`banyan_verify\` with \`directory\` set to that worktree. Without
   \`directory\` it checks your own checkout, not the task's.
3. Look closer only where it matters: \`git diff\` on the files that carry risk, \`detail: "report"\` for
   the worker's full final message, \`"diff"\` for every patch, \`"transcript"\` when you need to know why.

Look closer when the check fails, a file outside the brief changed, tests were edited, or
\`done_with_failures\` is true, which means a tool failure was never resolved or an approval was refused.

Fix small things yourself. If the worker misunderstood, correct the brief; if it failed twice, take
the piece over.

## Permissions

The server's default \`reject\` policy refuses file edits, so the diff stays empty. To let tasks edit,
the user installs the server with \`banyancode mcp install <client> --permission edits\`.

\`banyan_task_cancel\` with \`all: true\`, or \`banyan_kill\`, stops everything.
`
