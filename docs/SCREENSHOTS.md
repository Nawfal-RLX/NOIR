# Screenshots of the film

Press **Ctrl+Shift+S** while a film plays (or the shortcut you chose in Settings → Playback → Screenshots). In one
motion NOIR hides the controls, pauses on that exact frame, asks libmpv for its own picture of it, opens the system's
*Save* dialog, saves the picture where you say and carries on playing. This page says how that works, what the saved
file is, two things found on Linux that were not obvious, and what was and was not tested.

## What happens, step by step

1. The key is noticed by the player (`src/pages/player/useScreenshot.ts`). Before anything is asked of the engine the page
   puts `is-capturing` on `<html>`, **synchronously**, in the same breath as the key press: the controls, the top bar,
   the on-screen messages, the resume note, the up-next card, menus and notices all become `visibility: hidden` with no
   transition (and the mouse pointer is hidden), so the picture the person sees is already clean.
2. `player_capture_frame` (`crates/noir-core/src/playback/service/capture.rs`) pauses the film if it was playing, waits
   until the clock has come to rest (at most 0.8 s), and asks libmpv for `screenshot-to-file <private file> video`. The
   `video` flag is the point: it is the film's own pixels at the film's own size, **without subtitles, without the
   on-screen display and without anything of NOIR's interface**. The page receives a token and the facts about the frame
   (size, time, a suggested file name such as `Quiet Company - S01E01 - 00-00-23.png`); it never names a file of the
   engine's.
3. The page opens the system's Save dialog (titled *Save Screenshot*), in the folder used last (the pictures folder the
   first time), with that suggested name.
4. `player_capture_finish(token, destination)` copies the frame to the place chosen (written beside it as `.part` and then
   renamed, so a half-written picture is never left under the final name; the extension is forced to match the format:
   a PNG is never saved as `.jpg`), or throws it away when the dialog was cancelled, and **resumes playback if the capture
   was what paused it**. Resuming is this call's job, not the page's, so the page cannot forget it. A film that was
   paused before stays paused. A destination that cannot be written, or a dialog that cannot open, says what went wrong
   in a notice and the film plays on anyway.
5. Captures that were never finished (the program was closed while the dialog was open) are swept after an hour.

The format is PNG (the film's pixels exactly) or JPEG (quality 95, much smaller files), chosen in Settings → Playback.

## The shortcut

Written the same way everywhere, `Ctrl+Shift+S`, and checked by the same list on both sides: the grammar lives in
`crates/noir-core/src/config/shortcut.rs` (Rust) and `src/services/shortcuts.ts` (TypeScript), and
`tests/fixtures/shortcuts.json` is run through both.

* Modifiers: `Ctrl`, `Alt`, `Shift`, always in that order. The Windows key is refused (Windows keeps those combinations
  for itself and a page never hears them).
* **One of Ctrl or Alt is required** (function keys stand alone): a lone letter, or Shift and a letter, is typing, and the
  player's own keys (Space, the arrows, M, F, C, N, P, `[`, `]`, `.`, the digits) can never be taken.
* What the window or the system already does with a combination (close, reload, zoom, developer tools, copy and paste…) is
  not offered.
* The key is named for its **place on the keyboard** (`event.code`), not the letter printed on it: `S` is the key that
  makes `s` on an English keyboard and `س` on an Arabic one, so the shortcut keeps working when the layout is switched.
* The engine never keeps a shortcut it cannot honour, whatever the page sends: it puts the default back.
* In Settings the shortcut is recorded by pressing it; a combination that cannot be used says why at once and the
  recorder keeps listening; **Reset** puts the default back.

## Two things found on Linux

The Save dialog is built by NOIR's own shell on Linux (`src-tauri/src/dialogs.rs`, a GTK `FileChooserDialog`), not by the
dialog plugin, and it is deliberately *not* raised with `present()`. Both choices are the result of watching what happens
in the real window under i3, which is the window manager the reports came from.

### 1. The plugin's dialog has no parent, and i3 hides it during full screen

The plugin's GTK back end (rfd 0.16.1, GTK 3) ignores the parent window it is given. The dialog therefore has no
`WM_TRANSIENT_FOR`, and i3's default `popup_during_fullscreen smart` hides a window that is not related to the one that is
full screen: in full screen the Save dialog never appeared. NOIR's own dialog is a **modal transient child of the NOIR
window**, which is what the window manager is told is a dialog of the full-screen window, and it is shown in front of it.

### 2. `present()` makes i3 take the window out of full screen

With a parented dialog, the dialog showed, but the window **left full screen** the moment it opened and stayed out of it.
This was run down with a control that has no NOIR code in it: `scripts/dev/controls/fullscreen-dialog.mjs` builds a plain
GTK 3 window (`fullscreen-dialog.c`), makes it full screen and opens the same kind of Save dialog 1.5 s later, under
Xvfb and i3 4.23 with i3's verbose log. Calling `gtk_window_present()` on the dialog (what a dialog toolkit does to bring a
window to the front) sends `_NET_ACTIVE_WINDOW` for the dialog; i3's handler for that message (`handle_client_message`,
"Focusing con", `con_disable_fullscreen`) takes the parent out of full screen and never puts it back. The same program
**without** the `present()` call keeps the window full screen, shows the dialog and gives it the keyboard focus:

```text
node scripts/dev/controls/fullscreen-dialog.mjs parented smart present     # the window leaves full screen when the dialog opens
node scripts/dev/controls/fullscreen-dialog.mjs parented smart nopresent   # it stays full screen; the dialog has the keyboard
```

So NOIR's dialog is only `show_all()`ed. (Needs gcc, the GTK 3 development files, Xvfb, i3, xdotool and xprop.)

## What the saved picture is, measured

The saved file was compared with the film itself (`ffmpeg` decoding the same clip): it is the size of the film, it is the
frame libmpv was showing when it was paused (the frame the engine's clock gave, or the next one; brightness PSNR at least
38 dB against the right frame, and the next-best frame scores more than 8 dB lower), and its colours match (PSNR 30 dB
or better after an area-averaged reduction, which is how the two were compared). It contains no subtitles and nothing of
NOIR's interface.

One decision to know about: while the Save dialog is open, a subtitle that is on screen **stays visible behind the
dialog** (the controls are hidden; the subtitle belongs to the film's picture). It is never in the saved file.

## What was tested

| What | How | Result |
|---|---|---|
| The workflow with a real video, the real engine and a real browser: controls hidden in the same breath as the key (before the engine is asked), the film paused on the frame, the saved file is that frame at the film's size, playback resumes, a paused film stays paused, an unwritable destination and a dialog that cannot open are reported and the film plays on, JPEG when chosen (never under a PNG name), full screen, the player's own keys unharmed, nothing happens on other screens or when nothing plays, the Arabic layout; the shortcut screens in Settings (current shortcut, Reset, why a combination is refused, the first usable combination is taken and the old one stops working, the engine refusing an unusable shortcut) | `tests/e2e/screenshot.test.mjs` | 14 pass |
| The real window under Xvfb and i3 (the real GTK *Save* dialog, real libmpv painting the film into the window, keys through the X server): the dialog is a modal transient child; behind it the controls are hidden (read from the page) and the film is still (read from the engine, and from the screen: the uncovered columns match the saved picture); the saved PNG is the size of the film and that frame; the film plays on; Enter saves into the remembered folder; Escape saves nothing and resumes; a paused film stays paused; **full screen stays on while the dialog is open, and the film plays on afterwards**; the folder dialog; a shortcut chosen in Settings; the Arabic layout | `scripts/dev/real-window-screenshot.mjs` | 44 pass (also after the colour work, on the final binary) |
| Full screen in the real window, tiled and floating, which this feature must not disturb | `scripts/dev/real-window-fullscreen.mjs` | 56 pass (on the final binary) |
| The shortcut grammar, the suggested name and the format rules, the dialog helpers | `tests/unit/shortcuts.test.ts`, `crates/noir-core` unit tests (`config::shortcut`, `playback::service::capture`), `cargo test -p noir --lib -- dialogs` | pass (the whole suites are in the build report) |
| The Windows side compiles | `cargo check -p noir --lib --target x86_64-pc-windows-gnu`: no errors, no warnings | pass |
| The one libmpv command the feature rests on, with the **Windows** libmpv under Wine | `tests/stream/capture.test.mjs` through `scripts/windows/stream-test.sh`: `screenshot-to-file … video` on a paused film, as PNG and JPEG, into a folder named with Arabic and accented letters; the files are decoded and compared with the film | pass: 4 of 4 (the PNG is the film's size, whole, and the frame the film stopped on; the JPEG is the same picture) |

**Not tested:** the native Windows *Save* dialog, and anything in a real WebView2 window on Windows (the Windows build
uses the plugin's dialog with the NOIR window as its parent; it compiles, and the page and engine parts above are shared,
but it has not been run on Windows; only libmpv's own capture command was run with the Windows library, under Wine); Wayland; a compositing window manager; window managers other than i3 (the GTK
dialog is an ordinary transient dialog, which they treat as such, but only i3 was run); macOS.
