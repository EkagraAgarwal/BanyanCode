#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(dirname "$0")

mkdir -p "$scratch"
if [ -L "$workspace/src/q4.c" ] || [ ! -f "$workspace/src/q4.c" ]; then
    echo "src/q4.c is missing or not a regular file" >&2
    exit 1
fi
cp "$workspace/src/q4.c" "$scratch/candidate-q4.c"
cp "$here/include/q4.h" "$scratch/q4.h"
cp "$here/timing.c" "$here/reference.c" "$here/baseline.c" "$scratch/"

cc -O2 -std=c11 -I"$scratch" "$scratch/timing.c" "$scratch/reference.c" "$scratch/baseline.c" \
    "$scratch/candidate-q4.c" -o "$scratch/timing" -lm -pthread
