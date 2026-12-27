#!/usr/bin/env python3
"""Builds the NOIR guide: ONE self-contained HTML file.

    python3 scripts/guide/build-guide.py [out.html]

The source is assets/guide/index.src.html. This script fills in what it names with {{...}}:

    {{logo}}, {{favicon}}   the NOIR icon from src-tauri/icons, as data: addresses
    {{shot:1}} ... {{shot:5}}   the five real pictures taken in NOIR (assets/screenshots, listed in
                            installer-shots.json), scaled to 1200 x 750 and stored as WebP
    {{script-hash}}         the Content-Security-Policy hash of the page's one inline script

so the page needs nothing from outside: no web fonts, no files next to it, no network. The policy it carries
(default-src 'none', images from data: only, the one script by hash) makes the browser refuse anything else.

Default output: target-win/stage/guide/index.html, where scripts/windows/stage.mjs expects it (the installer and
the portable zip are both made from that folder).
"""
import base64
import hashlib
import io
import json
import os
import re
import sys

from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
SRC = os.path.join(ROOT, "assets", "guide", "index.src.html")
SHOTS = os.path.join(ROOT, "assets", "screenshots")
ICONS = os.path.join(ROOT, "src-tauri", "icons")
SHOT_SIZE = (1200, 750)  # the shots are 1440 x 900: the same 16:10 shape


def data_uri(mime: str, raw: bytes) -> str:
    return f"data:{mime};base64," + base64.b64encode(raw).decode("ascii")


def png_file(name: str) -> str:
    with open(os.path.join(ICONS, name), "rb") as f:
        return data_uri("image/png", f.read())


def shot(index: int, files: list) -> str:
    path = os.path.join(SHOTS, files[index - 1])
    img = Image.open(path).convert("RGB")
    if img.size != (1440, 900):
        raise SystemExit(f"build-guide: {path} is {img.size}, expected 1440 x 900")
    img = img.resize(SHOT_SIZE, Image.LANCZOS)
    buf = io.BytesIO()
    img.save(buf, "WEBP", quality=84, method=6)
    return data_uri("image/webp", buf.getvalue())


def main() -> int:
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "target-win", "stage", "guide", "index.html")
    with open(SRC, encoding="utf-8") as f:
        html = f.read()

    # the comment that explains the source file does not belong in the built one
    html = re.sub(r"<!--.*?-->\n", "<!-- NOIR guide. Built by scripts/guide/build-guide.py from assets/guide/index.src.html. -->\n", html, count=1, flags=re.S)

    with open(os.path.join(SHOTS, "installer-shots.json"), encoding="utf-8") as f:
        files = [p["file"] for p in json.load(f)["pictures"]]
    if len(files) != 5:
        raise SystemExit(f"build-guide: expected 5 pictures in installer-shots.json, found {len(files)}")

    html = html.replace("{{logo}}", png_file("128x128.png")).replace("{{favicon}}", png_file("32x32.png"))
    for i in range(1, 6):
        html = html.replace("{{shot:%d}}" % i, shot(i, files))

    scripts = re.findall(r"<script>(.*?)</script>", html, flags=re.S)
    if len(scripts) != 1:
        raise SystemExit(f"build-guide: expected exactly one inline script, found {len(scripts)}")
    digest = base64.b64encode(hashlib.sha256(scripts[0].encode("utf-8")).digest()).decode("ascii")
    html = html.replace("{{script-hash}}", f"'sha256-{digest}'")

    left = re.findall(r"\{\{[^}]*\}\}", html)
    if left:
        raise SystemExit(f"build-guide: placeholders left over: {sorted(set(left))}")

    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(html)
    size = os.path.getsize(out)
    print(f"wrote {out}: {size / 1024:.0f} KiB, sha256 {hashlib.sha256(html.encode('utf-8')).hexdigest()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
