# Architecture

How the repository is organised and how the parts talk to each other.

```text
crates/noir-core      the engine, with no UI toolkit in it
  config/               settings (validated, patched), credential storage, paths
  database/             SQLx pool, embedded migrations, repositories, counters
  library/              folder-name and file-name parser, scanner, organiser (moves, renames, missing), watcher, discovery
  metadata/             TMDB and AniList clients, HTTP core (rate limit, retry, offline breaker), matching, cache, artwork
  playback/             libmpv bound at run time (ffi), safe core, render API, play/resume/watch tracking
  discord/              Rich Presence (off until agreed to): frames, the line for each state, the local socket or pipe, the service
  services/             importer, background workers, jobs and sync, queries, watch tracking, the command registry
  bin/devserver.rs      the engine behind HTTP + SSE for browser testing (feature `devserver`)
src-tauri             the Tauri 2 shell: window, the picture stream (and the optional native video surface on Linux),
                      `noir_engine` command, event forwarding
src                   React + TypeScript interface
tests                 unit tests (vitest) and end-to-end tests (Playwright against the real engine)
scripts               dev stack, mock providers, demo library, packaging
```

* **One command surface.** The engine exposes a registry of named commands (`library_list`, `media_details`,
  `player_command`, `settings_update` …). The desktop shell forwards them through a single Tauri command; the dev
  server exposes the same registry over HTTP. Events (scan progress, discoveries, metadata queue, connectivity,
  player state …) go to the interface the same way, so the interface does not know which of the two it talks to.
* **Playback.** libmpv is loaded at run time and owns the clock: position, duration, tracks and volume shown by the
  interface are read back from it. On Windows and on Linux there is no surface behind the page: libmpv draws each
  picture into memory, a loopback-only server inside NOIR hands the newest one to the player page, and the page
  paints it on a canvas under the controls ([WINDOWS.md](WINDOWS.md) explains why). The window is then a
  plain, opaque web view. On Linux the older route is still available as an option
  (`NOIR_VIDEO_SURFACE=native`): libmpv's render API paints into a native surface placed *behind* a transparent web
  view. It was the Linux default in earlier builds; a report of whole-window black flashes on a desktop without a
  compositor is why it no longer is ([FLICKER.md](FLICKER.md) says what was found and what could not be
  tested).
* **Background work.** A scheduler runs the startup scan and periodic reconciliation; a queue matches titles and
  refreshes stale details when the providers can be reached; artwork is downloaded so the library looks right
  offline; a connectivity monitor tells the interface whether to show trending titles or the quiet "Offline" mark.
  The mark stays up for as long as no provider has answered, NOIR asks again every 30 seconds, and the mark clears
  (and trending titles appear) by itself when one does.
* **Errors.** Typed errors (`thiserror`) carry a code, a plain-language message and whether trying again can help;
  nothing in them ever contains a credential.
