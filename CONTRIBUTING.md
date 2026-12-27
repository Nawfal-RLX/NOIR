# Contributing to NOIR

Thank you for wanting to help. Bug reports, ideas, documentation fixes and pull requests are all welcome.

## Reporting a problem

Open an issue and pick **Bug report**. It helps most to include:

* what you did, what you expected and what happened instead;
* how NOIR was installed (Windows installer, portable zip, `.deb`, AppImage, or built from source) and the version and
  system shown under **Settings → Advanced → About NOIR**;
* on Linux, whether you use X11 or Wayland, and what **Settings → Playback** says about libmpv;
* the latest log lines (**Settings → Advanced**; the log folder is listed under **Settings → Storage → Where things are
  kept**). For stutter, run NOIR with `NOIR_DIAGNOSTICS=1` and keep the line it writes to the log; see
  [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

Please look through [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) and
[docs/KNOWN-LIMITATIONS.md](docs/KNOWN-LIMITATIONS.md) first: a good part of what was not tested is written down there.
**Remove anything private before you paste:** your TMDB key (NOIR never logs it, but check what you copy), and file or
folder names you would rather not share.

## Suggesting a feature

Open an issue and pick **Feature request**. Say what you are trying to do and what gets in the way; a description of the
problem is more useful than a finished design.

## Sending a change

1. Fork the repository and create a branch for one change.
2. Set up the project as described in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): Rust, Node.js 20.19 or newer,
   libmpv, and the Tauri 2 prerequisites for your system. `npm ci` installs the interface's dependencies.
3. Make the change, with a test when it changes behavior. [docs/TESTING.md](docs/TESTING.md) says where each kind of
   test lives and what it proves.
4. Run what applies to your change before you open the pull request:

   ```bash
   npm run check:rust       # cargo fmt --check and cargo clippy -D warnings
   npx tsc --noEmit         # type check (npm run typecheck)
   npm test                 # interface unit tests
   npm run test:rust        # engine tests (need libmpv and ffmpeg)
   npm run build            # the interface builds
   npm run test:e2e         # browser tests (need the built interface and the noir-devserver binary)
   npm run verify:branding  # only when you touched icons or branding
   ```

5. Open the pull request and say what it changes, why, and **which of those checks you ran**. If you could not run
   one (the Windows build, a real GPU, Wayland), say so instead of leaving it out; this project writes down what was not
   tested, and a pull request should too.

Keep a pull request to one change. Small, focused ones are reviewed fastest.

## What NOIR holds to

A change is easier to accept when it keeps these:

* **libmpv is the only player.** No HTML5 `<video>` element and no second playback engine; every control sends a real
  command to libmpv and shows what libmpv reports.
* **Your files are never touched.** NOIR reads media folders; it never deletes, moves or renames a user's files.
* **Nothing is made up.** A missing title, picture or score is shown as missing, not invented.
* **The network is for TMDB and AniList only**, and only to describe a title. No analytics, no account, no automatic
  updater, and a secret is never written to a log, a message or a file that is committed.
* **The interface is dark, readable and usable by keyboard.**

## What not to commit

The `.gitignore` already keeps these out; do not force them in: `.env` files and any key or token, media files and
subtitles, library databases and logs (`*.db`, `secrets.json`, `NOIR-Data/`), build output (`target/`, `target-win/`,
`dist/`, `node_modules/`), and compiled programs or libraries (`.exe`, `.dll`, `.deb`, `.AppImage`). The Windows
`libmpv-2.dll` is downloaded and checked against `vendor/windows/libmpv.lock.json`; it is never committed.

## License

By contributing you agree that your contribution is released under the project's [MIT License](LICENSE).
