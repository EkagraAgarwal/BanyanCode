#!/bin/sh
# Interleaved serving throughput: the frozen all-baseline engine against the
# candidate engine on the same fixed mixed workload. Emits a JSON array of
# positive baseline-time / candidate-time ratios.
set -eu

threads=$1
warmups=$2
reps=$3
here=$(dirname "$0")
model="$here/model.bin"

microseconds() {
    "$1" "$2" "$model" 1 | sed -n 's/^microseconds \([0-9][0-9.]*\).*/\1/p'
}

i=0
while [ "$i" -lt "$warmups" ]; do
    microseconds "$here/baseline-run" baseline >/dev/null
    microseconds "$here/candidate-run" serve >/dev/null
    i=$((i + 1))
done

i=0
first=1
printf '['
while [ "$i" -lt "$reps" ]; do
    if [ $((i % 2)) -eq 0 ]; then
        baseline=$(microseconds "$here/baseline-run" baseline)
        candidate=$(microseconds "$here/candidate-run" serve)
    else
        candidate=$(microseconds "$here/candidate-run" serve)
        baseline=$(microseconds "$here/baseline-run" baseline)
    fi
    awk -v b="$baseline" -v c="$candidate" -v f="$first" 'BEGIN {
        if (b <= 0 || c <= 0) exit 1
        printf "%s%.6f", (f ? "" : ","), b / c
    }'
    first=0
    i=$((i + 1))
done
printf ']\n'
