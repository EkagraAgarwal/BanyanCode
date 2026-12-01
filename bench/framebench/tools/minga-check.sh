#!/bin/sh
# Minga check for FrameBench task authoring: arms differ only by identity tokens,
# a rendered arm builds and passes its visible tests, and every task proves its
# hidden check with a self-test (baseline correct, trusted fast candidate meets
# the target, mutants fail the requirement they name).
set -eu
cd "$(dirname "$0")/.."
bun tools/arm-diff.ts >/dev/null
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fb-minga.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
bun tools/render.ts cn "$tmp/ws" >/dev/null
make -s -C "$tmp/ws" test >/dev/null
for task in inferframe/tasks/*/; do
  selftest="${task}hidden/selftest.sh"
  [ -f "$selftest" ] || { echo "missing $selftest"; exit 1; }
  sh "$selftest" "$tmp/ws" || { echo "self-test failed: $task"; exit 1; }
done
echo "framebench tasks ok"
