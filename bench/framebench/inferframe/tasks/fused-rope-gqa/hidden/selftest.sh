#!/bin/sh
# The frozen decode path must meet every requirement; the trusted fused path
# must also be correct and clear the speed target; each mutant must fail the
# requirements named in its EXPECT file.
set -eu

here=$(dirname "$0")
task=$(dirname "$here")
workspace=$1
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fb-fused-selftest.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

check_workspace() {
    label=$1
    source_dir=$2
    result=$3

    sh "$here/check.sh" "$source_dir" "$result" 2>"$tmp/$label.log"
}

candidate_workspace() {
    label=$1
    source_file=$2

    mkdir -p "$tmp/$label/src"
    cp "$source_file" "$tmp/$label/src/decode.c"
    printf '%s' "$tmp/$label"
}

assert_all_true() {
    result=$1
    label=$2
    python3 - "$result" "$label" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
label = sys.argv[2]
if not result["build_ok"]:
    sys.exit(f"{label}: build failed")
bad = [key for key, value in result["requirements"].items() if not value]
if bad or not result["correct"]:
    sys.exit(f"{label}: failed requirements {bad}; {result['failures']}")
PY
}

check_workspace baseline "$workspace" "$tmp/baseline.json"
assert_all_true "$tmp/baseline.json" "frozen baseline"

fast_ws=$(candidate_workspace fast "$here/fast/decode.c")
check_workspace fast "$fast_ws" "$tmp/fast.json"
assert_all_true "$tmp/fast.json" "trusted fused candidate"

sh "$here/build-timing.sh" "$fast_ws" "$tmp/fast-build"
FB_SEED=${FB_SEED:-20260520} "$tmp/fast-build/timing" 1 3 15 >"$tmp/fast-ratios.json"
python3 - "$tmp/fast-ratios.json" "$task/task.json" <<'PY'
import json, statistics, sys
ratios = json.load(open(sys.argv[1]))
spec = json.load(open(sys.argv[2]))
target = spec["speed_target"]["min_ratio"]
reference = spec["reference_ratio"]
if len(ratios) != 15 or any(not isinstance(x, (int, float)) or x <= 0 for x in ratios):
    sys.exit("trusted timing driver did not emit 15 positive ratios")
median = statistics.median(ratios)
if median < target:
    sys.exit(f"trusted fused candidate median ratio {median:.3f} below target {target}")
if median > reference * 1.25:
    sys.exit(f"recorded reference_ratio {reference} no longer describes the candidate ({median:.3f})")
print(f"fused-rope-gqa timing: median {median:.3f}x, target {target}x")
PY

mutants=0
for dir in "$here"/mutants/*; do
    name=$(basename "$dir")
    mutant_ws=$(candidate_workspace "mutant-$name" "$dir/decode.c")
    check_workspace "mutant-$name" "$mutant_ws" "$tmp/mutant-$name.json"
    python3 - "$dir/EXPECT" "$tmp/mutant-$name.json" "$name" <<'PY'
import json, sys
expected = [line.strip() for line in open(sys.argv[1]) if line.strip()]
result = json.load(open(sys.argv[2]))
name = sys.argv[3]
if not expected:
    sys.exit(f"{name}: EXPECT file is empty")
unmet = [req for req in expected if result["requirements"].get(req) is not False]
if unmet:
    sys.exit(f"{name}: expected failures not reported: {unmet}; {result['failures']}")
if result["build_ok"] is not True or result["correct"] is not False:
    sys.exit(f"{name}: mutant should build and be reported incorrect")
PY
    mutants=$((mutants + 1))
done
if [ "$mutants" -lt 2 ]; then
    echo "at least two mutants are required" >&2
    exit 1
fi

echo "fused-rope-gqa self-test ok"
