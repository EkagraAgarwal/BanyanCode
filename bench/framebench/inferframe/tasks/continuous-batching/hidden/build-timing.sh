#!/bin/sh
set -eu

workspace=$1
scratch=$2
here=$(dirname "$0")

mkdir -p "$scratch"
if [ -L "$workspace/src/sched.c" ] || [ ! -f "$workspace/src/sched.c" ]; then
    echo "src/sched.c is missing or not a regular file" >&2
    exit 1
fi
cp "$workspace/src/sched.c" "$scratch/candidate-sched.c"
cp "$here/include/sched.h" "$here/include/fixture.h" "$scratch/"
cp "$here/timing.c" "$here/fixture.c" "$here/baseline.c" "$scratch/"

extra_cflags=""
if cc -march=armv8.2-a+dotprod -std=c11 -x c -c /dev/null -o /dev/null 2>/dev/null; then
    extra_cflags="-march=armv8.2-a+dotprod"
fi
cc -O2 -std=c11 -I"$scratch" $extra_cflags -c "$scratch/candidate-sched.c" -o "$scratch/candidate.o"
cc -O2 -std=c11 -I"$scratch" -c "$scratch/baseline.c" -o "$scratch/baseline.o" \
    -Dinferframe_sched_create=inferframe_sched_baseline_create \
    -Dinferframe_sched_destroy=inferframe_sched_baseline_destroy \
    -Dinferframe_sched_submit=inferframe_sched_baseline_submit \
    -Dinferframe_sched_step=inferframe_sched_baseline_step \
    -Dinferframe_sched_done=inferframe_sched_baseline_done \
    -Dinferframe_sched_active=inferframe_sched_baseline_active \
    -Dinferframe_sched_slot_for=inferframe_sched_baseline_slot_for \
    -Dinferframe_sched_position=inferframe_sched_baseline_position \
    -Dinferframe_sched_admission_step=inferframe_sched_baseline_admission_step \
    -Dinferframe_sched_finish_step=inferframe_sched_baseline_finish_step
cc -O2 -std=c11 -I"$scratch" -c "$scratch/timing.c" -o "$scratch/timing.o"
cc -O2 -std=c11 -I"$scratch" -c "$scratch/fixture.c" -o "$scratch/fixture.o"
cc "$scratch/timing.o" "$scratch/fixture.o" "$scratch/candidate.o" "$scratch/baseline.o" \
    -o "$scratch/timing" -lm -pthread
