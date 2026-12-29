#!/usr/bin/env bash
# Runs a Windows program under Wine with a small, clean environment.
#
#   scripts/windows/wine-run.sh program.exe [arguments...]
#
# Why not just `wine program.exe`: Wine aborts ("free(): invalid pointer") when the environment it
# inherits is very large, as it is in some sandboxes and CI systems. This starts it with only what it
# needs. Variables beginning NOIR_ or RUST_ are passed on (tests use them); DISPLAY must be set when the
# program opens a window (start Xvfb first).
#
# Text: with no LANG at all Wine reads the program's arguments as ASCII, so a path with Arabic or accented letters
# reaches a Windows program as junk. A test that needs such a path sets NOIR_WINE_LANG (for instance C.UTF-8), which is
# handed to Wine as LANG and LC_ALL; without it nothing changes.
set -u
passthrough=()
lang=()
[ -n "${NOIR_WINE_LANG:-}" ] && lang=("LANG=$NOIR_WINE_LANG" "LC_ALL=$NOIR_WINE_LANG")
while IFS='=' read -r name value; do
  case "$name" in
    NOIR_*|RUST_*) passthrough+=("$name=$value") ;;
  esac
done < <(env)
exec env -i \
  PATH=/usr/local/bin:/usr/bin:/bin \
  HOME="${HOME:-/root}" \
  DISPLAY="${DISPLAY:-}" \
  WINEPREFIX="${NOIR_WINEPREFIX:-${HOME:-/root}/.noir-wineprefix}" \
  WINEDEBUG="${WINEDEBUG:--all}" \
  WINEDLLOVERRIDES="${WINEDLLOVERRIDES:-mscoree,mshtml=}" \
  "${lang[@]}" \
  "${passthrough[@]}" \
  "$(command -v wine64 || command -v wine)" "$@"
