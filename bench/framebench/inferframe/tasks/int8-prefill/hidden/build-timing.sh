#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(dirname "$0")

mkdir -p "$scratch"
if [ -L "$workspace/src/prefill.c" ] || [ ! -f "$workspace/src/prefill.c" ]; then
    echo "src/prefill.c is missing or not a regular file" >&2
    exit 1
fi
cp "$workspace/src/prefill.c" "$scratch/candidate-prefill.c"
cp "$here/include/prefill.h" "$scratch/"
cp "$here/timing.c" "$here/baseline.c" "$scratch/"

cc -O2 -std=c11 -D_POSIX_C_SOURCE=200809L -march=armv8.2-a+dotprod -I"$scratch" "$scratch/timing.c" "$scratch/baseline.c" \
    "$scratch/candidate-prefill.c" -o "$scratch/timing" -lm
