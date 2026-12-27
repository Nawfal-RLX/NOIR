# Features in detail

The [README](../README.md) lists what NOIR does in a few lines. This page is the long version: how each part behaves, and
where the behaviour is documented or tested further.

## Library

* Folders are named `Title,category` (see [Media folders and naming](../README.md#media-folders-and-naming)); NOIR reads the category, the year
  and the season/episode of each file, including `S01E02`, `1x02`, ` - 02` and anime numbering that runs straight
  through (kept as written and flagged "Absolute numbering", never silently converted into seasons).
* Repeated scans never create duplicates. Moves and renames are followed (same episode, same history); files that
  vanish are marked missing and never deleted; a folder that goes away keeps its history, favorites and details.
* A debounced file-system watcher with stability checks (it waits until a file has stopped growing) sees new
  files while NOIR is open. A check of the folders when NOIR starts (on by default) and a slow sweep every 30
  minutes (the default; changeable or off) catch what a watcher can miss, such as changes made while NOIR was closed
  or on a network drive.
* New content shows a short toast (about four seconds) with **Import**, **Ignore** and **Review details**. While a
  film is playing the toast only offers Import and Ignore, and no dialog ever opens over it. Ignored items stay
  ignored until you restore them. New episodes always join the show they belong to.

## Details and matching

* Movies and series come from TMDB, anime from AniList. NOIR never blindly takes the first search result: when
  several candidates are plausible it asks you to choose, remembers the choice, and lets you change it later.
* Nothing is made up. A title with no match stays a typeset title card; an anime episode without a provider title is
  shown as "Episode 01". AniList has no episode data, so TMDB episode details for anime are an explicit opt-in
  (Settings → Metadata), clearly labelled where they are used.
* The provider's episode count, the number of files on your disk, what you watched and what is left are four
  separate numbers.
* Requests are rate-limited, retried with back-off, cached on disk and tolerant of being offline.

## Seasons

* A series with several seasons has `[Whole series] [Season 1] [Season 2] …` on its page. A season's page is the
  season: its own poster, backdrop, description, release date and score, and its episodes, with *Refresh this
  season* (for an anime also *Match this season…*) at the very end of the page. The card of numbers belongs to the
  Whole Series page: the series' own (listed by the provider / on your disk / watched / still to watch) and, in a
  block of their own, the same numbers for each season. Where a season has nothing of its own, the series' value is
  shown and marked as the series'. Choosing a season only reads what is stored: no provider is asked, playback is
  not touched, and it works offline.
* An episode shows the score its provider gave **that episode** (TMDB's `vote_average` for it), small, beside the
  episode; an episode without one shows nothing at all. Scores are saved with the episode, so they work offline and
  cost no request; a refresh updates them and never erases a saved one when it brings none. AniList has no episode
  scores and none is made up.
* TMDB seasons come from `GET /3/tv/{id}/season/{n}`. An anime's seasons (entries of their own on AniList) are found
  by following TV sequel links from its first season; movies, OVAs, specials and spin-offs are never merged in, and
  a season the provider does not link can be matched by hand (*Match this season…*). How it works, what is checked
  and what is not: [SEASONS.md](SEASONS.md).

## Watching

* Progress is saved as you watch; a film or episode counts as watched past a threshold (90 % by default).
  Resume, next/previous episode and an "up next" countdown are built in. Opening something you stopped says
  "Resumed at 11:04 · Start over" on the picture; the note goes by itself after about three seconds.
* The navigation rail leads to Home, Continue watching, Library, Movies, Series, Anime, Anime movies, Favorites,
  Recently added, the *Found in your folders* list and Settings; hover a place to see how many titles are behind it.
  The home page adds category shortcuts, a hero, and shelves for Continue watching, Recently added, New episodes,
  Favorites and Recently watched, plus trending titles (only while the providers can be reached).
* Every list can be searched (titles, alternative titles, genres, episode titles), sorted (title, year, rating,
  recently added, recently watched, unwatched episodes) and filtered by category, Unwatched / In progress / Watched,
  Favorites, Recently added (last 30 days), Missing local files and Available episodes, in any combination.
* Watched marks can be set or taken away for an episode, for one season (**Mark whole season 2 watched** touches that
  season and no other) or for a whole title (**Mark all watched**, every season), and the position of a half-watched
  episode or film can be reset on its own (**Reset progress**). That an episode was watched and that its file is on
  your disk are separate facts: any listed episode can be marked watched, with or without a file, and the mark stays
  through restarts, refreshes, a file turning up later and a file going missing.
* Subtitles, audio tracks, speed, aspect ratio, subtitle delay, frame step and hardware decoding come straight
  from libmpv.
* **Screenshots.** `Ctrl`+`Shift`+`S` (or any other shortcut with Ctrl or Alt, chosen in Settings → Playback) hides the
  controls at once, pauses on that exact frame, asks libmpv for its own picture of the film (full size, no subtitles, no
  NOIR controls), opens the system's *Save* dialog (in the folder used last, named from the title, the episode and the
  time), saves a PNG or JPEG and carries on playing; cancelling saves nothing and carries on too. How it works and what
  has and has not been tested: [SCREENSHOTS.md](SCREENSHOTS.md).

## Colours

Ten dark themes (Noir, Midnight, Black, Graphite, Ember, Forest, Ocean, Plum, Wine and a background of your own), fifteen
accent colours and one of your own, a colour picker inside the application (mouse and keyboard), and a live preview of
the whole application (side bar, buttons, switches, progress bars, posters, the player's controls, dialogs, notices)
before **Apply**. **Cancel** puts the saved colours back, **Reset to default** returns to Noir with the violet accent, and
the choice is kept across restarts. Whatever is chosen stays dark and readable: that is worked out, not left to the
person. How, and the tests that prove it: [APPEARANCE.md](APPEARANCE.md).

## Refreshing details

*Every setting is saved and applied; colours are tried first and kept with **Apply**.*

Separate persistent switches for **Update New Episodes**, **Update New Shows & Movies** and **Refresh Metadata**.
Refresh Metadata opens a chooser (searchable list, multi-select, Select All / Clear Selection, a count). One clear
**Confirm** button runs, once, only the operations that are switched on, with progress, a result for each operation
and errors that stay inside their own operation; an operation that is switched off is skipped and says so.
Refreshing keeps your watch history, progress, favorites and local file associations.

## Discord Rich Presence

*Off until you turn it on, in Settings → Discord.*

NOIR can show on your Discord profile that you are using it and, if you allow that too, what you are watching, as a card
made for it. While an episode plays it says **Watching NOIR**, then the series, `S1 • E1 · Episode title`, the episode's
own picture (the NOIR logo sits small in its corner) and a time bar; paused says so and drops the bar; a film shows its
poster and year; browsing says *Exploring the NOIR universe* · *Discovering anime, movies & series* beside the NOIR logo.
It asks before it does anything, says what is and what is never shared (no file names, no library, no links, no
buttons; of a picture only its public web address, which Discord loads itself, and none at all while you keep the title
private), talks only to the Discord app on the same computer (no account, no token, nothing sent over the internet by
NOIR), and clears the card when you switch it off, withdraw your consent or close NOIR. If Discord ever refuses the richer
card, NOIR falls back to the plain one it always had. How it works, how to check it and what has and has not been tested
(it has never been run against a real Discord app): [DISCORD.md](DISCORD.md).

## Details pages

Every details page carries an "Art & Fan Art — Coming Soon" section.

## Settings tab by tab

| Tab | What is in it |
|---|---|
| Library | **Media folders** (add, switch off, remove); **Check folders when NOIR starts**; **Watch folders for changes**; **Check everything again** (the slow sweep, every 30 minutes by default); **Add new items automatically** (off by default); **Ignored items** (restore them on the *Found in your folders* page) |
| Missing Media Manager | the titles marked *Files missing*, with their posters, to select and remove from NOIR for good (your video files are never deleted) |
| Updates | **Update New Episodes**, **Update New Shows & Movies** and **Refresh Metadata** (each remembered; Refresh Metadata opens the chooser dialog); **Confirm** (under *Run now*) with live progress and a result per operation |
| Metadata | TMDB credential and connection test; **Language**; **Include adult titles in searches**; **Where anime details come from**; **Anime title language** (English, Romaji, Native); **Borrow anime episode details from TMDB** (opt-in, clearly labelled where used); **Keep fetched details for**; what is waiting to be fetched |
| Playback | libmpv status; **Mark as watched at** (90 % by default); **Resume where you stopped**; **Ignore the first seconds**; **Play the next episode** and its **Countdown**; **Hardware decoding**; **Starting volume**; **Start muted**; **Short skip** and **Long skip**; **Screenshot shortcut** and **Picture format**; **Preferred audio languages** and **Preferred subtitle languages**; **Show subtitles by default**; **Load subtitle files next to the video** |
| Notifications | **Show notices**; **How long a notice stays**; **Show artwork in notices**; a sample notice |
| Discord | **Show NOIR on my Discord profile** (asks first; off until you agree); **Show what I am watching** (off: the card only says "A private screening"); **Status** (Off, Waiting for Discord, Connected as your Discord name, Not working); what is shared and what never is |
| Appearance | **Theme** (ten); **Accent colour** (fifteen and your own); a colour picker; a live preview with **Apply**, **Cancel** and **Reset to default**; **Animations** (Full, Reduced, System) |
| Storage | the size of the saved artwork and provider answers, with **Clear saved artwork**, **Clear saved answers** and **Clear everything saved**; **Most artwork to keep**; **Where things are kept** (the exact folders) |
| Advanced | **How much to record** in the log and the latest log lines; **Performance** (**Details fetched at once**, **Images downloaded at once**, **Wait after a file changes**, **A new file must stay unchanged for**, **Deepest folder level to read**); **Reset every setting** (the credential and your library are untouched); **About NOIR**, including what leaves your computer |
