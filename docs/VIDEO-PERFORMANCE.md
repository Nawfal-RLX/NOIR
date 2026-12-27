# Smooth video, and how to measure it

What was done about stutter, what was measured, and how to measure your own machine.

**Which route this section is about.** The two fixes and the measurements below belong to the native Linux surface
(`NOIR_VIDEO_SURFACE=native`), which was the Linux default in earlier builds. The default route now draws the
picture in memory on a thread of its own and hands it to the page; what was measured for it (a 1080p clip in the
real window, on a computer without a graphics card, nothing on a real GPU) is in [FLICKER.md](FLICKER.md).
The diagnostics at the end of this section work with both routes.

On the native surface libmpv draws the film on the window's main thread, the same thread that paints the web view,
handles the mouse and runs every timer. Two things made the picture stutter whenever the player controls appeared,
and both are fixed in the tree (the measurements are below):

* **The render call waited for the frame's display time.** By default libmpv makes `mpv_render_context_render`
  sleep until the frame is due (up to `video-timing-offset`, 50 ms: more than a whole frame of a 24 fps film).
  The window thread therefore slept for most of every frame, and the controls repainting above the picture had to
  wait for it. NOIR now sets `video-timing-offset=0` (libmpv announces each frame when it is due) and renders
  without `BLOCK_FOR_TARGET_TIME`, so the call returns as soon as the frame is drawn
  (`crates/noir-core/src/playback/render.rs`, `service.rs`).
* **Everything on the page repainted the film.** On the native software surface every GTK repaint of the window
  rendered a new frame; it now renders only when libmpv has a new frame (or the area is resized) and paints the last one
  otherwise (`src-tauri/src/surface.rs`). The seek bar used to move its fill on every animation frame; it now
  writes it only when the drawn position changes by a whole pixel, at most ten times a second and not at all while
  the controls are hidden or the film is paused (`src/pages/player/SeekBar.tsx`). The player page no longer
  re-renders as a whole for each of the four position reports a second.

**Measured** with a real libmpv, a 1080p H.264 clip, the window on a virtual X11 display (Xvfb) under the `i3`
window manager with no compositor, software rendering (Mesa llvmpipe, two cores), controls shown and hidden
repeatedly:

| | before | after |
|---|---|---|
| frames of the page per second, controls visible | 11.8 – 12.8 | 61.6 |
| 95th percentile of the time between frames | 90 – 117 ms | 18 ms |
| frames later than 33 ms | 168 – 246 | 0 |
| time libmpv takes to draw a frame (mean) | 34 – 38 ms | 2.8 ms |
| CPU of the web view, controls visible | 35 – 51 % | 14.3 % |
| frames libmpv dropped | | 0 |

**A longer run** (5.5 minutes of the same clip, the controls shown and hidden 17 times, same environment, repeated
twice): no frame dropped by libmpv, no paint of the window or turn of the main loop later than 33 ms, the page at
60.9 frames per second with a 95th percentile of 20 ms, and memory that did not run away (the application
301 → 303 MiB, the web view 423 → 441 MiB, flattening out towards the end; a run of minutes cannot rule out a
slow leak). What remains is small: 52 of about 20 800 page frames were later than 33 ms (the worst 89 ms), and 48
of those 52 fall within 0.7 s of the controls fading in or out, one or two slightly late frames in the fade
itself. The picture is not affected (libmpv dropped nothing); the likely cause is that the two cores of the test
machine also decode the film in software, and it was not tested on a machine with a GPU. (The "long task" meter is
not available in WebKit, so it is not used.)

These are numbers from that environment, not from a desktop with a GPU: the OpenGL path (`GtkGLArea`), hardware
decoding (VA-API, NVDEC), a compositor, a real display's vsync and audio/video sync on real sound hardware were
**not** tested here. The same code runs on all of them, and the diagnostics below are how to check your own machine.

**Diagnostics.** Nothing is measured unless asked for.

```bash
NOIR_DIAGNOSTICS=1 noir     # one line about the picture's health every ten seconds of playback, in the log
```

The log folder is shown in Settings → Storage → Logs. The line says what is playing (codec, size, frame rate),
whether it is decoded in hardware or software and which `hwdec` setting asked for that, which video output and
surface draw it (`stream` by default; `gl` or `software` on the native Linux surface), and libmpv's counters of
frames dropped, mistimed and delayed. With the picture stream it then gives the stream's own counters: the size
libmpv draws at, how many pictures it drew (and how long one takes), how many the page fetched (*served*), how many
were replaced by a newer one before anybody fetched them (*superseded*), how many were turned down and how many
failed. On the native surface it gives what the window side measures instead: **mpv draw** (how long libmpv takes
to draw a frame), **window paint** (how long a paint of the whole window takes) and **ui thread lag** (how late the
main loop runs). The same numbers are available from the engine command `player_diagnostics`, which is what the
real-window performance tests read. `NOIR_MPV_LOG=v` adds libmpv's own log. `NOIR_VIDEO_SURFACE` chooses the route
(`stream` is the default, `native` the older Linux surface, `gl` and `software` force one of its two drawing
paths, `off` starts no picture route at all, so films cannot be played); `NOIR_STREAM_MAX_PIXELS` limits the size
of the streamed picture.
