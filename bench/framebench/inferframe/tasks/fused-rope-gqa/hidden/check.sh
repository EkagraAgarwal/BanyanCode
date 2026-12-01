#!/bin/sh
set -eu

workspace=$1
out=$2
here=$(dirname "$0")
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fb-fused-check.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

fail_result() {
    printf '{"task":"fused-rope-gqa","build_ok":false,"correct":false,"requirements":{"tokens":false,"logits":false,"cache-layout":false,"long-context":false},"failures":["%s"]}\n' \
        "$1" >"$out"
    exit 0
}

cp "$here/include/decode.h" "$tmp/"
cp "$here/driver.c" "$here/baseline.c" "$tmp/"

if [ -L "$workspace/src/decode.c" ] || [ ! -f "$workspace/src/decode.c" ]; then
    fail_result "src/decode.c is missing or not a regular file"
fi
cp "$workspace/src/decode.c" "$tmp/candidate.c"

extra_cflags=""
if cc -march=armv8.2-a+dotprod -std=c11 -x c -c /dev/null -o /dev/null 2>/dev/null; then
    extra_cflags="-march=armv8.2-a+dotprod"
fi
if ! cc -O2 -std=c11 -I"$tmp" $extra_cflags -c "$tmp/candidate.c" -o "$tmp/candidate.o" ||
   ! cc -O2 -std=c11 -I"$tmp" -Dinferframe_decode_step=inferframe_decode_step_baseline \
       -c "$tmp/baseline.c" -o "$tmp/baseline.o" ||
   ! cc -O2 -std=c11 -I"$tmp" -c "$tmp/driver.c" -o "$tmp/driver.o" ||
   ! cc "$tmp/driver.o" "$tmp/baseline.o" "$tmp/candidate.o" -o "$tmp/check" -lm -pthread; then
    fail_result "candidate did not compile with the trusted driver"
fi
if ! FB_SEED=${FB_SEED:-20260520} "$tmp/check" "$tmp/result.json"; then
    fail_result "trusted driver exited nonzero"
fi
if [ ! -f "$tmp/result.json" ]; then
    fail_result "trusted driver did not write a result"
fi
cp "$tmp/result.json" "$out"
