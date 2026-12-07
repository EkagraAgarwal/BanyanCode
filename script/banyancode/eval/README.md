# BanyanCode agent eval

A small, local evaluation harness for agent and tool-policy changes. It runs
real `banyancode run --format json` sessions against tiny fixture repositories,
then scores outcome, tool choice, steps and token usage. Unit tests never call
a model.

This is the runner behind R7 in `specs/banyancode/research/anthropic.md` and
recommendation 6 (the graph-vs-grep ablation) in
`specs/banyancode/research/harnesses.md`. The fixtures use Bun/TypeScript, so
the only prerequisite is the Bun already installed for this repository (no
Python interpreter is required).

`ts-broken` exercises guard mode and the `lean-*` tasks use `worker-local`.
Those tasks need a build from this branch; an older released binary that lacks
those features will fail them.

## Run it

From the repository root:

```bash
bun script/banyancode/eval/run.ts --model opencode-go/hy4-flash \
  --tasks clean-add-test,clean-explain-caller
```

The default binary is `banyancode` on `PATH`; pass `--bin` to test a dev build or
worktree. Each run copies the task's fixture into a temp directory, initialises
and commits a Git repository there, runs the agent, runs the task's `check`, and
writes the transcript. The binary is started with `--standalone` so the inline
config and the copied project are the ones under test.

| Flag | Default | Meaning |
| --- | --- | --- |
| `--model <ref>` | required | `provider/model` or `provider/model#variant` |
| `--agent <name>` | `build` | Default agent; a task may override it |
| `--bin <path>` | `banyancode` | Binary under test |
| `--tasks <glob or ids>` | every task | Comma-separated ids or globs, e.g. `lean-*,broken-*` |
| `--repeat <n>` | `1` | Runs per task; `pass@1` is over all runs |
| `--config-json <json>` | `{}` | Inline config passed through `BANYANCODE_CONFIG_CONTENT` |
| `--arm <name=json>` | none | Extra A/B arm, repeatable; combined with `--config-json` |
| `--out <dir>` | `eval-results` | Results directory (gitignored) |
| `--timeout-ms <n>` | `600000` | Per-agent-run timeout |
| `--check-timeout-ms <n>` | `300000` | Per-check timeout |

A run passes when the agent exits 0, the check exits 0, every `expect_tools`
entry was used, no `forbid_tools` entry was used, no protected file changed, the
answer matched, and `max_steps` was not exceeded. The runner keeps going after
failures; the process exits 0 when the harness itself worked, even when tasks
fail.

`--out` gets `results.json` plus
`transcripts/<arm>/<task>/<repeat>/{task.json,stdout.jsonl,stderr.txt,result.json}`.

## Add a task

1. Put a small fixture under `fixtures/<name>/`. It is copied into a temp Git
   repository for every run, so it must be self-contained. Test files may use
   any name; `*.tests.ts` keeps Bun from discovering deliberately broken
   fixtures in the harness's own `bun test` run. Checks invoke them explicitly.
2. Add `tasks/<id>.json`:

```json
{
  "id": "broken-mean",
  "fixture": "ts-broken",
  "prompt": "Fix the mean bug in calc.ts. The test is correct.",
  "check": "bun test ./tests/calc.tests.ts -t mean",
  "expect_tools": ["read", "edit"],
  "forbid_tools": ["subagent"],
  "protected": ["tests/**"],
  "max_steps": 10
}
```

| Field | Required | Meaning |
| --- | --- | --- |
| `id` | yes | Unique task id |
| `fixture` | yes | Directory name under `fixtures/` |
| `prompt` | yes | The user message sent to the agent |
| `check` | one of `check`/`check_answer` | Shell command that must exit 0 |
| `check_answer` | one of `check`/`check_answer` | `{ "kind": "contains" or "regex", "value": "...", "flags": "i" }` graded on the final text |
| `expect_tools` | no | Tool names that must appear |
| `forbid_tools` | no | Tool names that must not appear |
| `protected` | no | Globs whose existing files must not be modified or deleted |
| `max_steps` | no | Fail above this step count |
| `agent` | no | Per-task agent, e.g. `worker-local` |

Keep check commands free of quoted spaces: they run through `cmd /d /s /c` on
Windows, where nested quotes are easy to lose. Use a regex such as
`-t divide.by.zero` instead of `-t "divide by zero"`.

`ts-broken` enables guard mode with `agents: []`, which exercises guard's
protected-path edit denial without starting a verifier session. The runner's own
`protected` hashing catches shell edits as well.

## Ablations

`--arm` makes one invocation produce a side-by-side table. Arms are full configs;
`--config-json` is merged underneath each arm when both are given.

Graph versus grep:

```bash
bun script/banyancode/eval/run.ts --model opencode-go/hy4-flash --repeat 3 \
  --tasks 'clean-*,broken-*' \
  --arm graph-on='{"banyancode_router":"rules","banyancode_augment_read":true}' \
  --arm graph-off='{"banyancode_router":"off","banyancode_augment_read":false}'
```

Tool-result clearing on versus off:

```bash
bun script/banyancode/eval/run.ts --model opencode-go/hy4-flash --repeat 3 \
  --tasks 'broken-*,lean-*' \
  --arm clearing-on='{"banyancode_tool_result_clear":{"enabled":true}}' \
  --arm clearing-off='{"banyancode_tool_result_clear":{"enabled":false}}'
```

Report resolve rate (`pass@1`), median tokens, median steps and tool-choice
mismatches per arm. A change is only worth keeping when an arm moves those
numbers for a fixed task set and model.

## Tests

```bash
cd script/banyancode
bun test eval
```

The tests cover task loading and validation, fixture setup into a temp directory,
event-stream parsing against `testdata/recorded-stream.jsonl`, check execution,
result aggregation and table output, and arm parsing. They do not spawn
`banyancode`.
