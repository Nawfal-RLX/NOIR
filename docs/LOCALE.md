# The numeric locale and libmpv

## The problem

libmpv refuses to start in a process whose `LC_NUMERIC` category is not exactly `"C"`:

```text
Non-C locale detected. This is not supported.
Call 'setlocale(LC_NUMERIC, "C");' in your code.
```

`mpv_create` prints that and returns NULL, so NOIR has no player: the Play button reports
"libmpv could not create a player". Measured on libmpv 0.37 (the distribution's build), by calling
`setlocale(LC_NUMERIC, name)` and then `mpv_create`:

| `LC_NUMERIC` | `mpv_create` |
|---|---|
| `C`, `POSIX`, `C.UTF-8` | works |
| `en_US.UTF-8`, `de_DE.UTF-8`, `fr_FR.UTF-8`, `ar_SA.UTF-8`, `ar_EG.UTF-8` | refused |

It is not the decimal separator it looks at (`en_US` has a point); libmpv's documentation asks for
exactly `"C"`, and that is what NOIR guarantees.

A process starts in the `C` locale and leaves it only when something calls `setlocale(LC_ALL, "")`,
which applies the user's environment (`LANG`, `LC_ALL`, `LC_NUMERIC`). **GTK does that inside
`gtk_init`**, which Tauri runs while it builds the window. So on a normal desktop session the numeric
category is already the user's when the player is created. `LC_NUMERIC=C ./noir` "worked" only
because it made the user's value `C`.

## The fix (`crates/noir-core/src/locale.rs`)

Only `LC_NUMERIC` is ever changed, and only inside the program, with `setlocale`. The environment
(`LANG`, `LC_ALL`, `LC_MESSAGES`, `LC_CTYPE`, ...), the system locale and the keyboard layout are never
touched, no launcher or wrapper is involved, and nobody has to start NOIR with `LC_NUMERIC=C`.

| Where | What |
|---|---|
| first statement of `run()` (`src-tauri/src/lib.rs`), and of the dev server's `main` | `locale::initialize()`: once, before the async runtime starts a thread; later calls change nothing |
| the Tauri `setup` hook (runs after GTK has applied the user's locale) | `locale::ensure_c_numeric()` |
| `Mpv::create`, immediately before `mpv_create` | `locale::ensure_c_numeric()`: the guard that matters; an `Err` becomes the player's error message |

`ensure_c_numeric` reads the category first and writes only when it differs, under one lock, and
verifies both `setlocale`'s return value and a read-back. A failure is an error message, never a
panic. `setlocale` is process-wide and not thread-safe, so it is never called from player threads or
callbacks.

On Windows the C runtime numbers the category differently (`LC_NUMERIC` is 4, glibc's is 1), so the
module has its own `setlocale` binding there; a Windows C runtime starts in `C`, so the call is an
explicit guarantee rather than a repair.

## Audit: every `setlocale` call in a real run

`scripts/dev/locale-probe.c` is an `LD_PRELOAD` shim that logs each call with its callers. One run of
the fixed app under `LANG=en_US.UTF-8` (no `LC_NUMERIC`):

1. `setlocale(LC_NUMERIC, "C") -> C`: NOIR's start-up call, then its read-back.
2. `setlocale(LC_ALL, "") -> en_US.UTF-8` from `gtk_init_check` -> `gtk_parse_args`: **the cause**.
3. a dozen `setlocale(LC_CTYPE|LC_MESSAGES, NULL)` queries from GLib, GDK, libX11, WebKit (reads only).
4. `setlocale(LC_NUMERIC, "C") -> C`: the repair in the `setup` hook.
5. Then nothing writes again for the rest of the session (typing, playback, pause and resume, seeking).
   The separate WebKit web process calls `setlocale(LC_ALL, "")` once for itself; it is another
   process and has no libmpv.

NOIR's own sources never call `setlocale` anywhere else.

## How it is tested

* `cargo test -p noir-core --test locale`: six tests against the real C library, and against the
  real libmpv with a negative control (libmpv on its own must refuse the user's locale first, or the
  test proves nothing; then `Mpv::create` must succeed under the same locale). It needs a locale
  libmpv refuses: one of `en_US`, `de_DE`, `fr_FR`, `ar_SA`, ... installed, or generated privately,
  without touching the system, with
  `localedef -i en_US -f UTF-8 DIR/en_US.UTF-8` and `LOCPATH=DIR cargo test ...`.
* `node scripts/dev/locale-check.mjs --bin target/debug/noir --before OLD_BINARY --probe liblocale-probe.so`:
  the real window (Xvfb, i3, the real binary, real libmpv) under generated locales:
  R reproduces the bug on an unfixed binary; A a desktop session's environment; B a terminal's;
  C seven regional and mixed locale setups; D keyboard input; E playback, progress that survives a
  restart, settings, search, scanning and artwork. Every run also reads the state of each locale
  category from inside the live process: `LC_NUMERIC` is `C`, every other category is exactly what
  the user's environment asks for.

### Not tested

* The keyboard-layout switch key itself. The sandbox's X server ignores every keymap it is given
  (setxkbmap, xkbcomp and xdotool's key remapping have no effect), so no second layout could be loaded
  and no Arabic key event produced. What was checked: English keys reach the window, Arabic text can
  be entered in it, playback is unaffected, and the tracer sees no `setlocale` write after start-up,
  which is the only way a layout change could have reached the locale. Please try the switch on your
  own desktop.
* A launch from a real application launcher (rofi, dmenu, a desktop file) on the user's own
  machine. The tests start the binary the way a launcher does (a session locale in the environment, no
  `LC_NUMERIC`, no wrapper).
