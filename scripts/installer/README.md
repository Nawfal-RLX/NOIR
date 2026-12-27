# The NOIR Windows installer

`NOIR-Setup-x64.exe` is made by **Tauri's own NSIS bundler**. Nothing in it is a replacement for the stock installer's
logic: install modes, upgrade and reinstall, shortcuts, the Apps & features entry, WebView2, the `/S` switch and the
uninstaller all come from Tauri's template. What NOIR adds is its **look**, a short **slideshow** of real screenshots, an
**opt-in data deletion** on the uninstaller and a **link to the guide** on the last page.

| Piece | Where | What it is |
|---|---|---|
| Template | `src-tauri/windows/installer.nsi` | Generated from the stock template (`installer.nsi.orig`) by `make-template.py`. **Change the generator, then run it**, never the generated file. |
| Generator | `scripts/installer/make-template.py` | Exact-block replacements on the stock template; every anchor must occur once, so a newer Tauri template stops it at the first block that no longer matches. |
| Hooks | `src-tauri/windows/installer-hooks.nsh` | Tells the template where the plugin and the pictures are (`installerHooks` in `tauri.windows.conf.json`). |
| Skin plugin | `scripts/installer/noirskin/` | An NSIS plugin in C (32-bit, Unicode) that paints the window dark, with GDI+. It changes how things look, never what they do. If it cannot start, the installer still works with the system look. |
| Pictures | `scripts/installer/make-art.py` → `target-win/installer/art/` | Sidebar, header, the five slideshow pictures. They are made from the official logo (`assets/branding/`) and the real screenshots (`assets/screenshots/`). |
| Screenshots | `scripts/dev/installer-shots.mjs` → `assets/screenshots/` | Photographs of the real application in a window of its own (demo library of invented titles, fake providers). Nothing is drawn or retouched. |
| Guide | `assets/guide/index.src.html` → `scripts/guide/build-guide.py` | One offline page, installed as `guide\index.html`, linked from the finish page, carried by the portable zip. `npm run guide:check` tests it in a browser. |

## Pages

Welcome, five "A look inside NOIR" pages, install folder, installing, finish ("NOIR is ready.": Launch NOIR, Create desktop
shortcut, Read the NOIR guide). The uninstaller has a confirmation page with an **unticked** *Delete the application data*
box (library database, settings, artwork cache; never the user's media), then progress. The slideshow pages are skipped
for `/S` (silent), passive and update installs.

On the install-folder page the path box starts with its text not selected (an edit box selects all of its text when the
page opens, which the system draws in blue; the template clears the selection).

The window is 660 × 500 design pixels (96 DPI), with a 64-px header, a 56-px footer holding Back, Next and Cancel, and the
copyright line. The plugin scales positions by the screen's DPI.

## Building it

```bash
sudo apt install gcc-mingw-w64-i686 nsis          # makensis 3.09 and the 32-bit MinGW compiler
npm run installer:plugin                          # target-win/installer/plugins/x86-unicode/noirskin.dll
npm run installer:art                             # target-win/installer/art/   (needs Pillow, numpy, fonttools, brotli)
npm run installer:template                        # only after the generator changed
source scripts/windows/cross-env.sh
node scripts/windows/stage.mjs                    # libmpv, licences, README and the guide, into target-win/stage/
npx tauri build --target x86_64-pc-windows-gnu --no-bundle
npx tauri bundle --target x86_64-pc-windows-gnu --bundles nsis
```

The bundler writes `target-win/x86_64-pc-windows-gnu/release/bundle/nsis/NOIR_1.0.0_x64-setup.exe`; the release is
that file under the name `NOIR-Setup-x64.exe`. `tauri bundle` stamps the bundle type into `noir.exe` itself, so make the
portable zip from a copy taken *before* bundling (see `docs/WINDOWS.md`). The configuration keys used
(`installMode`, `template`, `installerHooks`, `headerImage`, `sidebarImage`, `uninstallerHeaderImage`, `installerIcon`,
`languages`, `compression`) were each checked against the schema of the installed Tauri CLI
(`node_modules/@tauri-apps/cli/config.schema.json`).

## Moving to a newer Tauri

1. Put the new stock template (tauri-bundler, `src/bundle/windows/nsis/installer.nsi`) in place of `installer.nsi.orig`.
2. `npm run installer:template`. It stops at the first anchor that is not found exactly once and prints it.
3. Fix that block in `make-template.py`; repeat; then rebuild and run the tests below.

## Tests

| Script | What it does |
|---|---|
| `scripts/installer/test-skin.sh` | A throw-away installer and uninstaller that use the plugin on every kind of page; photographs them and dumps the window trees. |
| `scripts/installer/test-pages.sh <setup.exe> <out>` | Runs the **real installer and uninstaller** under Wine, page by page, on a private X display. Photographs every page, then checks the files, shortcuts, the uninstaller, that the data is kept when the box is unticked and removed when it is ticked, and a silent reinstall. |
| `scripts/windows/installer-test.sh` | Installs with `/S`, upgrades over an existing install, uninstalls with and without `/DELETEAPPDATA`, and unpacks the portable zip. |
| `npm run guide:check` | Opens the guide in Chromium at desktop and phone width: no outside request, no console error, links, pictures, headings, contrast, no sideways scrolling. |

**Written but never run** (so not tests yet, only code waiting for a first run):

| Script | What it is for |
|---|---|
| `scripts/windows/installer-smoke.mjs` | The silent-install, upgrade, uninstall and portable-zip checks of `installer-test.sh`, rewritten in Node for a **real Windows** computer. It deletes the current user's NOIR data (it asks for `NOIR_SMOKE_I_UNDERSTAND=1`). Only `node --check` was run on it; it has never been run on Windows, nor under Wine. |
| `.github/workflows/windows-release.yml` | Builds the installer and the zip on a GitHub runner, runs the Wine tests there, then runs the smoke script on a Windows runner. Never run. |
| `.github/workflows/ci.yml` | Formatting, lints, unit and browser tests and the real-window fullscreen script. Never run. |

### What these tests are, and are not

They run under **Wine 9.0 on Linux**. The pictures are Wine's rendering at 100 % scale; the title bar is Wine's (the dark
title bar of Windows 10 and 11 is requested through DWM, which Wine ignores). Nothing here has been run on a real Windows
PC, so these are **not verified**: how Windows draws the window and its title bar, scaling above 100 % (the plugin scales
by DPI; that code was not exercised), the real WebView2 bootstrapper (the test prefix declares WebView2 present with a
stand-in registry key), and **Launch NOIR** on the finish page, which Tauri's installer runs through a helper that needs
the Windows shell (`explorer.exe`) and so cannot run under Wine. Clicking the guide link was not tested either; the
file it opens (`guide\index.html`) is checked to be installed.
