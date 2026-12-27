#!/usr/bin/env bash
# Runs the real NOIR installer and uninstaller under Wine, page by page, on a private X display, and photographs
# every page (the installer window only, cropped from the screen). It also checks what each step must have done.
#
#   scripts/installer/test-pages.sh <NOIR-Setup-x64.exe> <output-dir>
#
# The pictures are what a person sees at 100 % scale. They are Wine's rendering, not Windows': the title bar is
# Wine's (the dark title bar of Windows 10/11 is requested through DWM, which Wine ignores), fonts differ, and
# WebView2 is declared "present" in the test prefix by a stand-in registry key because the real one cannot run
# under Wine.
set -u
cd "$(dirname "$0")/../.."
installer="${1:?usage: test-pages.sh <installer.exe> <output-dir>}"
out="${2:?usage: test-pages.sh <installer.exe> <output-dir>}"
[[ "$installer" == /* ]] || installer="$PWD/$installer"
mkdir -p "$out"
[[ "$out" == /* ]] || out="$(cd "$out" && pwd)"
# shellcheck source=scripts/installer/lib.sh
. "$PWD/scripts/installer/lib.sh"

pass=0
fail=0
log="$out/test-pages.log"
: >"$log"
note() { echo "$*" | tee -a "$log"; }
ok() { pass=$((pass + 1)); note "  ok    $1"; }
bad() { fail=$((fail + 1)); note "  FAIL  $1"; }

noir_display_start 1024x768
trap 'noir_wine_stop; noir_display_stop' EXIT

# a computer that never had NOIR
noir_wine_stop
rm -rf "$NOIR_WINEPREFIX"
noir_wine wineboot --init >>"$log" 2>&1
drive_c="$NOIR_WINEPREFIX/drive_c"
user="$(ls "$drive_c/users" | grep -v '^Public$' | head -n1)"
appdata="$drive_c/users/$user/AppData/Roaming"
localappdata="$drive_c/users/$user/AppData/Local"
startmenu="$appdata/Microsoft/Windows/Start Menu/Programs"
inst="$localappdata/NOIR"
noir_wine reg add 'HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' /v pv /d '131.0.2903.112' /f >>"$log" 2>&1

# shoot <name> <window id>: the window cropped out of the screen
shoot() {
  local name="$1" wid="$2" geo
  noir_shot "$out/full.png"
  geo="$(xwininfo -id "$wid" | awk '/Absolute upper-left X/{x=$4} /Absolute upper-left Y/{y=$4} /Width/{w=$2} /Height/{h=$2} END{print x, y, w, h}')"
  python3 -I - "$out/full.png" "$out/$name.png" $geo <<'PY'
import sys
from PIL import Image
src, dst, x, y, w, h = sys.argv[1], sys.argv[2], *map(int, sys.argv[3:7])
Image.open(src).crop((max(x, 0), max(y, 0), x + w, y + h)).save(dst)
PY
  rm -f "$out/full.png"
}

# step <name> <key> <seconds to wait after the key>: photograph the page that is up, then press the key
step() {
  shoot "$1" "$wid"
  [ -n "${2:-}" ] && noir_press "$wid" "$2"
  sleep "${3:-3}"
}

# click <window id> <x> <y>: a left click at a point of the window, in design pixels (the window is the client area
# and the scale is 100 %, so one design pixel is one screen pixel)
click() {
  local wid="$1" x="$2" y="$3" ox oy
  read -r ox oy < <(xwininfo -id "$wid" | awk '/Absolute upper-left X/{x=$4} /Absolute upper-left Y/{y=$4} END{print x, y}')
  xdotool mousemove $((ox + x)) $((oy + y)) click 1
}
check_file() { if [ -e "$2" ]; then ok "$1"; else bad "$1 ($2)"; fi; }
check_gone() { if [ ! -e "$2" ]; then ok "$1"; else bad "$1 ($2 is still there)"; fi; }

note "== 1. the installer, page by page"
noir_wine "$installer" >"$out/wine-install.log" 2>&1 &
wid="$(noir_wait_window 'NOIR Setup' 180)" || { bad "the installer window never appeared"; exit 1; }
ok "the installer window opens (title: $(xdotool getwindowname "$wid"))"
sleep 4
geo="$(xwininfo -id "$wid" | awk '/Width/{w=$2} /Height/{h=$2} END{print w "x" h}')"
if [ "$geo" = "660x500" ]; then ok "the window is 660 x 500 at 100 % scale"; else bad "the window is 660 x 500 (got $geo)"; fi

step 01-welcome Return
for n in 1 2 3 4; do step "0$((n + 1))-showcase-$n" Return; done
step 06-showcase-5 ""
# the round buttons of a showcase page press the window's Back and Next: back to page 4, forward to page 5
click "$wid" 508 38; sleep 2; shoot 07-showcase-4-by-round-previous "$wid"
click "$wid" 552 38; sleep 2; shoot 08-showcase-5-by-round-next "$wid"
noir_press "$wid" Return   # Next: the install folder
sleep 3
step 09-folder "" 0
noir_press "$wid" Return   # Install
sleep 3
shoot 10-installing "$wid"
for _ in $(seq 1 240); do [ -e "$inst/uninstall.exe" ] && break; sleep 1; done
sleep 10
step 11-install-complete Return 4   # Next, to the finish page
step 12-finish ""                    # "Launch NOIR" and "Create desktop shortcut" are ticked
noir_press "$wid" Return             # Finish
for _ in $(seq 1 60); do ls "$appdata"/noir/logs/* >/dev/null 2>&1 && break; sleep 1; done
sleep 2

check_file "installed: noir.exe" "$inst/noir.exe"
check_file "installed: libmpv-2.dll" "$inst/libmpv-2.dll"
check_file "installed: uninstall.exe" "$inst/uninstall.exe"
check_file "installed: guide/index.html (the finish page's link target)" "$inst/guide/index.html"
check_file "installed: installer/header.png (the uninstaller's header picture)" "$inst/installer/header.png"
check_file "Start-menu shortcut" "$startmenu/NOIR.lnk"
check_file "desktop shortcut (ticked on the finish page)" "$drive_c/users/$user/Desktop/NOIR.lnk"
# "Launch NOIR" starts the program through Tauri's RunAsUser helper, which needs the Windows shell (explorer.exe).
# The Wine session here has none, so the launch itself cannot be tested; it is reported, not counted as a failure.
if ls "$appdata"/noir/logs/* >/dev/null 2>&1; then
  ok "Launch NOIR started the program (its log file exists)"
else
  note "  n/a   Launch NOIR: the launcher needs the Windows shell, which this Wine session does not have (not tested)"
fi
noir_wine_stop

# the user's data, as a library would have left it
mkdir -p "$appdata/noir" "$localappdata/noir/cache/artwork"
echo "my library" >"$appdata/noir/library-marker.txt"
echo "poster" >"$localappdata/noir/cache/artwork/poster-marker.jpg"

note ""
note "== 2. the uninstaller, page by page: the box stays unticked, so the data stays"
noir_wine "$inst/uninstall.exe" >"$out/wine-uninstall.log" 2>&1 &
wid="$(noir_wait_window 'NOIR Uninstall' 120)" || { bad "the uninstaller window never appeared"; exit 1; }
ok "the uninstaller window opens (title: $(xdotool getwindowname "$wid"))"
sleep 4
step 13-uninstall-confirm Return 6
step 14-uninstall-done Return 3
for _ in $(seq 1 60); do [ ! -e "$inst/noir.exe" ] && break; sleep 1; done
noir_wine_stop
check_gone "uninstalled: noir.exe is gone" "$inst/noir.exe"
check_gone "uninstalled: the install folder's guide is gone" "$inst/guide"
check_gone "uninstalled: Start-menu shortcut removed" "$startmenu/NOIR.lnk"
check_gone "uninstalled: desktop shortcut removed" "$drive_c/users/$user/Desktop/NOIR.lnk"
check_file "data kept: the library folder (%APPDATA%\\noir)" "$appdata/noir/library-marker.txt"
check_file "data kept: the artwork cache (%LOCALAPPDATA%\\noir)" "$localappdata/noir/cache/artwork/poster-marker.jpg"

note ""
note "== 3. the uninstaller with \"Delete the application data\" ticked"
noir_wine "$installer" /S >>"$log" 2>&1
noir_wine_stop
check_file "reinstalled silently (noir.exe)" "$inst/noir.exe"
check_file "the library marker survived the reinstall" "$appdata/noir/library-marker.txt"
noir_wine "$inst/uninstall.exe" >"$out/wine-uninstall2.log" 2>&1 &
wid="$(noir_wait_window 'NOIR Uninstall' 120)" || { bad "the uninstaller window never appeared"; exit 1; }
sleep 4
click "$wid" 40 208                    # the check box
sleep 1
shoot 15-uninstall-confirm-ticked "$wid"
noir_press "$wid" Return               # Uninstall
for _ in $(seq 1 60); do [ ! -e "$inst/noir.exe" ] && break; sleep 1; done
sleep 4
noir_wine_stop
check_gone "uninstalled again: noir.exe is gone" "$inst/noir.exe"
check_gone "data deleted: the library folder (%APPDATA%\\noir)" "$appdata/noir"
check_gone "data deleted: the artwork cache folder (%LOCALAPPDATA%\\noir)" "$localappdata/noir"

note ""
note "pages: $pass checks passed, $fail failed; pictures are in $out"
[ "$fail" -eq 0 ]
