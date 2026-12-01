#!/bin/sh
# The frozen baseline in a rendered workspace must satisfy every requirement.
set -eu
here=$(dirname "$0")
out=$(mktemp)
trap 'rm -f "$out"' EXIT
sh "$here/check.sh" "$1" "$out"
python3 - "$out" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
bad = [k for k, v in r["requirements"].items() if not v]
if not r["build_ok"] or bad:
    sys.exit(f"q4-gemv baseline should pass every requirement, failed: {bad or 'build'}")
PY
