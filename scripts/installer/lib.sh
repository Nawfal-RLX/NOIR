#!/usr/bin/env bash
# Helpers shared by the installer test scripts (source this file). Everything here only touches what the caller
# started: a private Xvfb display (stopped by its pid) and the Wine prefix named by NOIR_WINEPREFIX (its wineserver
# is the only one stopped).
#
# Why polling: the first start of Wine after its server was stopped takes 10-60 s on a small machine, so a fixed
# sleep photographs an empty screen (the first test runs did exactly that).

NOIR_ROOT="${NOIR_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
export NOIR_WINEPREFIX="${NOIR_INSTALLER_PREFIX:-$HOME/.noir-installer-prefix}"

noir_display_start() { # [WxH] -> exports DISPLAY, sets XVFB_PID
  local size="${1:-1024x768}"
  DISPLAY_FILE="$(mktemp)"
  Xvfb -displayfd 3 -screen 0 "${size}x24" -nolisten tcp 3>"$DISPLAY_FILE" >/dev/null 2>&1 &
  XVFB_PID=$!
  for _ in $(seq 1 50); do [ -s "$DISPLAY_FILE" ] && break; sleep 0.1; done
  export DISPLAY=":$(head -n1 "$DISPLAY_FILE")"
}

noir_display_stop() {
  kill "$XVFB_PID" 2>/dev/null || true
  rm -f "$DISPLAY_FILE"
}

noir_wine() { "$NOIR_ROOT/scripts/windows/wine-run.sh" "$@"; }

# Stops the Wine session of the installer prefix (and with it every program running in it).
noir_wine_stop() {
  env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$HOME" WINEPREFIX="$NOIR_WINEPREFIX" WINEDEBUG=-all \
    timeout 30 wineserver -k >/dev/null 2>&1 || true
}

# noir_wait_window <title-regex> [seconds] -> prints the X window id of the first visible match
noir_wait_window() {
  local title="$1" limit="${2:-120}" wid
  for _ in $(seq 1 "$limit"); do
    wid="$(xdotool search --onlyvisible --name "$title" 2>/dev/null | head -n1 || true)"
    if [ -n "$wid" ]; then echo "$wid"; return 0; fi
    sleep 1
  done
  return 1
}

# noir_press <key> — there is no window manager on the private display, so keys go to the window under the pointer;
# the pointer is parked on the (dark, control-free) top-left corner of the installer window first.
noir_press() {
  local wid="$1" key="$2"
  xdotool mousemove --window "$wid" 6 6 2>/dev/null || true
  xdotool key --clearmodifiers "$key" || true
}

noir_shot() { import -window root "$1"; }
