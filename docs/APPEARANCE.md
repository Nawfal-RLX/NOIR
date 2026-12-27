# Colours and themes

Settings → Appearance lets you change how NOIR looks: ten dark themes, fifteen accent colours, a background of your
own and an accent of your own, tried live on the whole application before anything is kept. This page says how that
works, what it promises, and which of the promises were tested and how.

## What you can do

* **Theme** (the background and the surfaces cards, panels and menus are drawn on): Noir (the default, blue-black),
  Midnight, Black (true black, for OLED screens), Graphite, Ember, Forest, Ocean, Plum, Wine, and **Custom**.
* **Accent colour** (buttons, the selected item, switches, progress bars, focus rings, the player's controls): violet
  (the default), indigo, blue, sky, cyan, teal, emerald, lime, amber, orange, red, rose, pink, fuchsia, and **Custom**.
* **A colour of your own** for the background and for the accent: a picker inside the application (the square and the
  hue slider work with the mouse and with the arrow keys, Shift for bigger steps), a field for a code such as
  `#7c3aed`, and a row of quick picks. A code that is not six digits (or three) is marked wrong and never used; leaving
  the field shows the colour that is in use again.
* **Try before you keep.** Every click changes the *whole* application at once: the side bar, buttons, switches,
  progress bars, posters, the player's controls, dialogs and notices. A bar at the top of the screen says *Previewing
  the Forest theme with the Amber accent. Not saved yet.* **Apply** keeps it; **Cancel** puts the saved colours back, and
  so does leaving the screen or reloading. Nothing is saved, in the engine or in the page's memory, before Apply.
* **Reset to default** saves Noir with the violet accent *and* the default custom colours, and drops whatever was being
  tried. (The button is disabled when there is nothing to reset.)
* **Animations** (Full, Reduced, System) moved to their own *Motion* section. They are saved at once and have nothing
  to do with the colours being tried.

## How the colours reach every part of the interface

Everything the style sheets draw comes from custom properties on `<html>` (`--bg`, `--bg-raised`, `--surface`,
`--surface-2`, `--surface-3`, `--text`, `--text-2`, `--text-3`, `--accent`, `--accent-hover`, `--accent-text`,
`--accent-soft`, `--on-accent`, `--line`, `--line-strong`, `--scrim`, and `--bg-rgb` / `--raised-rgb` for translucent
layers). `src/app/theme.ts` works all of them out from four settings (`theme`, `accent`, `customAccent`,
`customBackground`) and writes them; the style sheets never name a colour of their own. Two unit tests keep it that way
(`tests/unit/themeCss.test.ts`): no sheet may contain a colour literal that is tinted (neutral whites and blacks, and the
fixed state colours for success, warning and danger, are the only ones allowed), and no component may either. Putting a
`#ff00aa` into a sheet makes the test fail (that was tried).

The two sides agree on names through `tests/fixtures/appearance.json`: the engine's settings (`AppearanceSettings` in
Rust) refuse any theme, accent or colour code that is not on the list and put the default back, and the interface's
lists are compared with the same file.

## What stays true whatever you choose

NOIR is a cinema: it stays dark and readable. That is worked out in `theme.ts`, not left to the person.

* **Background.** The ready-made themes are fixed colours (Noir, Midnight and Black) or derived from a seed colour with
  a fixed ladder of lighter surfaces (the other six). A custom background is treated the same way, with one extra rule:
  the lightest surface built on it must stay as dark as the ready-made themes' (relative luminance 0.05 at most). A
  colour that would break that is **shown darker, with its hue kept**, and a note under the picker says which colour is
  really used (*That is lighter than a background for films can be, so it is shown as #xxxxxx: the same colour, darker.*). What you chose is what is saved; the darker shade is only what is drawn.
* **Text.** The three text colours are lightened until they reach their contrast on every surface: body text 10 : 1,
  secondary text 6 : 1, quiet text 4.5 : 1 (3.9 : 1 on the lightest surface). Contrast is the WCAG formula, judged on the
  8-bit colours that are really drawn.
* **Accent.** A fill that would vanish into the surfaces is lightened until it is at least 2.2 : 1 against the lightest
  one (a note says so: *That is too dark to be seen on these surfaces, so it is drawn as #xxxxxx: the same colour, lighter.*). The writing on it is white, or a near-black tinted with
  the accent, whichever reads at 4.5 : 1 or better (one of the two always can, since white and black multiply to 21). The
  colour under the pointer is the fill lightened a little, only as far as that writing still reads at 4.5 : 1. The accent
  used *as text* (links, the selected item, progress fills) is a lighter tone of the same hue, at least 4.5 : 1 on the
  lightest surface.
* **What did not change.** Six of the fifteen accents (violet, indigo, sky, emerald, amber, rose) are the ones the
  application always had, and keep their original text and soft-background colours exactly. Noir looks as it did; the one
  change is that its quiet text is one level lighter (`#8381a0` → `#8482a1`), because the new test found it was 4.49 : 1
  where 4.5 : 1 is promised. A unit test compares the default `:root` in `tokens.css` with what `theme.ts` produces.

| Theme | background | surfaces (raised, 1, 2, 3) | text |
|---|---|---|---|
| Noir | `#08080e` | `#0e0e17` `#14141f` `#1c1c2a` `#262637` | `#eceaf6` |
| Midnight | `#060a16` | `#0a1020` `#101a2f` `#17233d` `#21304f` | `#e8eefc` |
| Black | `#000000` | `#050507` `#0d0d12` `#15151c` `#202029` | `#eceaf6` |
| Graphite | `#0b0c0e` | `#121316` `#181a1e` `#212328` `#2c2f34` | `#edeff3` |
| Ember | `#110a06` | `#1b110b` `#241710` `#302017` `#3e2b20` | `#fbede4` |
| Forest | `#07110c` | `#0c1b13` `#12231b` `#192f24` `#223d2f` | `#e5faf0` |
| Ocean | `#061118` | `#0a1922` `#10212c` `#162b38` `#1e3747` | `#e1f3fe` |
| Plum | `#0e0715` | `#150c1f` `#1d1128` `#261834` `#312142` | `#f0e3fc` |
| Wine | `#13070b` | `#1d0c12` `#261118` `#321821` `#40212b` | `#fbe4ec` |

## Keeping the colours

The four settings are saved by the engine, in its database with all the other settings (`appearance`), so they survive closing the application.
The page also keeps the *palette it derived* in its own local storage (`noir.palette.v1`), and `src/main.tsx` applies it
before React renders anything, so the first picture is already in your colours instead of Noir's while the engine is
still answering. The remembered value is checked before it is used (known theme and accent names, every variable present,
values made only of the characters a colour needs); anything else is ignored and the engine's answer is used. A page
that remembers nothing (a wiped web view, another computer's profile) gets the colours from the engine.

## What was tested, and how

| What | How | Result |
|---|---|---|
| The colour arithmetic (hex, HSL/HSV, luminance, contrast, lightening) | `tests/unit/color.test.ts` | 12 pass |
| Every theme with every accent (150 combinations), a grid of about 250 custom backgrounds, about 280 custom accents on four themes: all the contrast promises above; remembered-palette validation and tampering; storage that throws; the default `:root` against the engine's look; names against the shared fixture | `tests/unit/theme.test.ts` | 172 pass |
| No tinted colour literal in any style sheet or component; the accent is used for progress, switches and selection | `tests/unit/themeCss.test.ts` (also run with a colour deliberately put into a sheet: it failed, as it should) | 17 pass |
| Preview, Cancel, leaving the screen, reload, Apply (engine, notice, remembered palette), the remembered colours painted **before** the engine has answered (the request is held), closing the engine and opening it again with the same data, Reset, a custom background and accent (kept, darkened or lightened, with the note), a colour typed wrongly, the picker with the pointer, drag, arrow keys, the hue slider and the quick picks, every theme with four accents measured on the real buttons, the side bar, switches, progress bars, chips, links, the focus ring, a notice, a dialog and the player's progress bar and on-screen messages as drawn in a real browser | `tests/e2e/appearance.test.mjs` against the real engine | 16 pass; with the remembered-palette call deliberately removed from `main.tsx` the "painted before the engine has answered" test failed, as it should |
| The same in the **real Linux window** (WebKitGTK under Xvfb and i3): real clicks, real typing into the colour field, a real click in the picker, pixels read off the X screen and compared with the colour the page says it uses, Apply, closing and reopening the program with the same home folder, a window with no memory, Reset | `scripts/dev/real-window-appearance.mjs` | 52 pass |

Pictures of every theme (`SHOT_DIR=<folder> node --test tests/e2e/appearance.test.mjs`) were looked at by eye as well.

**Not tested:** WebView2 on a real Windows computer (the Windows build uses the same page code and the same engine, and
the browser tests run it in Chromium, which WebView2 is built on, but it has not been run there); macOS; a window
manager with a compositor, and Wayland.

**Known and left as it is:** the native window has its own base colour, `#0a0a10`, which shows for a moment in the strip
that is uncovered while the window is being enlarged (see `docs/FLICKER.md`). It is near-black like every theme, but not
the same colour as the Forest or Wine background.
