#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(cd "$(dirname "$0")" && pwd)
reference="$here/reference"

mkdir -p "$scratch/pin"
cp "$reference/include/serve.h" "$reference/include/sched.h" "$scratch/pin/"

extra_cflags=""
if cc -march=armv8.2-a+dotprod -std=c11 -x c -c /dev/null -o /dev/null 2>/dev/null; then
    extra_cflags="-march=armv8.2-a+dotprod"
fi

# Trusted weights: the shipped generator and quantizer, never the candidate's.
cc -O2 -std=c11 $extra_cflags -I"$reference/include" -I"$reference/src" "$reference/tools/gen_weights.c" \
    "$reference/src/q4.c" -o "$scratch/gen_weights" -lm
"$scratch/gen_weights" "$scratch/model.bin"

candidate_sources=""
for source in "$workspace"/src/*.c; do
    [ -f "$source" ] || continue
    [ "$(basename "$source")" = "main.c" ] && continue
    candidate_sources="$candidate_sources $source"
done
if [ -z "$candidate_sources" ]; then
    echo "candidate has no engine sources" >&2
    exit 1
fi
cc -O2 -std=c11 $extra_cflags -I"$scratch/pin" -I"$workspace/include" -I"$workspace/src" "$here/runner.c" \
    $candidate_sources -o "$scratch/candidate-run" -lm -pthread

reference_sources=""
for source in "$reference"/src/*.c; do
    [ -f "$source" ] || continue
    [ "$(basename "$source")" = "main.c" ] && continue
    reference_sources="$reference_sources $source"
done
cc -O2 -std=c11 $extra_cflags -I"$reference/include" -I"$reference/src" "$here/runner.c" \
    $reference_sources -o "$scratch/baseline-run" -lm -pthread

cp "$here/timing.sh" "$scratch/timing"
chmod +x "$scratch/timing"
