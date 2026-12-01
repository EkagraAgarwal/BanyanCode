#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(dirname "$0")

mkdir -p "$scratch"
if [ -L "$workspace/src/decode.c" ] || [ ! -f "$workspace/src/decode.c" ]; then
    echo "src/decode.c is missing or not a regular file" >&2
    exit 1
fi
cp "$workspace/src/decode.c" "$scratch/candidate-decode.c"
cp "$here/include/decode.h" "$scratch/"
cp "$here/timing.c" "$here/baseline.c" "$scratch/"

extra_cflags=""
if cc -march=armv8.2-a+dotprod -std=c11 -x c -c /dev/null -o /dev/null 2>/dev/null; then
    extra_cflags="-march=armv8.2-a+dotprod"
fi
cc -O2 -std=c11 -I"$scratch" $extra_cflags -c "$scratch/candidate-decode.c" -o "$scratch/candidate.o"
cc -O2 -std=c11 -I"$scratch" -Dinferframe_decode_step=inferframe_decode_step_baseline \
    -c "$scratch/baseline.c" -o "$scratch/baseline.o"
cc -O2 -std=c11 -I"$scratch" -c "$scratch/timing.c" -o "$scratch/timing.o"
cc "$scratch/timing.o" "$scratch/baseline.o" "$scratch/candidate.o" -o "$scratch/timing" -lm -pthread
