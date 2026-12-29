#!/usr/bin/env bash
# Starts a built NOIR the way a desktop launcher does, and checks that it came up and kept running.
#
#   scripts/dev/launch-smoke.sh BINARY [LOCALE]
#
# The program sees a minimal environment: PATH, a temporary HOME, the display, and LANG=LOCALE. Nothing
# else: no LC_NUMERIC, no LC_ALL, no wrapper, no .desktop tricks. That is exactly what a launcher
# (rofi, dmenu, a desktop entry, the file manager) hands a program. When the locale is not installed on
# this machine, generate it privately and pass LOCPATH (the system is never changed):
#
#   localedef -i en_US -f UTF-8 "$DIR/en_US.UTF-8" && LOCPATH=$DIR scripts/dev/launch-smoke.sh ./noir
#
# What it checks (exit status 1 if any fails):
#   * a window appears and the process is still running several seconds later
#   * the log says the numeric locale is "C" and carries no warning about it
#   * libmpv does not print "Non-C locale detected"
#   * the process is not left running afterwards
# It saves a screenshot (SMOKE_SHOT, default ./launch-smoke.png).
set -u

BIN=${1:?usage: launch-smoke.sh BINARY [LOCALE]}
LOCALE=${2:-en_US.UTF-8}
SHOT=${SMOKE_SHOT:-$PWD/launch-smoke.png}
WAIT_WINDOW=${SMOKE_WAIT_WINDOW:-40}
SETTLE=${SMOKE_SETTLE:-8}

work=$(mktemp -d)
home=$work/home
mkdir -p "$home"
fail=0
pids=()

cleanup() {
  for p in "${pids[@]}"; do kill "$p" 2>/dev/null; done
  sleep 0.5
  for p in "${pids[@]}"; do kill -9 "$p" 2>/dev/null; done
  rm -rf "$work"
}
trap cleanup EXIT

ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }

# a private X server and a window manager
Xvfb -displayfd 3 -screen 0 1600x900x24 -nolisten tcp 3>"$work/display" >/dev/null 2>&1 &
pids+=($!)
for _ in $(seq 1 50); do [ -s "$work/display" ] && break; sleep 0.1; done
DISPLAY=:$(head -n1 "$work/display")
export DISPLAY
echo "# i3 config" >"$work/i3.conf"
i3 -c "$work/i3.conf" >/dev/null 2>&1 &
pids+=($!)
sleep 1

env_args=(PATH="$PATH" HOME="$home" XDG_RUNTIME_DIR="$home" DISPLAY="$DISPLAY" LANG="$LOCALE")
[ -n "${LOCPATH:-}" ] && env_args+=(LOCPATH="$LOCPATH")
env -i "${env_args[@]}" "$BIN" >"$work/stdout.log" 2>&1 &
app=$!
pids+=($app)
echo "launched $BIN with LANG=$LOCALE (pid $app), no LC_NUMERIC"

# a window of the program appears (found by its process id, not by name)
seen=""
for _ in $(seq 1 "$WAIT_WINDOW"); do
  kill -0 "$app" 2>/dev/null || break
  seen=$(xdotool search --onlyvisible --pid "$app" 2>/dev/null | head -n1)
  [ -n "$seen" ] && break
  sleep 1
done
if [ -n "$seen" ]; then
  geometry=$(xdotool getwindowgeometry "$seen" 2>/dev/null | awk '/Geometry/{print $2}')
  ok "a window appeared (${geometry:-unknown size}, \"$(xdotool getwindowname "$seen" 2>/dev/null)\")"
else
  bad "no window appeared within ${WAIT_WINDOW}s"
fi

sleep "$SETTLE"
if kill -0 "$app" 2>/dev/null; then ok "still running ${SETTLE}s after the window appeared"; else bad "the process exited: $(tail -n 5 "$work/stdout.log" | tr '\n' ' ')"; fi
import -window root "$SHOT" 2>/dev/null && echo "  screenshot: $SHOT"

# the log: it lives wherever the program keeps it under the temporary home
log=$(find "$home" -type f -name '*.log*' 2>/dev/null | head -n 20)
text=$(cat "$work/stdout.log" $log 2>/dev/null | tr -d '\000')
if grep -q 'numeric locale is "C"' <<<"$text"; then ok 'the log says: numeric locale is "C"'; else bad 'the log does not confirm the numeric locale'; fi
if grep -q 'playback will not start' <<<"$text"; then bad 'the log warns that playback will not start'; else ok 'no warning about the numeric locale'; fi
if grep -qi 'Non-C locale' <<<"$text"; then bad 'libmpv complained about the locale'; else ok 'libmpv did not complain about the locale'; fi
if grep -qiE 'panicked|SIGSEGV' <<<"$text"; then bad 'a panic or crash was logged'; fi

# the process's own environment: nothing was added
if [ -r "/proc/$app/environ" ]; then
  if tr '\0' '\n' <"/proc/$app/environ" | grep -q '^LC_NUMERIC='; then bad 'LC_NUMERIC is in the environment: the test is not honest'; else ok 'LC_NUMERIC is not in the process environment (and was not added)'; fi
  now=$(tr '\0' '\n' <"/proc/$app/environ" | grep -E '^(LANG|LC_[A-Z]+)=' | sort | tr '\n' ' ')
  echo "  environment of the running program: $now"
fi

kill "$app" 2>/dev/null
for _ in $(seq 1 20); do kill -0 "$app" 2>/dev/null || break; sleep 0.25; done
if kill -0 "$app" 2>/dev/null; then bad 'the program did not quit when asked'; else ok 'the program quit when asked'; fi

[ "$fail" -eq 0 ] && echo "launch smoke: PASSED" || echo "launch smoke: FAILED"
echo "--- log lines about the locale and the player ---"
grep -aiE 'locale|libmpv|player|surface' <<<"$text" | head -n 12 | cut -c1-220
exit "$fail"
