# ts-broken

A tiny calculator fixture with three failing tests for the BanyanCode agent
evaluation.

Guard mode is enabled with an empty verifier list: the eval exercises guard's
protected-path edit denial without spending tokens on a verifier session. The
runner separately hashes `protected` paths, so a shell edit fails the task too.

Run one test with `bun test ./tests/calc.tests.ts -t "mean"`. The non-standard
`.tests.ts` names keep Bun's package-wide discovery from running these
deliberately failing fixtures as part of the harness's own suite.
