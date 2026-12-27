# Flicker in the release build

Two reports, two rounds of work:

1. *"`./target/release/noir` flickers heavily; `npm run tauri:dev` does not."* The page itself repainted more than
   it needed to. That is [round 1](#round-1-what-the-page-itself-did), further down.
2. *"The flickering issue has NOT been fixed … the production build still flickers heavily"*, with a screen
   recording and an i3 configuration from the computer it happens on. That is [round 2](#round-2-the-recording-from-a-cachyos-desktop-i3-no-compositor),
   next.

This page says what was looked at, what was found, what was changed, what was measured (and on what) and what could
**not** be tested. It does not claim that the flicker on your computer is gone. Every measurement here was made on a
computer without a graphics card, and the thing that most likely matters (how your graphics driver and X server
present NOIR's window) cannot be seen from there.

## Round 2: the recording from a CachyOS desktop (i3, no compositor)

**Report:** the production build (`npm install`, then `npm run tauri:build`) still flickers heavily. Attached: a
screen recording and the i3 configuration. The computer: CachyOS (Arch), i3 on X11, **no compositor** (no picom), no
wallpaper tool (the root window stays black), English and Arabic keyboard layouts, output `HDMI-1` at 1920 × 1080.

### What the recording shows

The recording was made with `ffmpeg -f x11grab -framerate 30 -video_size 1920x1080 -i $DISPLAY -t 10 -c:v libx264
-preset ultrafast -crf 23`: ten seconds at 30 frames per second (300 frames), NOIR in the left half of the screen
and a terminal in the right half, then NOIR made full screen. I measured every frame on its own (the mean
brightness of the whole frame and of each half). 74 of the 300 frames are **pure black** (a mean below one grey
level out of 255):

| Frames (1 to 300) | What is on the screen |
|---|---|
| 10–11 and 16 | the **left half (NOIR)** is pure black for one or two frames; the terminal in the right half is not |
| 51–55 | the right half (where the terminal was) turns black |
| 56–113 | the **whole screen is pure black for 1.9 seconds**; at frame 114 the page appears, full screen |
| 118, 138, 183, 190, 223, 231, 234, 237, 242–244, 269, 282, 296–297, 300 | 13 more blinks of the **whole screen**, one to three frames each (33–100 ms) |

What this says, and what it does not:

* A blink is a frame in which the window showed **nothing at all**, pure black. It is not a repaint with other
  content: the page before and after a blink is the same page, apart from video-encoder noise.
* The terminal does not blink when NOIR does (frames 10, 11 and 16). So it is NOIR's window, not the screen, the
  recorder or the display.
* The mouse pointer stays still, but the page moves: it scrolls up and down (the home page's featured picture slides
  in and out, and the mean brightness of the screen goes from 54 up to 73 and back between frames 148 and 209).
  That is the mouse wheel. Several blinks come while the page scrolls, some after it has reached the end where
  nothing moves any more, and the gaps between blinks are irregular (3 to 45 frames). (My first reading of the
  recording said the page was not moving and the blinks came by themselves. That was wrong.)
* Frames 51 to 113 are NOIR being made full screen (most likely i3's `fullscreen toggle`, which I cannot see in a
  recording of the screen): for 63 frames, 2.1 seconds, the enlarged window shows nothing before the page appears at
  its new size.

### What the i3 configuration says

Nothing unusual: a one-pixel border on every window, black client colours, `fullscreen toggle` on Mod4+f, no
compositor, `xset s off` and `xset -dpms` (the server does not blank the screen), `xrandr --output HDMI-1 --mode
1920x1080 --rate 60`. Two things follow. Without a compositor the X server shows exactly what each window's buffer
holds at every moment, so a frame in which NOIR's window hands over an empty buffer is visible as black. And the
black does not look like i3's: `client.background` is `#ffffff`, which i3 documents as the colour that shows where a
window does not cover its frame, and the recording is black, not white, so the black is most likely the window's own
buffer.

### What I could reproduce, and what I could not

`scripts/dev/flicker-repro.mjs` re-creates the scene on a display of its own: 1920 × 1080, i3 with a configuration
like yours (`scripts/dev/fixtures/i3-like-user.conf`), NOIR tiled beside another window, the same `ffmpeg` command,
then NOIR full screen, then the mouse wheel in bursts with the pointer standing still, then idle. 14 seconds, 420
frames, read back frame by frame.

| Build (same display, one run each) | pure-black frames | the new area when NOIR is enlarged |
|---|---|---|
| before this change, default (the native surface on its software path) | 0 | black for 12 frames (0.4 s) |
| before this change, OpenGL surface forced (`NOIR_VIDEO_SURFACE=gl`) | 0 | black for 16 frames (0.53 s) |
| the final build, `NOIR_VIDEO_SURFACE=native` (the old route, kept as an option) | 0 | black for 8 frames (0.27 s) |
| the final build, default (the picture stream) | 0 | the page's own colour for 7 frames (0.23 s) |

The black gap lasts 8, 12 or 16 frames from one run to the next on the old route, so do not read anything into the
frame counts. What is consistent is the colour: black on the old route, the page's own colour with the picture stream.

* **The black blinks did not reproduce.** The test computer has no graphics card: OpenGL is drawn by the processor
  (llvmpipe), there is no DRI3, no driver-side buffer swap, no GPU. Whatever makes your window blink needs something
  that only exists on a real graphics stack, and I cannot run one here.
* What did reproduce is the gap on enlarging: the new area was black until the window had painted at its new size,
  0.27 to 0.53 seconds here against 2.1 seconds in your recording, which fits a heavier path on a real driver. With
  the picture stream the same area shows the page's colour instead of black.

### The most likely cause (a hypothesis from the source code, not something I saw on hardware)

Before this change NOIR drew the film on Linux in a native surface *behind* a transparent web view: an RGBA window
holding a `GtkOverlay` with a `GtkGLArea` (or a drawing area) at the bottom and the web view on top, the page made
see-through while a film played. Reading GTK 3.24's source (`gdk/gdkwindow.c`, `gtk/gtkglarea.c`) shows what that does
to the **whole window**:

* realising a `GtkGLArea` creates the GL *paint context of the top-level window* (`gdk_window_create_gl_context`
  calls `gdk_window_get_paint_gl_context`);
* from then on `gdk_window_begin_paint_internal` paints **everything in the window through OpenGL**: it clears to
  transparent black (`glClearColor(0, 0, 0, 0)`), uploads what GTK drew as a texture and presents it with
  `gdk_gl_context_end_frame`, a buffer swap whose update region comes from the buffer age;
* hiding the `GtkGLArea` does not undo it: the paint context lives as long as the window.

So every repaint of the page, not only of the film, depended on the graphics driver's buffer swap. With no
compositor, a swap that presents a buffer that is not (or not yet) filled shows as what the recording shows: the
whole window pure black for a frame or a few. A full-screen switch, which makes the buffers be created again at the
new size, could leave it black for a long time. It also fits that a computer which draws OpenGL in software shows none
of this. **It is a hypothesis.** I have not seen it happen and cannot see it from here.

Similar symptoms are known for WebKitGTK on X11, independently of NOIR (I have read these; I have not matched them to
your machine). Tauri's page *Linux Graphics Issues* (`https://v2.tauri.app/develop/debug/linux-graphics/`) lists "The
window flickers, especially while resizing" among the symptoms of WebKitGTK and the graphics driver disagreeing, "on
some setups, most often NVIDIA GPUs", and offers `WEBKIT_DISABLE_DMABUF_RENDERER=1` (at the cost of the faster
rendering path) and, as a last resort, `WEBKIT_DISABLE_COMPOSITING_MODE=1` (no accelerated compositing at all). WebKit
bug 272364 describes glitchy screen pixels for a transparent GTK 3 web view with DMABuf since WebKitGTK 2.42
(`https://bugs.webkit.org/show_bug.cgi?id=272364`); bug 303811 a blank web view on an NVIDIA RTX 50 card on Arch with
WebKitGTK 2.50.3 (`https://bugs.webkit.org/show_bug.cgi?id=303811`), where the DMABuf switch also stops
`backdrop-filter`. I do not know which graphics card you have: the output name `HDMI-1` is common to all of them.

### What was changed

On Linux the picture now goes the way it already goes on Windows, where you verified it: libmpv draws every frame **in
memory** (its software render API), a small server that listens only on `127.0.0.1` hands the newest one to the player
page, and the page paints it on a canvas under the controls. The window is then a plain, opaque web view: no RGBA
window, no `GtkOverlay`, no `GtkGLArea`, no transparent web view, and nothing in it painted through OpenGL by GTK.
That removes the mechanism described above instead of tuning it. What changed in the files:

* `src-tauri/src/surface.rs`: the choice of route is `NOIR_VIDEO_SURFACE`, read by `Route::parse` (unit-tested).
  Unset, `stream`, `auto` or anything not listed: **the picture stream** (new default on Linux; unchanged on
  Windows). `native` (or `gl`, `software`): the old native surface, kept as an option. `off`: no picture route at
  all.
* `src-tauri/tauri.linux.conf.json` (new): the Linux content security policy allows the page to fetch from the
  loopback address, as the Windows one does.
* `crates/noir-core/src/playback/diagnostics.rs`: with `NOIR_DIAGNOSTICS=1` the log line now also carries the
  stream's counters, so a log from your computer says whether pictures are being drawn, fetched, replaced or refused.
* `scripts/dev/flicker-repro.mjs`, `scripts/dev/play-probe.mjs` and `scripts/dev/fixtures/i3-like-user.conf`: the tools
  used for the measurements below. `scripts/dev/flicker-matrix.sh` is for your computer: it records NOIR on your own
  screen under six settings and counts the black frames in each (see the last section).

### Measured (all of it on the computer without a graphics card)

* **The same scene as above** (table above): 0 pure-black frames before and after; the enlarged area is no longer
  black.
* **The plain production build**, the binary `npm run tauri:build` produces, started the way a desktop launcher
  starts a program (`scripts/dev/launch-smoke.sh`): the window appears, keeps running, the log says `picture stream
  ready`, and the process quits when asked. Passed.
* **The real window plays a film on the new default route.** A 1080p, 30 frames per second H.264 test film, 10 s
  measured after a 3 s warm-up: the picture is on the screen (a screenshot of the display shows the film's colour bars
  and its time code across the whole screen: about 1,480 different colours in its middle, none of it dark). In the 13
  seconds since the film started libmpv drew 402 pictures (mean 4.9 ms each, worst 16.6 ms), the page fetched 354,
  48 were replaced by a newer one before anybody fetched them, none was turned down and there were no errors. The
  pictures were 960 × 540 at that moment: the page asks for smaller pictures by itself while it cannot keep up, and
  here WebGL is drawn by the processor (I did not log the page's own step).
* **What it costs.** Same small film (320 × 180), six seconds, same computer: the native software surface used 26, 28
  and 24 % of one processor core in all (three runs); the picture stream 168, 170 and 173 % (three runs: the web
  process 134 to 141 %, NOIR 13 to 14 %, the network process 14 to 25 %), 112 % with `WEBKIT_DISABLE_DMABUF_RENDERER=1`
  and 120 % with `WEBKIT_DISABLE_COMPOSITING_MODE=1` (one run each). With the 1080p film the stream used 171 % (two
  runs, both 171). **The new default uses clearly more processor than the native surface does** on this computer, and
  most of it is in the web process, where WebGL is drawn by the processor (llvmpipe). On a computer with a graphics
  card that part moves to the card, but the copy of every picture through memory stays; how much that costs there was
  not measured. If it is too much, `NOIR_STREAM_MAX_PIXELS=921600` limits the streamed picture to 1280 × 720.
* **The WebKit switches work with the new default.** With `WEBKIT_DISABLE_DMABUF_RENDERER=1` and with
  `WEBKIT_DISABLE_COMPOSITING_MODE=1` (each set alone) the window starts, the film plays and the picture is on the
  screen. That says the new route does not depend on a transparent page; it says nothing about whether either switch
  changes a flicker, which only your computer can show.
* **The old route still works as an option.** `NOIR_VIDEO_SURFACE=native` played the film in the real window on its
  software path with the picture on the screen. `NOIR_VIDEO_SURFACE=off` starts no picture route, and the player then
  says that the video window is not available.
* **The diagnostic script.** `scripts/dev/flicker-matrix.sh` ran end to end on the virtual display (four of its six
  settings, 12-second recordings): it started NOIR itself, made it full screen with `i3-msg`, moved the pointer and
  turned the wheel with `xdotool`, recorded, counted no black run in any of them and stopped only the copies of NOIR it
  had started. I looked at frames of a kept recording to confirm that the choreography happens (tiled, then full
  screen, the pointer on the page). The counting itself, run on your recording, gives 13 runs, 2.43 s in all, the
  longest 1.93 s, which is what counting frame by frame gives.
* **The rest of the program.** `cargo test -p noir-core -p noir` on the final code: 9 + 549 + 6 = 564 tests passed
  (one test helper that could lose a second HTTP answer when both arrived in one read, and failed once under load, was
  fixed and then run 30 more times with two processors kept busy: no failure), `cargo clippy --workspace
  --all-targets -- -D warnings` (also with the `e2e` feature) and `cargo fmt --all --check` are clean, `tsc --noEmit`
  is clean, `vitest`: 171 tests passed. The browser-driven end-to-end suite against the real engine and libmpv:
  10 files, 200 tests, 200 passed. The real-window walkthrough of the release build
  (`scripts/dev/release-walkthrough.mjs`): 52 of 52 checks. The locale and playback check
  (`scripts/dev/locale-check.mjs`, 12 launches of the real window): 43 of 43, with the film played, paused, resumed,
  sought, its progress saved and restored after a restart, and Arabic and English input.

### Not tested, and what is only my reading

* **Any real graphics card or driver** (Intel, AMD, NVIDIA; DRI3, Present, the DMABuf renderer) and any compositor.
  That is where your flicker is, and it is the one place I could not look.
* **That the black blinks are gone on your computer.** They did not reproduce here, so the connection between the
  cause I read in GTK's source and the blinks you recorded is an inference. If it holds, the blinks and the long black
  gap should be gone; if it does not, they are not, and the section below is where to go next.
* The picture stream **on a real graphics card**, with hardware decoding (`auto-copy-safe`, which copies decoded
  pictures back to memory), full-screen switching while a film plays, and Wayland: the stream has no X11-specific
  code, but that is not the same as having run it. On Windows it was verified by you.
* The processor cost on real hardware (see above): it may well be a price you have to pay for a window that does not
  flicker, or it may turn out not to be worth paying if the flicker has another cause.
* While the window grows, the newly exposed area shows the window's base colour, `#0a0a10`. The themes' own
  backgrounds are all near black but not identical: `#08080e` (Noir, the default), `#060a16` (Midnight), `#000000`
  (Black), `#0b0c0e` (Graphite), `#110a06` (Ember), `#07110c` (Forest), `#061118` (Ocean), `#0e0715` (Plum), `#13070b`
  (Wine), and whatever dark colour a custom background is (see [APPEARANCE.md](APPEARANCE.md)). The window's base colour
  stays one fixed value, because it is set before the interface has loaded and so before a theme could be read. That was
  left as it is: it shows for a moment, only in a strip that has just been uncovered, and no round of this work has
  tried to measure it.

## Round 1: what the page itself did

This round was done before the recording existed, from the report alone. It changed what the page does; it did not
touch the video route (round 2 did). The text below is as it was written then, apart from the headings.

### What could be tested, and what could not

The real window (the real shell binary, the real page) was run on an X server of its own (Xvfb with i3, 1440 × 900,
software drawing), against fake providers and a library of tiny real videos, and **filmed at 20 frames per second**
(`ffmpeg` on the X display). `scripts/dev/frame-stats.py` compares each frame with the one before and counts:

| Count | Meaning |
|---|---|
| changed | frames that differ from the previous one |
| big | frames in which more than 2 % of the picture changed at once (a repaint of the page) |
| flashes | frames whose overall brightness jumps by more than 3 grey levels and is back within two frames: what a flicker looks like |
| dip | the deepest drop in overall brightness that recovers within about 1.5 s (grey levels, 0 to 255) |

`scripts/dev/flicker-probe.mjs` also counts, from inside the page, what the page itself did: full-window loading
screens, navigation-rail removals, picture placeholders inserted, how many times the home picture was cut, engine
calls per second and document changes per second.

```text
node scripts/dev/flicker-probe.mjs --bin target/release/noir --label release            # the release executable
node scripts/dev/flicker-probe.mjs --bin target/debug/noir --label dev --vite           # what `tauri dev` runs
```

It needs `Xvfb`, `i3`, `ffmpeg`, ImageMagick and `xdotool`, and never touches your display, your library or your
settings (the X server, the home folder and the data folder are all temporary).

**Before any change, the release executable and the development build measured the same** in every phase (idle home,
idle library, idle title page, navigating): both had one flash on the idle home page, none anywhere else, and the
same few repaints when moving between screens. So the difference you see between the two is **not** something this
computer shows. A flicker that depends on the graphics driver, on how WebKitGTK composes the transparent web view
over the video surface, or on the compositor cannot appear on a computer that draws everything in software.

What was done instead: look for everything in NOIR's own page and shell that makes the window repaint more than
it needs to, or that shows a frame it should not, remove those, and measure that each one really went away.

### What differs between `tauri dev` and the release executable

Checked in the code and in the configuration:

| | `tauri dev` (debug build) | release executable |
|---|---|---|
| The page comes from | the Vite dev server, `http://localhost:5173` (modules one by one; a hot-reload socket stays open) | the files embedded in the executable, `tauri://localhost` |
| JavaScript | React's development build: `StrictMode` runs every effect twice, extra checks | production build, minified, split into chunks (a screen's code is fetched the first time it is opened) |
| Content security policy | the policy in `tauri.conf.json` (`csp`) is the one for the embedded pages; no `devCsp` is configured | enforced on the embedded pages |
| Logging | an extra layer writes to the terminal | log file only |
| Diagnostics | the technical log of a title (`services/diagnostics.rs`, `import.meta.env.DEV`) | none: compiled out |

What is **the same**: the window's configuration (`transparent: false`, background `#0a0a10`), the video-surface
chooser and the drawing code of the shell, the `noir:` artwork protocol (it already answers with
`Cache-Control: public, max-age=31536000, immutable`, in both), and the environment: `npm run tauri:dev` sets no
variable that the plain executable would not have (the scripts in `package.json` and `scripts/` set no `WEBKIT_*`,
`GDK_*` or `LIBGL_*` variable).

### What was found and changed

Each item names the cause in NOIR's own code, the change, and the measured effect (table below).

1. **A whole-window loading screen whenever a screen's code had to be fetched.** The lazily loaded screens (a title's
   page, Settings, Discoveries, the player) showed a window-sized spinner while their code arrived, which removed the
   navigation rail and top bar for a moment. Now the code of those screens is fetched in the background while the
   window is idle (1.2 s after start, then one every 0.4 s), a second `Suspense` boundary lives *inside* the shell so
   that only the content area can ever wait (the rail and the top bar never go), and the router changes screens
   inside a React transition (`v7_startTransition`) so the previous screen stays until the next one is ready.
2. **The home page cut from one featured picture to the next.** The hero's picture was unmounted and mounted again at
   every rotation (every nine seconds). It now cross-fades between the two pictures (`SwapArtwork`, opacity only).
3. **Pictures that were already seen faded in again.** Every card faded its picture in from transparent after a
   typeset placeholder, also for a picture the window had finished loading a second ago, so going back to a list
   repainted every card twice. The window now remembers which pictures have finished loading in this session (a
   bounded memory of 4,000 addresses, oldest forgotten first); a card for a known picture starts with the picture
   in place, with no placeholder and no fade. A picture that fails is forgotten again.
4. **A burst of engine events repainted the page again and again.** Every announcement of a library change refreshed
   all the lists at once. A fast engine working through a big library announces dozens a second. Refreshes are now
   coalesced: one refresh after 120 ms of quiet, and never less often than every 500 ms (the scan-progress status:
   250 ms and 1 s).
5. **A blurred layer behind every small badge on every card.** `backdrop-filter: blur(6px)` on the small badges asks
   the compositor for a blurred copy of what is behind each one. The badges now use a slightly more opaque
   background and no blur. (This is cheaper for the compositor; it was **not** measured separately here, since a
   computer without a graphics card cannot show what it costs on yours.)
6. **Switching seasons dissolved through the page background.** The season's picture and text came in from opacity 0.
   They now come in from 0.55, so the page never dips to the background colour. The seasons test of the real window
   watches every frame of a season switch for a flash of the stand-in card and for any change of the layout.

### Measured

Same probe, same display, same demo library, 20 frames per second. "old release" is the executable built before these
changes (kept for the comparison), "new release" the one built from this source, "new dev" the debug shell with the
Vite server.

| | old release | new release | new dev |
|---|---|---|---|
| Home, 21 s of rotation: picture cuts | 3 | **0** | 0 |
| Home, 21 s of rotation: flashes | 2 | **0** | 0 |
| Home, 21 s of rotation: deepest brightness dip | 5.57 | **0.45** | 0.57 |
| Home, idle 8 s: flashes | 1 | **0** | 0 |
| Opening Settings, Discoveries, a title, … (12 s): full-window loading screens | 2 | **0** | 0 |
| … the same: flashes | 1 | **0** | 0 |
| … the same: placeholders inserted | 65 | **20** | 20 |
| Moving between home, library, a title and its seasons (12 s): placeholders inserted | 101 | **57** | 57 |
| … the same: changed frames / repaints of more than 2 % | 28 / 7 | **17 / 5** | 16 / 5 |
| … the same: deepest brightness dip | 3.14 | **0.05** | 0.11 |
| Burst of 25 library announcements a second, library open: engine calls per second | 33.6 | **13.3** | 13.6 |
| … document changes per second | 65.3 | **13.6** | 15.0 |
| Burst, a title open: engine calls per second | 55.8 | **15.3** | 16.2 |
| Library idle 8 s, title idle 8 s: changed frames | 0 | 0 | 0 |

Read these numbers for what they are: counts from a recording of a window drawn in software. They show that the
page does less and shows fewer unwanted frames. They do not show how your graphics driver draws it.

The 57 placeholders that remain while moving are pictures seen for the first time (a placeholder is the right thing
to show before a picture exists). A brightness dip of about 8 remains in the screen-opening run (8.17 now, 8.43
before): that run replaces the whole content area five times in 12 s, between screens that are not equally bright, so
some dip is expected; its count of *flashes* is 0 now (1 before). I did not separate the dip any further.

### What was not changed

* The typeface (Archivo, a variable font loaded with `font-display: swap`) can swap once, on the first launch,
  when its file arrives. That is one change at start-up, not a continuing flicker.
* The action buttons at the top of a title's page and of the home page's hero (`backdrop-filter: blur(8px)`), the
  scrim behind dialogs, the footer of the first-run screens and the player's overlays still use a blur. Each is a
  single layer, not one per card.
* Nothing was done to the shell's drawing code in this round: no release-only draw path exists to fix. (Round 2
  changed the video route; see above.)

## If it still flickers on your machine

These are switches for finding out *which layer* is responsible. **None of them has been tried on your hardware**,
and none is promised to fix anything.

The quickest way to try them is `scripts/dev/flicker-matrix.sh` (run it in a terminal inside your X session, with NOIR
closed). It starts NOIR by itself under each setting below in turn, makes the window full screen with `i3-msg`, turns
the mouse wheel over the page with `xdotool` the way your recording does, records the screen with the same `ffmpeg`
command and counts the pure-black frames in each recording with ffmpeg's `blackdetect`. It takes about two and a half
minutes, writes a `summary.txt` with one line per setting plus your graphics card and driver, and keeps the recordings
that contain black frames. Its counting was checked against your recording: it finds the same 1.9 s gap and the same
short blinks as counting frame by frame. The script itself was run here on the display without a graphics card (see
*Measured* above) and never on yours.

To do it by hand instead, try the settings one at a time, from the same terminal, and record each with the command from
the top of this page (it is also in [TROUBLESHOOTING.md](TROUBLESHOOTING.md)).

* `NOIR_VIDEO_SURFACE=native ./target/release/noir` is the old route (the film in a surface behind a transparent web
  view). If the flicker is *worse* with it than without, that supports the cause described above. If it is the same,
  the cause is something else.
* `WEBKIT_DISABLE_COMPOSITING_MODE=1 ./target/release/noir` is WebKitGTK's own switch for drawing the page without
  accelerated compositing (scrolling may become less smooth). If the flicker stops, the cause is the compositing path
  of WebKitGTK on your driver, not NOIR's page. Use it to find out, not to keep running with.
* `WEBKIT_DISABLE_DMABUF_RENDERER=1 ./target/release/noir` switches off WebKit's DMABuf renderer. With the default
  route that is now allowed (NOIR no longer needs a transparent page, and the film still plays: tested here, on a
  computer where that renderer was probably not in use anyway). Reports say it can stop `backdrop-filter` blurs from
  being drawn; I did not check that in NOIR. With `NOIR_VIDEO_SURFACE=native` it still hides the picture.
* `NOIR_VIDEO_SURFACE=off ./target/release/noir` starts nothing for the picture, so films cannot play (the player says
  the video window is not available). If the window still flashes with it, the cause is not NOIR's video code.
* `LIBGL_ALWAYS_SOFTWARE=1 ./target/release/noir` makes Mesa draw OpenGL in software for that program, WebKit's
  included. If the flicker stops, the cause is in the graphics driver path. A diagnostic, not a setting to keep, and not
  tried with NOIR.
* `NOIR_STREAM_MAX_PIXELS=921600 ./target/release/noir` is not about flicker: it limits the streamed picture to
  1280 × 720 if the processor load while a film plays is too high.

What I would need to take this further: the recording made the same way; which of the switches above changed what;
the graphics card and driver (`lspci -k | grep -A3 -E "VGA|3D"` and `glxinfo -B`, from the package `mesa-utils`); and
the log of a run with `NOIR_DIAGNOSTICS=1` (Settings → Storage → Logs shows where it is), which says which route
started and how many pictures were drawn, fetched, replaced or refused.
