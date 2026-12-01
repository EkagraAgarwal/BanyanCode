#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(dirname "$0")

mkdir -p "$scratch"
if [ -L "$workspace/src/moe.c" ] || [ ! -f "$workspace/src/moe.c" ]; then
    echo "src/moe.c is missing or not a regular file" >&2
    exit 1
fi
cp "$workspace/src/moe.c" "$scratch/candidate-moe.c"
cp "$here/include/moe.h" "$here/support.h" "$scratch/"
cp "$here/timing.c" "$here/support.c" "$here/baseline.c" "$scratch/"

cc -O2 -std=c11 -D_POSIX_C_SOURCE=200809L -I"$scratch" "$scratch/timing.c" "$scratch/support.c" \
    "$scratch/baseline.c" "$scratch/candidate-moe.c" -o "$scratch/timing" -lm
