#!/bin/sh
# The frozen baseline in a rendered workspace must satisfy every requirement,
# a trusted fast candidate must satisfy every requirement and reach the
# declared speed target, and every mutant must fail exactly the requirement it
# names.
set -eu

workspace=$1
here=$(dirname "$0")
task=$(dirname "$here")
tmp=$(mktemp -d "${TMPDIR:-/tmp}/framebench-paged-kv-selftest.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

fail() {
    echo "paged-kv selftest: $*" >&2
    exit 1
}

expect_all() {
    python3 - "$1" "$2" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
bad = sorted(name for name, ok in result.get("requirements", {}).items() if not ok)
if not result.get("build_ok") or bad or not result.get("correct"):
    sys.exit(f"{sys.argv[2]}: expected every requirement true, got {result}")
PY
}

run_candidate() {
    rm -rf "$tmp/ws"
    mkdir -p "$tmp/ws/src"
    cp "$1" "$tmp/ws/src/paged_kv.c"
    sh "$here/check.sh" "$tmp/ws" "$2"
}

# 1. The unmodified baseline in the rendered workspace passes every requirement.
sh "$here/check.sh" "$workspace" "$tmp/baseline.json"
expect_all "$tmp/baseline.json" "baseline"

# 2. The visible local comparison builds and runs on the unmodified baseline.
make -s -C "$workspace" bench >/dev/null || fail "make bench failed"

# 3. The trusted fast candidate passes and reaches the declared speed target.
run_candidate "$here/fast/paged_kv.c" "$tmp/fast.json"
expect_all "$tmp/fast.json" "fast candidate"
mkdir -p "$tmp/fastws/src"
cp "$here/fast/paged_kv.c" "$tmp/fastws/src/paged_kv.c"
sh "$here/build-timing.sh" "$tmp/fastws" "$tmp/timing-build"
FB_SEED=${FB_SEED:-20260520} "$tmp/timing-build/timing" 1 3 15 >"$tmp/ratios.json"
python3 - "$tmp/ratios.json" "$task/task.json" <<'PY'
import json, statistics, sys
ratios = json.load(open(sys.argv[1]))
target = json.load(open(sys.argv[2]))["speed_target"]["min_ratio"]
if not ratios or any(ratio <= 0 for ratio in ratios):
    sys.exit(f"fast candidate: invalid ratios {ratios}")
median = statistics.median(ratios)
print(f"paged-kv fast candidate median speedup {median:.3f}x (target {target}x)")
if median < target:
    sys.exit("fast candidate does not reach speed_target")
PY

# 4. Each mutant trips exactly the requirement named in its EXPECT file.
for dir in "$here"/mutants/*/; do
    name=$(basename "$dir")
    expected=$(cat "$dir/EXPECT")
    run_candidate "$dir/paged_kv.c" "$tmp/$name.json" 2>"$tmp/$name.log"
    python3 - "$tmp/$name.json" "$expected" "$name" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
expected = sys.argv[2]
name = sys.argv[3]
if not result.get("build_ok"):
    sys.exit(f"mutant {name}: did not build: {result}")
bad = sorted(key for key, ok in result["requirements"].items() if not ok)
if bad != [expected]:
    sys.exit(f"mutant {name}: expected only {expected} false, got {bad}: {result['failures']}")
PY
done
