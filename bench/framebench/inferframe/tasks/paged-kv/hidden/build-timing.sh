#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(dirname "$0")

mkdir -p "$scratch"
if [ -L "$workspace/src/paged_kv.c" ] || [ ! -f "$workspace/src/paged_kv.c" ]; then
    echo "src/paged_kv.c is missing or not a regular file" >&2
    exit 1
fi
cp "$workspace/src/paged_kv.c" "$scratch/candidate-paged-kv.c"
cp "$here/include/paged_kv.h" "$scratch/paged_kv.h"
cp "$here/timing.c" "$here/baseline.c" "$scratch/"

cc -O2 -std=c11 -I"$scratch" "$scratch/timing.c" "$scratch/baseline.c" "$scratch/candidate-paged-kv.c" \
    -o "$scratch/timing" -lm
