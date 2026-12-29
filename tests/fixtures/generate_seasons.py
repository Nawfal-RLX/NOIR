#!/usr/bin/env python3
"""Artwork for the season fixtures (`seasons.mjs`).

Season tests need pictures that can be told apart: the series' poster, the poster of each season,
the cover of each AniList entry that is a season. Everything is invented, like the rest of the
catalog (see generate.py). This script writes only the files below; it never touches the pictures
the other fixtures use.

    python3 tests/fixtures/generate_seasons.py

The outputs are committed, so running this is only needed when the season fixtures change.
Requires Pillow.
"""
from __future__ import annotations

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import generate as g  # noqa: E402  (the poster/backdrop painters of the main catalog)

ART = g.ART

# (top, bottom, accent)
TEAL = ("#0f2a2a", "#041010", "#2dd4bf")
TEAL_2 = ("#12303a", "#05141a", "#38bdf8")
AMBER = ("#3a2a0f", "#140d03", "#fbbf24")
ORCHARD_1 = ("#2a1f3d", "#0c0814", "#a78bfa")
ORCHARD_2 = ("#3d1f2e", "#14080f", "#fb7185")
ORCHARD_3 = ("#1f3d2a", "#08140d", "#4ade80")
SIDE = ("#2b2b33", "#0d0d11", "#9ca3af")
CLUB_1 = ("#3a2f1a", "#140f06", "#f59e0b")
CLUB_2 = ("#1a2f3a", "#060f14", "#22d3ee")

# file stem -> (title lettered on the poster, line under it, palette, also a backdrop)
POSTERS = {
    # a TMDB series: its own poster and one for each of the seasons that have one
    "tidewater-signals-2018": ("Tidewater Signals", "2018", TEAL, True),
    "tidewater-signals-s1": ("Tidewater Signals", "Season 1", TEAL_2, False),
    "tidewater-signals-s2": ("Tidewater Signals", "Season 2", AMBER, False),
    # an anime whose seasons are entries of their own on AniList
    "moonlit-orchard-s1": ("Moonlit Orchard", "2019", ORCHARD_1, True),
    "moonlit-orchard-s2": ("Moonlit Orchard 2nd Season", "2020", ORCHARD_2, True),
    "moonlit-orchard-s3": ("Moonlit Orchard Final Harvest", "2022", ORCHARD_3, True),
    # entries that are not seasons: an OVA, a film, a spin-off
    "moonlit-orchard-picnic": ("Moonlit Orchard Picnic Special", "OVA", SIDE, False),
    "moonlit-orchard-night-bloom": ("Moonlit Orchard the Movie Night Bloom", "2023", SIDE, True),
    "moonlit-orchard-little-lanterns": ("Moonlit Orchard Little Lanterns", "2021", SIDE, False),
    # an anime whose provider knows nothing of its seasons
    "paper-lantern-club-s1": ("Paper Lantern Club", "2021", CLUB_1, True),
    "paper-lantern-club-s2": ("Paper Lantern Club 2nd Season", "2022", CLUB_2, True),
}


def build() -> None:
    os.makedirs(ART, exist_ok=True)
    for stem, (title, line, palette, with_backdrop) in POSTERS.items():
        g.poster(title, line, palette, os.path.join(ART, f"{stem}-poster.png"))
        if with_backdrop:
            g.backdrop(title, line, palette, os.path.join(ART, f"{stem}-backdrop.png"))
    print(f"{len(POSTERS)} posters written to {ART}")


if __name__ == "__main__":
    build()
