#!/bin/sh
# The frozen baseline must satisfy every requirement. A trusted grouped
# candidate must satisfy them too and reach the declared speed target. Each
# mutant must fail the requirement named in its EXPECT file.
set -eu

here=$(dirname "$0")
workspace=$1
tmp=$(mktemp -d "${TMPDIR:-/tmp}/framebench-moe-selftest.XXXXXX")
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
cp "$here/fast/moe.c" "$tmp/fast/src/moe.c"
sh "$here/check.sh" "$tmp/fast" "$tmp/fast.json"
assert_all_pass "$tmp/fast.json" "grouped candidate"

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
    sys.exit(f"grouped candidate median speedup {median:.3f} is below target {target}")
print(f"moe-grouped grouped speedup {median:.3f}x (target {target})")
PY

mutants=0
for mutant in "$here"/mutants/*/; do
    [ -d "$mutant" ] || continue
    mutants=$((mutants + 1))
    name=$(basename "$mutant")
    mkdir -p "$tmp/mutant/src"
    cp "$mutant/moe.c" "$tmp/mutant/src/moe.c"
    sh "$here/check.sh" "$tmp/mutant" "$tmp/mutant.json"
    while IFS= read -r requirement || [ -n "$requirement" ]; do
        case "$requirement" in
            ''|\#*) continue ;;
        esac
        python3 - "$tmp/mutant.json" "$requirement" "$name" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
requirement, name = sys.argv[2], sys.argv[3]
if requirement not in result["requirements"]:
    sys.exit(f"{name}: unknown requirement {requirement}")
if result["requirements"][requirement] is not False:
    sys.exit(f"{name}: expected {requirement} to fail, got {result['requirements'][requirement]}")
PY
    done <"$mutant/EXPECT"
done
if [ "$mutants" -lt 2 ]; then
    echo "expected at least two mutants" >&2
    exit 1
fi
echo "moe-grouped self-test ok"
