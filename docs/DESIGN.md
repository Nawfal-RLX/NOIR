# NOIR interface design record

NOIR is a desktop library for one person's own films, series and anime. The job of
the interface is to get from "I feel like watching something" to the picture playing
in as few moves as possible, and to keep the library tidy without asking the user to
understand how it works. The brief asks for a dark, cinematic, Stremio-inspired look.

## Direction: a projection booth, not a dashboard

* **One memorable thing - slatted light.** Light falling through blinds is the
  signature image of film noir. It appears only where the app has nothing to show
  yet (onboarding, empty states) and as the beam behind the hero. Everything else
  stays quiet so the posters carry the colour.
* **Titles are poster titles.** Hero and details titles use a *condensed, heavy*
  setting of the interface family (Archivo, width 62-75). Interface text is the
  same family at normal width. One family, two widths, no second typeface.
* **No invented art.** When the provider has no image, the poster is a typeset
  title card (title, year, category) - clearly a placeholder, never a fake picture.
* **Structure carries information.** Badges mean something (an amber bulb = new
  episodes, a thin bar under a poster = watch progress, a rose outline = files
  missing). Metadata lines are separate items with hairline dividers, not strings
  joined with dots.

## Tokens

The values below are the look the application starts with (Noir, violet), the same ones `src/styles/tokens.css` ships
for the first paint. Every colour token is replaced at run time by `src/app/theme.ts` from the person's choice of theme
and accent (see [APPEARANCE.md](APPEARANCE.md)), so a rule never writes a colour of its own: it asks for a token.

| Token | noir (default) | Role |
|---|---|---|
| `--bg` | `#08080e` | window background |
| `--bg-raised` | `#0e0e17` | rail, top bar |
| `--surface` / `-2` / `-3` | `#14141f` / `#1c1c2a` / `#262637` | panels, inputs, hover |
| `--text` / `-2` / `-3` | `#eceaf6` / `#a9a7be` / `#8482a1` | primary, secondary, quiet |
| `--accent` | per accent, default violet `#7c3aed` | filled controls (white text) |
| `--accent-text` | `#a78bfa` | links, active icons on dark |
| `--new` | `#f5b544` | the marquee bulb: new episodes |
| `--ok` / `--warn` / `--danger` | `#34d399` / `#fbbf24` / `#fb7185` | state |

Themes (ten): `noir` (default), `midnight` (blue-black), `amoled` (shown as *Black*, true black), `graphite`, `ember`,
`forest`, `ocean`, `plum`, `wine`, and `custom` (any dark colour the person picks). Accents: fifteen named ones (violet
is the default) plus a custom colour. Whatever the choice, `theme.ts` lightens the text until it reads on every
surface (body text 10:1, secondary 6:1, quiet 4.5:1, or 3.9:1 on the lightest surface), lightens an accent fill that
would vanish into the surfaces until it is 2.2:1 against the lightest one, and picks writing for a fill that reads at
4.5:1 or better. A custom background too light for a film's surround is shown darker, hue kept, and a note under the
picker says which colour is drawn. Radii are deliberately unequal: posters 8, controls 8, panels 16, pills full.

## Layout

```text
┌────┬───────────────────────────────────────────────┐
│ N  │ search                          offline · sync │  top bar (60)
│    ├───────────────────────────────────────────────┤
│ ⌂  │ ▓▓▓▓▓▓▓▓▓▓▓▓ hero, letterboxed ▓▓▓▓▓▓▓▓▓▓▓▓▓▓ │
│ ▭  │ ▓ Title in condensed heavy        [Resume]  ▓ │
│ ☰  │ ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓ │
│ ★  │ Continue watching   ▭▭▭▭▭▭▭                    │
│ ⚙  │ Recently added      ▯▯▯▯▯▯▯▯▯▯                 │
└────┴───────────────────────────────────────────────┘
```

Icon rail on the left (labels as tooltips, active item marked by a bar), content
left-aligned, rows of posters scroll sideways, library pages are virtualised grids.

## Motion

One orchestrated moment: the hero's light sweeps in once when Home first opens.
Everything else only answers the pointer (hover lift on posters, dialogs opening).
`Settings -> Appearance -> Animations` and the operating system's reduced-motion
preference both switch it all off.

## Words

Plain verbs, sentence case, the same name for an action everywhere ("Import" on the
toast, in the review dialog and in the confirmation). Errors say what happened and
what to do. Empty screens say what to do next.
