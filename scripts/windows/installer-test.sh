#!/usr/bin/env bash
# Runs the Windows installer (and the portable zip) under Wine in a fresh, private Wine prefix and
# checks what a user would rely on: files in place, the entry in "Apps & features", shortcuts, an
# upgrade that keeps the user's data, and an uninstall that cleans up — and, only on request, deletes
# the data.
#
#   scripts/windows/installer-test.sh <NOIR-Setup-x64.exe> [<NOIR-Portable-x64.zip>]
#
# NOIR_BUILT_EXE names the noir.exe the installer and the zip were made from (default: the build's own, in
# target-win/x86_64-pc-windows-gnu/release/). `tauri bundle` stamps the bundle type into the program it finds there, so
# when the zip was made from a copy taken before bundling, give that copy: the installed program must then differ from it
# by the stamp only, and the zip's NOIR.exe must be it exactly.
#
# This script checks the installer's FILES and LOGIC through its silent switches. The pages (what a person sees) are
# photographed and checked by scripts/installer/test-pages.sh.
#
# What this proves and what it does not: Wine runs NSIS installers faithfully, so the file layout, the
# registry entries, the upgrade/uninstall logic and the command-line switches are exercised for real.
# It is not Windows: the WebView2 download, UAC, SmartScreen and the Explorer shell (pinning,
# notifications) are not. WebView2 is declared "already installed" in the test prefix with a clearly
# named stub key, because the real runtime cannot run under Wine.
#
# The full log is kept in target-win/installer-test.log.
set -u
cd "$(dirname "$0")/../.."
installer="${1:?usage: installer-test.sh <installer.exe> [<portable.zip>]}"
portable="${2:-}"
[[ "$installer" == /* ]] || installer="$PWD/$installer"
[ -n "$portable" ] && [[ "$portable" != /* ]] && portable="$PWD/$portable"

export NOIR_WINEPREFIX="${NOIR_INSTALLER_PREFIX:-$HOME/.noir-installer-prefix}"
log="$PWD/target-win/installer-test.log"
mkdir -p "$PWD/target-win"
: >"$log"
wine="$PWD/scripts/windows/wine-run.sh"
# The NSIS uninstaller copies itself away, starts the copy and returns at once; the copy goes on deleting after
# "noir.exe is gone". Waiting for the first sign of progress and then ending the Wine session cut it short on a busy
# machine, so wait until no Wine process of this test's prefix is left (wineserver -w returns when the last has ended).
wait_idle() {
  env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$HOME" WINEPREFIX="$NOIR_WINEPREFIX" WINEDEBUG=-all \
    timeout 180 wineserver -w >/dev/null 2>&1 || true
}

display_file="$(mktemp)"
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$display_file" >/dev/null 2>&1 &
xvfb=$!
cleanup() {
  "$wine" wineboot -e >/dev/null 2>&1 || true
  kill "$xvfb" 2>/dev/null || true
  rm -f "$display_file"
}
trap cleanup EXIT
for _ in $(seq 1 50); do [ -s "$display_file" ] && break; sleep 0.1; done
export DISPLAY=":$(head -n1 "$display_file")"

pass=0
fail=0
note() { echo "$*" | tee -a "$log"; }
ok() { pass=$((pass + 1)); note "  ok    $1"; }
bad() { fail=$((fail + 1)); note "  FAIL  $1"; }
check() { # check "description" command...
  local what="$1"
  shift
  if "$@" >>"$log" 2>&1; then ok "$what"; else bad "$what"; fi
}
sha() { sha256sum "$1" | cut -d' ' -f1; }
reg_value() { # reg_value <key> <value name>  → value text
  "$wine" reg query "$1" /v "$2" 2>>"$log" | tr -d '\r' | awk -v n="$2" '$1 == n { $1=""; $2=""; sub(/^ +/, ""); print; exit }'
}
reg_has_key() { "$wine" reg query "$1" >/dev/null 2>&1; }

# ── a fresh prefix, like a computer that never had NOIR ─────────────────────────────────────────
note "== fresh Wine prefix: $NOIR_WINEPREFIX"
"$wine" wineboot -e >/dev/null 2>&1 || true
rm -rf "$NOIR_WINEPREFIX"
"$wine" wineboot --init >>"$log" 2>&1
drive_c="$NOIR_WINEPREFIX/drive_c"
user="$(ls "$drive_c/users" | grep -v '^Public$' | head -n1)"
appdata="$drive_c/users/$user/AppData/Roaming"
localappdata="$drive_c/users/$user/AppData/Local"
startmenu="$appdata/Microsoft/Windows/Start Menu/Programs"
desktop="$drive_c/users/$user/Desktop"
inst="$localappdata/NOIR"
uninst_key='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\NOIR'
note "   user=$user  install dir=$inst"

# WebView2 cannot run under Wine. The installer asks the registry whether it is there; tell it so.
"$wine" reg add 'HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' \
  /v pv /d '131.0.2903.112' /f >>"$log" 2>&1
note "   (test prefix declares WebView2 131.0.2903.112 as present — a stand-in key, not a real runtime)"

lock_dll_sha="$(python3 -I -c "import json;print(json.load(open('vendor/windows/libmpv.lock.json'))['dllSha256'])")"
built_exe="${NOIR_BUILT_EXE:-target-win/x86_64-pc-windows-gnu/release/noir.exe}"
[ -f "$built_exe" ] || { echo "installer-test: $built_exe does not exist (set NOIR_BUILT_EXE)" >&2; exit 2; }

# ── 1. silent install ───────────────────────────────────────────────────────────────────────────
note ""
note "== 1. silent install (NOIR-Setup /S)"
"$wine" "$installer" /S >>"$log" 2>&1
rc=$?
[ "$rc" -eq 0 ] && ok "installer exits 0" || bad "installer exits 0 (got $rc)"
"$wine" wineboot -e >/dev/null 2>&1 || true
for f in noir.exe libmpv-2.dll WebView2Loader.dll fallback/vulkan-1.dll README-WINDOWS.txt uninstall.exe \
  guide/index.html installer/header.png licenses/NOIR-LICENSE.txt licenses/LGPL-2.1.txt licenses/libmpv-NOTICE.txt licenses/THIRD-PARTY-NOTICES.txt; do
  check "installed: $f" test -s "$inst/$f"
done
check "the installed guide is the real page (the finish page links to it)" grep -q "The NOIR guide" "$inst/guide/index.html"
[ -f "$inst/libmpv-2.dll" ] && [ "$(sha "$inst/libmpv-2.dll")" = "$lock_dll_sha" ] \
  && ok "libmpv-2.dll is byte-identical to the locked build" || bad "libmpv-2.dll is byte-identical to the locked build"
# Tauri's bundler stamps the bundle type ("nsis") into the program: three bytes differ, nothing else.
if [ -f "$inst/noir.exe" ] && [ "$(stat -c %s "$inst/noir.exe")" = "$(stat -c %s "$built_exe")" ]; then
  diff_bytes="$(cmp -l "$inst/noir.exe" "$built_exe" | wc -l)"
  [ "$diff_bytes" -le 3 ] && ok "noir.exe is the build (only the $diff_bytes-byte bundle-type stamp differs)" \
    || bad "noir.exe is the build ($diff_bytes bytes differ)"
else
  bad "noir.exe is the build (missing or a different size)"
fi
[ "$(reg_value "$uninst_key" DisplayName)" = "NOIR" ] && ok "Apps & features: DisplayName = NOIR" || bad "Apps & features: DisplayName = NOIR"
[ "$(reg_value "$uninst_key" DisplayVersion)" = "1.0.0" ] && ok "Apps & features: DisplayVersion = 1.0.0" || bad "Apps & features: DisplayVersion = 1.0.0"
[ "$(reg_value "$uninst_key" Publisher)" = "NOIR" ] && ok "Apps & features: Publisher = NOIR" || bad "Apps & features: Publisher = NOIR"
reg_value "$uninst_key" UninstallString | grep -qi 'AppData\\Local\\NOIR\\uninstall.exe' \
  && ok "Apps & features: UninstallString points into the install folder" || bad "Apps & features: UninstallString points into the install folder"
check "Start-menu shortcut NOIR.lnk" test -f "$startmenu/NOIR.lnk"
check "no Program Files install (per-user)" test ! -e "$drive_c/Program Files/NOIR"

# ── 2. the user's data is not part of the install ───────────────────────────────────────────────
note ""
note "== 2. user data survives an upgrade"
mkdir -p "$appdata/noir" "$localappdata/noir/cache/artwork"
echo "my library" >"$appdata/noir/noir.db"
echo "poster" >"$localappdata/noir/cache/artwork/poster.jpg"
# damage the installed files so a real re-install has something to repair
printf 'tampered' >"$inst/libmpv-2.dll"
rm -f "$inst/README-WINDOWS.txt"
"$wine" "$installer" /S >>"$log" 2>&1
rc=$?
[ "$rc" -eq 0 ] && ok "second install over the first exits 0" || bad "second install over the first exits 0 (got $rc)"
"$wine" wineboot -e >/dev/null 2>&1 || true
[ "$(sha "$inst/libmpv-2.dll")" = "$lock_dll_sha" ] && ok "damaged libmpv-2.dll was replaced" || bad "damaged libmpv-2.dll was replaced"
check "missing README-WINDOWS.txt was put back" test -s "$inst/README-WINDOWS.txt"
[ "$(cat "$appdata/noir/noir.db" 2>/dev/null)" = "my library" ] && ok "library database untouched" || bad "library database untouched"
check "artwork cache untouched" test -f "$localappdata/noir/cache/artwork/poster.jpg"
[ "$(reg_value "$uninst_key" DisplayVersion)" = "1.0.0" ] && ok "still exactly one Apps & features entry (version 1.0.0)" || bad "still exactly one Apps & features entry"

# ── 3. uninstall keeps the data by default ──────────────────────────────────────────────────────
note ""
note "== 3. silent uninstall (uninstall.exe /S) keeps the data"
"$wine" "$inst/uninstall.exe" /S >>"$log" 2>&1
rc=$?
[ "$rc" -eq 0 ] && ok "uninstaller exits 0" || bad "uninstaller exits 0 (got $rc)"
# the NSIS uninstaller copies itself away and exits at once; wait for the copy to finish
wait_idle
"$wine" wineboot -e >/dev/null 2>&1 || true
check "noir.exe removed" test ! -e "$inst/noir.exe"
check "libmpv-2.dll removed" test ! -e "$inst/libmpv-2.dll"
check "licenses folder removed" test ! -e "$inst/licenses"
check "guide folder removed" test ! -e "$inst/guide"
check "install folder removed" test ! -e "$inst"
check "Start-menu shortcut removed" test ! -e "$startmenu/NOIR.lnk"
reg_has_key "$uninst_key" && bad "Apps & features entry removed" || ok "Apps & features entry removed"
[ "$(cat "$appdata/noir/noir.db" 2>/dev/null)" = "my library" ] && ok "library database kept" || bad "library database kept"
check "artwork cache kept" test -f "$localappdata/noir/cache/artwork/poster.jpg"

# ── 4. uninstall that also deletes the data ─────────────────────────────────────────────────────
note ""
note "== 4. uninstall with /DELETEAPPDATA removes the data too"
"$wine" "$installer" /S >>"$log" 2>&1
"$wine" wineboot -e >/dev/null 2>&1 || true
mkdir -p "$localappdata/app.noir.desktop/EBWebView"
echo x >"$localappdata/app.noir.desktop/EBWebView/cache"
"$wine" "$inst/uninstall.exe" /S /DELETEAPPDATA >>"$log" 2>&1
wait_idle
"$wine" wineboot -e >/dev/null 2>&1 || true
check "install folder removed" test ! -e "$inst"
check "library folder (%APPDATA%\\noir) removed" test ! -e "$appdata/noir"
check "artwork cache (%LOCALAPPDATA%\\noir) removed" test ! -e "$localappdata/noir"
check "web-view cache (%LOCALAPPDATA%\\app.noir.desktop) removed" test ! -e "$localappdata/app.noir.desktop"

# ── 5. portable zip ─────────────────────────────────────────────────────────────────────────────
if [ -n "$portable" ]; then
  note ""
  note "== 5. portable zip"
  work="$(mktemp -d)"
  python3 -I - "$portable" "$work" <<'PY' >>"$log" 2>&1
import sys, zipfile
zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])
PY
  p="$work/NOIR-Portable-x64"
  # start from a computer with no NOIR data, whatever the earlier sections left behind
  rm -rf "${appdata:?}/noir" "${localappdata:?}/noir"
  check "zip has one top folder, NOIR-Portable-x64/" test -d "$p"
  for f in NOIR.exe WebView2Loader.dll libmpv-2.dll fallback/vulkan-1.dll noir-portable.txt README-WINDOWS.txt \
    guide/index.html licenses/NOIR-LICENSE.txt licenses/LGPL-2.1.txt licenses/libmpv-NOTICE.txt licenses/THIRD-PARTY-NOTICES.txt; do
    check "zip has $f" test -s "$p/$f"
  done
  [ "$(sha "$p/libmpv-2.dll")" = "$lock_dll_sha" ] && ok "zip libmpv-2.dll matches the locked build" || bad "zip libmpv-2.dll matches the locked build"
  [ "$(sha "$p/NOIR.exe")" = "$(sha "$built_exe")" ] && ok "zip NOIR.exe is exactly the build" || bad "zip NOIR.exe is exactly the build"
  # run it from the unzipped folder: the engine starts before the window, so even though Wine cannot
  # run WebView2 the program shows where it keeps its data
  (cd "$p" && timeout 40 "$wine" ./NOIR.exe >>"$log" 2>&1) || true
  "$wine" wineboot -e >/dev/null 2>&1 || true
  check "portable run created NOIR-Data/data/noir.db beside the program" test -s "$p/NOIR-Data/data/noir.db"
  check "portable run wrote its log beside the program" bash -c "ls '$p'/NOIR-Data/data/logs/* >/dev/null 2>&1"
  check "portable run wrote nothing to %APPDATA%\\noir" test ! -e "$appdata/noir"
  check "portable run wrote nothing to %LOCALAPPDATA%\\noir" test ! -e "$localappdata/noir"
  grep -ah "where NOIR keeps its data" "$p"/NOIR-Data/data/logs/* 2>/dev/null | tail -n1 | tee -a "$log" | grep -q "portable mode" \
    && ok "the log says it runs in portable mode" || bad "the log says it runs in portable mode"
  rm -rf "$work"
fi

note ""
note "installer test: $pass passed, $fail failed   (log: target-win/installer-test.log)"
[ "$fail" -eq 0 ]
