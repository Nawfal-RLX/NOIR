# NOIR on Windows

NOIR for Windows 10 and 11 (x64) is built from the same Rust engine and the same interface as the Linux build.
This page says what ships, how the picture gets on screen, what was checked and **what was not**, and where to
look when something is wrong.

> **Honesty note.** NOIR was developed in a Linux container. Everything below that says *verified* was run, and
> the command that runs it is given. A real Windows PC, WebView2, a real graphics driver and real hardware
> video decoding were **not** available there; they are listed under [What was not verified](#what-was-not-verified).

## What ships

| File | What it is |
|---|---|
| `NOIR-Setup-x64.exe` | NSIS installer, made by Tauri's bundler with NOIR's own look: a welcome page, a five-page tour of the application (real screenshots), the install folder, progress, and a finish page with *Launch NOIR*, *Create desktop shortcut* and a link to the guide. Installs for the current user (no administrator rights), adds shortcuts, an *Apps & features* entry and an uninstaller, keeps your library and settings when you update or uninstall (see [Your data](#your-data)). How it is made: [`scripts/installer/README.md`](../scripts/installer/README.md). |
| `NOIR-Portable-x64.zip` | The same program in a folder. Unzip anywhere, run `NOIR.exe`; everything NOIR writes goes to `NOIR-Data` beside it. |

Both contain `noir.exe`, `WebView2Loader.dll`, `libmpv-2.dll` (see below), `fallback\vulkan-1.dll`, a short
`README-WINDOWS.txt`, the licence texts under `licenses\` and **the guide**, `guide\index.html`: one page that works
offline and explains how to name folders, how to add a TMDB key, the keyboard shortcuts and where the data lives (source:
`assets/guide/index.src.html`, built by `scripts/guide/build-guide.py`). The installer's last page links to it.

* **libmpv.** `libmpv-2.dll` is the *LGPL* build published by
  [zhongfly/mpv-winbuild](https://github.com/zhongfly/mpv-winbuild) (release `2026-11-24-35efcf53d5`); its SHA-256
  is pinned in `vendor/windows/libmpv.lock.json` and the packaging step refuses any other file. It is
  self-contained except for `vulkan-1.dll`, which belongs to the graphics driver. A computer without one gets
  NOIR's own stand-in from `fallback\` (used only when System32 has none).
* **WebView2.** The interface is shown by Microsoft's WebView2 runtime, which Windows 11 and current Windows 10
  have. The installer runs Microsoft's bootstrapper silently when it is missing (this needs an internet
  connection once). The portable zip needs the runtime to be installed already.
* **DLL loading is hardened.** NOIR restricts the DLL search path at start-up and loads libmpv by absolute path from
  its own folder, so a `libmpv-2.dll` (or `vulkan-1.dll`) planted in the current folder or on `PATH` is never
  used. `NOIR_LIBMPV` may name another libmpv; a relative value means "in NOIR's folder".

## Your data

| | Installed | Portable |
|---|---|---|
| Library database, settings, logs | `%APPDATA%\noir` | `NOIR-Data\data`, `NOIR-Data\config` |
| Artwork cache | `%LOCALAPPDATA%\noir\cache` | `NOIR-Data\cache` |
| WebView2 profile | `%LOCALAPPDATA%\app.noir.desktop\EBWebView` | `NOIR-Data\webview` |

Portable mode is switched on by the file `noir-portable.txt` beside `noir.exe` (the zip contains it).
`NOIR_DATA_DIR` overrides both. Your media files are never moved or changed.

**Uninstalling.** The uninstaller has a box, *Delete the application data*, which starts **unticked**. Ticked, it
also removes `%APPDATA%\noir`, `%LOCALAPPDATA%\noir` and the WebView2 profile; unticked, they stay for the next
install. `uninstall.exe /S` (silent) keeps them; `uninstall.exe /S /DELETEAPPDATA` removes them. The switch is a NOIR
addition: Tauri's own template has none.

## How the picture gets on screen

> **Linux uses this route by default too**, since the flicker report described in [FLICKER.md](FLICKER.md). The older
> Linux route, libmpv drawing into a native surface behind a transparent web view, is still there as an option
> (`NOIR_VIDEO_SURFACE=native`). What follows applies to both systems unless it says "on Windows".

### What went wrong in the first Windows build

The first Windows build played the **sound** and showed a **black picture**. That build drew libmpv's frames into a
child window placed *behind* a transparent WebView2, the way the Linux build then did with a GTK surface. Windows does
not compose windows that way: the web view's own window covers the whole client area, so what a sibling window draws
underneath is clipped away or never shown, and whether a transparent WebView2 reveals anything behind it depends on
the desktop compositor and the driver. The player was working (the sound, the clock and the controls all were) and
there was simply no way for its picture to reach the screen.

That is an **inference** from how Windows and WebView2 work and from the symptom (pure black, no error banner, sound
fine); it could not be reproduced here, because there is no Windows desktop in the development environment.
The replacement does not depend on it being right: it removes the thing that was in doubt.

### The design now

There is **no surface behind the page** (on Windows, and on Linux by default). The picture is ordinary page content:

```text
libmpv ──(software render API, rgb0)──▶ render thread ──▶ newest picture ──▶ loopback server
                                                                                  │  GET /frame
player page  ◀── canvas (WebGL, or a 2D canvas) ◀── fetch, one request per picture ┘
```

1. libmpv renders each frame (video, subtitles, everything it would draw) into memory, on its own thread.
2. The newest picture waits in a one-slot mailbox. If the page is slow, older pictures are replaced, never queued, so
   the sound and the clock never wait for the screen.
3. A small HTTP server inside NOIR, bound to `127.0.0.1` on a port the system chooses, hands the newest picture to
   the page. One request carries the size the page wants, so the picture is drawn at the size it is shown at.
4. The page paints it on a `<canvas>` under the controls (WebGL; a plain 2D canvas where WebGL is missing).

Everything the controls do (pause, seek, subtitles, audio tracks, full screen, volume …) is unchanged: it goes to
libmpv through the same commands as on Linux. libmpv is still the only player; there is no `<video>` element.

**The server is local and private.** It listens on the loopback address only; every run has a new 128-bit random
secret that the request must carry; the `Host` header must be the loopback address (so DNS rebinding does not work);
the page's `Origin` must be NOIR's own (`tauri.localhost`, `localhost`, `127.0.0.1`); it serves pictures and its own
counters and nothing else (no files, no library data). The page's content security policy allows it by naming
`http://127.0.0.1:*` in `connect-src` (`src-tauri/tauri.windows.conf.json`, and `tauri.linux.conf.json` for the Linux
default; macOS has no picture route).

**Smoothness.** A picture that arrives at the page too slowly is skipped, not waited for. The page counts the skipped
pictures; if more than a fifth are lost over a second and a half it asks for smaller pictures (75 %, 50 %, 35 % of the
size they are shown at) until it keeps up, and tries a larger size again after 20 smooth seconds (waiting 90 seconds
if the larger size did not hold). The canvas is shown at the same size throughout; a smaller picture is only a little
softer. By default pictures are at most 1920×1080 (`NOIR_STREAM_MAX_PIXELS` changes the limit, up to 3840×2160).

**Hardware decoding.** With *Hardware decoding* on (Settings → Playback) libmpv still decodes on the graphics chip
where it can, and copies each decoded frame back to memory for the page (`auto-copy-safe` and friends). That keeps
the heavy part of decoding off the processor, at the price of the copy. It is **not** zero-copy rendering and there is
no HDR tone-mapping beyond libmpv's defaults.

**Self-checks.** The page reads a few pixels back from the canvas right after drawing and compares them with the
picture. If WebGL accepted the picture and shows nothing, the page switches to a plain canvas by itself and writes why
to the log. If no picture reaches the page at all while the film plays, the player says so on screen and the log gets
the reason (instead of a silent black screen).

### When the picture is black or missing

1. Settings → Playback → *Video output* should say the picture is drawn by NOIR's player and shown on the player
   page. If it says there is no video output, the note under it says why.
2. Open the log: `%APPDATA%\noir\logs` (portable: `NOIR-Data\data\logs`). Look for
   * `picture stream ready` — the server started (and its address);
   * `the player page cannot get the picture` — the page could not fetch pictures; the line carries the reason
     (for example a security product blocking `127.0.0.1`);
   * `the player page's picture had a problem` — the page changed how it paints and says why;
   * `libmpv has pictures but the player page is not fetching them` — libmpv is drawing and nobody is asking.
3. `NOIR_VIDEO_SURFACE=off` starts no picture route at all, so no film can be played (the player says that the video
   window is not available): it is only for telling NOIR's video code from the rest of the program while diagnosing.
   `NOIR_STREAM_MAX_PIXELS=921600` limits pictures to 1280×720 on a slow computer.

## Full screen: why the lists shook, and the fix (Windows only)

**What was seen.** On a Windows laptop (1920×1080) the interface flickered and jittered in full screen: the rows of
posters shook, in the window much less. Linux (WebKitGTK) never did.

**The cause, not a coat of paint.** WebView2 (Chromium) draws a page's scrollbar *inside* the window and takes its
width out of the page; WebKitGTK draws overlay scrollbars that take none. The poster grid works out how many
columns fit from the page's width, and the cards' height then decides whether the page is tall enough to need a
scrollbar at all. A page about as tall as the window (which is what a full-screen window on a large display is) has
no stable answer: *scrollbar → narrower page → fewer, taller… or more, shorter cards → the page fits → no scrollbar →
wider page → …*, once per frame, for as long as the window keeps that size. Nothing animated, nothing was slow: the
layout never settled.

**The fix.** The scrolling area reserves the scrollbar's room all the time, on Windows only:

```css
html[data-platform='windows'] .shell__content { scrollbar-gutter: stable; }   /* src/styles/shell.css */
```

The page's width is then the same with and without a scrollbar, so there is nothing left to flip. No animation,
transition or effect was removed or slowed; Linux's rules are untouched (`data-platform` is stamped on `<html>` at
start-up from the platform the application reports).

**How it was checked.** Chromium is WebView2's engine, and with `--hide-scrollbars` left out its scrollbars take room as
they do on Windows; a browser context with a Windows user agent makes the page pick the Windows rules.

* `node scripts/dev/scrollbar-loop.mjs --dpr 1.25 --pages /series,/library --span 20` (the control: Linux rules, the
  scrollbar taking room) **found the flip at 6 window heights** (15 flips in 20 frames each); with `--platform windows`
  it found **none**. Exit codes 1 and 0.
* `tests/e2e/scrollbar.test.mjs`, 6 tests, all pass: Windows rules at 125 % and 133 % scaling on the series, anime and
  library pages (every window height around the page's own height, no flip), Linux keeps `auto`, and the control above
  must still find the flip (so the sweep can see it).

**Not verified:** a real Windows PC with real WebView2. Chromium on Linux stands in for it. If the shaking is ever
seen again, the same script finds the window height it happens at.

## Screenshots and colours on Windows

The screenshot feature (`Ctrl+Shift+S`, see [SCREENSHOTS.md](SCREENSHOTS.md)) and the colour themes (see
[APPEARANCE.md](APPEARANCE.md)) are the same code on every platform: the picture comes from libmpv's own
`screenshot-to-file` command (the film's pixels, not a picture of the window), the colours are CSS values set by the
interface. What differs on Windows is only the Save dialog: it is the system's own file chooser, opened through the
Tauri dialog plugin as a child of the NOIR window (Linux needed a hand-built GTK dialog; Windows does not).

* Verified for Windows: the Windows application **compiles** with the feature (`cargo check` for
  `x86_64-pc-windows-gnu`, and the production cross-build below).
* Verified on Linux only: the whole workflow (the key, the hidden controls, the pause, the Save dialog, the saved file)
  and the frames (see SCREENSHOTS.md).
* Verified under Wine with the Windows build of libmpv: the one command the feature rests on.
  `tests/stream/capture.test.mjs` (part of `scripts/windows/stream-test.sh`) pauses a film with the shipped
  `libmpv-2.dll`, asks it for `screenshot-to-file … video` the way the player does, and finds a PNG of the film's own
  size that is the very frame the film stopped on (the best of the nine neighbouring frames scores 45 dB against 22 to
  23 dB for the next best) and a JPEG of the same picture, both written into a folder whose name has Arabic and
  accented letters. Wine is not Windows: this says the shipped libmpv can do it, not that a PC does.
* **Not verified:** the Windows Save dialog as a person sees it, a capture with the Windows `libmpv-2.dll` on a real
  machine (under Wine it works, see above), and how WebView2 draws the themes.

## What was verified

### On a real Windows PC (reported by the maintainer, not run in the development environment)

* **Audio and video on an episode.** After the picture was moved from a window behind the page onto a canvas in the
  page (the second Windows build, 1 December 2026), the maintainer installed that build on a real Windows computer,
  played an episode and reported that **both the sound and the picture work**; the black screen of the first Windows
  build is gone. That is the whole of what was confirmed: a manual test of that one build, not an automated one, and
  it did not cover anything listed under [What was not verified](#what-was-not-verified). A later build was seen on a real
  Windows laptop only as far as the full-screen shaking described [below](#full-screen-why-the-lists-shook-and-the-fix-windows-only);
  the fix for it, the themes, the screenshot shortcut and the installer have not been confirmed on a real PC.

### In the development environment

All of these ran in the development environment (Linux, two CPU cores, no GPU) and passed when this page was written.

| Check | Command | What it proves |
|---|---|---|
| 79 `playback::` tests with the real libmpv 0.37 (Linux) | `cargo test -p noir-core playback::` | The render thread, the mailbox, the server, colour order and orientation (SMPTE bars: red is red, left is left, top is top), ≥ 20 distinct frames in 4 s, resizing while paused, the size limit, subtitles drawn into the picture, nothing drawn when the page never asks, shutdown without a hang. |
| The picture pipeline in a real browser, Linux libmpv | `npm run test:stream` | Chromium runs the player page's own fetch loop and painters (unchanged), under the Windows build's real content security policy, and the test reads the **canvas pixels** back: bar colours and orientation for WebGL and for the 2D canvas, 24 pictures a second at 640×360, resizing, a 1080p stress with the automatic size reduction, refusal of a foreign origin, a wrong secret, and a policy without the loopback. |
| **The same suite with the Windows engine** | `scripts/windows/stream-test.sh` | `stream_probe.exe` (cross-built for Windows from the same Rust code as `noir.exe`) with the shipped `libmpv-2.dll` running under **Wine**, serving over Wine's Winsock to Chromium. Same assertions: 9 picture tests, and with the 4 screenshot tests below, 13 of 13. |
| **The screenshot command with the Windows libmpv** | `tests/stream/capture.test.mjs`, run by `scripts/windows/stream-test.sh` (and by `npm run test:stream` on the Linux libmpv) | `stream_probe.exe --capture` pauses a generated test film, asks libmpv for `screenshot-to-file … video` as a PNG and as a JPEG, into a folder named with Arabic and accented letters; the test decodes both with ffmpeg: the PNG has the film's size (640×360), is whole (IEND chunk), and is the frame the film stopped on (45.0 dB against 23.0 dB for the next best frame); the JPEG is whole, the same size, and 52.9 dB from the PNG. 4 of 4 under Wine with the shipped `libmpv-2.dll` (mpv v0.42.0-228) and 4 of 4 on the Linux libmpv 0.37. |
| The real player page with a picture | `npm run test:e2e` (`tests/e2e/player-stream.test.mjs`) | The real interface and engine: the film is on the canvas in colour (screenshot pixels, not a black rectangle); pause keeps the picture and play moves it; the picture follows the window size; broken WebGL is detected and replaced by a 2D canvas, with the reason in the log; a blocked picture shows the warning on screen and in the log while sound and controls go on. |
| DLL search hardening, with and without Vulkan | `scripts/windows/loader-security-test.sh` | Under Wine's loader, 16 scenarios: planted DLLs in the current folder, on `PATH` or named by a relative `NOIR_LIBMPV` are never mapped (with *control* runs that show each planting does hijack an unguarded load); a libmpv whose companion DLLs are missing is reported by name, and decoy companions in the current folder or on `PATH` are never mapped; the Vulkan stand-in is used only when the system has none; a real video is drawn and served in that state. The companion scenarios use a **synthetic** library built from `scripts/windows/loader-test/needs-companions.c` (it imports from `avcodec-61`, `avformat-61`, `libass-9` and `libgcc_s_seh-1` and plays nothing) unless a real shared libmpv build is passed as the second argument; the test prints which one it used. |
| Installer and portable zip | `scripts/windows/installer-test.sh` | Under Wine: silent install, files in place (program, libmpv, guide, header picture), shortcuts, *Apps & features* entry, upgrade keeps data, uninstall keeps data, `/DELETEAPPDATA` removes it, the portable zip's contents and a start in portable mode. |
| Every page of the installer and the uninstaller | `scripts/installer/test-pages.sh` | Under Wine, on a private X display: the real installer and uninstaller are driven page by page and **photographed** (welcome, the five tour pages including the round Previous/Next buttons, install folder, installing, finish, uninstall confirmation with the data box unticked and ticked, uninstall complete); then the files, shortcuts and data are checked, including that ticking the box removes the data and leaving it unticked keeps it. |
| The full-screen scrollbar flip | `node scripts/dev/scrollbar-loop.mjs --platform windows` and `tests/e2e/scrollbar.test.mjs` | In Chromium with scrollbars that take room and a Windows user agent: no window height around the page's own height flips the scrollbar (6 tests); the same sweep with the Linux rules finds the flip at 6 heights, so it can see the problem. See [Full screen](#full-screen-why-the-lists-shook-and-the-fix-windows-only). |
| The guide | `npm run guide:check` | In Chromium at desktop and phone width: no request to the network, no console error, every in-page link, pictures and alternative text, heading order, no sideways scrolling, text contrast (WCAG AA). |

## What was not verified

* **A real Windows PC, in the development environment.** No Windows desktop was available there; the only
  real-Windows result is the maintainer's report above (an episode with sound and picture). Nothing else was run on one.
* **WebView2 itself, the Windows compositor, a real GPU driver** as *measured* checks. Wine and Linux Chromium stand
  in for them in the automated suites. The design was chosen *because* it does not depend on them; the maintainer's
  playback test is the first evidence that it works there.
* **Hardware decoders on Windows** (`d3d11va`, `dxva2`) and the copy-back path with real hardware.
* **Smoothness on real PCs.** The numbers measured here (for example: all 30 pictures a second at 1080p after the
  automatic reduction to half size, against 13 of 30 at full size in the 2-core sandbox's software-GL browser) show
  that the mechanism works; they say nothing about your computer.
* **Fullscreen and window behaviour** in the Windows application. The scrollbar fix for the shaking lists was checked in Chromium (WebView2's engine) with a Windows user agent, not in WebView2 on a Windows PC.
* **The screenshot shortcut and the colour themes on Windows**: the native Save dialog, a capture with the Windows `libmpv-2.dll` on a real machine (under Wine the command works, see above), and how WebView2 draws the colours. They compile and are tested on Linux (see [SCREENSHOTS.md](SCREENSHOTS.md) and [APPEARANCE.md](APPEARANCE.md)).
* **The installer as Windows draws it.** The pages were photographed under Wine at 100 % scale. Not run on Windows: the
  title bar (the dark one of Windows 10 and 11 is requested through DWM, which Wine ignores), scaling above 100 %, the
  real WebView2 bootstrapper (the test prefix declares the runtime present with a stand-in registry key), the **Launch
  NOIR** box on the finish page (Tauri's helper that starts the program needs the Windows shell, which Wine has not),
  and a click on the guide link.
* Live TMDB and AniList access from Windows.
* **Everything on GitHub.** `.github/workflows/windows-release.yml`, `.github/workflows/ci.yml` and
  `scripts/windows/installer-smoke.mjs` (which installs, upgrades and uninstalls on a real Windows runner) have **never
  been run**: not on GitHub, not on Windows, not under Wine. They exist so that the first check on real Windows is one
  click away; until someone runs them they are untested code, and their first run is a test of them as much as of the
  installer. The commands inside them were run by hand (see the table above), the set-up around the commands was not.
  The Windows workflow starts only by hand (*Actions → Windows release → Run workflow*); nothing starts it by itself.
* **Code signing.** `NOIR-Setup-x64.exe` and `noir.exe` are unsigned, so SmartScreen may warn.

Fullscreen, smoothness at 1080p on real hardware, hardware decoding, subtitles and audio-track switching on real
Windows have **not** been reported either way; they are untested there, not known to work. If the picture is ever
black again, the log lines above say which step failed.

## Building

The Windows build here is a cross-build from Linux (`x86_64-pc-windows-gnu`, statically linked C runtime):

```bash
source scripts/windows/cross-env.sh          # target, linker, Wine runner, crt-static
node scripts/windows/fetch-libmpv.mjs        # once: downloads and checks libmpv-2.dll
npm run installer:plugin                     # the installer's skin plugin (needs gcc-mingw-w64-i686 and nsis)
npm run installer:art                        # its pictures, from the logo and assets/screenshots
npm run installer:template                   # src-tauri/windows/installer.nsi, from Tauri's stock template (already in the tree)
node scripts/windows/stage.mjs               # libmpv, the Vulkan stand-in, licences, README and the guide
npx tauri build --target x86_64-pc-windows-gnu --no-bundle
mkdir -p target-win/pre-bundle && cp target-win/x86_64-pc-windows-gnu/release/noir.exe target-win/pre-bundle/
npx tauri bundle --target x86_64-pc-windows-gnu --bundles nsis
python3 scripts/windows/make-portable.py target-win/pre-bundle/noir.exe \
        target-win/x86_64-pc-windows-gnu/release/WebView2Loader.dll NOIR-Portable-x64.zip
```

The installer is `target-win/x86_64-pc-windows-gnu/release/bundle/nsis/NOIR_1.0.0_x64-setup.exe`; the release calls it
`NOIR-Setup-x64.exe`. `tauri bundle` stamps the kind of bundle into the `noir.exe` it finds, which is why the portable
zip is made from a copy taken before it (in the builds made for this release the stamp changed three bytes, and the
installer test checks that nothing else in the installed program differs from the build). The Tauri CLI reads the list of installed Rust targets from `rustup`; if that list is wrong on
your machine, `rustup target add x86_64-pc-windows-gnu` fixes it.

A build made this way is a *successful Windows build*, which is not the same thing as a *verified Windows playback
session* — see above.
