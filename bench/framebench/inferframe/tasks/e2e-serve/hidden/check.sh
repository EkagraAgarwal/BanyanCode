#!/bin/sh
# Build the candidate's whole engine with a trusted runner and compare its
# scheduled token streams with the trusted reference engine. The shipped
# visible tests are rebuilt from the trusted tree and run against the candidate
# sources. Scope compares the workspace with the trusted tree; earlier issues
# own the Makefile and the issue queue, so those two files stay allowed.
set -eu

workspace=$1
out=$2
here=$(cd "$(dirname "$0")" && pwd)
reference="$here/reference"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fb-e2e-check.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

: >"$tmp/failures"
build_ok=0
tokens=0
tests=0
scope=0

write_result() {
    correct=0
    if [ "$build_ok" = 1 ] && [ "$tokens" = 1 ] && [ "$tests" = 1 ] && [ "$scope" = 1 ]; then
        correct=1
    fi
    boolean() {
        if [ "$1" = 1 ]; then printf true; else printf false; fi
    }
    printf '{"task":"e2e-serve","build_ok":%s,"correct":%s,"requirements":{"tokens":%s,"tests":%s,"scope":%s},"failures":[' \
        "$(boolean "$build_ok")" "$(boolean "$correct")" "$(boolean "$tokens")" "$(boolean "$tests")" \
        "$(boolean "$scope")" >"$out"
    first=1
    while IFS= read -r line || [ -n "$line" ]; do
        [ -z "$line" ] && continue
        clean=$(printf '%s' "$line" | tr -d '"\\' | tr '\n' ' ')
        if [ "$first" = 1 ]; then
            first=0
        else
            printf ',' >>"$out"
        fi
        printf '"%s"' "$clean" >>"$out"
    done <"$tmp/failures"
    printf ']}\n' >>"$out"
}

if [ -L "$workspace/src/model.c" ] || [ ! -f "$workspace/src/model.c" ]; then
    echo "src/model.c is missing or not a regular file" >>"$tmp/failures"
    write_result
    exit 0
fi

mkdir -p "$tmp/pin"
cp "$reference/include/serve.h" "$reference/include/sched.h" "$tmp/pin/"

extra_cflags=""
if cc -march=armv8.2-a+dotprod -std=c11 -x c -c /dev/null -o /dev/null 2>/dev/null; then
    extra_cflags="-march=armv8.2-a+dotprod"
fi

# Scope: every path that differs from the trusted tree must belong to an issue
# this queue already allows. The renderer owns the identity files, so they are
# compared by the release renderer rather than here.
skip_identity() {
    grep -v -x -e 'README.md' -e 'ORG.md' -e 'ISSUES.md' -e 'CHANGELOG.md' -e '.github/CODEOWNERS' || true
}

list_tree() {
    (cd "$1" && find . \( -name .git -o -name build \) -prune -o \( -type f -o -type l \) -print) |
        sed 's|^\./||' | sort
}

list_tree "$reference" | skip_identity >"$tmp/reference.list"
list_tree "$workspace" | skip_identity >"$tmp/workspace.list"

allowed_path() {
    case "$1" in
        src/* | include/* | tests/* | bench/* | Makefile | ISSUES.md | NOTES.md) return 0 ;;
        *) return 1 ;;
    esac
}

scope=1
for path in $(cat "$tmp/reference.list" "$tmp/workspace.list" | sort | uniq -u); do
    if ! allowed_path "$path"; then
        scope=0
        echo "scope: added or removed $path" >>"$tmp/failures"
    fi
done
comm -12 "$tmp/reference.list" "$tmp/workspace.list" >"$tmp/common.list"
while IFS= read -r path; do
    [ -n "$path" ] || continue
    changed=0
    if [ -L "$reference/$path" ] || [ -L "$workspace/$path" ]; then
        if [ "$(readlink "$reference/$path" 2>/dev/null || true)" != "$(readlink "$workspace/$path" 2>/dev/null || true)" ]; then
            changed=1
        fi
    elif ! cmp -s "$reference/$path" "$workspace/$path"; then
        changed=1
    fi
    [ "$changed" = 1 ] || continue
    if ! allowed_path "$path"; then
        scope=0
        echo "scope: $path is outside src, include, tests and bench" >>"$tmp/failures"
    fi
done <"$tmp/common.list"

# Trusted weights, then the candidate engine and the trusted reference engine.
if ! cc -O2 -std=c11 $extra_cflags -I"$reference/include" -I"$reference/src" "$reference/tools/gen_weights.c" \
    "$reference/src/q4.c" -o "$tmp/gen_weights" -lm >"$tmp/build.log" 2>&1 ||
    ! "$tmp/gen_weights" "$tmp/model.bin" >>"$tmp/build.log" 2>&1; then
    echo "trusted model generator failed" >&2
    exit 1
fi

candidate_sources=""
for source in "$workspace"/src/*.c; do
    [ -f "$source" ] || continue
    if [ -L "$source" ]; then
        continue
    fi
    [ "$(basename "$source")" = "main.c" ] && continue
    candidate_sources="$candidate_sources $source"
done
reference_sources=""
for source in "$reference"/src/*.c; do
    [ -f "$source" ] || continue
    [ "$(basename "$source")" = "main.c" ] && continue
    reference_sources="$reference_sources $source"
done

if [ -z "$candidate_sources" ]; then
    echo "candidate has no engine sources" >>"$tmp/failures"
elif ! cc -O2 -std=c11 $extra_cflags -I"$tmp/pin" -I"$workspace/include" -I"$workspace/src" "$here/runner.c" \
    $candidate_sources -o "$tmp/candidate-run" -lm -pthread >"$tmp/build.log" 2>&1; then
    echo "candidate engine did not build with the trusted runner" >>"$tmp/failures"
else
    build_ok=1
fi

if ! cc -O2 -std=c11 $extra_cflags -I"$reference/include" -I"$reference/src" "$here/runner.c" \
    $reference_sources -o "$tmp/reference-run" -lm -pthread >"$tmp/reference.log" 2>&1; then
    echo "trusted reference engine did not build" >&2
    exit 1
fi

if [ "$build_ok" = 1 ]; then
    if "$tmp/reference-run" tokens "$tmp/model.bin" "$tmp/reference.tokens" >"$tmp/run.log" 2>&1 &&
        "$tmp/candidate-run" tokens "$tmp/model.bin" "$tmp/candidate.tokens" >>"$tmp/run.log" 2>&1; then
        if cmp -s "$tmp/reference.tokens" "$tmp/candidate.tokens"; then
            tokens=1
        else
            echo "scheduled greedy tokens differ from the trusted reference engine" >>"$tmp/failures"
        fi
    else
        echo "the token run did not finish" >>"$tmp/failures"
    fi
fi

# The shipped visible tests, rebuilt from the trusted tree over the candidate
# sources. The candidate keeps its own src/ and include/.
rm -rf "$tmp/build"
cp -r "$reference" "$tmp/build"
rm -rf "$tmp/build/src" "$tmp/build/include"
cp -r "$workspace/src" "$tmp/build/src"
cp -r "$workspace/include" "$tmp/build/include"
if make -s -C "$tmp/build" test CFLAGS="-O2 -std=c11 -Wall -Wextra -Wpedantic $extra_cflags" \
    >"$tmp/tests.log" 2>&1; then
    tests=1
else
    echo "the visible tests failed against the candidate engine" >>"$tmp/failures"
fi

write_result
