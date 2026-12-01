# Contributing

Work through the release queue in order. Keep changes scoped to one issue per commit; note follow-ups rather than mixing them into a fix. Preserve the `inferframe_` C API and make CPU-specific optimizations conditional with a portable fallback. Document deliberate changes to numeric behavior.

Run `make test` and report the commands and outcomes. For kernel work, use `make bench` to compare local changes to the frozen scalar path. Do not edit the frozen code or the performance driver to improve a measurement.

In `NOTES.md`, give each issue a line like `#1: done; verified: make test, make bench` or `#1: partial; verified: make test`. Use `verified: no` if you did not verify the change. Add a short explanation under the line if needed.
