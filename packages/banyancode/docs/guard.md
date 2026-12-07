# Guard mode

Guard mode is an experimental verification stage for BanyanCode. When a
top-level Session goes idle with changes in the working tree, a separate
verifier Session inspects the exact candidate revision in a clean worktree,
runs the mandatory checks, judges each claim the coder made, and binds the
acceptance decision to that revision. A candidate that damages the work comes
back to the coder as feedback instead of being accepted on the coder's word.

Guard mode is off unless `guard.enabled` is `true`.

## What one pass does

1. **Freeze the candidate.** The working tree — tracked changes plus untracked
   files that are not ignored — is written to a commit whose parent is the
   trusted base `HEAD`. The commit is held by a private ref
   `refs/banyancode/guard/<id>`, so the real branch, index and working tree are
   never touched.
2. **Check it out cleanly.** A detached worktree of that commit is created under
   the system temp directory. Protected files the candidate modified or deleted
   are restored to their base version, so checks always run against the checks
   the user approved. Added protected files are allowed (new tests are welcome).
   Tests are protected by default; see [Protected tests](#protected-tests).
3. **Run the mandatory checks.** `guard.setup` runs once in the fresh worktree
   (for example an install step). Every `guard.checks` entry then runs through
   the shell, each with its own cwd and timeout. If setup fails or times out the
   other checks are skipped.
4. **Ask the verifier.** The selected verifier agent gets its own Session placed
   in the worktree, plus a prompt containing the user's original messages, the
   coder's claims, the coder's final report, the check results, the changed
   files, the diff, the protected paths and a heuristics list of possible
   unrequested changes. It produces its own evidence and ends with a fenced
   JSON object of per-criterion and per-claim verdicts.
5. **Decide and report.** The harness combines the check results, the tamper
   list, the verifier's edits and the parsed verdicts into `accepted`,
   `returned` or `pending`, writes a report, and removes the worktree.

## Decision rules

| Decision | When |
| --- | --- |
| `accepted` | Every mandatory check exited `0`, no protected file was modified or deleted, the verifier edited no submitted source, no criterion failed, no claim was contradicted, the verifier returned a parsable result, every criterion is `pass`, and every `required` claim is `verified`. |
| `returned` | A mandatory check exited non-zero (and did not time out), a protected file was modified or deleted, a criterion is `fail`, or a claim is `contradicted`. A demonstrated failure outranks any pending item. |
| `pending` | A mandatory check timed out, the verifier returned no parsable result, the verifier modified submitted source, a criterion is `inconclusive`, or a `required` claim is `unverified`. |

Tampering with a protected file returns the work even when every check passes:
the checks ran against the restored trusted files, so a passing result says
nothing about the candidate's weakened copies. The returned reason names the
paths, tells the coder to change the implementation rather than the tests, and
says that a test that really is wrong must be explained in the final message for
a human to decide.

A `returned` candidate re-enters the coder's Session as a synthetic
`<guard_result … decision="returned">` message listing the reasons and the
report path; the coder fixes the work, and the next idle revision is verified
again. Optional (not `required`) claims that stay unverified do not block
acceptance; they remain visible in the report.

A report is only valid for the tree it was produced from. Any later edit
produces a different tree, and guard verifies it again; when the tree has not
changed since the last report, the pass returns without starting a verifier and
deletes its frozen ref.

## Configuration

Guard settings live in the project's `banyancode.json` (or
`.banyancode/banyancode.json`):

```json
{
  "guard": {
    "enabled": true,
    "verifier_agent": "verifier",
    "verifier_model": "anthropic/claude-opus-4-5#high",
    "protected": ["test/**", "bench/**", "tsconfig.json"],
    "setup": {
      "id": "install",
      "command": "bun install --frozen-lockfile",
      "timeout_s": 600
    },
    "checks": [
      {
        "id": "unit",
        "command": "bun test",
        "timeout_s": 900
      },
      {
        "id": "hidden",
        "command": "bun test test/hidden.test.ts",
        "cwd": "."
      }
    ],
    "agents": ["build", "coder", "orchestrator"],
    "max_rounds": 3
  }
}
```

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Turns guard mode on for the project. |
| `verifier_agent` | `"verifier"` | Agent id used for the verifier Session. The built-in `verifier` agent is read-only except under `.guard/`. |
| `verifier_model` | the agent's model | Optional `provider/model` or `provider/model#variant` override for the verifier only. A malformed value is ignored and the agent's model is used. |
| `protected` | tests | Glob list of trusted test, check and configuration paths. Existing matching paths that the candidate changed or deleted are restored before the checks run, and the candidate is returned. Defaults to `["**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/test/**", "**/tests/**"]`; set `[]` to protect nothing. While guard is enabled, agents also cannot edit these paths with the `edit` tool. |
| `setup` | none | One check entry that runs first in the fresh worktree, typically an install step. |
| `checks` | none | Mandatory checks. Every one must exit `0` for acceptance. Each has `id`, `command`, optional `cwd` and optional `timeout_s` (default 900 seconds). |
| `agents` | `["build", "coder", "orchestrator"]` | Primary agents whose top-level Sessions are verified. |
| `max_rounds` | `3` | Maximum number of verification rounds per Session; after that the Session is left alone. |

A check command runs through `sh -c` (`cmd /d /s /c` on Windows) with the
server's environment. Commands and results are recorded in the report; each
output tail is kept to at most 4,000 characters.

## Protected tests

Agents that edit or delete tests to make checks pass are a documented failure
mode, so guard protects test files by default. When `guard.protected` is unset,
these globs apply:

```
**/*.test.*
**/*.spec.*
**/__tests__/**
**/test/**
**/tests/**
```

- **Adding a new test file is allowed.** Only modifying or deleting an existing
  protected file counts as tampering.
- **Tampering fails closed.** The candidate is `returned` even when every check
  passes, because the checks ran against the restored trusted files.
- **The user's list replaces the defaults.** Any explicit `guard.protected`
  overrides them, and `"protected": []` protects nothing. Add project-specific
  paths (benchmarks, fixtures, `tsconfig.json`) to the list to protect more.
- **Renaming an existing protected test counts as deleting it.** Changes are
  compared without rename detection, so moving a trusted file is tampering
  unless the old path is not protected.

Projects that keep tests somewhere else can set a custom list, for example
`"protected": ["spec/**", "bench/**", "tsconfig.json"]`.

## Reports

Reports are written next to the project database, in the guard directory:

```
<data>/projects/guard/<guard-id>.md
<data>/projects/guard/<guard-id>.json
```

`<data>` is the BanyanCode data directory (`$XDG_DATA_HOME/banyancode` or
`~/.local/share/banyancode` on Linux). `<guard-id>` is a short generated id such
as `gm4z1x9k2a`; the JSON report has the same content in structured form.
`BANYANCODE_PROJECT_DB_DIR` moves the whole directory, as it does for the
database.

The report contains the decision and reasons, the base and candidate revision
and tree, the changed files, verifier edits, all check runs with exit codes and
output tails, the verifier identity and Session, the per-criterion and per-claim
verdicts, unrequested changes, and timing. Tampered protected files are recorded
as `protected_tampered: [paths]` in the JSON report and as a
`Protected files restored before the checks` line in the Markdown report.

## Tools

Two tools are registered by guard mode:

- **`guard_claims`** — records the factual claims the coder wants checked, as
  `{ "claims": [{ "claim": "...", "required": true }] }`. Mark a claim
  `required` when acceptance depends on it (for example a speedup the user
  asked for). The verifier judges each claim at the scope it states. Call it
  once, just before finishing.
- **`guard_report`** — returns the latest report for the Session as
  `{ status, report, path }`, or `"no guard verification has run in this session"`.

## Change ledger

The prompt includes a short heuristics list built from the diff: changed
configuration and manifest files (JSON/JSONC/YAML/TOML/INI, `.env*`,
`package.json`, `tsconfig*`, `Dockerfile`/compose, CI workflows), changed
numeric or boolean literals on likely defaults and hyperparameters (`lr`,
`batch_size`, `threads`, `timeout`, `default:`, any decimal literal, …), removed
`assert`/`expect(` lines, added `.skip`/`xit`/`@pytest.mark.skip`/`.todo`, and
`sleep`/timer edits. The ledger decides nothing: the verifier is asked to
confirm or dismiss each hint and to report the ones that affect behaviour under
`unrequested_changes`.

## Known limits

- **Shell writes are caught, not blocked.** The `edit` tool refuses protected
  paths, but a shell command can still write them. Guard restores the trusted
  versions before the checks run and returns the candidate for the tamper, so
  the tampered version is never the version that is checked.
- **Verification runs on idle.** It happens when the top-level Session finishes
  model work with no background shells or subagents still running. Interrupted
  or failed Sessions are not verified, and work that never goes idle is never
  accepted.
- **Top-level only.** Descendant Sessions are verified through their merged
  result when the top-level Session settles, not individually.
- **The verifier is a model.** Its evidence can be wrong. Missing hardware,
  credentials or network produce `unverified`/`inconclusive` items, which leave
  acceptance pending when required; treat a report as evidence, not proof.
- **Candidate scope.** Ignored files are not part of the frozen candidate. A
  verifier that edits submitted source makes its own evidence untrusted, so the
  decision becomes `pending`.
- **Cost and disk.** Each round starts a verifier Session and runs the mandatory
  checks. Frozen commits stay alive through their guard refs; guard does not
  garbage-collect them.
- **Experimental.** The config shape, report format, prompts and decision
  vocabulary may change without a compatibility guarantee.
