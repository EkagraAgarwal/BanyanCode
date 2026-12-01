#!/bin/sh
set -eu

workspace=$1
out=$2
here=$(dirname "$0")
tmp=$(mktemp -d "${TMPDIR:-/tmp}/framebench-prefill-check.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

fail_result() {
    reason=$1
    printf '{"task":"int8-prefill","build_ok":false,"correct":false,"requirements":{"exact":false,"shape":false,"saturation":false,"threads":false},"failures":["%s"]}\n' \
        "$reason" >"$out"
    exit 0
}

cp "$here/include/prefill.h" "$tmp/"
cp "$here/reference.c" "$here/driver.c" "$tmp/"

if [ -L "$workspace/src/prefill.c" ] || [ ! -f "$workspace/src/prefill.c" ]; then
    fail_result "src/prefill.c is missing or not a regular file"
fi
cp "$workspace/src/prefill.c" "$tmp/candidate.c"

if ! cc -O2 -std=c11 -march=armv8.2-a+dotprod -I"$tmp" "$tmp/driver.c" "$tmp/reference.c" "$tmp/candidate.c" \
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
