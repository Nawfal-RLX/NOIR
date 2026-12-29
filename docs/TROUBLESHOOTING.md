# Windows, Testing & Troubleshooting

Notes for running NOIR on Windows (x64), verifying builds, and resolving common issues.

## Windows (x64)

* **Packages:** `NOIR-Setup-x64.exe` (NSIS installer, no admin rights required) and `NOIR-Portable-x64.zip` (stores data in `NOIR-Data` beside `noir.exe`).
* **Data paths:**
  * Installed: `%APPDATA%\noir` (DB, config, logs), `%LOCALAPPDATA%\noir\cache` (artwork), `%LOCALAPPDATA%\app.noir.desktop\EBWebView` (WebView2).
  * Portable: `NOIR-Data\data`, `NOIR-Data\config`, `NOIR-Data\cache`, `NOIR-Data\webview`.
* **Runtime & playback:** Uses WebView2 and loads `libmpv-2.dll` (LGPL build) from its own directory; frames render into memory and stream over a loopback server (`127.0.0.1`) to a canvas (`NOIR_STREAM_MAX_PIXELS` caps resolution, `NOIR_VIDEO_SURFACE=off` disables playback).
* **Cross-build from Linux (`x86_64-pc-windows-gnu`):**

```bash
source scripts/windows/cross-env.sh
node scripts/windows/fetch-libmpv.mjs
node scripts/windows/stage.mjs
npx tauri build --target x86_64-pc-windows-gnu --no-bundle
npx tauri bundle --target x86_64-pc-windows-gnu --bundles nsis
