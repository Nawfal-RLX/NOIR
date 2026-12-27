# Known limitations

What NOIR does not do, and what has not been tested.

These are things this repository does not do or could not verify. They are listed so nobody has to find them out.

* **Live providers were not exercised.** The TMDB and AniList clients are tested against mock servers built from the
  providers' documented response shapes. The AniList GraphQL query in particular was never run against the real
  service from the development environment, which had no route to it.
* **The picture routes were verified without a graphics card.** On Linux/X11 the default route (libmpv draws in
  memory, the page paints the picture) was run in the real window on a virtual display (Xvfb, llvmpipe), including a
  1080p film; the older native surface was run there too, on its software path and on OpenGL through llvmpipe.
  Neither was run on a real GPU (Intel, AMD or NVIDIA), with a compositor, or on Wayland (the stream has no X11-specific
  code, but that is not the same as having run it). In particular, **whether the whole-window black flashes reported
  from one Linux desktop are gone was not verified**: they did not reproduce here, and the change is based on reading
  GTK's source (see [FLICKER.md](FLICKER.md)). macOS has no picture route: NOIR starts and the rest works,
  but the player cannot show its picture. On Windows the picture is drawn into the web page too (see
  [WINDOWS.md](WINDOWS.md) for what was and was not verified there).
* **Discord Rich Presence has never been run against a real Discord app.** The tests (67 unit tests, 62 of them on the
  Windows build under Wine, 9 browser tests and 32 checks in the real window) talk to a stand-in that follows Discord's
  documented local protocol. How Discord draws the card (the header wording, the time bar, the tooltips), whether it
  loads the artwork from TMDB's and AniList's addresses, whether the `noir_logo` picture is uploaded to the
  application, other clients (Vesktop, ArmCord), a Flatpak or Snap Discord, macOS and a real Windows machine were not
  tried ([DISCORD.md](DISCORD.md) has the list).
* **The installable Linux bundles were built on one machine and only started there.** `npm run tauri:build` produced
  `NOIR_1.0.0_amd64.deb` (10.3 MB) and `NOIR_1.0.0_amd64.AppImage` (88.5 MB) on Ubuntu 24.04 (x86-64, glibc 2.39). The
  AppImage was started in a fresh home folder on a virtual X11 display (Xvfb, no window manager): the window came up,
  the process kept running, and the first-run welcome page was on screen; nothing beyond that was tried with the packaged
  program. The `.deb`'s control data and file list were read; it was **not installed or run**. Neither was tried on a
  real desktop session, a real GPU, Wayland, an Arch-based system or another distribution. The AppImage carries its own
  WebKitGTK but needs the host's libmpv (NOIR loads it at run time) and, having been built where glibc is 2.39, runs
  only where glibc is 2.39 or newer. No macOS installer was built; the Windows installer and portable zip are described
  in [WINDOWS.md](WINDOWS.md).
* **The stutter fix was measured in a virtual display, not on your hardware.** The numbers in [*Smooth video*](VIDEO-PERFORMANCE.md) (the
  native surface) come from Xvfb with the `i3` window manager and no compositor, software rendering and a two-core
  machine; they show the cause and the cure, not what a GPU, a compositor, a real vsync or real sound hardware will
  do. The OpenGL surface on a real GPU, VA-API/NVDEC decoding, Wayland, and audio/video sync on real hardware were
  not run. The picture stream's cost was measured the same way (one 1080p film, software drawing everywhere) and is
  higher than a GPU surface would need; how much it costs on a real GPU was not measured. Use `NOIR_DIAGNOSTICS=1`
  to check a machine.
* **Episode details beyond what AniList lists need your say-so.** The TMDB fallback for anime is off by default (the
  original specification of NOIR says so, and a test pins it), so the unlisted episodes show a plain name and the
  show's artwork until you turn it on. The provider calls were tested against mock servers: the live TMDB, AniList
  and their image hosts were not reachable from the development environment, so the data of one particular show
  was reproduced by its shape, not fetched.
* **Screenshots, colour themes and the full-screen fix were tested on Linux, not on a Windows PC.** The Windows
  application is built with all three, and they are the same code as on Linux, where they were run in the real window
  (X11, i3, no compositor) and in the browser tests; the counts are in [SCREENSHOTS.md](SCREENSHOTS.md) and
  [APPEARANCE.md](APPEARANCE.md). Not run on Windows: the system's Save dialog, a capture with the Windows
  `libmpv-2.dll`, how WebView2 draws the colours, and whether reserving the scrollbar's room
  ([WINDOWS.md](WINDOWS.md#full-screen-why-the-lists-shook-and-the-fix-windows-only)) stops the lists shaking in
  full screen on a real laptop (it was checked in Chromium, which is WebView2's engine, with scrollbars that take room).
  Not run on Linux either: Wayland, a compositor, window managers other than i3.
* **Only libmpv's own subtitle rendering** is used; subtitles may sit underneath the bottom controls while they are
  shown.
* **Fan art** is announced ("Coming Soon") on every details page and not implemented.
