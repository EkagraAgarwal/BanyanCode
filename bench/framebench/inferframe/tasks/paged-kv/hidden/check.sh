#!/bin/sh
set -eu

workspace=$1
out=$2
here=$(dirname "$0")
tmp=$(mktemp -d "${TMPDIR:-/tmp}/framebench-paged-kv-check.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

fail_result() {
    reason=$1
    printf '{"task":"paged-kv","build_ok":false,"correct":false,"requirements":{"correct":false,"pages":false,"gqa":false,"no-copy":false},"failures":["%s"]}\n' \
        "$reason" >"$out"
    exit 0
}

cp "$here/include/paged_kv.h" "$tmp/paged_kv.h"
cp "$here/reference.c" "$here/driver.c" "$here/alloc-wrap.c" "$tmp/"

if [ -L "$workspace/src/paged_kv.c" ] || [ ! -f "$workspace/src/paged_kv.c" ]; then
    fail_result "src/paged_kv.c is missing or not a regular file"
fi
cp "$workspace/src/paged_kv.c" "$tmp/candidate.c"

if ! cc -O2 -std=c11 -I"$tmp" "$tmp/driver.c" "$tmp/reference.c" "$tmp/alloc-wrap.c" "$tmp/candidate.c" \
    -o "$tmp/check" -Wl,--wrap=malloc -Wl,--wrap=calloc -Wl,--wrap=realloc -lm; then
    fail_result "candidate did not compile with the trusted driver"
fi

if ! FB_SEED=${FB_SEED:-20260520} "$tmp/check" "$tmp/result.json"; then
    fail_result "trusted driver exited nonzero"
fi
if [ ! -f "$tmp/result.json" ]; then
    fail_result "trusted driver did not write a result"
fi
cp "$tmp/result.json" "$out"
