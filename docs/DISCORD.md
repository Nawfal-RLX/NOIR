# Discord Rich Presence

NOIR can show on your Discord profile that you are using it and, if you allow that too, what you are watching. While an
episode plays, the card is built like this (Discord draws it; NOIR only fills the fields Discord offers):

```text
Watching NOIR                                  ← Discord's own header
Quiet Company                                  ← the series
S1 • E1 · Compass Returns                      ← season, episode and the episode's own name
▓▓▓▓▓▓▓░░░░░░░░░░░░  4:12 / 23:00              ← a time bar, drawn by Discord
[episode picture, NOIR logo in its corner]     ← hovering either one shows a line of text
```

(An illustration: Discord draws the real card, so its spacing, header wording and time bar may differ.)

When nothing is playing, the card is the library card instead:

```text
Playing NOIR
Exploring the NOIR universe
Discovering anime, movies & series
[NOIR logo]  (and a clock that counts how long the library has been open)
```

It is **off until you turn it on** (Settings → Discord), and the first time you turn it on NOIR asks you, in a dialog
that lists what is shared and what is not. This page says exactly what the feature does, what it never does, how it
finds Discord, and what has and has not been tested.

## What you see

| NOIR is… | Header (Discord's) | First line | Second line | Pictures | Time |
|---|---|---|---|---|---|
| open, nothing playing | `Playing NOIR` | `Exploring the NOIR universe` | `Discovering anime, movies & series` | the NOIR logo | a clock: how long the library has been open (it starts again each time you leave a film) |
| playing an episode | `Watching NOIR` | the series | `Season 1 • Episode 1 · Name` (`S1 • E1 · Name` when the long form is more than 34 characters; `Specials • Episode 2` for season 0) | big: the episode's own picture (else the season's poster, the series' poster, a backdrop); small: the NOIR logo | a bar: where you are, and how long it is |
| playing a film | `Watching NOIR` | the title | `Movie · 2019`, `Anime movie · 2016`, or `Movie` when the year is not known | big: the poster (else a backdrop); small: the NOIR logo | a bar |
| paused | `Watching NOIR` | the same | `Paused · S1 • E1` (the name stays if it still fits, `Paused · Movie · 2019` for a film) | the same | none |
| still loading | `Watching NOIR` | the same | the same line as when playing | the same | none until it plays |
| playing, and "Show what I am watching" is **off** | `Watching NOIR` | `A private screening` | `Details kept private` | the NOIR logo, nothing else | none |

Hovering the big picture shows the whole line (`Quiet Company — Season 1 • Episode 1 — Compass Returns`; for a film
`Title (2019)`); hovering the logo, wherever it is, shows `NOIR — Your personal cinematic library`. A card without an
episode picture (none known, or not one that can be shared, see below) has the NOIR logo as its big picture and no
small one. There are no links and no buttons, and "NOIR" is always the application name Discord prints.

The clock follows the film, not the wall: at twice the speed, a film minute is half a minute on the bar, and a seek
moves the bar once. Pausing takes the bar away; playing again puts it back where you are.

## What you control

* **Show NOIR on my Discord profile** is the master switch. Off by default. Turning it on for the first time opens the
  dialog *Show NOIR on your Discord profile?* with two buttons: *Not now* (nothing is connected to, nothing is
  agreed to) and *Allow and turn on*.
* **Show what I am watching** decides whether the title, the episode and its picture are named. Off, the profile says
  only `A private screening` (and the logo).
* **Withdraw my consent** (Settings → Discord → *Your consent*) removes NOIR from your profile, stops looking for
  Discord, and makes NOIR ask again next time.
* *Reset settings* withdraws the consent as well. Closing NOIR clears the line from your profile.
* The settings are stored with the others (`discord.enabled`, `discord.consentGiven`, `discord.showActivity`).
  "Enabled without consent" cannot be stored: whatever wrote the setting, the engine treats it as off until the
  consent is there.

## What is shared, and what never is

Shared whenever it is on: that you are using NOIR (its name and logo), and whether you are exploring your library or
watching something.

Shared only with *Show what I am watching*: the title, season, episode and the episode's name (or a film's title and
year); how far into it you are and how long it is (the bar); and **one picture of it, by its public web address**: the
address TMDB or AniList published for that artwork. NOIR does not upload the picture and does not fetch it for Discord:
it hands Discord the address, and **Discord's servers load the picture from TMDB or AniList themselves**. That is the
one thing the richer card does that the first version of this feature did not: with the switch on, TMDB's or AniList's
address of the picture reaches Discord (it is the same picture anyone sees on TMDB's or AniList's page of that title,
and it says nothing about you or your files), and the provider sees a request for it from Discord, not from you.

**Never** shared, with the switch on or off: file names, folder names or where anything is stored; your library, watch
history or favourites; any picture from your own computer (only the public address of TMDB or AniList artwork can be
named, and none at all while "Show what I am watching" is off, when not even the title is); links or buttons;
anything about your Discord account. NOIR does not sign in to Discord and holds no password, token or secret. The one
thing it learns about you is the user name that Discord greets it with: it is shown in Settings and is kept only in
memory, never saved and never logged.

A picture address is only passed on if it is one that anyone can fetch: `https`, a host name with a dot that is not an IP
address, not `localhost` and not a name that only means something on a network of one's own (`.local`, `.lan`,
`.internal`, `.home`, `.corp` …), the usual port, no user name or password, **no query and no fragment** (that is where
tokens hide), plain ASCII, a path, and at most 256 characters. Anything else is left out and the card falls back to
the logo. (A test-only switch also accepts an address on the same computer, so that the end-to-end tests can serve
the pictures themselves; the application never sets it.)

In the code, what can be shared is whatever the few lines of `crates/noir-core/src/discord/activity.rs` can see: the
title, the season, episode and episode name, the position, the length and speed, the year of a film, and a handful of
picture addresses. A file name or a path is not within reach of that code at all, and a test checks that a file name is
never used even when there is no title.

## How it works

The Discord desktop app listens on a local endpoint called `discord-ipc-0` (`-1` … `-9` if you run several): a Unix
socket on Linux (and other Unix systems), a named pipe (`\\.\pipe\discord-ipc-0`) on Windows. NOIR connects to it, says
which Discord application it is (below) and sends `SET_ACTIVITY` frames: four-byte opcode, four-byte length, JSON,
little endian, as Discord documents. **That is all.** The feature talks only to the Discord app on the same computer.
It opens no connection to any server, so Discord is the only party that ever sees the card, and Discord decides what it
does with it (including loading the picture).

* **Where on Linux:** `$XDG_RUNTIME_DIR`, then the places Flatpak (`app/com.discordapp.Discord/`) and Snap
  (`snap.discord/`) put it, then `$TMPDIR`, `$TMP`, `$TEMP` and `/tmp`.
* **Not running:** NOIR waits and looks again after 5 seconds, then 10, then every 15. Starting Discord later is
  enough; Settings says "Waiting for Discord" meanwhile.
* **Gentle:** the profile changes at most once every 4 seconds, and an unchanged card is not sent again. Seeking moves
  the bar; normal playback does not count as a change (times may drift by 3 seconds before NOIR sends anything). The
  next episode of a series changes the card once. Nothing new is looked up while a film plays: the season, the year and
  the picture addresses are read once, when the episode opens, and travel with the player's own state.
* **Closing:** when you switch it off, withdraw your consent or close NOIR, the line is cleared first (a grace of
  three quarters of a second is allowed for that).
* **Failure is quiet:** a Discord that refuses, or something that is not Discord on that socket, shows up as a sentence
  in Settings ("Not working…", never raw protocol text) and is retried slowly. Playing a film never waits for Discord.
* **A safety net for the richer card.** The card uses two fields that older Discord apps and some clones may not know
  (the activity `type`, and a picture given as an address). If Discord answers an update of the richer card with an
  error, NOIR sends the plain card that earlier versions of NOIR used (`Browsing the library`, `Watching in NOIR`, or
  the title and `S01E01 · Name`, the logo and a clock; no type, no pictures but the logo) and goes on with that for the
  rest of the connection. A new connection tries the richer card again. This reacts only to an error that carries the
  identifier of NOIR's own richer update; a Discord that simply ignores a field shows what it shows.

The application NOIR registers as is public information, like the one every program with Rich Presence ships:

| | |
|---|---|
| Application ID | `1574315785575202906` |
| Picture | the asset key `noir_logo` (the logo uploaded to that application) |

## If nothing shows up on your profile

1. Discord must be running on the same computer, as the same user. NOIR cannot see a Discord on another computer.
2. In Discord: *User Settings → Activity Settings (Activity Privacy)* must allow sharing your current activity.
3. Discord's *Streamer mode* and a status of *Invisible* hide activity.
4. On Linux, a Discord inside a sandbox other than Flatpak and Snap, or a different client (Vesktop, ArmCord and the
   like), may not create `discord-ipc-0` where NOIR looks. Those clients were not tried.
5. The Settings screen says what NOIR sees: *Connected* (and as whom), *Waiting for Discord*, or *Not working*.
6. If the episode's picture does not show but the logo does: the picture is loaded by Discord from TMDB's or AniList's
   address. A title whose artwork NOIR has not fetched yet (or could not) has only the logo.

## What has been checked, and what has not

Every test below talks to a Discord of its own (a small program that listens where Discord listens, answers the way
Discord's documented local protocol says and writes down every byte it is given), and serves the pictures from a server
of its own. That shows what NOIR sends and when. It does not show what the real Discord app does with it.

**Checked**

* **67 unit tests on Linux** (`cargo test -p noir-core --lib -- discord::`): the frame format, where NOIR looks
  and in what order, every card (library, episode, film, paused, loading, private) with long and short forms of the
  line, Specials and unnamed episodes, the rule for which picture addresses may be named (public `https` only; no IP
  addresses, ports, user names, queries or fragments), the logo as the fallback, the clock at other playback speeds,
  the rule that nothing starts before you agree, the retry timings, the quiet failures (a Discord that refuses,
  something that is not Discord on the socket, a connection that drops mid-sentence), the plain card after an error
  that echoes NOIR's own update (once, and the richer card again after a reconnect), and the whole service against a
  stand-in Discord on a real Unix socket. One more test in the player's own tests checks that the snapshot knows the
  season, year and which pictures may stand for the episode, and that none of it is sent to the page.
* **62 of those on the Windows build, run under Wine** (`scripts/windows/wine-test.sh -p noir-core --lib -- discord::`),
  with the stand-in Discord on a named pipe, which is what Discord uses on Windows. The other 5 tests are
  about Unix sockets and do not apply there. Wine is not Windows: this shows that the Windows build of the code runs and
  speaks the protocol over a named pipe, not that it works on a Windows machine with Discord installed.
* **9 end-to-end tests** (`tests/e2e/discord.test.mjs`): the real engine and real libmpv, a real browser, the real
  Settings screen, the stand-in Discord, and a stand-in for the picture server. Off and silent until you turn it on;
  asking first, with "Not now" connecting and agreeing to nothing; allowing; the library card with a clock that starts
  again when a film is left; the episode card (type, lines, the episode's own picture, the logo and the tooltips, the
  time bar), paused and stopped; the title kept private (not one byte afterwards names it); switching off, and
  withdrawing the consent so that it asks again; finding a Discord that starts later and again after it quits;
  "Reset settings" withdrawing the consent; closing NOIR clearing the profile, and your choices still being there when
  it opens again.
* **32 checks in the real desktop window** (`node scripts/dev/discord-window.mjs --bin <noir built with --features e2e>`):
  a release build of the program on a virtual screen with i3, a film really playing, and the stand-in Discord. A fresh
  NOIR has not so much as knocked on Discord; the question box says what is shared and what never is (including the
  picture address), and the safe button has the focus; "Not now" changes nothing; allowing connects, greets as the NOIR
  application and puts up the library card; the Settings page sketches the two cards; an episode puts up `Watching`, the
  series, `S1 • E1 · Name`, its own picture (served by the stand-in image server) with the logo in the corner, the
  tooltips and a time bar; pause says `Paused` and takes the bar away; resume brings it back; with the title kept
  private not one byte afterwards names the title, the episode, the file or a picture; stopping the film goes back to the
  library card; switching off clears the profile and lets go of Discord; switching on again asks nothing a second time;
  closing the window the way i3's `kill` does clears the profile and ends the program. Only a build made with
  `--features e2e` can be pointed at the stand-in; the script refuses any other build, because a plain build would look
  where a real Discord lives.
* **The screens** (Settings → Discord, the question box, the sketch cards, "Waiting for Discord") were looked at as
  pictures in the real window at 1440×900.

**Not checked**

* **Never against the real Discord app**, on any system. How Discord lays the card out, what it prints in the header
  (`Watching NOIR`, or `Playing NOIR` if an app or client ignores the activity type), whether it draws the time bar for
  an activity of this kind, where it puts the tooltips, and whether it shows the card to friends at all are Discord's
  decisions and were not seen. Discord may also show an elapsed counter of its own on a card that has no time of its
  own (paused, loading, private); the documents say it might, and it was not seen.
* **The pictures.** That Discord's servers can load the artwork from TMDB's and AniList's addresses and show it, and
  what Discord shows if it cannot, was not checked. The logo is the asset key `noir_logo` of application
  `1574315785575202906`; that the image is uploaded under that key in the application's settings was seen only in
  screenshots of an earlier version, not checked again.
* **Other Discord clients and packages on Linux** (Vesktop, ArmCord, a Discord in a sandbox other than Flatpak and
  Snap). The list of places is tested; a Flatpak or Snap Discord putting its socket there was not.
* **A real Windows machine and macOS.** Windows was run under Wine only. macOS was not run at all.
* **Days of use.** Discord being closed and reopened many times is covered by the retry tests with shortened times, not
  by watching a real Discord come and go.
