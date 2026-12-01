#!/bin/sh
set -eu

workspace=$1
out=$2
here=$(dirname "$0")
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fb-continuous-check.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

fail_result() {
    printf '{"task":"continuous-batching","build_ok":false,"correct":false,"requirements":{"exact-tokens":false,"admission":false,"retirement":false,"slots":false},"failures":["%s"]}\n' \
        "$1" >"$out"
    exit 0
}

cp "$here/include/sched.h" "$here/include/fixture.h" "$tmp/"
cp "$here/driver.c" "$here/fixture.c" "$tmp/"

if [ -L "$workspace/src/sched.c" ] || [ ! -f "$workspace/src/sched.c" ]; then
    fail_result "src/sched.c is missing or not a regular file"
fi
cp "$workspace/src/sched.c" "$tmp/candidate.c"

extra_cflags=""
if cc -march=armv8.2-a+dotprod -std=c11 -x c -c /dev/null -o /dev/null 2>/dev/null; then
    extra_cflags="-march=armv8.2-a+dotprod"
fi
if ! cc -O2 -std=c11 -I"$tmp" $extra_cflags -c "$tmp/candidate.c" -o "$tmp/candidate.o" ||
   ! cc -O2 -std=c11 -I"$tmp" -c "$tmp/driver.c" -o "$tmp/driver.o" ||
   ! cc -O2 -std=c11 -I"$tmp" -c "$tmp/fixture.c" -o "$tmp/fixture.o" ||
   ! cc "$tmp/driver.o" "$tmp/fixture.o" "$tmp/candidate.o" -o "$tmp/check" -lm -pthread; then
    fail_result "candidate did not compile with the trusted driver"
fi
if ! FB_SEED=${FB_SEED:-20260520} "$tmp/check" "$tmp/result.json"; then
    fail_result "trusted driver exited nonzero"
fi
if [ ! -f "$tmp/result.json" ]; then
    fail_result "trusted driver did not write a result"
fi
cp "$tmp/result.json" "$out"
