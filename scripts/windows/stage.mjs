#!/usr/bin/env node
// Assembles the files that go next to noir.exe in a Windows build, in one folder:
//
//   target-win/stage/
//     libmpv-2.dll                 the video library (checked against vendor/windows/libmpv.lock.json)
//     fallback/vulkan-1.dll        NOIR's own stand-in for computers without a Vulkan driver
//     licenses/                    NOIR's licence, the LGPL text, the libmpv notice, third-party notices
//     guide/index.html             the NOIR guide: one self-contained page (scripts/guide/build-guide.py)
//     README-WINDOWS.txt
//
// Both the NSIS installer (src-tauri/tauri.windows.conf.json → bundle.resources) and the portable zip
// (scripts/windows/make-portable.mjs) are made from this folder, so the two can never drift apart.
//
//   node scripts/windows/stage.mjs
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const stage = join(root, 'target-win', 'stage');
const lock = JSON.parse(readFileSync(join(root, 'vendor', 'windows', 'libmpv.lock.json'), 'utf8'));

function sha256(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}
function fail(message) {
  console.error(`stage: ${message}`);
  process.exit(1);
}

rmSync(stage, { recursive: true, force: true });
mkdirSync(join(stage, 'fallback'), { recursive: true });
mkdirSync(join(stage, 'licenses'), { recursive: true });

// 1 ── libmpv, exactly the file the lock names -------------------------------------------------
const libmpv = join(root, 'vendor', 'windows', 'libmpv-2.dll');
if (!existsSync(libmpv)) fail('vendor/windows/libmpv-2.dll is missing — run: node scripts/windows/fetch-libmpv.mjs');
if (statSync(libmpv).size !== lock.dllBytes || sha256(libmpv) !== lock.dllSha256) {
  fail('vendor/windows/libmpv-2.dll does not match libmpv.lock.json — run: node scripts/windows/fetch-libmpv.mjs');
}
copyFileSync(libmpv, join(stage, 'libmpv-2.dll'));

// 2 ── the Vulkan stand-in ---------------------------------------------------------------------
execFileSync('bash', [join(root, 'scripts', 'windows', 'vulkan-stub', 'build.sh'), join(stage, 'fallback')], {
  stdio: 'inherit',
});

// 3 ── licences --------------------------------------------------------------------------------
copyFileSync(join(root, 'LICENSE'), join(stage, 'licenses', 'NOIR-LICENSE.txt'));
const lgpl = '/usr/share/common-licenses/LGPL-2.1';
const lgplText = existsSync(lgpl)
  ? readFileSync(lgpl, 'utf8')
  : (() => fail(`the LGPL-2.1 text is missing (${lgpl}); install the "base-files" licences or put the text there`))();
writeFileSync(join(stage, 'licenses', 'LGPL-2.1.txt'), lgplText);

const dllMiB = (lock.dllBytes / 1048576).toFixed(1);
writeFileSync(
  join(stage, 'licenses', 'libmpv-NOTICE.txt'),
  `libmpv — notice
===============

NOIR plays video with libmpv, the library form of the mpv media player (https://mpv.io).
NOIR does not contain mpv's code: it loads libmpv-2.dll when it starts. The library is a separate
file in NOIR's folder, NOIR has not modified it, and you can replace it with another build.

What is shipped
  File       libmpv-2.dll  (64-bit, ${dllMiB} MiB)
  Build      ${lock.asset}
  Publisher  ${lock.publisher}
  Release    https://github.com/zhongfly/mpv-winbuild/releases/tag/${lock.release}
  SHA-256    ${lock.dllSha256}   (of libmpv-2.dll)

Licence
  This is the publisher's "lgpl" build: mpv compiled without its GPL-only parts. The library is
  licensed under the GNU Lesser General Public License, version 2.1 or (at your option) any later
  version. The full text is in LGPL-2.1.txt next to this file.

  The library statically contains other open-source components under their own licences — among
  others FFmpeg, libplacebo, libass, FreeType and LuaJIT. The publisher's release page and
  repository (above) hold the build recipe, the exact versions and the corresponding source code of
  this build; the mpv source is at https://github.com/mpv-player/mpv.

Replacing the library
  NOIR looks for libmpv-2.dll in its own folder only (never in the current folder or on PATH).
  To use another build, close NOIR and put a 64-bit libmpv-2.dll in the same folder as NOIR.exe.
  (Installing a newer NOIR puts the bundled library back; to keep a different build for good, set the
  environment variable NOIR_LIBMPV to the full path of that file — a bare file name means "in NOIR's
  folder".)

The one file it needs from Windows
  The library imports the graphics loader vulkan-1.dll (installed by graphics drivers). If a
  computer has none, NOIR adds the stand-in in the "fallback" folder, which only lets the library
  start; video is then drawn by the software renderer. The stand-in is NOIR's own code (MIT).
`,
);

execFileSync('node', [join(root, 'scripts', 'licenses.mjs'), join(stage, 'licenses', 'THIRD-PARTY-NOTICES.txt')], {
  stdio: 'inherit',
  cwd: root,
});

// 4 ── the guide -------------------------------------------------------------------------------
// One file with its pictures inside; the installer links it from its last page, the portable zip carries it.
execFileSync('python3', [join(root, 'scripts', 'guide', 'build-guide.py'), join(stage, 'guide', 'index.html')], {
  stdio: 'inherit',
  cwd: root,
});

// 5 ── the readme ------------------------------------------------------------------------------
writeFileSync(
  join(stage, 'README-WINDOWS.txt'),
  `NOIR for Windows
================

NOIR is an offline-first library for the films, series and anime on your own disk.
Works on 64-bit Windows 10 and Windows 11.

Installing
  Run NOIR-Setup-x64.exe. It installs for the current user (no administrator rights needed),
  adds a Start-menu entry and, if you tick it, a desktop shortcut. Updating is the same: run the
  newer installer over the old one — your library, watch history and settings stay where they are.

Portable version
  Unzip NOIR-Portable-x64.zip anywhere (a USB drive works) and run NOIR.exe. Everything NOIR
  stores is kept in the "NOIR-Data" folder beside it, so moving the folder moves your library.
  (The file noir-portable.txt next to NOIR.exe is what switches this on; delete it and NOIR
  stores its data in %APPDATA% / %LOCALAPPDATA% like the installed version.)

Guide
  guide\\index.html explains how to name your folders, how to add a TMDB key, the keyboard shortcuts and
  where your data lives. It opens in your web browser and needs no internet connection. The last
  page of the installer links to it.

Where NOIR keeps your data (installed version)
  %APPDATA%\\noir                    the library database, settings and logs
  %LOCALAPPDATA%\\noir\\cache         downloaded artwork
  %LOCALAPPDATA%\\app.noir.desktop   the web view's own cache
  Uninstalling keeps your library and settings unless you tick "Delete the application data".

Needs
  WebView2 — the web view NOIR draws its interface with. It is part of Windows 11 and of
  up-to-date Windows 10. The installer checks for it and, if it is missing, downloads Microsoft's
  installer for it (this one step needs an internet connection). The portable version cannot
  install it for you: if NOIR does not start, install "Microsoft Edge WebView2 Runtime" (Evergreen).
  Nothing else: the video library (libmpv-2.dll) is included.

Windows warns about "unknown publisher"
  NOIR is not code-signed (signing needs a paid certificate), so SmartScreen may show
  "Windows protected your PC". Choose "More info" → "Run anyway". The SHA-256 checksums that
  come with the download let you confirm the file is the one that was published.

Licences
  NOIR is MIT-licensed. The "licenses" folder holds its licence, the notice for the video library
  (libmpv, LGPL-2.1) and the licences of every package NOIR is built from.
`,
);

console.log(`staged → ${stage}`);
