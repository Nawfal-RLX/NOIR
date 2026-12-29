# Appearance & Design

NOIR uses a dark, Stremio-inspired desktop interface built around Archivo (regular and condensed heavy), CSS custom properties generated at runtime by `src/app/theme.ts`, and live theme/accent previews before saving[cite: 18, 19].

## Direction & Layout

* **Visual direction:** Slatted light accents for empty/hero states, typeset title cards when artwork is absent, and semantic badges (new episodes, watch progress, missing files)[cite: 18, 19].
* **Layout:** Left icon rail, top bar, horizontal poster rows, and virtualized library grids[cite: 19].
* **Motion:** Subtle hero sweep and pointer transitions; controlled via **Settings -> Appearance -> Animations** (`Full`, `Reduced`, `System`) and OS reduced-motion preferences[cite: 18, 19].
* **Copy:** Plain verbs, sentence case, and consistent action labels[cite: 19].

## Themes & Accents

* **Themes (10):** `noir` (default), `midnight`, `amoled` (*Black*), `graphite`, `ember`, `forest`, `ocean`, `plum`, `wine`, and `custom`[cite: 18, 19].
* **Accents (15 + custom):** `violet` (default), `indigo`, `blue`, `sky`, `cyan`, `teal`, `emerald`, `lime`, `amber`, `orange`, `red`, `rose`, `pink`, `fuchsia`, and custom hex colors[cite: 18].
* **Preview & persistence:** Changes preview live across the app; **Apply** saves to the engine and caches the derived palette in `noir.palette.v1` for instant first paint, **Cancel** reverts, and **Reset to default** restores Noir + violet[cite: 18].

| Theme | Background | Surfaces (raised, 1, 2, 3) | Text |
|---|---|---|---|
| Noir | `#08080e` | `#0e0e17` `#14141f` `#1c1c2a` `#262637` | `#eceaf6` |
| Midnight | `#060a16` | `#0a1020` `#101a2f` `#17233d` `#21304f` | `#e8eefc` |
| Black | `#000000` | `#050507` `#0d0d12` `#15151c` `#202029` | `#eceaf6` |
| Graphite | `#0b0c0e` | `#121316` `#181a1e` `#212328` `#2c2f34` | `#edeff3` |
| Ember | `#110a06` | `#1b110b` `#241710` `#302017` `#3e2b20` | `#fbede4` |
| Forest | `#07110c` | `#0c1b13` `#12231b` `#192f24` `#223d2f` | `#e5faf0` |
| Ocean | `#061118` | `#0a1922` `#10212c` `#162b38` `#1e3747` | `#e1f3fe` |
| Plum | `#0e0715` | `#150c1f` `#1d1128` `#261834` `#312142` | `#f0e3fc` |
| Wine | `#13070b` | `#1d0c12` `#261118` `#321821` `#40212b` | `#fbe4ec`[cite: 18]

## Contrast & Tokens

Style sheets consume CSS custom properties (`--bg`, `--bg-raised`, `--surface`, `--text`, `--accent`, `--accent-text`, etc.) without hard-coded tinted literals[cite: 18, 19]. `theme.ts` enforces dark surface luminance caps and WCAG contrast targets (darkening overly bright custom backgrounds while preserving hue, and adjusting accent/text contrast)[cite: 18, 19].

## Notes & Verification

* **Verification:** Covered by `tests/unit/color.test.ts`, `tests/unit/theme.test.ts`, `tests/unit/themeCss.test.ts`, `tests/e2e/appearance.test.mjs`, and `scripts/dev/real-window-appearance.mjs`[cite: 18].
* **Caveats:** Real-hardware Windows WebView2, macOS, compositors, and Wayland were not directly tested; window resize may briefly expose the `#0a0a10` base color before theme paint[cite: 18].
