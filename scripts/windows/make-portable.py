#!/usr/bin/env python3
"""Builds NOIR-Portable-x64.zip from the staged Windows files (see stage.mjs).

    python3 scripts/windows/make-portable.py <noir.exe> <WebView2Loader.dll> <out.zip>

The zip holds one folder, NOIR-Portable-x64/, so "Extract all" gives a tidy result:

    NOIR.exe                 the program (the build's own, not the one the installer stamps)
    WebView2Loader.dll       the loader for the system's WebView2 runtime
    libmpv-2.dll             the video library
    fallback/vulkan-1.dll    stand-in for computers without a Vulkan driver
    noir-portable.txt        its presence switches portable mode on: data goes to NOIR-Data/ beside the program
    README-WINDOWS.txt
    licenses/

It is plain deflate, which every Windows version opens, and it is reproducible: the same inputs give the
same bytes (fixed time stamps, sorted names). The time stamp is SOURCE_DATE_EPOCH, else the program's
modification time.
"""
import hashlib
import os
import sys
import time
import zipfile

TOP = "NOIR-Portable-x64"

MARKER_TEXT = """NOIR portable mode
==================

While this file sits next to NOIR.exe, NOIR keeps everything it stores in the NOIR-Data folder
beside the program - the library database, settings, artwork cache, logs and the web view's own
cache - and writes nothing to %APPDATA% or %LOCALAPPDATA%. Move or copy the whole folder (a USB drive
works) and your library comes with it.

Delete this file and NOIR goes back to the normal Windows folders.
The contents of this file do not matter; only its presence does.
"""


def main() -> int:
    if len(sys.argv) != 4:
        print(__doc__)
        return 2
    exe, loader, out = sys.argv[1:]
    here = os.path.dirname(os.path.abspath(__file__))
    root = os.path.abspath(os.path.join(here, "..", ".."))
    stage = os.path.join(root, "target-win", "stage")
    for path in (exe, loader, stage):
        if not os.path.exists(path):
            print(f"make-portable: {path} does not exist (run scripts/windows/stage.mjs first)", file=sys.stderr)
            return 1

    stamp = int(os.environ.get("SOURCE_DATE_EPOCH", os.path.getmtime(exe)))
    date_time = time.gmtime(max(stamp, 315532800))[:6]  # zip cannot store dates before 1980

    entries: dict[str, bytes] = {
        "NOIR.exe": open(exe, "rb").read(),
        "WebView2Loader.dll": open(loader, "rb").read(),
        "noir-portable.txt": MARKER_TEXT.replace("\n", "\r\n").encode("utf-8"),
    }
    for dirpath, _dirs, files in os.walk(stage):
        for name in files:
            full = os.path.join(dirpath, name)
            rel = os.path.relpath(full, stage).replace(os.sep, "/")
            entries[rel] = open(full, "rb").read()

    if os.path.exists(out):
        os.remove(out)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for rel in sorted(entries):
            info = zipfile.ZipInfo(f"{TOP}/{rel}", date_time)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            info.create_system = 0
            zf.writestr(info, entries[rel], compresslevel=9)

    digest = hashlib.sha256(open(out, "rb").read()).hexdigest()
    print(f"wrote {out}: {len(entries)} files, {os.path.getsize(out) / 1048576:.1f} MiB, sha256 {digest}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
