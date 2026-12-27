#!/usr/bin/env bash
# Records NOIR on THIS computer's screen under several settings, one recording each, and counts the pure-black
# frames in every recording. It turns "it flickers" into a number per setting, on the graphics card that matters.
#
#   scripts/dev/flicker-matrix.sh [PATH-TO-NOIR]           (default: ./target/release/noir)
#
# Run it from a terminal inside your X session (it needs $DISPLAY). It takes about two and a half minutes, and it
# uses your screen while it runs: NOIR opens, goes full screen, and the mouse wheel is turned over its page, so do
# not touch the mouse until it says it is done. Close NOIR first (a second copy would only raise the first one).
# It starts NOIR itself, with your own library and settings, and stops only the copies it started.
#
# Needs: ffmpeg. Used when present: i3-msg (to make the window full screen, as in the recording that was sent),
# xdotool (to move the pointer onto the page and turn the wheel), xdpyinfo or xrandr (the size of the screen),
# lspci and glxinfo (to write down the graphics card and driver in the summary).
#
# Settings tried (override with VARIANTS="default native ..."):
#   default          NOIR as it is
#   native           NOIR_VIDEO_SURFACE=native            the older route: the film in a surface behind the page
#   compositing-off  WEBKIT_DISABLE_COMPOSITING_MODE=1    WebKitGTK without accelerated compositing
#   dmabuf-off       WEBKIT_DISABLE_DMABUF_RENDERER=1     WebKitGTK's DMABuf renderer off
#   gl-software      LIBGL_ALWAYS_SOFTWARE=1              Mesa draws OpenGL with the processor
#   video-off        NOIR_VIDEO_SURFACE=off               no picture route at all (pages only)
#
# Other knobs: SECS=14 (length of each recording), OUT=DIR (where the summary and recordings go), KEEP=1 (keep every
# recording; by default only the ones in which a black frame was found are kept).
#
# A black frame is one in which (almost) every pixel is black: a frame in which the window showed nothing. NOIR's own
# background is dark grey-blue, not black, so a page that is merely dark is not counted. The counting is checked on the
# recording that was sent in with the first report: it finds the same 1.9 s gap and the same short blinks as counting
# frame by frame.
set -u

BIN=${1:-./target/release/noir}
SECS=${SECS:-14}
OUT=${OUT:-$PWD/flicker-matrix-$(date +%Y%m%d-%H%M%S)}
VARIANTS=${VARIANTS:-"default native compositing-off dmabuf-off gl-software video-off"}
KEEP=${KEEP:-0}

have() { command -v "$1" >/dev/null 2>&1; }

have ffmpeg || { echo "ffmpeg is needed (it records the screen and finds the black frames)." >&2; exit 2; }
[ -n "${DISPLAY:-}" ] || { echo "DISPLAY is not set: run this in a terminal inside your X session." >&2; exit 2; }
[ -x "$BIN" ] || { echo "No executable at $BIN. Build first (npm run tauri:build) or pass the path." >&2; exit 2; }
NAME=$(basename "$BIN")
if pgrep -x "${NAME:0:15}" >/dev/null 2>&1; then
  echo "A program called $NAME is already running. Close it first: a second copy would only raise the first." >&2
  exit 2
fi

variant_env() {
  case "$1" in
    default) echo "" ;;
    native) echo "NOIR_VIDEO_SURFACE=native" ;;
    compositing-off) echo "WEBKIT_DISABLE_COMPOSITING_MODE=1" ;;
    dmabuf-off) echo "WEBKIT_DISABLE_DMABUF_RENDERER=1" ;;
    gl-software) echo "LIBGL_ALWAYS_SOFTWARE=1" ;;
    video-off) echo "NOIR_VIDEO_SURFACE=off" ;;
    *) return 1 ;;
  esac
}

screen_size() {
  local s=""
  have xdpyinfo && s=$(xdpyinfo 2>/dev/null | awk '/dimensions:/{print $2; exit}')
  if [ -z "$s" ] && have xrandr; then
    s=$(xrandr --current 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i ~ /^[0-9]+x[0-9]+\+[0-9]+\+[0-9]+$/){split($i,a,"+"); print a[1]; exit}}')
  fi
  echo "${s:-1920x1080}"
}
SIZE=$(screen_size)

mkdir -p "$OUT" || exit 2
SUMMARY=$OUT/summary.txt

window_up() {
  if have xdotool; then
    xdotool search --onlyvisible --name '^NOIR$' >/dev/null 2>&1
  elif have i3-msg; then
    i3-msg -t get_tree 2>/dev/null | grep -q '"name":"NOIR"'
  else
    return 1
  fi
}

# the same choreography as the recording that was sent: pointer onto the page, full screen at 2 s, the mouse wheel in
# bursts from 5.5 s, then quiet. Parts that need a tool that is missing are skipped, and the summary says so.
choreography() {
  local t0; t0=$(date +%s.%N)
  at() { local want=$1 now; now=$(date +%s.%N); local wait; wait=$(awk -v w="$want" -v n="$now" -v s="$t0" 'BEGIN{d=w-(n-s); print (d>0)?d:0}'); sleep "$wait"; }
  at 1.0
  have xdotool && xdotool mousemove $(( ${SIZE%x*} / 2 )) $(( ${SIZE#*x} / 2 )) 2>/dev/null
  at 2.0
  have i3-msg && i3-msg '[title="^NOIR$"] fullscreen enable' >/dev/null 2>&1
  if have xdotool; then
    local burst
    for burst in "5.5 4 3" "6.3 5 4" "7.1 4 2" "7.7 5 5" "8.6 4 3" "9.2 5 6"; do
      set -- $burst
      at "$1"
      xdotool click --repeat "$3" --delay 70 "$2" 2>/dev/null
    done
  fi
}

{
  echo "NOIR flicker matrix, $(date '+%Y-%m-%d %H:%M')"
  echo "binary: $BIN    screen: $SIZE    recording: $SECS s at 30 frames per second, ffmpeg x11grab"
  echo "session: ${XDG_SESSION_TYPE:-?}    kernel: $(uname -r)"
  have i3-msg && echo "i3: $(i3 --version 2>/dev/null)" || echo "i3-msg: not found (the window is not made full screen)"
  have xdotool || echo "xdotool: not found (the pointer is not moved and the wheel is not turned: scroll by hand while it records)"
  have lspci && lspci -k 2>/dev/null | grep -A3 -E "VGA|3D" | sed 's/^/gpu: /'
  have glxinfo && glxinfo -B 2>/dev/null | grep -E "OpenGL (vendor|renderer|version)" | sed 's/^/gl: /'
  have pacman && pacman -Q webkit2gtk-4.1 mesa nvidia-utils 2>/dev/null | sed 's/^/package: /'
  echo
  printf '%-16s %-10s %-12s %-9s %s\n' "setting" "black runs" "black secs" "longest" "environment"
} | tee "$SUMMARY"

echo
echo "Recording starts now. Do not touch the mouse or keyboard until it says it is done."
sleep 3

for v in $VARIANTS; do
  assign=$(variant_env "$v") || { echo "unknown setting: $v" >&2; continue; }
  mp4=$OUT/$v.mp4
  log=$OUT/$v.log
  # shellcheck disable=SC2086
  env $assign "$BIN" >"$log" 2>&1 &
  pid=$!
  waited=0
  if have xdotool || have i3-msg; then
    until window_up; do
      sleep 0.5; waited=$((waited + 1))
      kill -0 "$pid" 2>/dev/null || break
      [ "$waited" -gt 120 ] && break
    done
  else
    sleep 15
  fi
  sleep 5   # let the window settle, as it would have before somebody starts a recording
  if ! kill -0 "$pid" 2>/dev/null; then
    printf '%-16s %-10s %-12s %-9s %s\n' "$v" "-" "-" "-" "NOIR did not stay up (see $log)" | tee -a "$SUMMARY"
    continue
  fi
  ffmpeg -hide_banner -loglevel error -y -f x11grab -framerate 30 -video_size "$SIZE" -i "$DISPLAY" -t "$SECS" \
    -c:v libx264 -preset ultrafast -crf 23 "$mp4" &
  rec=$!
  choreography
  wait "$rec" 2>/dev/null
  # stop the copy of NOIR that was started here, and nothing else
  kill -TERM "$pid" 2>/dev/null
  for _ in $(seq 1 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  kill -0 "$pid" 2>/dev/null && kill -KILL "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  # a recording with no frames (ffmpeg failed) must not read as "0 black frames"
  if [ ! -s "$mp4" ]; then
    printf '%-16s %-10s %-12s %-9s %s\n' "$v" "-" "-" "-" "the recording failed (is another program grabbing the screen?)" | tee -a "$SUMMARY"
    continue
  fi
  read -r runs secs longest < <(
    ffmpeg -hide_banner -nostats -i "$mp4" -vf "blackdetect=d=0.01:pix_th=0.02:pic_th=0.98" -an -f null - 2>&1 |
      awk '/black_duration:/ { for (i = 1; i <= NF; i++) if ($i ~ /^black_duration:/) { split($i, c, ":"); n++; t += c[2]; if (c[2] > m) m = c[2] } } END { printf "%d %.2f %.2f\n", n, t, m }'
  )
  printf '%-16s %-10s %-12s %-9s %s\n' "$v" "$runs" "$secs" "$longest" "${assign:-(none)}" | tee -a "$SUMMARY"
  if [ "$KEEP" != "1" ] && [ "${runs:-0}" = "0" ]; then rm -f "$mp4"; fi
done

{
  echo
  echo "How to read this: 'black runs' counts stretches of pure black frames (a blink of one frame is one run), 'black"
  echo "secs' is their total length and 'longest' the longest run. The recording that was sent in with the first report"
  echo "has 13 runs, 2.4 s in all, the longest 1.9 s (NOIR becoming full screen). A setting with clearly fewer runs than"
  echo "'default' points at the layer that causes them. Send this summary (and any .mp4 left here) back."
  echo "Files are in: $OUT"
} | tee -a "$SUMMARY"
