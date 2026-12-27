# Full screen, and a window manager that does it on its own

Full screen is on the regression list of the Windows installer work, and NOIR's own way into it (the F key, Esc, a
double click on the picture, the button in the controls, leaving the player) was always tested in the browser tests.
Nothing had ever run it **in the real window under a real window manager**. `scripts/dev/real-window-fullscreen.mjs`
does, and its first run found a bug that matters to anyone who uses a tiling window manager.

## What was wrong

Tauri's window layer only knows about full-screen changes that it asked for itself. When the **window manager** makes
the window full screen on its own, the answer to "is the window full screen?" stays "no". That is what i3's
`fullscreen toggle` does (it is `Mod+f` in i3's default configuration, and the configuration this project's flicker
reports came from has it too), and so does the same key in any tiling manager, or a button on a panel.
Everything in the player that goes by that answer is wrong while the window manager has the window full screen. What
the script **saw** on the program as it was before the fix, in both layouts:

* the button in the controls kept saying **Full screen** (it should say **Leave full screen**);
* **Esc left the player**, back to the film's page, and the window stayed full screen there (it should have left full
  screen and stayed in the film);
* leaving the player did not leave full screen.

By the code, **F** also did nothing visible the first time it was pressed (the player thinks it is putting the window
into full screen, which it already is) and only the second press took it out. That one is read from the code, not
observed: on the old program the script's check for it could not get that far, because the checks before it had already
gone wrong. Overall 44 of its 56 checks passed on that program, and the 12 that failed were the ones about a full screen
that the window manager made.

## The fix

`src-tauri/src/fullscreen.rs`. On Linux the state is taken from GTK, which follows the window manager's own state
(`_NET_WM_STATE_FULLSCREEN`): a listener on the main window's `window-state-event` remembers every change, whoever asked
for it, and tells the page with the `window-fullscreen` event. The page asks the new command `window_is_fullscreen`
(which answers from what was remembered) instead of the window layer, and `useFullscreen` listens for the event. The
older way to notice a change, the window's `resize` event, is still there as a second route. On other systems the
command asks the window layer, as before; nothing about Windows or macOS changed. The permission
`core:window:allow-is-fullscreen` is gone from `src-tauri/capabilities/default.json`, because the page no longer asks the
window layer.

## The check

```bash
npx tauri build --no-bundle --features e2e                      # the shell with the test channel
node scripts/dev/real-window-fullscreen.mjs --bin target/release/noir --out /some/folder
```

It starts the program on an X display of its own (Xvfb with i3, temporary home and data folders, fake metadata
providers, real libmpv, a library of tiny real videos), sends keys and mouse clicks through the X server, and reads
the window's own state (`_NET_WM_STATE_FULLSCREEN` and its size on the screen) rather than believing the page. It runs
twice, once with i3's default **tiled** layout (the window fills the screen anyway, so only the state tells the two
apart) and once with the window **floating** at 1000×700 (full screen must grow it to the screen and leaving must give
the size back), and for each layout it checks, 28 times:

* F in and out; the window fills the screen, the button follows, the film goes on playing, and the picture on the screen
  is not black;
* F then Esc leaves full screen and stays in the film, a second Esc leaves the player;
* a double click on the picture, and a click on the button, each way;
* the window manager on its own (`i3-msg fullscreen enable`): the button follows, Esc leaves full screen without
  leaving the film, the button follows i3 taking it out again, and F leaves at the first press;
* leaving the player while in full screen leaves full screen;
* the window still answers and the page reported no script errors.

Pictures of the screen are written next to the report.

## A dialog opened from full screen

The same window manager also decides what happens to a *dialog* opened while a window is full screen, and the screenshot
feature's Save dialog ran into it twice: i3 hides a dialog that has no parent window, and it takes the parent out of full
screen when the dialog is raised with `gtk_window_present()`. Both are written up, with a control program that has none
of NOIR's code in it, in [SCREENSHOTS.md](SCREENSHOTS.md#two-things-found-on-linux). The checks of this page are
unchanged; the screenshot script (`scripts/dev/real-window-screenshot.mjs`, step 7) takes a picture from full screen, with
the same i3, and checks that the Save dialog is on screen over the window and that the window is **still** full screen
afterwards; it also opens the *choose a folder* dialog from full screen and checks that it shows as a modal child of the
window and answers when cancelled or accepted.

## What was verified, and what was not

| Check | Result |
|---|---|
| The script on the program **with** the fix (Linux, X11, i3, Xvfb, release build with `--features e2e`) | 56 of 56, twice: on the first build with the fix, and again on a program rebuilt from the final source of this release (16 December, 0 compiler warnings) |
| The same script on the program **before** the fix (the negative control) | 44 of 56: the window-manager checks failed, as described above |
| The browser test suite (`tests/e2e`, run one file after the other), which loads the same player page | 202 of 202 in ten files on 16 December, when this fix was made (the run was cut off by a pause after eight files and the last two were run again on their own); 251 of 251 in fifteen files on the final source of the later work (22 December) |

Not verified: Windows (the Windows build has not been run through a script like this one; on Windows nothing but the
program itself and the user's own keys make a window full screen, so the case above does not arise there in the same
way), a compositing window manager, Wayland, macOS, and a real graphics card.
