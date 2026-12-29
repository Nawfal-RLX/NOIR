#!/usr/bin/env bash
# Runs NOIR's Rust tests for Windows (x86_64-pc-windows-gnu) under Wine, on a private X server.
#
#   scripts/windows/wine-test.sh [cargo test arguments...]
#   scripts/windows/wine-test.sh -p noir-core --lib
#   scripts/windows/wine-test.sh -p noir-core --lib -- playback::
#
# Set NOIR_LIBMPV to a Windows libmpv-2.dll (a Linux path is fine; it is turned into a Wine path)
# to run the playback tests against the real library. The full output is kept in
# target-win/wine-test.log; a summary of the failures is printed at the end.
set -u
cd "$(dirname "$0")/../.."
# shellcheck disable=SC1091
source scripts/windows/cross-env.sh

if [ -n "${NOIR_LIBMPV:-}" ] && [[ "$NOIR_LIBMPV" == /* ]]; then
  export NOIR_LIBMPV="Z:${NOIR_LIBMPV//\//\\}"
fi
if [ "$#" -eq 0 ]; then set -- -p noir-core --lib; fi

mkdir -p "$CARGO_TARGET_DIR"
log="$CARGO_TARGET_DIR/wine-test.log"
display_file="$(mktemp)"
Xvfb -displayfd 3 -screen 0 1600x900x24 -nolisten tcp 3>"$display_file" >/dev/null 2>&1 &
xvfb=$!
trap 'kill "$xvfb" 2>/dev/null; rm -f "$display_file"' EXIT
for _ in $(seq 1 50); do [ -s "$display_file" ] && break; sleep 0.1; done
export DISPLAY=":$(head -n1 "$display_file")"
export RUST_BACKTRACE="${RUST_BACKTRACE:-0}"

# Windows has no ffmpeg here, so the playback tests use the clips the Linux run made (run
# `cargo test -p noir-core --lib playback::` natively once to create them), unless NOIR_TEST_CLIPS says otherwise.
if [ -z "${NOIR_TEST_CLIPS:-}" ] && [ -s /tmp/noir-playback-test-clips-v1/rich.mkv ]; then
  export NOIR_TEST_CLIPS='Z:\tmp\noir-playback-test-clips-v1'
fi

echo "wine-test: $(date +%T) display=$DISPLAY libmpv=${NOIR_LIBMPV:-<default lookup>}"
cargo test "$@" >"$log" 2>&1
rc=$?
grep -aE '^test result:|^running ' "$log" || true
if grep -aq ' FAILED$' "$log"; then
  echo "--- failed tests ---"
  grep -aE '^test .* FAILED$' "$log" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/' | sort
fi
echo "wine-test: finished rc=$rc (full log: $log)"
exit "$rc"
