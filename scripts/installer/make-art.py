#!/usr/bin/env python3
"""Makes the pictures the Windows installer shows, into target-win/installer/art/.

    python3 scripts/installer/make-art.py [out-dir]

What goes in:
  * assets/branding/noir-icon-source.png, the official NOIR logo. It is only ever scaled (in one go, both ways by
    the same factor) and placed; it is never recoloured, cropped, stretched or redrawn.
  * assets/screenshots/shot-*.png, the real screenshots of the application (scripts/dev/installer-shots.mjs).
    They are only scaled down to the size the picture pages show them at, twice over (for sharp text), and saved.
  * the typeface of the application (Archivo, from node_modules/@fontsource-variable/archivo; needs the Python
    packages fonttools and brotli). Without it the wordmark falls back to a font of the system.

What comes out (all of it generated; nothing here is committed, `npm run installer:art` makes it again):
  sidebar.png      440 x 888   the welcome / finish / uninstall sidebar, drawn by the plugin at 220 x 444
  header.png       400 x 88    logo + wordmark for the top of the other pages, drawn at 200 x 44 (transparent)
  sidebar.bmp      164 x 314   the same sidebar as the stock Modern UI bitmap (Tauri's `sidebarImage`)
  header.bmp       150 x 57    the same header as the stock Modern UI bitmap (Tauri's `headerImage`)
  showcase-N.png   960 x 600   the five "A look inside NOIR" pictures, drawn at 480 x 300
  art.json         what was made from what (sizes, sha-256 of the sources)
"""
import hashlib
import json
import os
import sys

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
OUT = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else os.path.join(ROOT, "target-win", "installer", "art")
os.makedirs(OUT, exist_ok=True)

BG = (0x09, 0x09, 0x10)
ACCENT = (0x7C, 0x3A, 0xED)
ACCENT_T = (0xA7, 0x8B, 0xFA)
TEXT = (0xF1, 0xEE, 0xFB)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


# ---- fonts -------------------------------------------------------------------------------------------------------
_font_cache = {}


def archivo(weight, size):
    """Archivo at `weight`, cut from the variable font the application ships; a system font if that is not possible."""
    key = (weight, size)
    if key in _font_cache:
        return _font_cache[key]
    path = os.path.join(OUT, f".archivo-{weight}.ttf")
    if not os.path.exists(path):
        src = os.path.join(ROOT, "node_modules", "@fontsource-variable", "archivo", "files", "archivo-latin-wght-normal.woff2")
        try:
            from fontTools.ttLib import TTFont
            from fontTools.varLib import instancer

            font = instancer.instantiateVariableFont(TTFont(src), {"wght": weight})
            font.flavor = None
            font.save(path)
        except Exception as e:  # noqa: BLE001 - any failure means "use a system font"
            print(f"  (Archivo not available: {e}; using a system font)")
            path = None
    if path is None:
        for fallback in ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"):
            if os.path.exists(fallback):
                path = fallback
                break
    f = ImageFont.truetype(path, size)
    _font_cache[key] = f
    return f


def spaced_text(draw, xy, text, font, fill, spacing, anchor="la"):
    """Text with letter spacing (PIL has none): each letter placed by its advance plus `spacing`. Returns the width."""
    x, y = xy
    widths = [draw.textlength(ch, font=font) for ch in text]
    total = sum(widths) + spacing * (len(text) - 1)
    if anchor[0] == "m":
        x -= total / 2
    elif anchor[0] == "r":
        x -= total
    for ch, w in zip(text, widths):
        draw.text((x, y), ch, font=font, fill=fill, anchor="l" + anchor[1])
        x += w + spacing
    return total


# ---- the logo ----------------------------------------------------------------------------------------------------
LOGO_PATH = os.path.join(ROOT, "assets", "branding", "noir-icon-source.png")
LOGO = Image.open(LOGO_PATH).convert("RGBA")


def logo(size):
    """The official logo scaled to size x size, nothing else."""
    return LOGO.resize((size, size), Image.LANCZOS)


# ---- gradients ---------------------------------------------------------------------------------------------------
def vertical_gradient(w, h, stops):
    """stops: [(position 0..1, (r,g,b))...]"""
    ys = np.linspace(0, 1, h)
    out = np.zeros((h, w, 3), dtype=np.float32)
    for c in range(3):
        out[:, :, c] = np.interp(ys, [p for p, _ in stops], [col[c] for _, col in stops])[:, None]
    return Image.fromarray(out.astype(np.uint8), "RGB")


def glow(w, h, cx, cy, radius, color, strength):
    """A soft radial glow as an RGBA layer (alpha falls off smoothly to nothing at `radius`)."""
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    d = np.sqrt((xx - cx) ** 2 + (yy - cy) ** 2) / radius
    a = np.clip(1.0 - d, 0.0, 1.0) ** 2.2 * strength
    layer = np.zeros((h, w, 4), dtype=np.uint8)
    layer[:, :, 0], layer[:, :, 1], layer[:, :, 2] = color
    layer[:, :, 3] = (a * 255).astype(np.uint8)
    return Image.fromarray(layer, "RGBA")


def stripes(w, h, gap, alpha_top, alpha_bottom, color=(255, 255, 255)):
    """Fine diagonal lines (the same device as the artwork of the demo library), fading from top to bottom."""
    layer = Image.new("RGBA", (w, h), color + (0,))
    d = ImageDraw.Draw(layer)
    for x in range(-h, w + h, gap):
        d.line([(x, 0), (x + h, h)], fill=color + (255,), width=max(1, gap // 12))
    mask = np.linspace(alpha_top, alpha_bottom, h, dtype=np.float32)[:, None] * np.ones((1, w), dtype=np.float32)
    a = np.array(layer.split()[3], dtype=np.float32) / 255.0 * mask
    layer.putalpha(Image.fromarray((a * 255).astype(np.uint8), "L"))
    return layer


# ---- the sidebar -------------------------------------------------------------------------------------------------
def draw_sidebar(w, h):
    """The welcome / finish / uninstall sidebar at w x h (any size; the layout follows the width)."""
    u = w / 220.0  # one design pixel
    img = vertical_gradient(w, h, [(0.0, (0x1C, 0x11, 0x44)), (0.38, (0x12, 0x0C, 0x30)), (1.0, (0x08, 0x08, 0x0F))]).convert("RGBA")
    img.alpha_composite(glow(w, h, w * 0.5, h * 0.2, w * 1.0, (124, 58, 237), 0.55))
    img.alpha_composite(glow(w, h, w * 0.05, h * 1.02, w * 1.15, (79, 70, 229), 0.30))
    img.alpha_composite(stripes(w, h, max(6, int(20 * u)), 0.07, 0.0))
    # the logo, with a soft purple halo behind it
    size = int(112 * u)
    lx, ly = (w - size) // 2, int(52 * u)
    halo = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    halo.alpha_composite(glow(w, h, w / 2, ly + size / 2, size * 0.95, (139, 92, 246), 0.65))
    img.alpha_composite(halo)
    img.alpha_composite(logo(size), (lx, ly))
    d = ImageDraw.Draw(img)
    # NOIR / MEDIA LIBRARY
    spaced_text(d, (w / 2, ly + size + 34 * u), "NOIR", archivo(700, max(8, int(31 * u))), TEXT, 10 * u, "mm")
    spaced_text(d, (w / 2, ly + size + 62 * u), "MEDIA LIBRARY", archivo(600, max(6, int(10 * u))), ACCENT_T, 3.6 * u, "mm")
    d.line([(w / 2 - 14 * u, ly + size + 82 * u), (w / 2 + 14 * u, ly + size + 82 * u)], fill=ACCENT + (255,), width=max(1, int(2 * u)))
    return img.convert("RGB")


# ---- the header --------------------------------------------------------------------------------------------------
def draw_header(scale=2, background=None):
    """Logo + wordmark for the top of the pages: 200 x 44 design pixels at `scale`, transparent (or on `background`)."""
    w, h = 200 * scale, 44 * scale
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0) if background is None else background + (255,))
    s = scale
    size = 40 * s
    img.alpha_composite(logo(size), (0, 2 * s))
    d = ImageDraw.Draw(img)
    spaced_text(d, (52 * s, 22 * s), "NOIR", archivo(700, 19 * s), TEXT, 5.5 * s, "lm")
    spaced_text(d, (53 * s, 34 * s), "MEDIA LIBRARY", archivo(600, int(8.5 * s)), ACCENT_T, 2.4 * s, "lm")
    return img


# ---- the picture pages -------------------------------------------------------------------------------------------
SHOTS = [
    "shot-1-home.png",
    "shot-2-library.png",
    "shot-3-season.png",
    "shot-4-episodes.png",
    "shot-5-player.png",
]


def save_bmp(img, path):
    img.convert("RGB").save(path, "BMP")


def main():
    made = {"sources": {}, "files": {}}
    made["sources"]["assets/branding/noir-icon-source.png"] = sha256(LOGO_PATH)

    side = draw_sidebar(440, 888)
    side.save(os.path.join(OUT, "sidebar.png"), optimize=True)
    made["files"]["sidebar.png"] = list(side.size)
    sb = draw_sidebar(164, 314)
    save_bmp(sb, os.path.join(OUT, "sidebar.bmp"))
    made["files"]["sidebar.bmp"] = list(sb.size)

    head = draw_header(2)
    head.save(os.path.join(OUT, "header.png"), optimize=True)
    made["files"]["header.png"] = list(head.size)
    # the stock header bitmap: the 200 x 44 art, shrunk to the 150 px the bitmap is wide, on the window colour
    hb = Image.new("RGB", (150, 57), BG)
    art = draw_header(4, background=BG).resize((150, 33), Image.LANCZOS)
    hb.paste(art, (0, 12))
    save_bmp(hb, os.path.join(OUT, "header.bmp"))
    made["files"]["header.bmp"] = list(hb.size)

    for i, name in enumerate(SHOTS, start=1):
        src = os.path.join(ROOT, "assets", "screenshots", name)
        shot = Image.open(src).convert("RGB")
        made["sources"][f"assets/screenshots/{name}"] = sha256(src)
        pic = shot.resize((960, 600), Image.LANCZOS)
        dst = os.path.join(OUT, f"showcase-{i}.png")
        pic.save(dst, optimize=True)
        made["files"][f"showcase-{i}.png"] = list(pic.size)

    with open(os.path.join(OUT, "art.json"), "w") as f:
        json.dump(made, f, indent=2)
    for name, size in made["files"].items():
        print(f"  {name:18s} {size[0]} x {size[1]}  {os.path.getsize(os.path.join(OUT, name)):>8,} bytes")


if __name__ == "__main__":
    main()
