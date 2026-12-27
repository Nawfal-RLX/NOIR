# Configuration and data

Where NOIR keeps its files, how the TMDB credential is handled, and the environment variables NOIR understands.

## Where NOIR keeps its files

Where NOIR keeps its files (Settings → Storage shows the exact paths on your machine):

| | database and logs | artwork cache | settings and credential |
|---|---|---|---|
| Linux | `$XDG_DATA_HOME/noir` (`~/.local/share/noir`) | `$XDG_CACHE_HOME/noir` (`~/.cache/noir`) | `$XDG_CONFIG_HOME/noir` (`~/.config/noir`) |
| macOS | `~/Library/Application Support/noir` | `~/Library/Caches/noir` | `~/Library/Application Support/noir/config` |
| Windows | `%APPDATA%\noir` | `%LOCALAPPDATA%\noir\cache` | `%APPDATA%\noir\config` |

Set `NOIR_DATA_DIR` before starting the desktop application to keep all three under one directory
(`data/`, `cache/` and `config/` inside it).

## TMDB credential

NOIR works without one — it lists your library from the folder names and shows typeset title cards instead of
artwork — and AniList (anime) never needs one. For movie and series details, give NOIR a TMDB credential, either:

* in the environment: `TMDB_ACCESS_TOKEN` (v4 read-access token) **or** `TMDB_API_KEY` (v3 key); a `.env` file in
  NOIR's config folder or the working directory is read too (copy [`.env.example`](../.env.example)); or
* in the application: onboarding, or **Settings → Metadata**.

Nothing is hard-coded. The credential is stored in `secrets.json` in the config folder (readable by you only,
mode 600 on Linux and macOS), is never written to the logs, and is never sent to the interface after you submit it:
the interface only ever sees a hint such as `••••c9f2`. The environment wins over the stored credential.

**Test** asks TMDB whether it accepts the key. **Save** checks it first: a key TMDB reaches and refuses is *not*
kept. If TMDB cannot be reached (you are offline) the key is kept and NOIR says it could not be checked.
`.env` and everything like it is excluded from the archive and from version control.

## Environment variables

| Variable | Purpose |
|---|---|
| `TMDB_ACCESS_TOKEN`, `TMDB_API_KEY` | TMDB credential (see above) |
| `NOIR_DATA_DIR` | desktop application: keep NOIR's database, cache and config below one directory |
| `NOIR_LIBMPV` | the libmpv file or path to load first |
| `NOIR_LOG` | a `tracing` filter (`noir_core=debug`) that replaces the level chosen in Settings |
| `NOIR_MPV_LOG` | libmpv log level while diagnosing (`v`, `debug`, `trace`) |
| `NOIR_DIAGNOSTICS` | `1` measures the picture while it plays and logs a line about it every ten seconds (see [VIDEO-PERFORMANCE.md](VIDEO-PERFORMANCE.md)) |
| `NOIR_MPV_OPTIONS` | extra libmpv options, `key=value` separated by commas, for unusual graphics drivers |
| `NOIR_VIDEO_SURFACE` | how the picture reaches the screen: unset or `stream` (default: libmpv draws in memory, the page paints it), `native` (Linux: the older surface behind the page), `gl` or `software` (force that surface's drawing path), `off` (no picture route is started and films cannot be played: for telling NOIR's video code from the rest when diagnosing) |
| `NOIR_STREAM_MAX_PIXELS` | the largest picture the stream draws, in pixels (default 2073600, i.e. 1920×1080; `921600` is 720p) |
| `NOIR_TMDB_API_BASE`, `NOIR_TMDB_IMAGE_BASE`, `NOIR_ANILIST_API_BASE` | different provider endpoints (a proxy, a mirror, the mock server) |
| `NOIR_SKIP_PLAYBACK_TESTS` | skip the libmpv tests |
