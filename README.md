<div align="center">

<img src="public/noir-icon-256.png" alt="NOIR logo" width="128" height="128">

# NOIR

**An offline-first, cinematic desktop library for your own movies, series and anime.**

[Download](../../releases) · [Installation](#installation) · [Name your folders](#media-folders-and-naming) · [Documentation](docs/README.md) · [Report a problem](../../issues)

</div>

Point NOIR at the folders you already have. It reads their names, builds a library with posters and details from
**TMDB** (movies and series) and **AniList** (anime), keeps track of what you have watched, notices new files while it
is open, and plays everything through **libmpv**. Everything NOIR learns is saved on your computer, so the library keeps
working with no network at all.

> NOIR never deletes, moves or renames your files. A file that disappears is marked missing and comes back by itself
> when it returns.

## Screenshots

<p align="center">
  <img src="assets/screenshots/shot-1-home.png" alt="NOIR's Home page: Continue watching with progress marks, below the featured title" width="880">
</p>

<table>
  <tr>
    <td width="50%"><img src="assets/screenshots/shot-2-library.png" alt="The Library page: a shelf of posters with search, category and filter chips"><br><sub><b>Library</b>: search, sort and filter every title.</sub></td>
    <td width="50%"><img src="assets/screenshots/shot-3-season.png" alt="A series page showing one season with its own poster and description"><br><sub><b>Seasons</b>: each season has its own poster, details and episodes.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/screenshots/shot-4-episodes.png" alt="An episode list with thumbnails, a watched mark and a partly watched episode"><br><sub><b>Episodes</b>: watched marks and progress.</sub></td>
    <td width="50%"><img src="assets/screenshots/shot-5-player.png" alt="The player showing a film with a subtitle and the controls"><br><sub><b>Player</b>: libmpv draws the picture and the subtitles.</sub></td>
  </tr>
</table>

These are real captures of the running application (Linux build), taken by
[`scripts/dev/installer-shots.mjs`](scripts/dev/installer-shots.mjs). They show the demo library and mock providers of
the development stack (see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md#try-it-in-a-browser-with-mock-providers)): the
titles, descriptions and artwork are invented for the demo and are not data from TMDB or AniList.

## Key features

* **A library from the folders you already have.** Name each title's folder `Title,category` and NOIR does the rest.
  It watches your folders for new files, follows moves and renames, and marks files that vanish as missing instead of
  deleting anything. The **Missing Media Manager** in Settings lists the titles marked *Files missing* so you can remove
  them from NOIR for good; your video files are never deleted.
* **Details and artwork that stay on your disk.** Movies and series come from TMDB, anime from AniList. When several
  matches are plausible NOIR asks you; nothing is made up, and a title with no match stays a typeset title card.
* **Seasons and episodes.** A season's page has its own poster, description and score, and its episodes show their own
  pictures and scores where the provider has them. Anime numbering that runs straight through is kept as written and flagged, never silently
  converted.
* **Watch tracking.** Progress is saved as you watch, with resume, an *up next* countdown and a *Continue watching*
  shelf. Mark an episode, a season or a whole title as watched, and keep favorites.
* **Playback through libmpv only.** Subtitles (also from files next to the video), audio tracks, speed, aspect ratio,
  subtitle delay, frame step, hardware decoding and a screenshot shortcut for films. There is no HTML5 `<video>` and no
  look-alike controls: every button sends a real command to libmpv.
* **Search, sort and filter.** Titles, alternative titles, genres and episode titles; unwatched, in progress, watched,
  favorites, recently added, missing local files and available episodes.
* **Your look.** Ten dark themes and fifteen accent colors (each list includes a color of your own), with a live preview
  before you apply it. Details: [docs/APPEARANCE.md](docs/APPEARANCE.md).
* **Private by design.** No account, no usage tracking and no automatic updater. What leaves your computer is the
  lookups needed to describe a title (see [Acknowledgments](#acknowledgments-and-external-services)). Discord Rich
  Presence is off until you switch it on.

The long version, with every Settings tab, is in [docs/FEATURES.md](docs/FEATURES.md).

## Supported platforms

| Platform | Packages | State |
|---|---|---|
| **Linux**, x86-64, X11 or XWayland | `.deb` (Debian, Ubuntu), `.AppImage` | Developed and tested on Ubuntu 24.04 under X11; Wayland not tried |
| **Windows 10 and 11**, x64 | installer, portable zip | Cross-built from Linux; tested on Windows |

macOS is not supported: the code that shows libmpv's picture inside the window has not been written for it. There are
no ARM builds.

> [!NOTE]
> Testing has limits, and the documentation says where they are: the themes and accents were not directly tested on
> real-hardware Windows WebView2, macOS, desktop compositors or Wayland
> ([docs/APPEARANCE.md](docs/APPEARANCE.md#notes--verification)); the Linux builds were made only on Ubuntu 24.04
> ([docs/DEVELOPMENT.md](docs/DEVELOPMENT.md#requirements)); and Discord Rich Presence has never been run against a real
> Discord app ([docs/FEATURES.md](docs/FEATURES.md#discord-rich-presence)). The Windows programs are not code-signed, so
> Windows SmartScreen may warn the first time you run them.

## Technology stack

| Part | Built with |
|---|---|
| Desktop shell | [Tauri](https://tauri.app/) 2 and Rust (WebKitGTK on Linux, WebView2 on Windows) |
| Engine | Rust, Tokio, [SQLx](https://github.com/launchbadge/sqlx) with SQLite (embedded migrations), `reqwest` for the TMDB REST and AniList GraphQL APIs, `notify` for the file watcher |
| Playback | [libmpv](https://mpv.io/), loaded at run time |
| Interface | [React](https://react.dev/) 19, TypeScript, [Vite](https://vite.dev/) 7, TanStack Query and Virtual, React Router, [Lucide](https://lucide.dev/) icons, hand-written CSS |
| Tests | `cargo test`, Vitest, Playwright, Wine for the Windows build |

How the parts fit together: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Installation

Prebuilt packages are on the [Releases page](../../releases). To build them yourself, see
[Building from source](#building-from-source).

### Windows

| File | What it is |
|---|---|
| `NOIR-Setup-x64.exe` | The installer. It installs for the current user (no administrator rights), adds Start Menu shortcuts and an uninstaller, and keeps your library and settings when you update or uninstall. |
| `NOIR-Portable-x64.zip` | The same program in a folder: unzip it anywhere, including a USB drive, and run `NOIR.exe`. Everything NOIR stores goes into `NOIR-Data` beside it. |

NOIR shows its interface with Microsoft's WebView2 runtime, which Windows 11 and current Windows 10 already have. The
installer fetches it when it is missing; the portable zip needs it installed already. The installed program keeps your
library and settings in `%APPDATA%\noir` and its artwork cache in `%LOCALAPPDATA%\noir\cache`. More:
[Windows (x64)](docs/TROUBLESHOOTING.md#windows-x64) in docs/TROUBLESHOOTING.md.

### Linux

NOIR needs **libmpv** at run time (developed against libmpv 0.37). Without it the application starts and says so on
Settings → Playback.

```bash
# Debian, Ubuntu: apt installs libmpv, WebKitGTK and GTK for you
sudo apt install ./NOIR_1.0.0_amd64.deb

# AppImage: install libmpv first (Debian, Ubuntu: libmpv2; Fedora: mpv-libs; Arch: mpv), then
chmod +x NOIR_1.0.0_amd64.AppImage
./NOIR_1.0.0_amd64.AppImage
```

The AppImage carries its own WebKitGTK and was built where glibc is 2.39, so it needs glibc 2.39 or newer.

On first start NOIR walks you through choosing your media folder and, optionally, adding a TMDB key.

On Linux, NOIR keeps its database in `~/.local/share/noir`, its settings and TMDB credential in `~/.config/noir` and its
artwork cache in `~/.cache/noir` (see [docs/CONFIGURATION.md](docs/CONFIGURATION.md#where-noir-keeps-its-files)).

## Building from source

You need **Rust** (developed on 1.97), **Node.js** 20.19 or newer with npm, **libmpv**, and the
[Tauri 2 prerequisites](https://tauri.app/start/prerequisites/) for your system. On Debian and Ubuntu that is
`build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libssl-dev librsvg2-dev`. `ffmpeg` is
needed only for the tests and the browser demo stack.

```bash
git clone <the address from the "Code" button of this repository> noir
cd noir
npm ci

npm run tauri:dev       # the desktop window, with a hot-reloading interface
npm run tauri:build     # release build; on Linux also the .deb and .AppImage
                        # (in target/release/ and target/release/bundle/)
```

**Windows.** The Windows installer and portable zip are cross-built from Linux; the commands are under
[Windows (x64)](docs/TROUBLESHOOTING.md#windows-x64) in docs/TROUBLESHOOTING.md, and
[scripts/installer/README.md](scripts/installer/README.md) explains how the installer is made. `libmpv-2.dll` is
downloaded and checked against the checksum pinned in `vendor/windows/libmpv.lock.json`; it is never stored in the
repository. A build made natively on Windows is not documented and was not tried.

**Checks.** `npm run check:rust`, `npm run typecheck`, `npm test`, `npm run test:rust` and `npm run test:e2e` are the
ones to run before a pull request (the browser tests need the interface and the `noir-devserver` binary built first).
The full list and the demo stack that needs no internet are in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## TMDB API configuration

NOIR works without a TMDB key: it lists your library from the folder names and shows typeset title cards instead of
artwork. Anime comes from AniList, which needs no key. For movie and series details, add a TMDB credential:

1. Create a free account on [themoviedb.org](https://www.themoviedb.org/) and request an API key under
   [Settings → API](https://www.themoviedb.org/settings/api). Either the **API Read Access Token** (v4, a long string
   that starts with `eyJ`) or the **API Key** (v3, 32 hexadecimal characters) works.
2. Give it to NOIR in one of two ways:
   * **In the application:** during the first-run welcome, or later under **Settings → Metadata**. **Test** asks TMDB
     whether it accepts the key; **Save** checks it first, so a key TMDB refuses is not kept.
   * **In the environment:** set `TMDB_ACCESS_TOKEN` (v4) or `TMDB_API_KEY` (v3), or put it in a `.env` file in NOIR's
     config folder or in the folder you start NOIR from. [`.env.example`](.env.example) shows the names; it holds no real
     values. The environment wins over a stored key.

The key is kept in `secrets.json` in NOIR's config folder (readable only by you on Linux and macOS), is never written to
the logs, and is never sent back to the interface. `.env` files are ignored by git, so a key does not end up in the
repository. Where the config folder is, and every environment variable NOIR reads: [docs/CONFIGURATION.md](docs/CONFIGURATION.md).

## Media folders and naming

Use **one folder per title**, named `Title,category`. The **last comma** separates the category, so a title may
contain commas of its own. A year is optional but helps matching: `(2021)` or `[2021]` anywhere in the title.

| Category | Use it for | Details from |
|---|---|---|
| `movie` | a film | TMDB |
| `series` | a TV series, season by season | TMDB |
| `anime` | an anime series | AniList |
| `anime-movie` | an anime film | AniList |

```text
Movies/
  Dune (2021),movie/Dune (2021).mkv
  Spirited Away (2001),anime-movie/Spirited Away.mkv
Shows/
  Breaking Bad (2008),series/
      Season 1/Breaking Bad S01E01.mkv
      Season 2/Breaking Bad S02E01.mkv
  Frieren, Beyond Journey's End,anime/
      Frieren - 01.mkv        <- numbering that runs straight through is kept and flagged
```

* **Categories** are not case-sensitive (`Movie`, `ANIME`); `movies`, `animemovie` and `anime-movies` are accepted too.
* **Containers.** A folder whose name has no comma (`Movies/`, `Shows/`) is only searched inside. A folder with a comma
  but an unknown category is skipped, with a warning. Video files that sit outside any `Title,category` folder are not
  imported.
* **Episodes** are recognized as `S01E02`, `1x02`, `Season 1/Episode 02`, `S2/E01` and, for anime, `Show - 05`. A season
  folder such as `Season 1` or `S2` supplies the season for files that do not carry one.
* **Video files:** `mkv`, `mp4`, `avi`, `mov`, `webm`, `m4v`, `ts`, `m2ts`, `wmv`, `flv`, `mpg`, `mpeg`. Subtitle files
  next to a video are loaded automatically (Settings → Playback).

## Basic usage

1. **Add your folders.** The first start asks for the folder that holds your movies, series and anime. Add more any
   time under **Settings → Library → Media folders**.
2. **Let it scan.** NOIR reads the folder names, looks each title up and keeps watching the folders for new files. New
   content shows a short notice with **Import**, **Ignore** and **Review details**.
3. **Browse.** The rail on the left leads to Home, Continue watching, Library, Movies, Series, Anime, Anime movies,
   Favorites, Recently added, *Found in your folders* and Settings. Press `/` to search from anywhere.
4. **Play.** Open a title and press play. NOIR remembers where you stopped, and offers the next episode when one ends.
5. **Make it yours.** Themes, accents, playback defaults and Discord Rich Presence are in Settings.

| Keys | In the player |
|---|---|
| `Space` | Play or pause |
| `←` `→` · `Shift` `←` `→` | Seek 10 seconds · 60 seconds (changeable) |
| `↑` `↓` · `M` | Volume · mute |
| `F` · `Esc` | Full screen · leave full screen |
| `C` | Next subtitle track |
| `N` · `P` | Next or previous episode |
| `Ctrl` `Shift` `S` | Screenshot of the film (changeable) |
| `?` | Every shortcut |

## Documentation

Everything beyond this page is in [docs/](docs/README.md):

| Page | What it covers |
|---|---|
| [FEATURES.md](docs/FEATURES.md) | The long version of the feature list: library, matching, seasons, watching, refreshing details, Discord Rich Presence and what every Settings tab holds |
| [CONFIGURATION.md](docs/CONFIGURATION.md) | Where NOIR keeps its files, how the TMDB credential is handled, and every environment variable |
| [APPEARANCE.md](docs/APPEARANCE.md) | Visual direction, the themes and accents, the CSS tokens and contrast rules, and how they were verified |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | How the engine, the Tauri shell and the interface fit together, and how playback reaches the screen |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | Requirements, project layout, npm scripts, the checks before a pull request, the browser demo stack, CI and packaging |
| [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) | Windows (x64): packages, data folders, runtime and playback notes, and the cross-build commands |

## Contributing

Bug reports, ideas and pull requests are welcome; [CONTRIBUTING.md](CONTRIBUTING.md) says how.

## Acknowledgments and external services

NOIR stands on other people's work, and some of it is a service it talks to:

* **[TMDB](https://www.themoviedb.org/)** supplies movie and series details and artwork. *This product uses the TMDB API
  but is not endorsed or certified by TMDB.*
* **[AniList](https://anilist.co/)** supplies anime details and artwork through its public
  [GraphQL API](https://docs.anilist.co/); no account or key is needed.
* **[mpv](https://mpv.io/) and libmpv** play every film. The Windows packages include the LGPL build of
  [zhongfly/mpv-winbuild](https://github.com/zhongfly/mpv-winbuild).
* **[Tauri](https://tauri.app/)**, **[React](https://react.dev/)**, **[Vite](https://vite.dev/)**,
  **[SQLx](https://github.com/launchbadge/sqlx)** and **[SQLite](https://www.sqlite.org/)**,
  **[TanStack Query](https://tanstack.com/query)**, **[Lucide](https://lucide.dev/)** and the
  **[Archivo](https://fontsource.org/fonts/archivo)** typeface, among many other open-source crates and packages (all
  of them are in `Cargo.lock` and `package-lock.json`).

What NOIR sends to TMDB and AniList, and what it never sends, is listed in Settings → Advanced → About NOIR and in the
offline user guide that comes with the Windows packages: the title and year from a folder name, and your TMDB key as TMDB
requires; never file paths, file names or what you watch. Artwork is downloaded once and kept on your computer.

## License

NOIR is released under the **MIT License**; see [LICENSE](LICENSE). Third-party software keeps its own licenses: the
Windows packages carry the license texts, a notice for libmpv (LGPL) and one for every Rust crate and npm package built
into the program in a `licenses` folder.
