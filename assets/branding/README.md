# NOIR branding

`noir-icon-source.png` is the NOIR logo **exactly as it was supplied**: a 1024 x 1024 RGBA PNG on a
transparent square canvas. It is never edited, re-exported, recoloured, stretched or cropped. Its
SHA-256 is pinned in `noir-icon-source.sha256`; `npm run verify:branding` fails if either file is touched.

Every other icon is derived from it by `node scripts/branding.mjs` (`npm run branding`):

| File | Used for |
|---|---|
| `src-tauri/icons/icon.ico` (16, 24, 32, 48, 64, 128, 256 px) | the Windows `.exe`, the installer and uninstaller, the Start Menu and desktop shortcuts, the taskbar, the window |
| `src-tauri/icons/{32x32,64x64,128x128,128x128@2x,icon}.png` | the Linux package (hicolor sizes, `.desktop` Icon), the window icon |
| `src-tauri/icons/icon.icns` | macOS (not a release target; kept so `tauri build` has a complete set) |
| `public/noir-icon-{32,64,128,256}.png` | the interface (the side rail, the loading screen) and the favicon |

The installer's own artwork (header, sidebar, slideshow) is made from the same file by
`scripts/installer/`; see `scripts/installer/README.md`.

A source that is not square is centred, unscaled, on a transparent square canvas of its longer side.
