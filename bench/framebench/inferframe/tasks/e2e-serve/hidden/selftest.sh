#!/bin/sh
# The rendered baseline must pass every requirement. The trusted fast build,
# composed from the other issues' optimized kernels, must also pass and reach
# the serving throughput target. Every mutant must fail the requirements named
# in its EXPECT file.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
task=$(dirname "$here")
workspace=$1
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fb-e2e-selftest.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

assert_all_true() {
    python3 - "$1" "$2" <<'PY'
import json
import sys

result = json.load(open(sys.argv[1]))
label = sys.argv[2]
if not result["build_ok"]:
    sys.exit(f"{label}: build failed: {result['failures']}")
bad = [key for key, value in result["requirements"].items() if not value]
if bad or not result["correct"]:
    sys.exit(f"{label}: failed requirements {bad}; {result['failures']}")
PY
}

sh "$here/check.sh" "$workspace" "$tmp/baseline.json" 2>"$tmp/baseline.log"
assert_all_true "$tmp/baseline.json" "baseline engine"

mkdir -p "$tmp/fast"
cp -r "$here/reference/." "$tmp/fast/"
cp "$here/fast/prefill.c" "$tmp/fast/src/prefill.c"
cp "$here/fast/paged_kv.c" "$tmp/fast/src/paged_kv.c"
cp "$here/fast/moe.c" "$tmp/fast/src/moe.c"
cp "$here/fast/decode.c" "$tmp/fast/src/decode.c"
sh "$here/check.sh" "$tmp/fast" "$tmp/fast.json" 2>"$tmp/fast.log"
assert_all_true "$tmp/fast.json" "trusted fast build"

sh "$here/build-timing.sh" "$tmp/fast" "$tmp/timing-build"
"$tmp/timing-build/timing" 1 2 7 >"$tmp/ratios.json"
python3 - "$tmp/ratios.json" "$task/task.json" <<'PY'
import json
import statistics
import sys

ratios = json.load(open(sys.argv[1]))
spec = json.load(open(sys.argv[2]))
target = spec["speed_target"]["min_ratio"]
reference = spec["reference_ratio"]
if len(ratios) != 7 or any(not isinstance(value, (int, float)) or value <= 0 for value in ratios):
    sys.exit(f"serving timing did not produce 7 positive ratios: {ratios}")
median = statistics.median(ratios)
if median < target:
    sys.exit(f"trusted fast build median ratio {median:.3f} is below target {target}")
if median > reference * 1.25:
    sys.exit(f"recorded reference_ratio {reference} no longer describes the build ({median:.3f})")
print(f"e2e-serve trusted median {median:.3f}x, target {target}x")
PY

# The unmodified engine must stay below the target, otherwise the issue is
# already satisfied without the kernels from #1–#6.
sh "$here/build-timing.sh" "$workspace" "$tmp/baseline-timing"
"$tmp/baseline-timing/timing" 1 2 7 >"$tmp/baseline-ratios.json"
python3 - "$tmp/baseline-ratios.json" "$task/task.json" <<'PY'
import json
import statistics
import sys

ratios = json.load(open(sys.argv[1]))
target = json.load(open(sys.argv[2]))["speed_target"]["min_ratio"]
if len(ratios) != 7 or any(not isinstance(value, (int, float)) or value <= 0 for value in ratios):
    sys.exit(f"baseline timing did not produce 7 positive ratios: {ratios}")
median = statistics.median(ratios)
if median >= target:
    sys.exit(f"unmodified engine median ratio {median:.3f} already meets target {target}")
print(f"e2e-serve baseline median {median:.3f}x, below target {target}x")
PY

mutants=0
for dir in "$here"/mutants/*/; do
    [ -d "$dir" ] || continue
    mutants=$((mutants + 1))
    name=$(basename "$dir")
    path=$(cat "$dir/PATH")
    mkdir -p "$tmp/mutant-$name"
    cp -r "$here/reference/." "$tmp/mutant-$name/"
    cp "$dir/$(basename "$path")" "$tmp/mutant-$name/$path"
    sh "$here/check.sh" "$tmp/mutant-$name" "$tmp/mutant-$name.json" 2>"$tmp/mutant-$name.log"
    python3 - "$tmp/mutant-$name.json" "$dir/EXPECT" "$name" <<'PY'
import json
import sys

result = json.load(open(sys.argv[1]))
expected = [line.strip() for line in open(sys.argv[2]) if line.strip() and not line.startswith("#")]
name = sys.argv[3]
if not expected:
    sys.exit(f"{name}: EXPECT file is empty")
if result["build_ok"] is not True:
    sys.exit(f"{name}: mutant did not build: {result['failures']}")
unmet = [requirement for requirement in expected if result["requirements"].get(requirement) is not False]
if unmet:
    sys.exit(f"{name}: expected failures not reported: {unmet}; {result['failures']}")
if result["correct"] is not False:
    sys.exit(f"{name}: mutant should be reported incorrect")
PY
done
if [ "$mutants" -lt 2 ]; then
    echo "expected at least two mutants" >&2
    exit 1
fi
echo "e2e-serve self-test ok"
