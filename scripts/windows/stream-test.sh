#!/usr/bin/env bash
# The picture of the Windows player, with the Windows engine, in a real browser engine.
#
#   scripts/windows/stream-test.sh [<libmpv-2.dll>]        (default: vendor/windows/libmpv-2.dll)
#
# Under Wine this runs `stream_probe.exe` (built for x86_64-pc-windows-gnu from the same Rust code as
# noir.exe: the hardened DLL search, libmpv's render thread, the loopback picture server) with the
# libmpv-2.dll that NOIR ships, playing a real video. Chromium on Linux (the engine family WebView2 is
# built on) then does what the player page does: it fetches the pictures over Wine's Winsock, paints
# them on a canvas with the page's own code, and the test reads the canvas pixels back.
#
# Not shown by this: Windows' own window system, WebView2 itself, a real graphics driver, Windows'
# hardware decoders. The `tests/stream` suite is the same one that runs against the Linux libmpv.
set -u
cd "$(dirname "$0")/../.."
here="$PWD"
# shellcheck disable=SC1091
source scripts/windows/cross-env.sh

dll="${1:-$here/vendor/windows/libmpv-2.dll}"
[ -f "$dll" ] || { echo "no such libmpv: $dll" >&2; exit 2; }
win() { printf 'Z:%s' "${1//\//\\}"; }

log="$CARGO_TARGET_DIR/stream-test.log"
echo "building stream_probe.exe for Windows ..."
cargo build -q -p noir-core --example stream_probe >"$log" 2>&1 || { echo "cannot build the probe"; tail -30 "$log"; exit 2; }
exe="$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/debug/examples/stream_probe.exe"
[ -f "$exe" ] || { echo "the probe was not built: $exe" >&2; exit 2; }

# the test harness starts the program through Wine, and gives it Windows-style paths
unset CARGO_BUILD_TARGET CARGO_TARGET_DIR RUSTFLAGS
export NOIR_STREAM_WINE=1
export NOIR_STREAM_PROBE="$here/scripts/windows/wine-run.sh $(win "$exe")"
export NOIR_STREAM_LIBMPV="$(win "$dll")"
echo "libmpv: $dll"
echo "probe:  $exe (under Wine)"
exec node --test --test-concurrency=1 --test-timeout=240000 tests/stream/*.test.mjs
