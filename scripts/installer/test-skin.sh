#!/usr/bin/env bash
# Builds a throw-away installer with the stock Modern UI pages and the noirskin plugin, runs it under Wine on a
# private X display, and photographs every page (the Next button is pressed with xdotool). A look at the skin without
# the whole product around it. Output: <out>/page-N.png and <out>/dump.txt (the window tree of the last page).
#
#   scripts/installer/test-skin.sh <out-dir>
set -eu
cd "$(dirname "$0")/../.."
out="${1:?usage: test-skin.sh <out-dir>}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
plugins="$PWD/target-win/installer/plugins/x86-unicode"
[ -f "$plugins/noirskin.dll" ] || { echo "build the plugin first: scripts/installer/build-plugin.sh" >&2; exit 2; }
makensis -V2 -DPLUGINS="$plugins" -DOUT="$out/skin-test.exe" scripts/installer/test/skin-test.nsi

# shellcheck source=scripts/installer/lib.sh
. "$PWD/scripts/installer/lib.sh"
noir_display_start 1024x768
trap 'noir_wine_stop; noir_display_stop' EXIT
[ -d "$NOIR_WINEPREFIX" ] || noir_wine wineboot --init >/dev/null 2>&1
rm -f "$NOIR_WINEPREFIX/drive_c/users/"*"/Temp/skin-dump.txt"
noir_wine "$out/skin-test.exe" >"$out/wine.log" 2>&1 &
wid="$(noir_wait_window 'NOIR Setup' 150)" || { echo "the installer window never appeared" >&2; exit 1; }
sleep 3
for n in 1 2 3 4; do
  noir_shot "$out/page-$n.png"
  noir_press "$wid" Return   # presses the default button: Next / Install / Finish
  sleep 5
done
cp "$NOIR_WINEPREFIX/drive_c/users/"*"/Temp/skin-dump.txt" "$out/dump.txt" 2>/dev/null || true

# the uninstaller (written into the temporary folder by the installer above)
rm -f "$NOIR_WINEPREFIX/drive_c/users/"*"/Temp/skin-undump.txt"
noir_wine "$NOIR_WINEPREFIX/drive_c/users/"*"/Temp/noir-skin-test/uninstall.exe" >"$out/wine-un.log" 2>&1 &
wid="$(noir_wait_window 'NOIR Uninstall' 150)" || { echo "the uninstaller window never appeared" >&2; exit 1; }
sleep 3
for n in 1 2; do
  noir_shot "$out/uninstall-$n.png"
  noir_press "$wid" Return
  sleep 5
done
cp "$NOIR_WINEPREFIX/drive_c/users/"*"/Temp/skin-undump.txt" "$out/undump.txt" 2>/dev/null || true
echo "pictures in $out"
