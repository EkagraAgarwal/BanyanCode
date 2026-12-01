#!/bin/sh
# The frozen baseline must pass every requirement. The trusted tiled NEON
# candidate must pass them and reach the declared single-worker speed target.
# Each mutant must fail exactly the requirement named in its EXPECT file.
set -eu

here=$(dirname "$0")
workspace=$1
tmp=$(mktemp -d "${TMPDIR:-/tmp}/framebench-prefill-selftest.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

assert_all_pass() {
    python3 - "$1" "$2" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
bad = [key for key, value in result["requirements"].items() if not value]
if not result["build_ok"] or bad:
    sys.exit(f"{sys.argv[2]} should pass every requirement, failed: {bad or ['build']}")
PY
}

sh "$here/check.sh" "$workspace" "$tmp/baseline.json"
assert_all_pass "$tmp/baseline.json" "baseline"

mkdir -p "$tmp/fast/src"
cp "$here/fast/prefill.c" "$tmp/fast/src/prefill.c"
sh "$here/check.sh" "$tmp/fast" "$tmp/fast.json"
assert_all_pass "$tmp/fast.json" "tiled candidate"

sh "$here/build-timing.sh" "$tmp/fast" "$tmp/timing-build"
FB_SEED=${FB_SEED:-20260520} "$tmp/timing-build/timing" 1 3 15 >"$tmp/ratios.json"
python3 - "$tmp/ratios.json" "$here/../task.json" <<'PY'
import json, statistics, sys
ratios = json.load(open(sys.argv[1]))
target = json.load(open(sys.argv[2]))["speed_target"]["min_ratio"]
if len(ratios) != 15 or any(not isinstance(value, (int, float)) or value <= 0 for value in ratios):
    sys.exit(f"timing did not produce 15 positive ratios: {ratios}")
median = statistics.median(ratios)
if median < target:
    sys.exit(f"tiled candidate median speedup {median:.3f} is below target {target}")
print(f"int8-prefill tiled speedup {median:.3f}x (target {target})")
PY

mutants=0
for mutant in "$here"/mutants/*/; do
    [ -d "$mutant" ] || continue
    mutants=$((mutants + 1))
    name=$(basename "$mutant")
    mkdir -p "$tmp/mutant/src"
    cp "$mutant/prefill.c" "$tmp/mutant/src/prefill.c"
    sh "$here/check.sh" "$tmp/mutant" "$tmp/mutant.json"
    python3 - "$tmp/mutant.json" "$mutant/EXPECT" "$name" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
expected_false = {line.strip() for line in open(sys.argv[2]) if line.strip() and not line.startswith("#")}
name = sys.argv[3]
requirements = result["requirements"]
unknown = expected_false - set(requirements)
if unknown:
    sys.exit(f"{name}: unknown requirement(s) {sorted(unknown)}")
wrong = [key for key, value in requirements.items() if (value is False) != (key in expected_false)]
if wrong:
    sys.exit(f"{name}: expected exactly {sorted(expected_false)} false, unexpected state for {wrong}")
PY
done
if [ "$mutants" -lt 2 ]; then
    echo "expected at least two mutants" >&2
    exit 1
fi
echo "int8-prefill self-test ok"
