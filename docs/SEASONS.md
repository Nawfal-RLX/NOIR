# Seasons

A series in NOIR is one library title. Its seasons are not separate titles: they are parts of it, and each
part can have details of its own. This page says what NOIR stores for a season, where the details come
from, what the details page shows, what is never done, and what has (and has not) been checked.

## What a season has

A season carries only its **own** values. The title's own record is never written to on a season's account,
so nothing the series had can be lost to a season.

| | |
|---|---|
| Title, original title | the season's, when the provider gives one that is not just "Season N" |
| Overview | the season's own |
| Air date, year | the season's own |
| Rating, vote count | the season's own score; a vote count only where the provider has one |
| Poster, backdrop | the season's own pictures, saved in the artwork cache **apart** from each other and from the series' |
| Episodes | the episodes listed for it, and the files on your disk that belong to it |
| Counters | listed by the provider, on your disk, watched, still to watch (a season's own, and the series' as a whole) |
| Source | `provider`, `sequel` (found through the provider's sequel links) or `manual` (chosen by you) |

The numbers of the whole series are kept apart from the numbers of the seasons: the two appear together only on
the Whole Series page, in two blocks of their own, and one is never added into the other (see below).

## Where the details come from

**TMDB** has seasons. One request per season, `GET /3/tv/{id}/season/{n}`, gives the season's name, overview, air
date, score, poster and episodes. TMDB has no backdrops for a season and no vote count for a season. NOIR does not
make either up: the series' backdrop stays behind every season, and a season's score is shown without a vote count.

**AniList** has no seasons. Every cour is an entry of its own, tied to the others by relations (GraphQL
`relations`). NOIR files all the seasons of an anime under one library title (`Show/S2/…` is season 2 of `Show`,
never a second title), so the seasons of such a title are *found* by following SEQUEL links from its first
season. Only what can be relied on is followed:

* a link counts only between **TV** entries (or between **ONA** entries). Movies, OVAs, specials, shorts and music
  are different works: they stay in the *Related* shelf and never become a season;
* SIDE_STORY, SPIN_OFF, PARENT, SOURCE, ADAPTATION, ALTERNATIVE, SUMMARY, COMPILATION, CONTAINS and CHARACTER links
  are never followed, and an entry that hangs off a PARENT is not taken for a first season;
* the chain starts at the title's own entry, and only if that entry is a first season (no TV prequel);
* an entry with two TV sequels is a fork: the chain stops there instead of guessing;
* the next entry must name the previous one as its prequel (the link is confirmed from both sides), no entry is
  visited twice, and a chain is never longer than 15 entries;
* a season whose files hold an episode number beyond what the entry has (the entry says 12, the files go to 24) is
  not that entry's season, and is left without one.

What cannot be found automatically can be chosen by hand (see below). The series' totals (seasons, episodes) are
updated from a chain only when the chain is complete, has at least two seasons, and every entry gave its episode count.

## What the details page shows

* Above the episodes there is a row `[Whole series] [Season 1] [Season 2] …`. It is there only for a title with
  more than one season. Each chip says how many of the episodes on your disk are watched (`2/4`; `2/4 +1` when one
  more episode was watched without a file), and its tooltip spells the season's numbers out. The chosen chip is
  filled and carries a mark of its own, so it does not depend on colour alone. The arrow keys, Home and End move
  between the chips.
* The chosen season is kept in the address (`#/media/12?season=2`): reloading shows the same season, and a season
  that does not exist shows the whole series. Choosing a season does not add a step to the browser's history.
* Choosing a season is only a **read of what is stored**: no provider is asked, nothing is sent to the engine, and
  playback is never touched. Pictures and text cross-fade by opacity alone (no blur, no scaling).
* **A season's page is the season and nothing else:** its poster, its description, its information (release date,
  score) and the complete list of its episodes. The card of numbers is **not** there.
* **The Whole Series page has the card**, *About the series*: where the series' details come from (`Details from
  TMDB.`, with no entry numbers), a few facts (how many seasons, the years it aired), then two separate blocks. *Whole
  series* gives the series' own numbers (listed by the provider, on your disk, watched, still to watch). *Season by
  season* is a table of the same four numbers for every season, each row with an *Open* button. A season's numbers
  are never added into the series' block, and the series' are never shown in a season's.
* **Inherited values are said to be inherited.** Where a season has no value of its own, the series' value is shown
  and marked in words: a "Series poster" label on the picture, "About the series · Season 3 has no description of
  its own", a small `series` tag beside a year or score that is the series'. A broken picture is never shown: the
  best artwork the series has stands in. A season's score is never shown beside the series' vote count.
* The play button and the favourite button are the series'; they do not change when a season is chosen. The button
  that marks episodes watched follows the page (see *Marking episodes watched*).
* **The buttons that act on one season are at the very end of that season's page**, under the complete list of
  episodes, in a section called *Manage Season N* (reached by scrolling; they are not in the head of the page and
  not in the card). *Refresh this season* asks the provider about that season alone. For an anime, *Match this
  season…* lets you choose the AniList entry that is the season; *Change this season's match…* and *Use automatic
  matching* replace or undo a choice. The Whole Series page has none of them. A season with nothing to refresh or
  match shows no such section.
* **A development build writes what it knows about the title and the season on screen to the terminal**
  (provider, entry numbers, how the match was made, when it was last checked): see *What a development build logs*.
  A release build shows none of it and does not contain the code that gathers it.

## Choosing a season's entry by hand

For an anime whose provider does not link its seasons, *Match this season…* lists AniList entries and lets you
choose the one that is the season. The choice is stored with `source_type = 'manual'` and:

* nothing automatic ever replaces it (a refresh of the whole title keeps it);
* it survives restarts and works offline (the entry's details are stored);
* only that season changes: not the series, not the other seasons, not the files, not what you have watched;
* *Use automatic matching* removes the choice and looks the season up again by the rules above.

Seasons of a title that is not an anime (a TMDB series) have no such choice: the commands answer `invalid_input`.

## Local files

Season folders such as `Season 2`, `S2` or `Show S02E04.mkv` keep their episodes in the parent title. A season
folder never makes a second library entry. File associations and watch history are never touched by season work:
the same files stay the same episodes, and a new file joins the season its name says it belongs to, with the
season's own details left alone.

## Marking episodes watched

* The button beside *Play* says what it marks, and marks only that. On a season's page it is **Mark whole season 2
  watched** (and **Mark whole season 2 unwatched** once everything it reaches is marked). On the Whole Series page it
  is **Mark all watched** / **Mark all unwatched**, which reaches every season. On a season of specials it is
  **Mark all specials watched**.
* A season's button reaches that season of that title and nothing else. The engine command is
  `media_watched {id, watched, season}`: the rows it reads and writes are those of `episodes` with
  `media_item_id = id` and `season_number = season` (every season of the title when `season` is null), in one
  transaction that also recomputes the title's counters. No other season and no other title is read or written. The
  page sends the season the button was drawn for, taken at the moment it is pressed, so an answer that arrives after
  another season was opened cannot be about that one.
* Taking the mark away touches only episodes that are marked. The place in a half-watched episode and the viewing
  history (`watch_history`) are left as they were.
* **That an episode was watched and that a file for it is on the disk are two separate facts.** Every listed episode
  can be marked watched, with or without a file: its check button is always on, and an episode that is not on the
  disk says *Not on your disk* beside it. The mark belongs to the episode (its row in `episodes`, one per title,
  season and number), not to a file, so it is kept across restarts and metadata refreshes, when a file for the
  episode turns up later, and when its file goes missing or is removed. Nothing in a rescan or a refresh takes a
  mark away.
* One exception, for the **bulk** buttons only: an episode the provider dates in the future and that has no file is
  not marked by them (nobody has seen it, and marking it now would hide it the day it comes out). An episode with no
  date is marked, and any episode can still be marked by hand.
* The counters keep the two facts apart. **Watched** is every episode that was seen, with or without a file (`3`,
  with the note `2 on disk, 1 without a file`). **Still to watch** is what is on your disk and not yet seen. The
  chip says `watched/on disk` and, when some were watched without a file, `+N`. They are recomputed in the same
  transaction as the change, and the page reads them again straight after.

## Episode scores

* A score is shown beside an episode only when TMDB gave **that episode** one: `vote_average` of the episode in the
  season's own answer (`GET /3/tv/{id}/season/{n}`), with its vote count kept beside it. The season's score and the
  series' score are never used for an episode, and an episode without a score gets nothing: no `0`, no `0.0`, no
  `N/A`, no empty star, no space reserved. TMDB's `0.0` means that nobody has voted: it is stored as no score.
* The score is small and quiet, in the row of facts of the episode (`★ 8.7`), with the number of votes in its tooltip.
* Scores are saved with the episode, so they cost no request: moving between seasons or reopening the page asks the
  provider nothing, and the scores show when you are offline. A refresh (of the title or of one season) brings a
  changed score up to date and gives an episode that had none its first one; **a refresh that brings no score never
  erases one that was saved**.
* An anime listed by AniList has no episode scores, because AniList has none. Where you have switched on *Borrow anime
  episode details from TMDB* (Settings → Metadata), an anime gets the scores of its episodes only when that mapping is reliable (one TMDB series
  that is clearly the same show, exactly one season that fits the entry by episode count and year, an episode list
  that agrees with the count); otherwise it gets none. No score is ever made up or copied from a neighbour.

## What a development build logs

The technical details of a title are for whoever develops NOIR, and are **not** in the interface: no entry number,
no way the match was made, no time of the last check. In a development build (what `npm run tauri:dev` runs) the
page tells the engine which title or season is on screen, and the engine writes **one structured event per change
of view** to the terminal (and the log file), as `key=value` fields:

* `series on screen`: `media_id`, `title`, `category`, `scope`, `provider`, `entry` (the provider's number for it),
  `match_state`, `last_refresh`, `seasons`, `listed`, `on_disk`, `watched`, `watched_off_disk`, `unwatched`,
  `episode_fallback`, `folder`;
* `season on screen`: `media_id`, `title`, `season`, `season_title`, `provider`, `entry`, `source` (`provider`,
  `sequel` or `manual`), `last_checked`, `has_poster`, `has_overview` and the same counts.

The same view reported again (every refetch of the page does) writes nothing. In a release build the request is not
sent by the interface (`import.meta.env.DEV` is false) and the engine's side is compiled out: the text of these events
is not in the release executable (checked by searching for it).

## Data

`0002_season_metadata.sql` only **adds columns**: to `seasons` (original title, backdrop, rating, vote count, release
year, what only some providers know, where the data came from, when it was last asked for) and to `episodes` (rating,
vote count). Two `UPDATE`s fill the new columns from what the old rows already say. Nothing is rebuilt or dropped, so a
library from before keeps every title, season, episode, file, favourite, position and watch mark. The details a
provider has for the seasons come with the next refresh of the title (an AniList record cached before this version,
which did not keep the relations, is fetched once more when its seasons are worked out).

Season details are stored in the database and season pictures in the artwork cache, so every season page is read
from disk: it works offline, after a restart, and without a single provider request.

## What has been checked, and what has not

Checked, by tests that were run:

* the season rules (chain resolution, forks, loops, length, formats, local extents, manual choices never replaced,
  chain totals, one-season refresh and match writes only that season, migration without loss) by Rust unit tests in
  `crates/noir-core` (`metadata/seasons.rs`, `metadata/service_tests.rs`, `metadata/apply.rs`, `services/engine_tests.rs`,
  `database/mod.rs`);
* what a bulk "mark watched" reaches (one season, never another; every season for the whole title; with or without
  a file; not an episode dated in the future; a mark taken away leaves positions and history alone), what a season's
  and a title's counters say with episodes watched off the disk, the technical log (written once per view), and which
  episodes of an anime may borrow TMDB's scores, by Rust tests in `services/watch.rs` (13 tests),
  `services/query.rs` (17), `services/diagnostics.rs` (1) and `metadata/fallback.rs` (12);
* what the page shows for a season, for inherited values, for counters, dates, names and capabilities, by
  `tests/unit/seasonModel.test.ts` (38 tests), the episode rows and scores by `tests/unit/episodeModel.test.ts`
  (6), how pictures that were already loaded are remembered by `tests/unit/artworkModel.test.ts` (15), and how
  bursts of engine announcements are gathered by `tests/unit/coalesce.test.ts` (7);
* the whole thing in a **real browser against the real engine**, with fake providers that live on the computer:
  `tests/e2e/seasons.test.mjs` (51 tests: a TMDB series, an anime whose seasons are AniList entries, with an OVA, a
  film and a spin-off among its links, and an anime whose provider knows nothing of its second season) and
  `tests/e2e/episodes.test.mjs` (34 tests: the card on the Whole Series page and on no season; the two season
  buttons below the whole episode list, reached by scrolling, and working there; "Mark whole season 2 watched"
  changing Season 2 alone, also when the person moves on before the answer comes, and leaving positions and history
  alone; "Mark all watched" reaching every season; an episode with no file marked watched, kept when its file goes
  and when it returns, and for an episode only the provider lists; each score beside the right episode and nothing
  beside an episode without one; scores kept through a restart, a refresh and no network; the technical log);
* the **real desktop window** of the **release executable** (built with `--features e2e`, which is inert unless
  `NOIR_E2E_DIR` is set), on an X display of its own, by `scripts/dev/release-walkthrough.mjs`: 52 checks, run, all
  passed: every screen opened in turn with no page error; the card on the Whole Series page and none on Seasons 1
  and 2; both season buttons at the very end of a season's page after scrolling, "Refresh this season" asking the
  provider about that season alone; Season 2 marked watched with Seasons 1 and 3 left exactly as they were, and
  taken back; "Mark all watched" marking 15 of 15 (8 on disk, 7 without a file); an episode with no file marked
  watched, the application closed and opened again, still watched, the file added later, still watched and
  playable; the scores beside the right episodes, none made up, none for an AniList anime; and the same with the
  providers gone (scores from what was saved, a season still marked, and only that season).

The numbered tests of the brief and where they are:

| # | In `tests/e2e/seasons.test.mjs` |
|---|---|
| 1 Open a series | "1. opens the series …" |
| 2 Overall metadata | "2. shows the overall metadata of the series …" |
| 3 Season 1 | "3. selects Season 1 …" |
| 4 Season 2 | "4. selects Season 2 …" |
| 5 Poster changes | "5. the poster changes with the season …" (also compares the pixels, and watches every frame for a flash of the stand-in card) |
| 6 Description changes | "6. the description changes when the season has one of its own …" |
| 7 Date and rating update | "7. the release date and the rating are the season's own …" |
| 8 Correct episodes | "8. lists the episodes of the chosen season, and only those" |
| 9 Switch repeatedly | "9. switching seasons over and over stays right, and asks nobody for anything" (16 switches; no provider request, no engine command) |
| 10 Return to overall | "10. returns to the overall series …" |
| 11 Restart, cached info | "closed and opened again" (every season's details identical; zero provider requests) |
| 12 Offline | "closed and opened again, with no network" |
| 13 Anime, seasons as AniList entries | "13. …" (4 tests) |
| 14 Anime, provider has no season details | "14. …" (4 tests, with the manual choice) |
| 15 Never merge movies or spin-offs | "15. …" (the OVA, the film and the spin-off are never seasons and never added to the totals; the OVA and the spin-off were never even requested; the film is a library title of its own with no seasons) |

Also in that file: playback keeps running (same episode, position moving on, no player command sent) while seasons
are chosen; the play button leads to the same episode from every season; refreshing one season asks for that season
alone and leaves the others byte for byte as they were; a new file joins its season; favourites; layout of the
season pages at three widths (every text inside its box, no sideways scroll).

**Not checked.** The providers in every test are fakes written to follow the shape of the TMDB and AniList
responses NOIR reads; no test asked the real TMDB or AniList for anything (the work was done where neither is
reachable, and with no key). If either service answers differently from the fakes in a way NOIR does not expect,
only a run against the real service would show it. In particular the episode scores come from the `vote_average` of
an episode in the season answer of TMDB's documented API, as the fakes mimic it; no real answer has been read. The
season screens have not been run on a real Windows machine; that build's playback was confirmed by its owner (audio
and video of an episode) and nothing more. The real-window runs were made on a display without a graphics card, so
what they show about repaints does not cover your graphics path (see [FLICKER.md](FLICKER.md)).

## Limits, on purpose

* A movie between two TV seasons is not hopped: if season 2 is reachable only through a film, it is not found
  automatically (choose it by hand).
* TMDB has one season for an anime that numbers its episodes straight on (episode 101, 102 …): NOIR shows what
  TMDB says. AniList entries that are "Part 1" and "Part 2" are two entries and so two seasons, as AniList has them.
* If a saved picture file is gone and cannot be fetched again (offline), the usual typeset stand-in card shows, as
  anywhere in NOIR; it is never a broken image.
* The *Related* shelf lists the relations of the entry the series was matched to (the first season); a film that
  follows season 2 is not on it.
