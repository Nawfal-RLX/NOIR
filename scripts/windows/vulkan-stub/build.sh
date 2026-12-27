#!/usr/bin/env bash
# Builds fallback/vulkan-1.dll (see vulkan-1.c).   scripts/windows/vulkan-stub/build.sh <output dir>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${1:?usage: build.sh <output dir>}"
mkdir -p "$out"
res="$(mktemp --suffix=.o)"
trap 'rm -f "$res"' EXIT
x86_64-w64-mingw32-windres --target=pe-x86-64 -i "$here/vulkan-1.rc" -o "$res"
x86_64-w64-mingw32-gcc -O2 -s -shared -nostdlib -Wl,--entry=DllMain -Wl,--no-seh \
  -o "$out/vulkan-1.dll" "$here/vulkan-1.c" "$res"
echo "built $out/vulkan-1.dll ($(stat -c %s "$out/vulkan-1.dll") bytes)"
