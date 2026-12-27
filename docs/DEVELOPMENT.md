# Development guide

How to get NOIR's source running, what is where, which commands check it, and how to package it. The
[README](../README.md) has the short version; [CONTRIBUTING.md](../CONTRIBUTING.md) says how to send a change.

## Requirements

| | |
|---|---|
| Rust | developed and tested on 1.97 (`rustup`). The manifests declare 1.80 as the minimum; that was not tried. |
| Node.js | 20.19 or newer (Vite 7 needs it), with npm. Tested on Node 22. |
| libmpv | the shared library (`libmpv.so.2`, `libmpv.so.1` or `libmpv.so`; Debian/Ubuntu: `libmpv2` or `libmpv1`). NOIR loads it at run time, so the application starts without it and says so on the Playback settings tab. `NOIR_LIBMPV` can name a different file or path. Developed against libmpv 0.37. |
| ffmpeg | only for the tests and the browser demo stack, which generate tiny test clips with it. Not needed to use NOIR. |
| Linux build packages | the Tauri 2 prerequisites for your distribution ([tauri.app/start/prerequisites](https://tauri.app/start/prerequisites/)). The builds in this repository were made on Ubuntu 24.04 with `libwebkit2gtk-4.1-dev` `libgtk-3-dev` `libsoup-3.0-dev` `libssl-dev` `librsvg2-dev` `build-essential` `pkg-config`. Other distributions were not tried: install the equivalents from Tauri's list. The system tray is not used. |
| Linux display | X11 (or XWayland). A real GPU is recommended; a software renderer works but is slow for large video. |

Windows x64 has its own build (a branded installer and a portable zip) with libmpv and a built-in user guide bundled; see
[WINDOWS.md](WINDOWS.md) and, for how the installer is made, [scripts/installer/README.md](../scripts/installer/README.md).
macOS: the shell, the library engine and the interface are portable, but the code that shows libmpv's picture inside
the window is not written for it — see [Known limitations](KNOWN-LIMITATIONS.md).

## Project layout

```text
src/                  the interface: React 19 + TypeScript, built by Vite (pages, components, hooks, services, styles)
src-tauri/            the desktop shell (Tauri 2, Rust): window, native dialogs, full screen, the picture route;
                      tauri*.conf.json, capabilities, icons, and the Windows installer template (windows/)
crates/noir-core/     the engine (Rust): library scanner and watcher, TMDB and AniList clients, SQLite through SQLx
                      (migrations included), libmpv playback, Discord Rich Presence, settings and secrets;
                      also the `noir-devserver` binary that serves the same engine over HTTP for browser tests
tests/                unit/ (Vitest), e2e/ (Playwright against the real engine), stream/ (the picture pipeline),
                      fixtures/ (generated demo data)
scripts/              dev tools, the demo stack and mock providers, branding, the user guide, packaging,
                      and the Windows build, installer and Wine test scripts
assets/               branding/ (the logo as supplied), screenshots/ (real captures of the application),
                      guide/ (source of the offline user guide)
public/               the icons the interface uses
vendor/windows/       libmpv.lock.json, the pinned checksum of the Windows libmpv (the DLL itself is downloaded
                      by scripts/windows/fetch-libmpv.mjs and is never committed)
docs/                 documentation (start at docs/README.md)
.github/              workflows, issue forms, pull request template
```

The two Rust packages form one Cargo workspace (`Cargo.toml` at the root); the interface is the npm package in the same
folder. [ARCHITECTURE.md](ARCHITECTURE.md) explains how the three parts talk to each other.

## Run it

```bash
npm ci                  # or `npm install`

# development: the real desktop window, hot-reloading interface
npm run tauri:dev

# a release build and installable bundles (.deb and .AppImage on Linux)
npm run tauri:build

# install the .deb it leaves in target/release/bundle/deb/ (apt pulls in libmpv, WebKitGTK and GTK)
sudo apt install ./target/release/bundle/deb/NOIR_1.0.0_amd64.deb
```

The first start shows the onboarding: a welcome, **Choose Your Media Folder**, the optional TMDB credential, a few
behaviour switches, and your library. After that the library opens straight away. A TMDB credential for development goes
into a `.env` file in the checkout (copy [`.env.example`](../.env.example)); see [CONFIGURATION.md](CONFIGURATION.md).

## npm scripts

| Script | What it does |
|---|---|
| `npm run tauri:dev` | the desktop application in development mode (starts `npm run dev` itself) |
| `npm run tauri:build` | release build of the desktop application and its Linux bundles (`.deb`, `.AppImage`) |
| `npm run dev` | the Vite server for the interface alone on port 5173; in a browser it talks to the headless engine `noir-devserver` on port 5174 (`NOIR_DEV_API` changes that address) |
| `npm run build` | type-checks, then builds the interface into `dist/` |
| `npm run typecheck` | `tsc --noEmit` |
| `npm test` | the interface's unit tests (Vitest, `tests/unit`) |
| `npm run check:rust` | `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` |
| `npm run test:rust` | `cargo test --workspace` (needs libmpv and ffmpeg; see [TESTING.md](TESTING.md)) |
| `npm run test:e2e` | browser tests against the real engine and the built interface (`dist/` and the `noir-devserver` binary must exist; see below) |
| `npm run test:stream` | the picture pipeline and libmpv's screenshot command, in Chromium |
| `npm run dev:stack` | the browser demo stack with mock providers (see below) |
| `npm run branding` · `npm run verify:branding` | make every icon from `assets/branding/noir-icon-source.png` · check the logo against its pinned SHA-256 and that each icon still matches it (both need ImageMagick) |
| `npm run guide` · `npm run guide:check` | build the offline user guide, one HTML page for the Windows package (needs Python with Pillow) · check it in Chromium |
| `npm run installer:plugin` · `installer:art` · `installer:template` | the pieces of the Windows installer; see [scripts/installer/README.md](../scripts/installer/README.md) |
| `npm run package` | pack the source into `../NOIR-Desktop.tar.gz` and verify it (see the end of this page) |

## Before you open a pull request

Run what applies to your change; [TESTING.md](TESTING.md) says what each one proves.

```bash
npm run check:rust       # formatting and lints (warnings are errors)
npx tsc --noEmit         # the same type check as `npm run typecheck`
npm test                 # interface unit tests
npm run test:rust        # engine tests
npm run verify:branding  # only if you touched icons or branding
npm run build            # the interface builds
npm run test:e2e         # browser tests (build the interface and the devserver binary first, see below)
```

## Try it in a browser, with mock providers

For development and the end-to-end tests there is a stack that needs no desktop window and no internet:

```bash
npm run build                                   # the interface
cargo build -p noir-core --features devserver   # the engine behind HTTP
npm run dev:stack -- --fresh                    # http://127.0.0.1:5174
```

It starts a mock TMDB/AniList server with fictional titles, a demo library of tiny real videos, and the real NOIR
engine with the built interface. Options: `--no-key` (start without a credential), `--no-mock` (providers
unreachable: NOIR is offline), `--empty` (no demo library), `--port`, `--mock-port`, `--demo`. libmpv is real in
this mode; the picture is not drawn (there is no native window), everything else is.

`npm run test:e2e` starts this same stack for every test file, so it needs the `dist/` folder and the
`target/<profile>/noir-devserver` binary from the first two commands above.

## Windows

The Windows installer and portable zip are cross-built from Linux; the exact commands are under *Building* in
[WINDOWS.md](WINDOWS.md#building). A build made natively on Windows is not documented and was not tried.

## Continuous integration

`.github/workflows/ci.yml` runs the checks above in a clean Ubuntu environment, and `windows-release.yml` builds the
Windows installer and portable zip and smoke-tests them on a Windows runner (started by hand only). **Neither workflow has
been run on GitHub yet**; the commands inside them were run by hand, the set-up around them was not. What the first run
may still need fixing is said at the top of each file and in [TESTING.md](TESTING.md#continuous-integration).

## Packaging a source archive

```bash
npm run package        # writes ../NOIR-Desktop.tar.gz (+ .sha256) and verifies it
```

The archive contains the source tree and leaves out build output, `node_modules`, caches, logs, databases, demo
data, `.env` and any compiled file (`.exe`, `.dll`, `.whl`). The script then checks the result: gzip integrity, no
forbidden paths, the files that must be there, a scan for credential-looking strings and a SHA-256 checksum written next to
the archive. The scan lists what it finds as "review these"; the only thing it finds today is the fake key
`0123456789abcdef0123456789abcdef` that the Rust tests use, which is expected.
