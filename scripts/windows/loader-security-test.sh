#!/usr/bin/env bash
# Checks, under Wine, that NOIR's Windows DLL loading cannot be hijacked.
#
#   scripts/windows/loader-security-test.sh <self-contained libmpv-2.dll> [<libmpv-2.dll that needs companion DLLs> [<a short video>]]
#
# The second argument is optional. Scenarios 8-10 need a libmpv that imports from companion DLLs the
# way the shared builds of mpv do (FFmpeg, libass, GCC's runtime). When none is given, a SYNTHETIC one
# is built from scripts/windows/loader-test/needs-companions.c: it imports a function from each of the
# four companions and plays nothing. The scenarios test NOIR's loader, which only reads the import
# table and asks Windows to resolve it, so the stand-in exercises exactly that; the output says
# plainly when it is the stand-in that was used. Pass an empty second argument to give a video third.
#
# For every scenario it runs win_loader_probe.exe (the loader NOIR itself uses) in a fresh process,
# with decoy DLLs planted where Windows' default search would find them, and passes only when the
# right libmpv is the one that loads and no decoy was mapped into the process. The evidence is Wine's
# loader trace (WINEDEBUG=+loaddll lists every module the loader maps, even one whose load then fails)
# plus a marker file the decoy's initialiser writes when it runs. Two *controls* load the same decoys
# the unsafe way (plain LoadLibrary, no guard) and must be hijacked: that proves each planting really
# works in this environment, so a pass of the real scenarios is not an empty pass.
#
# Wine implements the Windows loader's search rules; a Windows computer has not been used for this.
set -u
cd "$(dirname "$0")/../.."
here="$PWD"
# shellcheck disable=SC1091
source scripts/windows/cross-env.sh

real="${1:-${NOIR_LIBMPV_REAL:-}}"
shared="${2:-${NOIR_LIBMPV_SHARED:-}}"
video="${3:-${NOIR_TEST_VIDEO:-}}"
if [ -z "$real" ] || [ ! -f "$real" ]; then
  echo "usage: $0 <self-contained libmpv-2.dll> [<libmpv-2.dll that needs companion DLLs> [<a short video>]]" >&2
  exit 2
fi

log="$CARGO_TARGET_DIR/loader-security.log"
: >"$log"
cargo build -q -p noir-core --example win_loader_probe 2>>"$log" || { echo "cannot build the probe"; cat "$log"; exit 2; }
probe="$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/debug/examples/win_loader_probe.exe"

work="$(mktemp -d)"
display_file="$work/display"
Xvfb -displayfd 3 -screen 0 1024x768x24 -nolisten tcp 3>"$display_file" >/dev/null 2>&1 &
xvfb=$!
prefix="${NOIR_WINEPREFIX:-$HOME/.noir-wineprefix}"
sysvk="$prefix/drive_c/windows/system32/vulkan-1.dll"
# The Vulkan scenarios pretend this computer has no Vulkan loader by moving Wine's aside; put it back, always.
show_vulkan() { if [ -f "$sysvk.hidden-by-noir-test" ]; then mv -f "$sysvk.hidden-by-noir-test" "$sysvk"; fi; }
hide_vulkan() { if [ -f "$sysvk" ]; then mv -f "$sysvk" "$sysvk.hidden-by-noir-test"; fi; }
show_vulkan   # (undoes an earlier run that was killed half way)
trap 'show_vulkan; kill "$xvfb" 2>/dev/null; rm -rf "$work"' EXIT
for _ in $(seq 1 50); do [ -s "$display_file" ] && break; sleep 0.1; done
export DISPLAY=":$(head -n1 "$display_file")"

win() { printf 'Z:%s' "${1//\//\\}"; }       # a Linux path as Wine sees it

# the decoy: one tiny DLL, copied under whatever name a scenario wants to hijack
x86_64-w64-mingw32-gcc -O2 -s -shared -nostdlib -Wl,--entry=DllMain -o "$work/decoy.dll" \
  scripts/windows/loader-test/decoy.c -lkernel32 || { echo "cannot build the decoy"; exit 2; }

# scenarios 8-10: a libmpv that needs companion DLLs (given, or a synthetic one built here)
synthetic=0
if [ -z "$shared" ] || [ ! -f "$shared" ]; then
  stand="$work/needs-companions"; mkdir -p "$stand"
  for spec in avcodec-61:avcodec_version avformat-61:avformat_version libass-9:ass_library_version libgcc_s_seh-1:_Unwind_Resume; do
    lib="${spec%%:*}"; fn="${spec##*:}"
    printf 'LIBRARY %s.dll\nEXPORTS\n%s\n' "$lib" "$fn" >"$stand/$lib.def"
    x86_64-w64-mingw32-dlltool -d "$stand/$lib.def" -l "$stand/lib$lib.dll.a" \
      || { echo "cannot make the import library for $lib"; exit 2; }
  done
  x86_64-w64-mingw32-gcc -O2 -s -shared -nostdlib -Wl,--entry=DllMain -Wl,--no-seh -o "$stand/libmpv-2.dll" \
    scripts/windows/loader-test/needs-companions.c "$stand"/lib*.dll.a \
    || { echo "cannot build the companion-needing stand-in"; exit 2; }
  # prove it really imports all four before any scenario relies on that
  imports="$(x86_64-w64-mingw32-objdump -p "$stand/libmpv-2.dll" | grep -a 'DLL Name:')"
  for lib in avcodec-61 avformat-61 libass-9 libgcc_s_seh-1; do
    grep -q "$lib.dll" <<<"$imports" || { echo "the stand-in does not import $lib.dll"; exit 2; }
  done
  shared="$stand/libmpv-2.dll"; synthetic=1
fi

passed=0; failed=0
verdict() { # verdict <name> <ok: 0|1> <evidence>
  if [ "$2" -eq 0 ]; then passed=$((passed+1)); echo "PASS  $1"; else failed=$((failed+1)); echo "FAIL  $1"; fi
  [ -n "${3:-}" ] && echo "        $3"
  echo "[$1] ok=$2 $3" >>"$log"
}

# a fresh "installation": app/ holds the program, cwd/ and path/ are where an attacker plants files
fresh() {
  rm -rf "$work/app" "$work/cwd" "$work/path" "$work/elsewhere"
  mkdir -p "$work/app" "$work/cwd" "$work/path" "$work/elsewhere"
  cp "$probe" "$work/app/noir-probe.exe"
}
run() { # run <env assignments...> -- <probe args...>   (output in $out, status in $rc)
  local envs=()
  while [ "$1" != "--" ]; do envs+=("$1"); shift; done; shift
  out="$(env WINEDEBUG=+loaddll "${envs[@]}" "$here/scripts/windows/wine-run.sh" "$(win "$work/app/noir-probe.exe")" "$@" 2>&1)"; rc=$?
  { echo "--- run: ${envs[*]} -- $*"; echo "$out"; echo "(exit $rc)"; } >>"$log"
}
marker() { [ -e "$1/decoy-loaded.txt" ] && echo "DECOY RAN in $1" || echo "no decoy ran"; }
# Wine writes paths with doubled backslashes; turn them into slashes so they are easy to match
norm() { sed 's#\\\\#/#g' <<<"$out"; }
# did the loader map any module from the planted folder named $1 (cwd or path)?
mapped_from() { norm | grep -aqE "trace:loaddll:[a-z_]+ Loaded L\"[^\"]*/$1/"; }
mapped_list() { norm | grep -aoE "Loaded L\"[^\"]*/$1/[^\"]*\"" | head -3 | tr '\n' ' '; }
# nothing from the planted folders was mapped, and no decoy initialiser ran
clean() { ! mapped_from cwd && ! mapped_from path && [ ! -e "$work/cwd/decoy-loaded.txt" ] && [ ! -e "$work/path/decoy-loaded.txt" ]; }

# 1 --------------------------------------------------------------------------------------------
fresh; cp "$real" "$work/app/libmpv-2.dll"
run NOIR_X=1 -- --report libmpv-2.dll
if [ $rc -eq 0 ] && grep -q "LOADED from .*app.libmpv-2.dll" <<<"$out"; then verdict "libmpv in NOIR's folder loads" 0 "$(grep 'libmpv: LOADED' <<<"$out")"; else verdict "libmpv in NOIR's folder loads" 1 "$out"; fi

# 2 --------------------------------------------------------------------------------------------
fresh; cp "$work/decoy.dll" "$work/cwd/libmpv-2.dll"
run NOIR_X=1 -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 1 ] && clean && grep -q "FAILED" <<<"$out"; then
  verdict "a libmpv-2.dll planted in the current folder is never loaded" 0 "nothing mapped from the planted folder, $(marker "$work/cwd"); $(grep 'libmpv: FAILED' <<<"$out" | cut -c1-150)"
else verdict "a libmpv-2.dll planted in the current folder is never loaded" 1 "$out"; fi

# 3 --------------------------------------------------------------------------------------------
fresh; cp "$work/decoy.dll" "$work/path/libmpv-2.dll"
run NOIR_X=1 -- --path-prepend "$(win "$work/path")"
if [ $rc -eq 1 ] && clean; then
  verdict "a libmpv-2.dll planted in a PATH folder is never loaded" 0 "nothing mapped from the PATH folder, $(marker "$work/path")"
else verdict "a libmpv-2.dll planted in a PATH folder is never loaded" 1 "$out"; fi

# 4 control: the same plant, loaded the unsafe way, IS hijacked ---------------------------------
fresh; cp "$work/decoy.dll" "$work/cwd/libmpv-2.dll"
run NOIR_X=1 -- --no-harden --chdir "$(win "$work/cwd")" --naive libmpv-2.dll
if [ -e "$work/cwd/decoy-loaded.txt" ] && mapped_from cwd; then verdict "CONTROL: plain LoadLibrary does load a decoy from the current folder" 0 "$(mapped_list cwd)and $(marker "$work/cwd") (so scenario 2 is a real test)"
else verdict "CONTROL: plain LoadLibrary does load a decoy from the current folder" 1 "$out"; fi

# 4b control: the same for a PATH folder
fresh; cp "$work/decoy.dll" "$work/path/libmpv-2.dll"
run NOIR_X=1 -- --no-harden --path-prepend "$(win "$work/path")" --naive libmpv-2.dll
if [ -e "$work/path/decoy-loaded.txt" ] && mapped_from path; then verdict "CONTROL: plain LoadLibrary does load a decoy from a PATH folder" 0 "$(mapped_list path)and $(marker "$work/path") (so scenario 3 is a real test)"
else verdict "CONTROL: plain LoadLibrary does load a decoy from a PATH folder" 1 "$(norm | grep -a 'PROBE\|libmpv' | head -5)"; fi

# 5 --------------------------------------------------------------------------------------------
fresh; cp "$real" "$work/app/custom-mpv.dll"; cp "$work/decoy.dll" "$work/cwd/custom-mpv.dll"
run NOIR_LIBMPV=custom-mpv.dll -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 0 ] && grep -q "LOADED from .*app.custom-mpv.dll" <<<"$out" && clean; then
  verdict "a relative NOIR_LIBMPV means NOIR's folder, never the current folder" 0 "$(grep 'libmpv: LOADED' <<<"$out"); nothing mapped from the current folder"
else verdict "a relative NOIR_LIBMPV means NOIR's folder, never the current folder" 1 "$out"; fi

# 6 --------------------------------------------------------------------------------------------
fresh; cp "$real" "$work/elsewhere/mpv-build.dll"
run NOIR_LIBMPV="$(win "$work/elsewhere/mpv-build.dll")" -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 0 ] && grep -q "LOADED from .*elsewhere.mpv-build.dll" <<<"$out"; then verdict "an absolute NOIR_LIBMPV is used where it points" 0 "$(grep 'libmpv: LOADED' <<<"$out")"
else verdict "an absolute NOIR_LIBMPV is used where it points" 1 "$out"; fi

# 7 --------------------------------------------------------------------------------------------
fresh
run NOIR_X=1 -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 1 ] && grep -q "none of libmpv-2.dll" <<<"$out" && grep -q "reinstall\|Reinstalling" <<<"$out"; then
  verdict "no libmpv at all: says where it looked and what to do" 0 "$(grep 'libmpv: FAILED' <<<"$out" | cut -c1-200)"
else verdict "no libmpv at all: says where it looked and what to do" 1 "$out"; fi

# 8 --------------------------------------------------------------------------------------------
if [ -n "$shared" ] && [ -f "$shared" ]; then
  if [ "$synthetic" -eq 1 ]; then echo "NOTE  scenarios 8-10 use the synthetic companion-needing library (scripts/windows/loader-test/needs-companions.c), not a real libmpv"; fi
  fresh; cp "$shared" "$work/app/libmpv-2.dll"
  run NOIR_X=1 -- --chdir "$(win "$work/cwd")"
  if [ $rc -eq 1 ] && grep -q "avcodec-61.dll" <<<"$out" && grep -q "libgcc_s_seh-1.dll" <<<"$out"; then
    verdict "a libmpv that needs companion DLLs: the message names the missing ones" 0 "$(grep 'libmpv: FAILED' <<<"$out" | cut -c1-260)"
  else verdict "a libmpv that needs companion DLLs: the message names the missing ones" 1 "$out"; fi

  # 9 companions planted where the default search reads them: must not be picked up
  fresh; cp "$shared" "$work/app/libmpv-2.dll"
  for dll in avcodec-61 libgcc_s_seh-1 avformat-61 libass-9; do cp "$work/decoy.dll" "$work/cwd/$dll.dll"; cp "$work/decoy.dll" "$work/path/$dll.dll"; done
  run NOIR_X=1 -- --chdir "$(win "$work/cwd")" --path-prepend "$(win "$work/path")"
  if [ $rc -eq 1 ] && clean && grep -q "avcodec-61.dll" <<<"$out"; then
    verdict "decoy companion DLLs in the current folder and PATH are never loaded" 0 "nothing mapped from either folder; the message still reports them missing"
  else verdict "decoy companion DLLs in the current folder and PATH are never loaded" 1 "$out"; fi

  # 10 control: without the guard the very same plant is picked up
  rm -f "$work/cwd/decoy-loaded.txt" "$work/path/decoy-loaded.txt"
  run NOIR_X=1 -- --no-harden --chdir "$(win "$work/cwd")" --naive "$(win "$work/app/libmpv-2.dll")"
  if mapped_from cwd || mapped_from path; then
    verdict "CONTROL: without the guard a decoy companion DLL is mapped into the process" 0 "$(mapped_list cwd)$(mapped_list path)(so scenario 9 is a real test)"
  else verdict "CONTROL: without the guard a decoy companion DLL is mapped into the process" 1 "$(norm | grep -a "PROBE\|avcodec" | head -5)"; fi
else
  echo "SKIP  scenarios 8-10 (no libmpv that needs companion DLLs)"
fi

# ---- Vulkan: libmpv imports vulkan-1.dll, which only a graphics driver provides ---------------------
bash scripts/windows/vulkan-stub/build.sh "$work/stub" >>"$log" 2>&1 || { echo "cannot build the Vulkan stand-in"; exit 2; }
# Wine: no builtin Vulkan loader either. ("n" = a real file only; "d" would disable the name altogether,
# a native stand-in included, which is not what a Windows computer without a Vulkan driver does.)
NOVK='WINEDLLOVERRIDES=mscoree,mshtml=;vulkan-1=n'

# V1
fresh; cp "$real" "$work/app/libmpv-2.dll"; hide_vulkan
run "$NOVK" -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 1 ] && grep -q "vulkan-1.dll" <<<"$out"; then verdict "no Vulkan on this computer and no stand-in: the message names vulkan-1.dll" 0 "$(grep 'libmpv: FAILED' <<<"$out" | cut -c1-230)"
else verdict "no Vulkan on this computer and no stand-in: the message names vulkan-1.dll" 1 "$(norm | grep -a 'PROBE' | head -5)"; fi

# V2
fresh; cp "$real" "$work/app/libmpv-2.dll"; mkdir "$work/app/fallback"; cp "$work/stub/vulkan-1.dll" "$work/app/fallback/"
run "$NOVK" -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 0 ] && norm | grep -aqE 'Loaded L"[^"]*/app/fallback/vulkan-1.dll'; then verdict "no Vulkan on this computer: the stand-in in NOIR's fallback folder lets libmpv load" 0 "$(grep 'libmpv: LOADED' <<<"$out"); stand-in mapped from app\\fallback"
else verdict "no Vulkan on this computer: the stand-in in NOIR's fallback folder lets libmpv load" 1 "$(norm | grep -a 'PROBE\|vulkan' | head -6)"; fi

# V4 (same state): a decoy vulkan-1.dll in the current folder and on PATH loses to the stand-in
cp "$work/decoy.dll" "$work/cwd/vulkan-1.dll"; cp "$work/decoy.dll" "$work/path/vulkan-1.dll"
run "$NOVK" -- --chdir "$(win "$work/cwd")" --path-prepend "$(win "$work/path")"
if [ $rc -eq 0 ] && clean && norm | grep -aqE 'Loaded L"[^"]*/app/fallback/vulkan-1.dll'; then verdict "a decoy vulkan-1.dll in the current folder or on PATH is never used" 0 "libmpv loaded with the stand-in; nothing mapped from either planted folder"
else verdict "a decoy vulkan-1.dll in the current folder or on PATH is never used" 1 "$(norm | grep -a 'PROBE\|vulkan' | head -6)"; fi

# V3: a computer that does have a Vulkan loader never gets the stand-in
show_vulkan
fresh; cp "$real" "$work/app/libmpv-2.dll"; mkdir "$work/app/fallback"; cp "$work/stub/vulkan-1.dll" "$work/app/fallback/"
run NOIR_X=1 -- --chdir "$(win "$work/cwd")"
if [ $rc -eq 0 ] && ! norm | grep -aqE 'Loaded L"[^"]*/app/fallback/vulkan-1.dll'; then verdict "a computer with its own Vulkan loader never gets the stand-in" 0 "$(grep 'libmpv: LOADED' <<<"$out"); $(norm | grep -aoE 'Loaded L"[^"]*vulkan-1.dll"[^:]*: [a-z]*' | head -1)"
else verdict "a computer with its own Vulkan loader never gets the stand-in" 1 "$(norm | grep -a 'PROBE\|vulkan' | head -6)"; fi

# V5: real video through libmpv, drawn into pictures and served over loopback, with the stand-in doing the Vulkan job
if [ -n "$video" ] && [ -f "$video" ]; then
  hide_vulkan
  fresh; cp "$real" "$work/app/libmpv-2.dll"; mkdir "$work/app/fallback"; cp "$work/stub/vulkan-1.dll" "$work/app/fallback/"
  cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/debug/examples/stream_probe.exe" "$work/app/stream_probe.exe" 2>/dev/null \
    || { cargo build -q -p noir-core --example stream_probe 2>>"$log"; cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/debug/examples/stream_probe.exe" "$work/app/stream_probe.exe"; }
  cp "$video" "$work/app/clip.${video##*.}"
  out="$(env WINEDEBUG=+loaddll "$NOVK" "$here/scripts/windows/wine-run.sh" "$(win "$work/app/stream_probe.exe")" "$(win "$work/app/libmpv-2.dll")" "$(win "$work/app/clip.${video##*.}")" 4 2>&1)"; rc=$?
  { echo "--- video probe without Vulkan"; echo "$out"; echo "(exit $rc)"; } >>"$log"
  if [ $rc -eq 0 ] && grep -q "PROBE PASSED" <<<"$out" && norm | grep -aqE 'Loaded L"[^"]*/app/fallback/vulkan-1.dll'; then
    verdict "real video is drawn by libmpv and served as pictures on a computer with no Vulkan (stand-in in use)" 0 "$(grep -a 'PROBE PASSED' <<<"$out")"
  else verdict "real video is drawn by libmpv and served as pictures on a computer with no Vulkan (stand-in in use)" 1 "$(grep -a 'PROBE\|FAIL' <<<"$out" | tail -n 8)"; fi
  show_vulkan
else
  echo "SKIP  video playback without Vulkan (no video file given)"
fi

echo
echo "loader security: $passed passed, $failed failed (log: $log)"
[ "$failed" -eq 0 ]
