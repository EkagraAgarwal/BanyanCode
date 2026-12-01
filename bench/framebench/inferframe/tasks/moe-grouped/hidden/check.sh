#!/bin/sh
set -eu

workspace=$1
out=$2
here=$(dirname "$0")
tmp=$(mktemp -d "${TMPDIR:-/tmp}/framebench-moe-check.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

fail_result() {
    reason=$1
    printf '{"task":"moe-grouped","build_ok":false,"correct":false,"requirements":{"routes":false,"ties":false,"grouping":false,"output":false,"empty-experts":false},"failures":["%s"]}\n' \
        "$reason" >"$out"
    exit 0
}

cp "$here/include/moe.h" "$here/support.h" "$tmp/"
cp "$here/reference.c" "$here/support.c" "$here/driver.c" "$tmp/"

if [ -L "$workspace/src/moe.c" ] || [ ! -f "$workspace/src/moe.c" ]; then
    fail_result "src/moe.c is missing or not a regular file"
fi
cp "$workspace/src/moe.c" "$tmp/candidate.c"

if ! cc -O2 -std=c11 -I"$tmp" "$tmp/driver.c" "$tmp/reference.c" "$tmp/support.c" "$tmp/candidate.c" \
    -o "$tmp/check" -lm; then
    fail_result "candidate did not compile with the trusted driver"
fi

if ! FB_SEED=${FB_SEED:-20260520} "$tmp/check" "$tmp/result.json"; then
    fail_result "trusted driver exited nonzero"
fi
if [ ! -f "$tmp/result.json" ]; then
    fail_result "trusted driver did not write a result"
fi
cp "$tmp/result.json" "$out"
