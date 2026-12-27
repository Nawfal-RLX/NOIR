#!/usr/bin/env bash
# Builds the noirskin NSIS plugin (32-bit Unicode, the installer stub is 32-bit) with MinGW-w64 into
# target-win/installer/plugins/x86-unicode/noirskin.dll. Needs: i686-w64-mingw32-gcc (Debian/Ubuntu: gcc-mingw-w64-i686).
set -eu
cd "$(dirname "$0")/../.."
out="target-win/installer/plugins/x86-unicode"
mkdir -p "$out"
i686-w64-mingw32-gcc -O2 -Wall -Wextra -Wno-unused-function -Wno-unused-parameter -shared -static-libgcc \
  -o "$out/noirskin.dll" scripts/installer/noirskin/noirskin.c \
  -luser32 -lgdi32 -lkernel32 -lcomctl32 -Wl,--kill-at -s
echo "built $out/noirskin.dll ($(stat -c %s "$out/noirskin.dll") bytes)"
