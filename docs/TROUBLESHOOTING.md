# Troubleshooting

What to check when something does not work.

* **"libmpv is not installed"** (Settings → Playback): install the shared library (`libmpv2` on current
  Debian/Ubuntu, `mpv-libs` on Fedora) and restart NOIR.
* **The window flashes black or flickers (Linux):** see [FLICKER.md](FLICKER.md), which says what was
  found, what changed and what could not be tested without your graphics card. In short: the default route no longer
  puts anything behind the page (no transparent web view, nothing painted through OpenGL by GTK). If it still
  happens, record it (`ffmpeg -f x11grab -framerate 30 -video_size 1920x1080 -i $DISPLAY -t 10 -c:v libx264 -preset
  ultrafast -crf 23 out.mp4`) and try, one at a time: `WEBKIT_DISABLE_COMPOSITING_MODE=1 noir`,
  `WEBKIT_DISABLE_DMABUF_RENDERER=1 noir`, `NOIR_VIDEO_SURFACE=off noir` (starts nothing for the picture, so films
  cannot play; if the window still flashes, the cause is not NOIR's video code) and `NOIR_VIDEO_SURFACE=native noir`
  (the older route, to compare). None of these has been tried on a real graphics card. `scripts/dev/flicker-matrix.sh`
  does all of this in one go: it records NOIR on your own screen under six settings and counts the pure-black frames in
  each recording (about two and a half minutes; ffmpeg is the only requirement, `i3-msg` and `xdotool` are used when
  present).
* **No picture, only controls, and a note about a transparent window:** only the older native surface
  (`NOIR_VIDEO_SURFACE=native`) draws video behind a transparent web view. If `WEBKIT_DISABLE_DMABUF_RENDERER` is
  set in your environment, WebKit paints a solid background over that video; start NOIR without it, or leave
  `NOIR_VIDEO_SURFACE` unset: the default route needs no transparent window and works with that setting.
  `NOIR_VIDEO_SURFACE=gl` or `=software` forces a native surface anyway.
* **Choppy video on a machine with no GPU acceleration:** set hardware decoding to `no` in Settings → Playback, or
  use a smaller file; software rendering is verified to work but is not fast. The default route draws the picture
  with the processor and the page paints it, which costs more processor than an OpenGL surface would:
  `NOIR_STREAM_MAX_PIXELS=921600` makes the streamed picture at most 720p, and the page already asks for a smaller
  picture by itself while it cannot keep up.
* **New files are not noticed on a network drive:** file-system events are often not delivered for network shares,
  so the live watcher can miss them. Keep **Check everything again** (Settings → Library) switched on: that slow
  sweep finds them, and so does the check when NOIR starts.
* **Video stutters while the controls are showing:** run `NOIR_DIAGNOSTICS=1 noir`, play the file for a minute and
  read the line in the log. A *software* decoder on a 4K or high-bit-rate file means this machine cannot decode it
  fast enough with the processor. The default hardware setting (*Automatic, safe choices only*) uses VA-API or NVDEC
  when the driver is installed: with the picture stream the decoded pictures are copied back to memory
  (`auto-copy-safe`), on the native OpenGL surface they stay on the card, and on the native software surface decoding
  always stays on the processor. The line says which route and which decoder are in use. `vainfo` (package
  `libva-utils`) shows whether VA-API works on your machine; the driver packages differ by distribution and release
  (on Arch-based systems: Mesa for AMD, `intel-media-driver` for recent Intel, `nvidia-utils` with
  `libva-nvidia-driver` for NVIDIA), and NOIR installs nothing itself. A draw time well above the length of a frame
  (*mpv draw* on the native surface, *drawn … mean* in the stream part of the line) means drawing is slow: try
  `NOIR_STREAM_MAX_PIXELS=921600`, or on Linux `NOIR_VIDEO_SURFACE=native`. Frames dropped with a small draw time
  point at the decoder or the disk. Please keep that line with a bug report.
* **No artwork or details:** add a TMDB credential (Settings → Metadata) and check the connection test.
* **An episode shows the show's picture, or the plain name "Episode 06":** the provider has no picture or name for
  it. AniList lists only some episodes; on the details page, **Fill in from TMDB** borrows the rest when the title
  can be matched there. A picture that could not be fetched is tried again by itself and with **Try again now**
  (Settings → Storage), which also says why each one failed.
* **A title is cut off with "…":** hover it, or move to it with the keyboard, to read it in full.
