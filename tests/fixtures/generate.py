#!/usr/bin/env python3
"""Builds the fictional test catalog: `catalog.json` and its artwork in `art/`.

Everything here is invented. The titles, plots and pictures exist so that tests,
demos and screenshots can run against a mock provider server without touching the
real TMDB / AniList and without putting anybody's artwork in the repository. None
of it is ever shipped inside the application or read by it.

    python3 tests/fixtures/generate.py

The outputs are committed, so running this is only needed when the catalog changes.
Requires Pillow.
"""
from __future__ import annotations

import hashlib
import json
import os
import random
import textwrap

from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
ART = os.path.join(HERE, "art")
FONT = "/usr/share/fonts/opentype/inter/InterDisplay-ExtraBold.otf"
FONT_FALLBACK = "/usr/share/fonts/truetype/dejavu/DejaVuSansCondensed-Bold.ttf"


def font(size: int) -> ImageFont.FreeTypeFont:
    for path in (FONT, FONT_FALLBACK):
        if os.path.exists(path):
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


def slug(title: str) -> str:
    return "".join(c.lower() if c.isalnum() else "-" for c in title).strip("-").replace("--", "-")


# --------------------------------------------------------------------------------------
# Artwork
# --------------------------------------------------------------------------------------

def hex_rgb(h: str) -> tuple[int, int, int]:
    h = h.lstrip("#")
    return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)


def gradient(size: tuple[int, int], top: str, bottom: str) -> Image.Image:
    w, h = size
    a, b = hex_rgb(top), hex_rgb(bottom)
    img = Image.new("RGB", size)
    px = img.load()
    for y in range(h):
        t = y / max(1, h - 1)
        row = tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))
        for x in range(w):
            px[x, y] = row
    return img


def decorate(img: Image.Image, accent: str, seed: str) -> Image.Image:
    """Slatted light and one large disc: enough to tell the titles apart at a glance."""
    rnd = random.Random(seed)
    w, h = img.size
    over = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(over)
    r, g, b = hex_rgb(accent)
    # the disc
    radius = int(min(w, h) * rnd.uniform(0.28, 0.42))
    cx, cy = int(w * rnd.uniform(0.55, 0.85)), int(h * rnd.uniform(0.18, 0.4))
    d.ellipse((cx - radius, cy - radius, cx + radius, cy + radius), fill=(r, g, b, 70))
    # slats
    step = max(26, w // 14)
    for i in range(-h, w + h, step):
        d.polygon([(i, 0), (i + step // 3, 0), (i + step // 3 + h // 2, h), (i + h // 2, h)], fill=(255, 255, 255, 12))
    return Image.alpha_composite(img.convert("RGBA"), over).convert("RGB")


def fit_title(draw: ImageDraw.ImageDraw, title: str, width: int, max_lines: int, start: int, floor: int):
    size = start
    while size >= floor:
        f = font(size)
        cols = max(4, int(width / (size * 0.58)))
        lines = textwrap.wrap(title.upper(), cols, break_long_words=False) or [title.upper()]
        if len(lines) <= max_lines and all(draw.textlength(l, font=f) <= width for l in lines):
            return f, lines, size
        size -= 4
    f = font(floor)
    return f, textwrap.wrap(title.upper(), max(4, int(width / (floor * 0.58))), break_long_words=False)[:max_lines], floor


def poster(title: str, year, palette, path: str):
    img = decorate(gradient((400, 600), palette[0], palette[1]), palette[2], title)
    d = ImageDraw.Draw(img)
    f, lines, size = fit_title(d, title, 340, 5, 64, 30)
    y = 600 - 60 - len(lines) * int(size * 1.0) - (34 if year else 0)
    for line in lines:
        d.text((30, y), line, font=f, fill=(255, 255, 255))
        y += int(size * 1.0)
    if year:
        d.text((32, y + 10), str(year), font=font(22), fill=(255, 255, 255, 190))
    img.save(path)


def backdrop(title: str, year, palette, path: str):
    """Wide art with no lettering (real backdrops carry none; the title is set by the interface)."""
    img = decorate(gradient((1280, 720), palette[0], palette[1]), palette[2], title + "bd")
    img.save(path)


def still(label: str, palette, path: str, seed: str):
    img = decorate(gradient((640, 360), palette[1], palette[0]), palette[2], seed)
    d = ImageDraw.Draw(img)
    d.text((28, 360 - 70), label, font=font(40), fill=(255, 255, 255))
    img.save(path)


# --------------------------------------------------------------------------------------
# Words for the episodes (deterministic per show)
# --------------------------------------------------------------------------------------

NOUNS = ["Lantern", "Harbor", "Ledger", "Compass", "Orchard", "Signal", "Threshold", "Almanac", "Ferry", "Archive",
         "Tide", "Cinder", "Meridian", "Garden", "Telegram", "Lighthouse", "Quarry", "Atlas", "Vesper", "Mirror"]
ADJS = ["Quiet", "Second", "Paper", "Salt", "Hollow", "Last", "Borrowed", "Winter", "Silver", "Slow", "Northern", "Unsent"]
VERBS = ["Returns", "Waits", "Burns", "Turns", "Arrives", "Leaves", "Breaks", "Sings"]


def episode_titles(seed: str, count: int) -> list[str]:
    rnd = random.Random(seed)
    seen: set[str] = set()
    out: list[str] = []
    while len(out) < count:
        pattern = rnd.choice(["adj_noun", "noun_verb", "the_noun"])
        a, n, v = rnd.choice(ADJS), rnd.choice(NOUNS), rnd.choice(VERBS)
        t = {"adj_noun": f"The {a} {n}", "noun_verb": f"{n} {v}", "the_noun": f"A {n} for {rnd.choice(ADJS)} Weather"}[pattern]
        if t not in seen:
            seen.add(t)
            out.append(t)
    return out


def episode_overview(show: str, season: int, number: int, title: str) -> str:
    rnd = random.Random(f"{show}{season}{number}")
    openers = ["A letter arrives that nobody wanted to open.", "The weather turns and plans change with it.",
               "Someone returns with a story that does not add up.", "An old promise comes due at the worst moment.",
               "A small mistake in the records leads somewhere larger.", "Two people who avoid each other share a long night."]
    ends = ["By morning, nothing is quite where it was left.", "The question is no longer who, but why.",
            "What they decide here will be remembered.", "Not everyone makes the last boat."]
    return f"{rnd.choice(openers)} {rnd.choice(ends)}"


def air_date(year: int, season: int, number: int) -> str:
    month = 1 + ((season - 1) * 5 + (number - 1) // 4) % 12
    day = 1 + ((number - 1) % 4) * 7
    return f"{year + season - 1}-{month:02d}-{day:02d}"


# --------------------------------------------------------------------------------------
# The catalog
# --------------------------------------------------------------------------------------

P = {  # (top, bottom, accent)
    "glass": ("#0d2238", "#08121f", "#3b82c4"),
    "salt": ("#3a2412", "#140c06", "#d9822b"),
    "moons": ("#2c1a3f", "#0e0817", "#c084fc"),
    "tide": ("#10261f", "#050f0c", "#34d399"),
    "ferry": ("#1c2433", "#080b12", "#7c9cd6"),
    "ferry98": ("#352218", "#120a06", "#e0a15c"),
    "carto": ("#2a2a14", "#0e0e06", "#d4c24a"),
    "quiet": ("#2e1b24", "#10080c", "#f472b6"),
    "kinoko": ("#3b1d2a", "#12070e", "#fb7185"),
    "iron": ("#16263a", "#060d16", "#38bdf8"),
    "ashes": ("#3a1a12", "#120604", "#f97316"),
    "tenmei": ("#1b2a52", "#070b1e", "#818cf8"),
    "lantern": ("#38250f", "#130c04", "#fbbf24"),
    "t1": ("#1f1f2e", "#0a0a12", "#a78bfa"),
    "t2": ("#122a2e", "#050f11", "#22d3ee"),
    "t3": ("#2d1a1a", "#100707", "#f87171"),
    "t4": ("#1d2e1a", "#080f07", "#84cc16"),
    "t5": ("#2b2342", "#0c0916", "#c4b5fd"),
    "t6": ("#2f2a1a", "#100e07", "#fcd34d"),
}

MOVIES = [
    dict(id=9101, title="The Glass Harbor", year=2019, palette="glass", runtime=118, rating=7.8, votes=4210, popularity=61.2,
         genres=["Drama", "Mystery"], tagline="Some tides bring back more than they took.",
         overview="When the night ferry stops running, a harbor pilot must decide whether to keep a secret that the whole town has agreed to forget."),
    dict(id=9102, title="Salt Road", year=2022, palette="salt", runtime=131, rating=7.2, votes=2890, popularity=48.9,
         genres=["Adventure", "Drama"], tagline="The shortest way is never the safest.",
         overview="Two estranged sisters cross a dried-up sea by cart to deliver a debt that is older than either of them."),
    dict(id=9103, title="Paper Moons", year=2015, palette="moons", runtime=104, rating=6.9, votes=1544, popularity=33.1,
         genres=["Romance", "Comedy"], tagline="Cut out for each other.",
         overview="A set painter and a night-shift projectionist keep missing each other in a theater that is about to close."),
    dict(id=9104, title="Low Tide at Midnight", year=2008, palette="tide", runtime=96, rating=7.5, votes=3302, popularity=27.4,
         genres=["Thriller"], tagline="Nothing stays buried.",
         overview="A salvage diver finds a locked case on the seabed and learns that someone else has been waiting years for it to surface."),
]

TV = [
    dict(id=9201, name="Night Ferry", year=2017, palette="ferry", rating=8.1, votes=5120, popularity=72.4, status="Ended",
         genres=["Drama", "Mystery"], runtime=48, tagline="Last boat of the evening.",
         overview="A ferry crew on a foggy northern route takes on passengers who never seem to have a destination.",
         seasons=[(1, 6), (2, 6)]),
    dict(id=9202, name="Night Ferry", year=1998, palette="ferry98", rating=6.4, votes=640, popularity=9.8, status="Ended",
         genres=["Drama"], runtime=45, tagline=None,
         overview="A short-lived drama about a ferry line and the families who depend on it.",
         seasons=[(1, 8)]),
    dict(id=9203, name="The Cartographers", year=2020, palette="carto", rating=7.6, votes=2410, popularity=40.2, status="Returning Series",
         genres=["Adventure", "Drama"], runtime=52, tagline="Every map is an argument.",
         overview="A guild of surveyors redraws the borders of a country that keeps changing its mind.",
         seasons=[(1, 8)]),
    dict(id=9204, name="Quiet Company", year=2021, palette="quiet", rating=7.3, votes=1190, popularity=22.6, status="Ended",
         genres=["Comedy"], runtime=24, tagline="Please keep it down.",
         overview="The residents of a very small library discover that the most dramatic place in town is the reading room.",
         seasons=[(1, 6)]),
]

ANIME = [
    dict(id=9301, fmt="TV", title=dict(romaji="Kinoko Eki", english="Kinoko Station", native="きのこ駅"), year=2021, palette="kinoko",
         eps=12, duration=24, score=78, popularity=18400, genres=["Slice of Life", "Fantasy"], studio="Studio Hanamaru", status="FINISHED",
         season="FALL",
         overview="A station master on a forgotten line discovers that the passengers who step off at night are mushrooms with opinions.",
         streaming=False),
    dict(id=9302, fmt="TV", title=dict(romaji="Tetsu no Niwa Gakuen", english="Iron Garden Academy", native="鉄の庭学園"), year=2022, palette="iron",
         eps=8, duration=24, score=82, popularity=36100, genres=["Action", "Drama"], studio="Studio Kasumi", status="FINISHED",
         season="SPRING",
         overview="Scholarship students at a school built inside a retired foundry learn what it costs to keep a furnace lit.",
         streaming=True),
    dict(id=9303, fmt="TV", title=dict(romaji="Karakuri no Hai", english="Ashes of the Clockwork", native="絡繰の灰"), year=2023, palette="ashes",
         eps=6, duration=23, score=74, popularity=9900, genres=["Fantasy", "Mystery"], studio="Orbit Works", status="RELEASING",
         season="WINTER",
         overview="A repairwoman inherits a workshop where every broken automaton asks for the same thing before it falls silent.",
         streaming=False),
    dict(id=9304, fmt="MOVIE", title=dict(romaji="Tenmei no Sora", english="Sky Over Tenmei", native="天命の空"), year=2020, palette="tenmei",
         eps=1, duration=107, score=85, popularity=52000, genres=["Adventure", "Fantasy"], studio="Studio Kasumi", status="FINISHED",
         season="SUMMER", overview="A courier who has never left her island is handed a letter addressed to the sky itself.", streaming=False),
    dict(id=9305, fmt="MOVIE", title=dict(romaji="Tourou no Shio", english="The Lantern Tide", native="灯籠の潮"), year=2017, palette="lantern",
         eps=1, duration=94, score=80, popularity=23100, genres=["Drama", "Fantasy"], studio="Studio Hanamaru", status="FINISHED",
         season="AUTUMN", overview="Every year the river carries lanterns out to sea. This year one of them comes back.", streaming=False),
]

# shown only as "trending" (not in the demo library)
TRENDING_TMDB_MOVIES = [
    dict(id=9151, title="Lowlight", year=2024, palette="t1", rating=7.0, votes=900, popularity=95.0, overview="A lighting technician is the only witness to a stage accident that did not happen."),
    dict(id=9152, title="The Long Division", year=2023, palette="t2", rating=7.7, votes=1500, popularity=88.0, overview="A mathematics teacher is asked to divide an inheritance that cannot be split evenly."),
    dict(id=9153, title="Ember Season", year=2024, palette="t3", rating=6.8, votes=700, popularity=80.0, overview="A fire lookout and a drifter share a tower through the longest summer on record."),
]
TRENDING_TMDB_TV = [
    dict(id=9251, name="Harbor Street", year=2024, palette="t4", rating=7.9, votes=2100, popularity=91.0, overview="Five neighbors, one shared wall, and a landlord nobody has ever met."),
    dict(id=9252, name="The Understudies", year=2023, palette="t5", rating=7.4, votes=1300, popularity=77.0, overview="The backup cast of a long-running play wait for a night that never comes."),
]
TRENDING_ANILIST = [
    dict(id=9351, fmt="TV", title=dict(romaji="Yoru no Kisha", english="Night Train Atlas", native="夜の汽車"), year=2024, palette="t6",
         eps=12, duration=24, score=79, popularity=61000, genres=["Adventure"], studio="Orbit Works", status="RELEASING", season="FALL",
         overview="A map-maker rides a train that is never in the same country twice.", streaming=False),
]

# what the demo library on disk looks like: folder name -> list of files (relative)
def library_plan():
    plan = []
    for m in MOVIES:
        year = f" ({m['year']})" if m["title"] != "Paper Moons" else ""
        plan.append(dict(folder=f"{m['title']}{year},movie", files=[f"{m['title']}{year}.mkv" if m['title'] != 'Salt Road' else "Salt.Road.2022.1080p.WEB-DL.mkv"]))
    plan.append(dict(folder="Night Ferry,series", files=[f"Season {s}/Night Ferry S{s:02d}E{e:02d}.mkv" for s, n in [(1, 6), (2, 6)] for e in range(1, n + 1)]))
    plan.append(dict(folder="The Cartographers (2020),series", files=[f"The.Cartographers.S01E{e:02d}.720p.mkv" for e in range(1, 9)]))
    plan.append(dict(folder="Quiet Company (2021),series", files=[f"Quiet Company 1x{e:02d}.mkv" for e in range(1, 7)]))
    plan.append(dict(folder="Kinoko Station,anime", files=[f"[SubGroup] Kinoko Station - {e:02d} [1080p].mkv" for e in range(1, 13)]))
    plan.append(dict(folder="Iron Garden Academy,anime", files=[f"Season 1/Iron Garden Academy S01E{e:02d}.mkv" for e in range(1, 9)]))
    plan.append(dict(folder="Ashes of the Clockwork,anime", files=[f"Ashes of the Clockwork - {e:02d}.mkv" for e in range(1, 7)]))
    plan.append(dict(folder="Sky Over Tenmei (2020),anime-movie", files=["Sky Over Tenmei.mkv"]))
    plan.append(dict(folder="The Lantern Tide (2017),anime-movie", files=["The Lantern Tide (2017).mkv"]))
    # nothing in the catalog matches this one: the "no match found" flow
    plan.append(dict(folder="Zzyzx Quarry,movie", files=["Zzyzx Quarry.mkv"]))
    return plan


def build():
    os.makedirs(ART, exist_ok=True)
    catalog: dict = {
        "note": "Fictional titles for tests and demos. Nothing in this file is real catalog data.",
        "tmdb": {"movies": [], "tv": []},
        "anilist": [],
        "library": library_plan(),
    }

    def art_for(title, year, key, with_backdrop=True):
        pal = P[key]
        s = slug(title) + (f"-{year}" if year else "")
        poster(title, year, pal, os.path.join(ART, f"{s}-poster.png"))
        if with_backdrop:
            backdrop(title, year, pal, os.path.join(ART, f"{s}-backdrop.png"))
        return s

    for m in MOVIES + TRENDING_TMDB_MOVIES:
        s = art_for(m["title"], m["year"], m["palette"], with_backdrop="runtime" in m)
        catalog["tmdb"]["movies"].append(dict(
            id=m["id"], title=m["title"], year=m["year"], date=f"{m['year']}-{(m['id'] % 12) + 1:02d}-{(m['id'] % 27) + 1:02d}",
            overview=m["overview"], tagline=m.get("tagline"), runtime=m.get("runtime", 100), genres=m.get("genres", ["Drama"]),
            rating=m["rating"], votes=m["votes"], popularity=m["popularity"],
            poster=f"/{s}-poster.png", backdrop=f"/{s}-backdrop.png" if "runtime" in m else None,
            imdb_id=f"tt9{m['id']:06d}", library="runtime" in m,
        ))

    for t in TV + TRENDING_TMDB_TV:
        s = art_for(t["name"], t["year"], t["palette"], with_backdrop="seasons" in t)
        seasons = []
        for si, (num, count) in enumerate(t.get("seasons", [(1, 6)])):
            titles = episode_titles(f"{t['name']}{t['year']}{num}", count)
            stills = []
            for k in range(3):
                fn = f"{s}-still-{k + 1}.png"
                if num == 1 and "seasons" in t:
                    still(f"{t['name']}", P[t["palette"]], os.path.join(ART, fn), f"{s}{k}")
                stills.append(f"/{fn}")
            eps = [dict(number=e, name=titles[e - 1], overview=episode_overview(t["name"], num, e, titles[e - 1]),
                        air_date=air_date(t["year"], num, e), runtime=t.get("runtime", 45), still=stills[(e - 1) % 3])
                   for e in range(1, count + 1)]
            seasons.append(dict(number=num, name=f"Season {num}", overview=f"Season {num} of {t['name']}.",
                                air_date=eps[0]["air_date"], poster=f"/{s}-poster.png", episodes=eps))
        catalog["tmdb"]["tv"].append(dict(
            id=t["id"], name=t["name"], year=t["year"], first_air_date=f"{t['year']}-01-0{(t['id'] % 8) + 1}", overview=t["overview"],
            tagline=t.get("tagline"), genres=t.get("genres", ["Drama"]), rating=t["rating"], votes=t["votes"], popularity=t["popularity"],
            status=t.get("status", "Ended"), runtime=t.get("runtime", 45), poster=f"/{s}-poster.png",
            backdrop=f"/{s}-backdrop.png" if "seasons" in t else None, seasons=seasons, library="seasons" in t,
        ))

    for a in ANIME + TRENDING_ANILIST:
        eng = a["title"]["english"]
        s = art_for(eng, a["year"], a["palette"], with_backdrop=a["id"] < 9350)
        streaming = []
        if a["streaming"]:
            tt = episode_titles(f"{eng}", a["eps"])
            streaming = [dict(title=f"Episode {i + 1} - {tt[i]}", thumbnail=f"/{s}-poster.png") for i in range(a["eps"])]
        catalog["anilist"].append(dict(
            id=a["id"], format=a["fmt"], status=a["status"], title=a["title"], year=a["year"], season=a["season"],
            description=a["overview"], episodes=a["eps"], duration=a["duration"], score=a["score"], popularity=a["popularity"],
            genres=a["genres"], studio=a["studio"], cover=f"{s}-poster.png",
            banner=f"{s}-backdrop.png" if a["id"] < 9350 else None, streaming=streaming, library=a["id"] < 9350,
            tags=[dict(name=g, rank=70 - i * 5) for i, g in enumerate(a["genres"])],
        ))

    with open(os.path.join(HERE, "catalog.json"), "w", encoding="utf-8") as fh:
        json.dump(catalog, fh, ensure_ascii=False, indent=1)
        fh.write("\n")
    print(f"catalog.json: {len(catalog['tmdb']['movies'])} movies, {len(catalog['tmdb']['tv'])} series, {len(catalog['anilist'])} anime; "
          f"{len(os.listdir(ART))} images")


if __name__ == "__main__":
    build()
