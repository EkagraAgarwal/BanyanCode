#!/bin/sh
# BanyanCode launcher for installs whose dependency scripts did not run.
#
# npm 11 blocks lifecycle scripts unless the package is allow-listed, and Bun
# and pnpm skip them by default, so bin/banyancode.exe is still this script on
# machines that never ran postinstall.mjs. Resolve the platform binary the same
# way postinstall does (one place for the glibc/musl, AVX2 and Windows-ARM64
# rules), then exec it so arguments, stdio and the exit code pass through.
# Resolving writes nothing, so a root-owned global prefix is fine.
set -u

self=$0
case $self in
  */*) ;;
  *) self=$(command -v "$self") || exit 1 ;;
esac
# npm links the command from the global bin directory on POSIX; follow the
# symlink back to the package so the sibling postinstall.mjs is found.
while [ -L "$self" ]; do
  link=$(readlink "$self") || break
  case $link in
    /*) self=$link ;;
    *) self=$(dirname "$self")/$link ;;
  esac
done
bin=$(CDPATH= cd -P "$(dirname "$self")" && pwd) || exit 1
package=$(dirname "$bin")

if [ ! -f "$package/postinstall.mjs" ]; then
  echo "BanyanCode: $package/postinstall.mjs is missing; reinstall the banyancode package." >&2
  exit 1
fi
if command -v node >/dev/null 2>&1; then
  runtime=node
elif command -v bun >/dev/null 2>&1; then
  runtime=bun
else
  echo "BanyanCode: Node.js is required to resolve the platform binary; install Node.js and retry." >&2
  exit 1
fi

binary=$("$runtime" "$package/postinstall.mjs" --print-binary) || exit $?
if [ -z "$binary" ]; then
  echo "BanyanCode: no platform binary is installed; reinstall with optional dependencies enabled: npm install -g banyancode" >&2
  exit 1
fi

exec "$binary" "$@"
