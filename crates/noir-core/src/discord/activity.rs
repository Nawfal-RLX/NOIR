//! What goes on the profile, and what never does.
//!
//! The whole of it is [`presence_of`]: the player's state in, one of three things out. Nothing else of the
//! application reaches [`activity_json`], so what can be shared is what these few lines can see: the title,
//! the season and episode, the episode's name, where in it the person is and how long it is, the year of a
//! film, and the public address of one picture of it. A file name, a folder, a path and the library are not
//! in a [`PlayerSnapshot`]'s reach of this code at all.
//!
//! # The card
//!
//! Discord draws the card; NOIR only fills the fields it offers, and keeps each line short (the small card
//! fits about 34 characters before it shortens a line).
//!
//! | | watching an episode | browsing |
//! |---|---|---|
//! | header | `Watching NOIR` (activity type 3) | `Playing NOIR` |
//! | line 1 | the series | `Exploring the NOIR universe` |
//! | line 2 | `S1 • E1 · Welcome to the Playground` | `Discovering anime, movies & series` |
//! | time | a bar: where the person is, and the length | how long the library has been open |
//! | large picture | the episode's own still (else the season's or the series' poster) | the NOIR logo |
//! | small picture | the NOIR logo | none |
//! | tooltips | the full line, and "NOIR — Your personal cinematic library" | the same tagline |
//!
//! Paused shows `Paused · S1 • E1` and no bar. Keeping the title to oneself shows `A private screening`, the
//! logo and nothing else, not even a picture of what is on.
//!
//! The older, plainer card ([`Look::Plain`]) is kept as a fallback: it is what the connection sends if
//! Discord ever refuses the richer one, and it uses only what Discord has always taken.

use reqwest::Url;
use serde_json::{json, Map, Value};

use super::{Shown, LOGO_KEY};
use crate::models::{PlaybackState, PlayerSnapshot};

/// Discord takes 2 to 128 characters for each line of text.
const MAX_CHARS: usize = 128;
/// How far apart two start times (or end times) may be for the profile to count as unchanged: playback
/// moves the time on by itself, and seeking is what changes it.
const SKEW_SECS: i64 = 3;
/// About how many characters fit on a line of the small profile card before Discord shortens it.
const LINE: usize = 34;
/// Discord takes the address of a picture up to 256 characters long.
const MAX_PICTURE_CHARS: usize = 256;
/// Activity type "Watching": the card's header says "Watching NOIR" and a time bar is drawn.
const WATCHING: u8 = 3;
/// What the tooltip of the logo says, wherever the logo is.
const TAGLINE: &str = "NOIR — Your personal cinematic library";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Playing,
    Paused,
}

/// What is being watched, as far as the profile says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// An episode: its season and number when they are known, the label the application gives it
    /// ("S02E03") for when they are not, and its own name.
    Episode {
        numbers: Option<(i32, i32)>,
        label: Option<String>,
        name: Option<String>,
    },
    /// A film (or anything that is not an episode).
    Film { year: Option<i32>, anime: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    /// Nothing is playing. `since` is the Unix second the library was left to itself (or opened).
    Browsing { since: i64 },
    /// Something is playing, and the person keeps its name to themselves.
    Generic,
    /// Something is playing, and the person lets it be named.
    Watching {
        title: String,
        kind: Kind,
        /// A picture Discord may be told of (see [`Pictures`]), if there is one.
        picture: Option<String>,
        phase: Phase,
        /// Unix seconds at which the position would have been zero (Discord counts up from it) ...
        started: Option<i64>,
        /// ... and at which the file ends (Discord counts down to it).
        ends: Option<i64>,
    },
}

impl Presence {
    pub fn shown(&self) -> Shown {
        match self {
            Presence::Browsing { .. } => Shown::Browsing,
            Presence::Generic => Shown::Generic,
            Presence::Watching { .. } => Shown::Watching,
        }
    }

    /// Whether the profile already says this (so that nothing needs sending): the same words, the same
    /// picture, the same phase, and times that differ by no more than playback itself moves them. How long
    /// the library has been open is not a change: Discord counts that by itself.
    pub fn same_as(&self, other: &Presence) -> bool {
        fn near(a: Option<i64>, b: Option<i64>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => (a - b).abs() <= SKEW_SECS,
                (None, None) => true,
                _ => false,
            }
        }
        match (self, other) {
            (Presence::Browsing { .. }, Presence::Browsing { .. })
            | (Presence::Generic, Presence::Generic) => true,
            (
                Presence::Watching {
                    title: t1,
                    kind: k1,
                    picture: a1,
                    phase: p1,
                    started: s1,
                    ends: e1,
                },
                Presence::Watching {
                    title: t2,
                    kind: k2,
                    picture: a2,
                    phase: p2,
                    started: s2,
                    ends: e2,
                },
            ) => t1 == t2 && k1 == k2 && a1 == a2 && p1 == p2 && near(*s1, *s2) && near(*e1, *e2),
            _ => false,
        }
    }
}

/// Which pictures may be named to Discord. Discord loads the picture itself, from the address it is given,
/// so the address has to be one that anyone can reach: the artwork addresses the metadata providers gave.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pictures {
    /// Also take `http` and an address on this computer. Only for the tests' own image server: the
    /// application never sets it.
    pub loopback: bool,
}

impl Pictures {
    /// The rule of the application.
    pub fn public_only() -> Self {
        Self::default()
    }

    /// The rule of the test builds, whose pictures come from a server on this computer.
    pub fn with_loopback() -> Self {
        Self { loopback: true }
    }

    /// The address as it may be sent, or `None`: a picture that is not one anyone can fetch is not named.
    ///
    /// Accepted: `https`, a host name with a dot (not an IP address, not `localhost`, not a name that only
    /// means something on a network of one's own), the usual port, no user name or password, no query and no
    /// fragment (those are where tokens hide), plain ASCII, and at most 256 characters.
    pub fn allow(&self, raw: &str) -> Option<String> {
        let raw = raw.trim();
        if raw.is_empty() || raw.len() > 4 * MAX_PICTURE_CHARS {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let host = url.host_str()?.to_ascii_lowercase();
        let near = host == "127.0.0.1" || host == "localhost";
        let ok = if self.loopback && near {
            matches!(url.scheme(), "http" | "https")
        } else {
            url.scheme() == "https" && url.port().is_none() && is_public_host(&host)
        };
        let text = url.as_str();
        // the whole address must be an address of something: a path, not just a host
        let has_path = url.path().len() > 1;
        (ok && has_path && text.is_ascii() && text.len() <= MAX_PICTURE_CHARS)
            .then(|| text.to_string())
    }
}

/// A name the whole internet knows: letters and digits in dot-separated labels, ending in a top-level
/// domain of letters, and not one of the endings that mean "on a network of one's own".
fn is_public_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let Some(tld) = labels.last() else {
        return false;
    };
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && !matches!(
            *tld,
            "local" | "localhost" | "internal" | "lan" | "home" | "corp" | "intranet" | "invalid"
        )
}

/// What the profile should say for this state of the player, by the rules of the application. `now` is in
/// Unix seconds.
pub fn presence_of(snapshot: &PlayerSnapshot, show_activity: bool, now: i64) -> Presence {
    presence_with(snapshot, show_activity, now, Pictures::public_only())
}

/// [`presence_of`] with a say in which pictures are named.
pub fn presence_with(
    snapshot: &PlayerSnapshot,
    show_activity: bool,
    now: i64,
    pictures: Pictures,
) -> Presence {
    let phase = match snapshot.state {
        PlaybackState::Idle | PlaybackState::Ended | PlaybackState::Error => {
            return Presence::Browsing { since: now }
        }
        PlaybackState::Loading => Phase::Loading,
        PlaybackState::Playing => Phase::Playing,
        PlaybackState::Paused => Phase::Paused,
    };
    // keeping the title to oneself keeps everything else to oneself as well: no picture, no numbers, no times
    if !show_activity {
        return Presence::Generic;
    }
    // without a title there is nothing to name, and a file name is not a title: it says nothing
    let title = match snapshot.media_title.as_deref().map(clean) {
        Some(t) if !t.is_empty() => t,
        _ => return Presence::Generic,
    };

    let facts = snapshot.presence.as_ref();
    let numbers = facts
        .and_then(|f| f.season.zip(f.episode))
        .filter(|(season, number)| *season >= 0 && *number >= 0);
    let label = snapshot
        .episode_label
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty());
    let kind = if numbers.is_some() || label.is_some() {
        Kind::Episode {
            numbers,
            label,
            name: snapshot
                .episode_title
                .as_deref()
                .map(clean)
                // an episode that is only called by the series' own name has no name of its own to give
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&title)),
        }
    } else {
        Kind::Film {
            year: facts.and_then(|f| f.year),
            anime: facts.is_some_and(|f| f.anime),
        }
    };
    let picture = facts.and_then(|f| f.pictures.iter().find_map(|url| pictures.allow(url)));

    let (started, ends) = if phase == Phase::Playing {
        let position = if snapshot.position.is_finite() {
            snapshot.position.clamp(0.0, 1.0e7)
        } else {
            0.0
        };
        // Discord's clock runs in real seconds, the film in its own: at twice the speed the film's minute
        // is half a minute on the clock. A speed that makes no sense counts as normal speed.
        let speed = if snapshot.speed.is_finite() && snapshot.speed > 0.0 {
            snapshot.speed.clamp(0.25, 4.0)
        } else {
            1.0
        };
        let real = |film_seconds: f64| (film_seconds / speed).round() as i64;
        let started = now - real(position);
        let ends = snapshot
            .duration
            .filter(|d| d.is_finite() && *d > 0.0 && *d < 1.0e7 && *d >= position)
            .map(|d| started + real(d));
        (Some(started), ends)
    } else {
        (None, None)
    };
    Presence::Watching {
        title,
        kind,
        picture,
        phase,
        started,
        ends,
    }
}

/// How the card is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Look {
    /// The card described in the module's documentation.
    #[default]
    Rich,
    /// The plain card: the logo, two short lines, a clock. What Discord has always taken.
    Plain,
}

/// The `activity` object of a `SET_ACTIVITY` command. There are no links and no buttons, and never a
/// picture that is not the logo or an address [`Pictures::allow`] let through.
pub fn activity_json(presence: &Presence, look: Look) -> Value {
    match look {
        Look::Rich => rich(presence),
        Look::Plain => plain(presence),
    }
}

fn rich(presence: &Presence) -> Value {
    match presence {
        Presence::Browsing { since } => json!({
            "details": "Exploring the NOIR universe",
            "state": "Discovering anime, movies & series",
            "timestamps": { "start": since },
            "assets": { "large_image": LOGO_KEY, "large_text": TAGLINE },
        }),
        Presence::Generic => json!({
            "type": WATCHING,
            "details": "A private screening",
            "state": "Details kept private",
            "assets": { "large_image": LOGO_KEY, "large_text": TAGLINE },
        }),
        Presence::Watching {
            title,
            kind,
            picture,
            phase,
            started,
            ends,
        } => {
            let (state, tooltip) = lines(title, kind, *phase);
            let mut assets = Map::new();
            match picture {
                // the picture of what is on is the big one, and NOIR's logo sits in its corner
                Some(url) => {
                    assets.insert("large_image".into(), json!(url));
                    assets.insert("large_text".into(), json!(truncate(tooltip)));
                    assets.insert("small_image".into(), json!(LOGO_KEY));
                    assets.insert("small_text".into(), json!(TAGLINE));
                }
                None => {
                    assets.insert("large_image".into(), json!(LOGO_KEY));
                    assets.insert("large_text".into(), json!(TAGLINE));
                }
            }
            let mut activity = json!({
                "type": WATCHING,
                "details": truncate(title_line(title)),
                "state": truncate(state),
                "assets": assets,
            });
            if let (Phase::Playing, Some(start)) = (phase, started) {
                let mut times = json!({ "start": start });
                if let Some(end) = ends {
                    times["end"] = json!(end);
                }
                activity["timestamps"] = times;
            }
            activity
        }
    }
}

/// The first line: the title, which Discord wants at least two characters long.
fn title_line(title: &str) -> String {
    if title.chars().count() >= 2 {
        title.to_string()
    } else {
        format!("Watching {title}")
    }
}

/// The second line of the card and the tooltip of the big picture.
fn lines(title: &str, kind: &Kind, phase: Phase) -> (String, String) {
    let paused = phase == Phase::Paused;
    let prefix = if paused { "Paused · " } else { "" };
    match kind {
        Kind::Film { year, anime } => {
            let what = if *anime { "Anime movie" } else { "Movie" };
            let line = match year {
                Some(year) => format!("{what} · {year}"),
                None => what.to_string(),
            };
            let tooltip = match year {
                Some(year) => format!("{title} ({year})"),
                None => title.to_string(),
            };
            (format!("{prefix}{line}"), tooltip)
        }
        Kind::Episode {
            numbers,
            label,
            name,
        } => {
            // where it sits, in full and in short
            let (long, short) = match (numbers, label) {
                (Some((0, number)), _) => (
                    format!("Specials • Episode {number}"),
                    format!("Specials • E{number}"),
                ),
                (Some((season, number)), _) => (
                    format!("Season {season} • Episode {number}"),
                    format!("S{season} • E{number}"),
                ),
                (None, Some(label)) => (label.clone(), label.clone()),
                (None, None) => (String::from("Episode"), String::from("Episode")),
            };
            let state = match name {
                Some(name) => {
                    let full = format!("{prefix}{long} · {name}");
                    let compact = format!("{prefix}{short} · {name}");
                    if fits(&full) {
                        full
                    } else if !paused || fits(&compact) {
                        // a name that is too long for the line is shortened by Discord, which knows how
                        // wide the line really is
                        compact
                    } else {
                        // "Paused" matters more than the name, and the tooltip has the name
                        format!("{prefix}{short}")
                    }
                }
                None => format!("{prefix}{long}"),
            };
            let tooltip = match name {
                Some(name) => format!("{title} — {long} — {name}"),
                None => format!("{title} — {long}"),
            };
            (state, tooltip)
        }
    }
}

fn fits(line: &str) -> bool {
    line.chars().count() <= LINE
}

/// The plain card, as NOIR wrote it before the richer one: what a Discord that does not take the richer
/// one still takes.
fn plain(presence: &Presence) -> Value {
    let assets = json!({ "large_image": LOGO_KEY, "large_text": "NOIR" });
    match presence {
        Presence::Browsing { .. } => json!({ "details": "Browsing the library", "assets": assets }),
        Presence::Generic => json!({ "details": "Watching in NOIR", "assets": assets }),
        Presence::Watching {
            title,
            kind,
            phase,
            started,
            ends,
            ..
        } => {
            let detail = match kind {
                Kind::Episode {
                    numbers,
                    label,
                    name,
                } => {
                    let label = label.clone().or_else(|| {
                        numbers.map(|(season, number)| {
                            crate::playback::service::episode_label(season, number)
                        })
                    });
                    match (label, name) {
                        (Some(l), Some(n)) => Some(format!("{l} · {n}")),
                        (Some(l), None) => Some(l),
                        (None, Some(n)) => Some(n.clone()),
                        (None, None) => None,
                    }
                }
                Kind::Film { .. } => None,
            };
            let state = match (phase, detail) {
                (Phase::Paused, Some(d)) => Some(format!("Paused · {d}")),
                (Phase::Paused, None) => Some("Paused".to_string()),
                (_, Some(d)) if d.chars().count() >= 2 => Some(d),
                _ => None,
            };
            let mut activity = json!({ "details": truncate(title_line(title)), "assets": assets });
            if let Some(state) = state {
                activity["state"] = json!(truncate(state));
            }
            if let (Phase::Playing, Some(start)) = (phase, started) {
                let mut times = json!({ "start": start });
                if let Some(end) = ends {
                    times["end"] = json!(end);
                }
                activity["timestamps"] = times;
            }
            activity
        }
    }
}

/// One line of plain text: no control characters, runs of white space made one space, at most 128
/// characters.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    for c in text.chars() {
        if c.is_control() || c.is_whitespace() {
            gap = !out.is_empty();
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        out.push(c);
    }
    truncate(out)
}

fn truncate(text: String) -> String {
    if text.chars().count() <= MAX_CHARS {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_CHARS - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PresenceFacts;

    const NOW: i64 = 1_800_000_000;
    const STILL: &str = "https://image.tmdb.org/t/p/w300/still-1.jpg";
    const POSTER: &str = "https://image.tmdb.org/t/p/w500/poster.jpg";

    fn rich_of(s: &PlayerSnapshot) -> Value {
        activity_json(&presence_of(s, true, NOW), Look::Rich)
    }

    /// The episode of the person's own example: Arcane, season 1, episode 1.
    fn arcane() -> PlayerSnapshot {
        PlayerSnapshot {
            state: PlaybackState::Playing,
            episode_id: Some(7),
            media_id: Some(3),
            media_title: Some("Arcane".into()),
            episode_label: Some("S01E01".into()),
            episode_title: Some("Welcome to the Playground".into()),
            file_name: Some("Arcane S01E01 [1080p] SECRET-GROUP.mkv".into()),
            position: 125.4,
            duration: Some(2610.0),
            speed: 1.0,
            presence: Some(PresenceFacts {
                season: Some(1),
                episode: Some(1),
                year: Some(2021),
                anime: false,
                pictures: vec![STILL.into(), POSTER.into()],
            }),
            ..Default::default()
        }
    }

    /// An episode the way a snapshot looked before the numbers and pictures were recorded.
    fn bare() -> PlayerSnapshot {
        PlayerSnapshot {
            media_title: Some("Tidewater Signals".into()),
            episode_label: Some("S02E03".into()),
            episode_title: Some("Ice Watch 3".into()),
            presence: None,
            ..arcane()
        }
    }

    fn film() -> PlayerSnapshot {
        PlayerSnapshot {
            media_title: Some("A Quiet Film".into()),
            episode_label: None,
            episode_title: Some("a quiet film".into()),
            presence: Some(PresenceFacts {
                year: Some(2019),
                pictures: vec![POSTER.into()],
                ..Default::default()
            }),
            ..arcane()
        }
    }

    fn state_of(s: &PlayerSnapshot) -> String {
        rich_of(s)["state"].as_str().unwrap().to_string()
    }

    #[test]
    fn nothing_playing_is_browsing_whatever_the_person_allows() {
        for state in [
            PlaybackState::Idle,
            PlaybackState::Ended,
            PlaybackState::Error,
        ] {
            for show in [true, false] {
                let s = PlayerSnapshot { state, ..arcane() };
                assert_eq!(
                    presence_of(&s, show, NOW),
                    Presence::Browsing { since: NOW }
                );
            }
        }
    }

    #[test]
    fn browsing_is_the_universe_the_tagline_and_the_logo() {
        assert_eq!(
            activity_json(&Presence::Browsing { since: NOW }, Look::Rich),
            json!({
                "details": "Exploring the NOIR universe",
                "state": "Discovering anime, movies & series",
                "timestamps": { "start": NOW },
                "assets": { "large_image": "noir_logo", "large_text": "NOIR — Your personal cinematic library" },
            })
        );
    }

    #[test]
    fn the_example_episode_is_the_card_that_was_asked_for() {
        // series on its own line; season, episode and the episode's name on the next; the episode's own
        // picture, big, with the logo small; a time bar: where the person is, and the length
        assert_eq!(
            rich_of(&arcane()),
            json!({
                "type": 3,
                "details": "Arcane",
                "state": "S1 • E1 · Welcome to the Playground",
                "timestamps": { "start": NOW - 125, "end": NOW - 125 + 2610 },
                "assets": {
                    "large_image": STILL,
                    "large_text": "Arcane — Season 1 • Episode 1 — Welcome to the Playground",
                    "small_image": "noir_logo",
                    "small_text": "NOIR — Your personal cinematic library",
                },
            })
        );
    }

    #[test]
    fn the_long_form_is_used_where_it_fits_a_line_and_the_short_one_where_it_does_not() {
        let named = |name: &str| PlayerSnapshot {
            episode_title: Some(name.into()),
            ..arcane()
        };
        assert_eq!(state_of(&named("Pilot")), "Season 1 • Episode 1 · Pilot");
        // 34 characters is what the line holds: this one is exactly that, and this one is a character over
        assert_eq!(
            state_of(&named("Eleven Char")),
            "Season 1 • Episode 1 · Eleven Char"
        );
        assert_eq!(state_of(&named("Twelve Chars")), "S1 • E1 · Twelve Chars");
        assert_eq!(
            state_of(&named("The Monster You Created")),
            "S1 • E1 · The Monster You Created"
        );
        // no name: the long form, whatever the length
        let unnamed = PlayerSnapshot {
            episode_title: None,
            ..arcane()
        };
        assert_eq!(state_of(&unnamed), "Season 1 • Episode 1");
        // a long run of numbers
        let long_run = PlayerSnapshot {
            episode_title: None,
            presence: Some(PresenceFacts {
                season: Some(12),
                episode: Some(104),
                ..Default::default()
            }),
            ..arcane()
        };
        assert_eq!(state_of(&long_run), "Season 12 • Episode 104");
    }

    #[test]
    fn specials_are_called_specials() {
        let special = |name: Option<&str>| PlayerSnapshot {
            episode_title: name.map(str::to_string),
            presence: Some(PresenceFacts {
                season: Some(0),
                episode: Some(2),
                ..Default::default()
            }),
            ..arcane()
        };
        assert_eq!(state_of(&special(None)), "Specials • Episode 2");
        assert_eq!(
            state_of(&special(Some("Behind the Scenes"))),
            "Specials • E2 · Behind the Scenes"
        );
    }

    #[test]
    fn a_snapshot_without_numbers_still_names_the_episode_by_its_label() {
        let a = rich_of(&bare());
        assert_eq!(a["details"], "Tidewater Signals");
        assert_eq!(a["state"], "S02E03 · Ice Watch 3");
        assert_eq!(
            a["assets"],
            json!({
                "large_image": "noir_logo",
                "large_text": "NOIR — Your personal cinematic library",
            }),
            "no picture is known: the logo is the picture, and there is no second logo beside it"
        );
    }

    #[test]
    fn the_first_picture_that_may_be_named_is_the_one_used() {
        let mut s = arcane();
        // the episode's own still is not an address that may be named; the poster is
        s.presence.as_mut().unwrap().pictures =
            vec!["http://image.tmdb.org/t/p/w300/a.jpg".into(), POSTER.into()];
        assert_eq!(rich_of(&s)["assets"]["large_image"], POSTER);
        // none that may be named: the logo
        s.presence.as_mut().unwrap().pictures = vec!["file:///home/kai/poster.jpg".into()];
        assert_eq!(rich_of(&s)["assets"]["large_image"], "noir_logo");
        assert!(rich_of(&s)["assets"].get("small_image").is_none());
        // none at all
        s.presence = None;
        assert_eq!(rich_of(&s)["assets"]["large_image"], "noir_logo");
    }

    #[test]
    fn only_a_public_https_picture_is_ever_named() {
        let rules = Pictures::public_only();
        for good in [
            "https://image.tmdb.org/t/p/w500/q0Sm.jpg",
            "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx1-a.jpg",
            "https://IMG1.AK.Crunchyroll.com/i/spire1-tmb/abc_full.jpg",
            "  https://image.tmdb.org/t/p/w500/q0Sm.jpg  ",
            "https://image.tmdb.org:443/t/p/w500/q0Sm.jpg",
        ] {
            assert!(rules.allow(good).is_some(), "{good}");
        }
        for bad in [
            "",
            "   ",
            "image.tmdb.org/t/p/w500/q0Sm.jpg",
            "http://image.tmdb.org/t/p/w500/q0Sm.jpg",
            "file:///home/kai/Pictures/poster.jpg",
            "data:image/png;base64,AAAA",
            "ftp://image.tmdb.org/a.jpg",
            "https://kai:secret@image.tmdb.org/a.jpg",
            "https://image.tmdb.org:8443/a.jpg",
            "https://image.tmdb.org/a.jpg?token=abc",
            "https://image.tmdb.org/a.jpg#top",
            "https://image.tmdb.org",
            "https://image.tmdb.org/",
            "https://127.0.0.1/a.jpg",
            "https://192.168.1.20/a.jpg",
            "https://[::1]/a.jpg",
            "https://localhost/a.jpg",
            "https://nas/a.jpg",
            "https://nas.local/a.jpg",
            "https://films.lan/a.jpg",
            "https://exa mple.com/a.jpg",
        ] {
            assert_eq!(rules.allow(bad), None, "{bad:?}");
        }
        // and not an address that is too long for Discord
        let long = format!("https://image.tmdb.org/t/p/w500/{}.jpg", "a".repeat(260));
        assert_eq!(rules.allow(&long), None);
        let just = format!("https://image.tmdb.org/t/p/w500/{}.jpg", "a".repeat(200));
        assert!(rules.allow(&just).is_some());
    }

    #[test]
    fn the_tests_own_image_server_is_named_only_when_the_test_build_says_so() {
        let local = "http://127.0.0.1:4190/t/p/w300/still.jpg";
        assert_eq!(Pictures::public_only().allow(local), None);
        assert_eq!(
            Pictures::with_loopback().allow(local).as_deref(),
            Some(local)
        );
        // and even then only this computer, and still no credentials
        assert_eq!(
            Pictures::with_loopback().allow("http://192.168.1.5/a.jpg"),
            None
        );
        assert_eq!(
            Pictures::with_loopback().allow("http://kai@127.0.0.1/a.jpg"),
            None
        );
        let s = PlayerSnapshot {
            presence: Some(PresenceFacts {
                season: Some(1),
                episode: Some(1),
                pictures: vec![local.into()],
                ..Default::default()
            }),
            ..arcane()
        };
        let named = activity_json(
            &presence_with(&s, true, NOW, Pictures::with_loopback()),
            Look::Rich,
        );
        assert_eq!(named["assets"]["large_image"], local);
        assert_eq!(rich_of(&s)["assets"]["large_image"], "noir_logo");
    }

    #[test]
    fn keeping_the_title_to_oneself_names_nothing_at_all() {
        let p = presence_of(&arcane(), false, NOW);
        assert_eq!(p, Presence::Generic);
        for look in [Look::Rich, Look::Plain] {
            let json = activity_json(&p, look).to_string();
            for secret in [
                "Arcane",
                "S01E01",
                "S1",
                "Season",
                "Playground",
                "SECRET-GROUP",
                ".mkv",
                "1080p",
                "tmdb",
                "http",
                "2021",
                "timestamps",
                "Paused",
            ] {
                assert!(!json.contains(secret), "{secret} must not be there: {json}");
            }
        }
        assert_eq!(
            activity_json(&p, Look::Rich),
            json!({
                "type": 3,
                "details": "A private screening",
                "state": "Details kept private",
                "assets": { "large_image": "noir_logo", "large_text": "NOIR — Your personal cinematic library" },
            })
        );
        assert_eq!(
            activity_json(&p, Look::Plain),
            json!({ "details": "Watching in NOIR", "assets": { "large_image": "noir_logo", "large_text": "NOIR" } })
        );
    }

    #[test]
    fn the_file_name_is_never_used_not_even_in_place_of_a_title() {
        let s = PlayerSnapshot {
            media_title: None,
            ..arcane()
        };
        let p = presence_of(&s, true, NOW);
        assert_eq!(p, Presence::Generic);
        for look in [Look::Rich, Look::Plain] {
            assert!(!activity_json(&p, look).to_string().contains("SECRET-GROUP"));
            // and where there is a title, the file name is not in what is sent either
            assert!(!activity_json(&presence_of(&arcane(), true, NOW), look)
                .to_string()
                .contains("SECRET-GROUP"));
        }
    }

    #[test]
    fn nothing_but_the_fields_discord_offers_and_no_links_or_buttons() {
        let paused = PlayerSnapshot {
            state: PlaybackState::Paused,
            ..arcane()
        };
        for look in [Look::Rich, Look::Plain] {
            for p in [
                Presence::Browsing { since: NOW },
                Presence::Generic,
                presence_of(&arcane(), true, NOW),
                presence_of(&paused, true, NOW),
                presence_of(&film(), true, NOW),
                presence_of(&bare(), true, NOW),
            ] {
                let a = activity_json(&p, look);
                for key in a.as_object().unwrap().keys() {
                    assert!(
                        ["type", "details", "state", "timestamps", "assets"]
                            .contains(&key.as_str()),
                        "{key}: {a}"
                    );
                }
                for key in a["assets"].as_object().unwrap().keys() {
                    assert!(
                        ["large_image", "large_text", "small_image", "small_text"]
                            .contains(&key.as_str()),
                        "{key}: {a}"
                    );
                }
                // the logo is the only picture that is a key; anything else is an address from the rules
                for key in ["large_image", "small_image"] {
                    if let Some(v) = a["assets"].get(key).and_then(Value::as_str) {
                        assert!(
                            v == "noir_logo" || (look == Look::Rich && v.starts_with("https://")),
                            "{key}: {v}"
                        );
                    }
                }
                // every line Discord shows is 2 to 128 characters
                for line in [
                    a.get("details"),
                    a.get("state"),
                    a["assets"].get("large_text"),
                    a["assets"].get("small_text"),
                ]
                .into_iter()
                .flatten()
                {
                    let n = line.as_str().unwrap().chars().count();
                    assert!((2..=128).contains(&n), "{line}: {a}");
                }
            }
        }
    }

    #[test]
    fn the_plain_card_is_the_one_discord_has_always_taken() {
        let a = activity_json(&presence_of(&bare(), true, NOW), Look::Plain);
        assert_eq!(
            a,
            json!({
                "details": "Tidewater Signals",
                "state": "S02E03 · Ice Watch 3",
                "timestamps": { "start": NOW - 125, "end": NOW - 125 + 2610 },
                "assets": { "large_image": "noir_logo", "large_text": "NOIR" },
            })
        );
        // an episode that is known by its numbers is labelled the way the application labels it
        let a = activity_json(&presence_of(&arcane(), true, NOW), Look::Plain);
        assert_eq!(a["state"], "S01E01 · Welcome to the Playground");
        assert_eq!(
            activity_json(&Presence::Browsing { since: NOW }, Look::Plain),
            json!({ "details": "Browsing the library", "assets": { "large_image": "noir_logo", "large_text": "NOIR" } })
        );
        // no picture address, no type, no small picture
        let all = a.to_string();
        for never in ["http", "\"type\"", "small_"] {
            assert!(!all.contains(never), "{never}: {all}");
        }
        // paused and a film
        let paused = PlayerSnapshot {
            state: PlaybackState::Paused,
            ..bare()
        };
        let a = activity_json(&presence_of(&paused, true, NOW), Look::Plain);
        assert_eq!(a["state"], "Paused · S02E03 · Ice Watch 3");
        assert!(a.get("timestamps").is_none());
        let a = activity_json(&presence_of(&film(), true, NOW), Look::Plain);
        assert_eq!(a["details"], "A Quiet Film");
        assert!(a.get("state").is_none());
    }

    #[test]
    fn paused_has_no_bar_and_says_so_where_the_season_and_episode_are() {
        let paused = PlayerSnapshot {
            state: PlaybackState::Paused,
            ..arcane()
        };
        let a = rich_of(&paused);
        assert_eq!(a["type"], 3);
        assert_eq!(a["details"], "Arcane");
        // the name would not fit the line behind "Paused", and the tooltip has it
        assert_eq!(a["state"], "Paused · S1 • E1");
        assert!(
            a.get("timestamps").is_none(),
            "a paused episode counts nothing"
        );
        assert_eq!(
            a["assets"]["large_text"],
            "Arcane — Season 1 • Episode 1 — Welcome to the Playground"
        );
        assert_eq!(a["assets"]["large_image"], STILL);
        // a short name fits, and stays (in the short form: "Paused" takes room too)
        let short = PlayerSnapshot {
            episode_title: Some("Pilot".into()),
            ..paused.clone()
        };
        assert_eq!(state_of(&short), "Paused · S1 • E1 · Pilot");
        let medium = PlayerSnapshot {
            episode_title: Some("The Hunt".into()),
            ..paused
        };
        assert_eq!(state_of(&medium), "Paused · S1 • E1 · The Hunt");
        // a film
        let film = PlayerSnapshot {
            state: PlaybackState::Paused,
            ..film()
        };
        assert_eq!(state_of(&film), "Paused · Movie · 2019");
    }

    #[test]
    fn loading_looks_like_playing_without_the_bar() {
        let s = PlayerSnapshot {
            state: PlaybackState::Loading,
            position: 0.0,
            ..arcane()
        };
        let a = rich_of(&s);
        assert_eq!(a["state"], "S1 • E1 · Welcome to the Playground");
        assert_eq!(a["assets"]["large_image"], STILL);
        assert!(a.get("timestamps").is_none());
    }

    #[test]
    fn a_film_is_its_title_its_kind_and_its_year() {
        let a = rich_of(&film());
        assert_eq!(a["type"], 3);
        assert_eq!(a["details"], "A Quiet Film");
        assert_eq!(a["state"], "Movie · 2019");
        assert_eq!(a["assets"]["large_image"], POSTER);
        assert_eq!(a["assets"]["large_text"], "A Quiet Film (2019)");
        let anime = PlayerSnapshot {
            presence: Some(PresenceFacts {
                year: Some(2016),
                anime: true,
                ..Default::default()
            }),
            ..film()
        };
        assert_eq!(state_of(&anime), "Anime movie · 2016");
        let unknown = PlayerSnapshot {
            presence: None,
            ..film()
        };
        assert_eq!(state_of(&unknown), "Movie");
        assert_eq!(
            rich_of(&unknown)["assets"]["large_text"],
            "NOIR — Your personal cinematic library"
        );
    }

    #[test]
    fn text_is_one_clean_line_of_at_most_128_characters() {
        let s = PlayerSnapshot {
            media_title: Some(format!("  Line one\n\tline\u{0}two  {}", "ж".repeat(300))),
            episode_label: None,
            episode_title: None,
            presence: None,
            ..arcane()
        };
        let a = rich_of(&s);
        let details = a["details"].as_str().unwrap();
        assert!(details.starts_with("Line one line"), "{details}");
        assert_eq!(details.chars().count(), 128);
        assert!(details.ends_with('…'));
        assert!(!details.chars().any(char::is_control));
        // the tooltip, which carries the title and the episode, is held to the same limit
        let long = PlayerSnapshot {
            media_title: Some("т".repeat(100)),
            episode_title: Some("ж".repeat(100)),
            ..arcane()
        };
        let tip = rich_of(&long)["assets"]["large_text"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(tip.chars().count(), 128);
        assert!(tip.ends_with('…'));
    }

    #[test]
    fn a_title_of_one_character_is_still_two() {
        for look in [Look::Rich, Look::Plain] {
            let s = PlayerSnapshot {
                media_title: Some("M".into()),
                episode_label: None,
                episode_title: None,
                presence: None,
                ..arcane()
            };
            assert_eq!(
                activity_json(&presence_of(&s, true, NOW), look)["details"],
                "Watching M"
            );
        }
    }

    #[test]
    fn an_episode_that_is_only_named_after_the_series_has_no_name_of_its_own() {
        let s = PlayerSnapshot {
            episode_title: Some("ARCANE".into()),
            ..arcane()
        };
        assert_eq!(state_of(&s), "Season 1 • Episode 1");
    }

    #[test]
    fn absurd_positions_and_lengths_do_not_make_absurd_times() {
        for (position, duration) in [
            (f64::NAN, Some(f64::INFINITY)),
            (-5.0, Some(0.0)),
            (1e300, Some(1e300)),
            (50.0, Some(10.0)),
        ] {
            let s = PlayerSnapshot {
                position,
                duration,
                ..arcane()
            };
            let a = rich_of(&s);
            let t = &a["timestamps"];
            assert!(t["start"].as_i64().unwrap() <= NOW, "{a}");
            assert!(t["start"].as_i64().unwrap() > NOW - 20_000_000, "{a}");
            if let Some(end) = t.get("end") {
                assert!(end.as_i64().unwrap() > t["start"].as_i64().unwrap(), "{a}");
            }
        }
    }

    #[test]
    fn the_bar_follows_the_playback_speed() {
        // 125.4 s into a 2610 s file, at double speed: 63 real seconds have passed, 1305 in all
        let fast = PlayerSnapshot {
            speed: 2.0,
            ..arcane()
        };
        assert_eq!(
            rich_of(&fast)["timestamps"],
            json!({ "start": NOW - 63, "end": NOW - 63 + 1305 })
        );
        // half speed: twice as long
        let slow = PlayerSnapshot {
            speed: 0.5,
            ..arcane()
        };
        assert_eq!(
            rich_of(&slow)["timestamps"],
            json!({ "start": NOW - 251, "end": NOW - 251 + 5220 })
        );
        // a speed that is not a speed is normal speed; one beyond what the player allows is the most it allows
        for odd in [f64::NAN, f64::INFINITY, 0.0, -2.0] {
            let s = PlayerSnapshot {
                speed: odd,
                ..arcane()
            };
            assert_eq!(rich_of(&s)["timestamps"]["start"], NOW - 125, "{odd}");
        }
        let wild = PlayerSnapshot {
            speed: 100.0,
            ..arcane()
        };
        assert_eq!(rich_of(&wild)["timestamps"]["start"], NOW - 31);
    }

    #[test]
    fn without_a_known_length_there_is_a_clock_and_no_end() {
        let s = PlayerSnapshot {
            duration: None,
            ..arcane()
        };
        assert_eq!(rich_of(&s)["timestamps"], json!({ "start": NOW - 125 }));
    }

    #[test]
    fn changing_the_speed_is_a_change_of_the_profile() {
        let a = presence_of(&arcane(), true, NOW);
        let faster = PlayerSnapshot {
            speed: 2.0,
            ..arcane()
        };
        assert!(!a.same_as(&presence_of(&faster, true, NOW)));
    }

    #[test]
    fn playing_on_does_not_look_like_a_change_but_a_seek_does() {
        let a = presence_of(&arcane(), true, NOW);
        // two seconds of playback later: the position is two seconds on, and so is the clock
        let later = PlayerSnapshot {
            position: 127.4,
            ..arcane()
        };
        assert!(a.same_as(&presence_of(&later, true, NOW + 2)));
        // a minute forward
        let seek = PlayerSnapshot {
            position: 185.4,
            ..arcane()
        };
        assert!(!a.same_as(&presence_of(&seek, true, NOW)));
        // another episode: its number, its name, its picture
        let next = PlayerSnapshot {
            presence: Some(PresenceFacts {
                episode: Some(2),
                ..arcane().presence.unwrap()
            }),
            ..arcane()
        };
        assert!(!a.same_as(&presence_of(&next, true, NOW)));
        let renamed = PlayerSnapshot {
            episode_title: Some("Some Mysteries Are Better Left Unsolved".into()),
            ..arcane()
        };
        assert!(!a.same_as(&presence_of(&renamed, true, NOW)));
        let repictured = PlayerSnapshot {
            presence: Some(PresenceFacts {
                pictures: vec![POSTER.into()],
                ..arcane().presence.unwrap()
            }),
            ..arcane()
        };
        assert!(!a.same_as(&presence_of(&repictured, true, NOW)));
        // a pause
        let paused = PlayerSnapshot {
            state: PlaybackState::Paused,
            ..arcane()
        };
        assert!(!a.same_as(&presence_of(&paused, true, NOW)));
        // the kinds of profile
        assert!(!Presence::Browsing { since: NOW }.same_as(&Presence::Generic));
        // how long the library has been open is Discord's to count, not a change
        assert!(Presence::Browsing { since: NOW }.same_as(&Presence::Browsing { since: NOW + 600 }));
    }
}
