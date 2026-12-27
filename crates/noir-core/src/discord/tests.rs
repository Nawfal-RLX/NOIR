//! The service against a fake Discord: what it connects to and when, what it says, and when it stops.
//!
//! Every test names the claim it checks. They use short timings (tens of milliseconds, where people get
//! seconds), and run on a Unix socket in a temporary directory or, on Windows, on a named pipe: the same
//! tests, so that the pipe is held to the same account as the socket (`scripts/windows/wine-test.sh`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::fake::{FakeDiscord, Place, Script};
use super::{DiscordOptions, DiscordService, DiscordState, DiscordStatus, Pictures, Shown, Timing};
use crate::config::Settings;
use crate::models::{PlaybackState, PlayerSnapshot, PresenceFacts};
use crate::services::events::{Event, EventBus};

const APP: &str = "4242";

fn quick() -> Timing {
    Timing {
        retry_first: Duration::from_millis(40),
        retry_max: Duration::from_millis(160),
        handshake: Duration::from_millis(400),
        min_gap: Duration::from_millis(120),
        clear_grace: Duration::from_millis(300),
    }
}

fn on() -> Settings {
    let mut s = Settings::default();
    s.discord.consent_given = true;
    s.discord.enabled = true;
    s
}

/// The still of the episode, as the metadata provider published it.
const STILL: &str = "https://image.tmdb.org/t/p/w300/ice-watch-3.jpg";

fn facts(season: i32, episode: i32) -> PresenceFacts {
    PresenceFacts {
        season: Some(season),
        episode: Some(episode),
        year: Some(2020),
        anime: false,
        pictures: vec![STILL.into()],
    }
}

/// Season 2, episode 3 of "Tidewater Signals", 125 seconds in.
fn film(state: PlaybackState) -> PlayerSnapshot {
    PlayerSnapshot {
        state,
        episode_id: Some(7),
        media_id: Some(3),
        media_title: Some("Tidewater Signals".into()),
        episode_label: Some("S02E03".into()),
        episode_title: Some("Ice Watch 3".into()),
        file_name: Some("Tidewater Signals S02E03 [1080p] SECRET-GROUP.mkv".into()),
        position: 125.4,
        duration: Some(1380.0),
        speed: 1.0,
        presence: Some(facts(2, 3)),
        ..Default::default()
    }
}

struct Rig {
    place: Place,
    settings: watch::Sender<Settings>,
    events: EventBus,
    stop: CancellationToken,
    service: Arc<DiscordService>,
    seen: Arc<Mutex<Vec<DiscordStatus>>>,
}

impl Rig {
    fn new(settings: Settings) -> Self {
        let place = Place::new();
        let (tx, rx) = watch::channel(settings);
        let events = EventBus::new();
        // every status the windows would be told of, in order
        let seen: Arc<Mutex<Vec<DiscordStatus>>> = Arc::default();
        {
            let mut listen = events.subscribe();
            let seen = seen.clone();
            tokio::spawn(async move {
                while let Ok(event) = listen.recv().await {
                    if let Event::Discord(status) = &*event {
                        seen.lock().unwrap().push(status.clone());
                    }
                }
            });
        }
        let stop = CancellationToken::new();
        let options = DiscordOptions {
            endpoints: place.endpoints(),
            application_id: APP.to_string(),
            timing: quick(),
            pictures: Pictures::public_only(),
        };
        let service = DiscordService::start(options, rx, events.clone(), &stop);
        Self {
            place,
            settings: tx,
            events,
            stop,
            service,
            seen,
        }
    }

    fn discord(&self, script: Script) -> FakeDiscord {
        FakeDiscord::start(&self.place, script)
    }

    fn change(&self, change: impl FnOnce(&mut Settings)) {
        self.settings.send_modify(change);
    }

    fn play(&self, snapshot: PlayerSnapshot) {
        self.events.emit(Event::PlayerState(Box::new(snapshot)));
    }

    /// Waits (at most five seconds) for a status that satisfies `condition`.
    async fn status_where(
        &self,
        what: &str,
        condition: impl Fn(&DiscordStatus) -> bool,
    ) -> DiscordStatus {
        for _ in 0..500 {
            let status = self.service.status();
            if condition(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "the status never became {what}: it is {:?}",
            self.service.status()
        );
    }

    async fn quiet(&self) {
        // longer than several looks and several gaps
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    fn statuses(&self) -> Vec<DiscordStatus> {
        self.seen.lock().unwrap().clone()
    }
}

fn details(activity: &Option<Value>) -> String {
    activity.as_ref().expect("a profile, not a cleared line")["details"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn off_means_off_nothing_is_connected_to_and_nothing_is_said() {
    let rig = Rig::new(Settings::default());
    let discord = rig.discord(Script::user("Kai"));
    rig.quiet().await;
    assert_eq!(
        discord.connections(),
        0,
        "a default NOIR never touches Discord's socket"
    );
    assert_eq!(rig.service.status(), DiscordStatus::default());
    assert_eq!(rig.service.status().state, DiscordState::Disabled);
    // watching something changes nothing while it is off
    rig.play(film(PlaybackState::Playing));
    rig.quiet().await;
    assert_eq!(discord.connections(), 0);
    assert!(discord.everything_received().is_empty());
}

#[tokio::test]
async fn the_switch_alone_is_not_enough_without_the_consent() {
    // a settings value that skipped `Settings::sanitize`: on, never consented to
    let mut raw = Settings::default();
    raw.discord.enabled = true;
    let rig = Rig::new(raw);
    let discord = rig.discord(Script::user("Kai"));
    rig.quiet().await;
    assert_eq!(discord.connections(), 0);
    assert_eq!(rig.service.status().state, DiscordState::Disabled);
    // and the consent alone is not the switch
    rig.change(|s| s.discord.consent_given = true);
    rig.change(|s| s.discord.enabled = false);
    rig.quiet().await;
    assert_eq!(discord.connections(), 0);
}

#[tokio::test]
async fn switching_on_connects_says_hello_as_noir_and_shows_browsing() {
    let rig = Rig::new(Settings::default());
    let discord = rig.discord(Script::user("Kai"));
    let before = crate::util::now_secs();
    rig.change(|s| *s = on());
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    let after = crate::util::now_secs();

    assert_eq!(
        discord.handshakes(),
        vec![json!({ "v": 1, "client_id": APP })]
    );
    let status = rig
        .status_where("connected", |s| s.state == DiscordState::Connected)
        .await;
    assert_eq!(status.user.as_deref(), Some("Kai"));
    assert_eq!(status.detail, None);

    let commands = discord.commands();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["cmd"], "SET_ACTIVITY");
    assert_eq!(commands[0]["args"]["pid"], std::process::id());
    assert!(
        commands[0]["nonce"].is_string(),
        "every command carries a nonce, as Discord asks"
    );
    let mut activity = commands[0]["args"]["activity"].clone();
    // how long the library has been open: a clock that starts about now
    let since = activity["timestamps"]["start"]
        .as_i64()
        .expect("a clock for the open library");
    assert!(
        (before..=after).contains(&since),
        "{since} vs {before}..{after}"
    );
    assert!(activity["timestamps"].get("end").is_none());
    activity.as_object_mut().unwrap().remove("timestamps");
    assert_eq!(
        activity,
        json!({
            "details": "Exploring the NOIR universe",
            "state": "Discovering anime, movies & series",
            "assets": { "large_image": "noir_logo", "large_text": "NOIR — Your personal cinematic library" },
        }),
        "the whole profile: two lines, the logo and its tagline; no link, no button, no other picture"
    );
    let status = rig
        .status_where("showing browsing", |s| s.shown == Shown::Browsing)
        .await;
    assert_eq!(status.state, DiscordState::Connected);
}

#[tokio::test]
async fn playing_names_the_title_the_episode_and_the_clock() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the first profile", |s| !s.frames.is_empty())
        .await;

    let before = crate::util::now_secs();
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| s.frames.len() >= 2)
        .await;
    let after = crate::util::now_secs();

    let activities = discord.activities();
    let film_line = activities.last().unwrap().clone().unwrap();
    assert_eq!(film_line["type"], 3, "watching, not playing");
    assert_eq!(film_line["details"], "Tidewater Signals");
    assert_eq!(film_line["state"], "Season 2 • Episode 3 · Ice Watch 3");
    assert_eq!(
        film_line["assets"],
        json!({
            "large_image": STILL,
            "large_text": "Tidewater Signals — Season 2 • Episode 3 — Ice Watch 3",
            "small_image": "noir_logo",
            "small_text": "NOIR — Your personal cinematic library",
        }),
        "the episode's own picture, big, and the logo in its corner"
    );
    let start = film_line["timestamps"]["start"].as_i64().unwrap();
    let end = film_line["timestamps"]["end"].as_i64().unwrap();
    assert!(
        (before - 126..=after - 125).contains(&start),
        "125 s into the film: {start} vs {before}..{after}"
    );
    assert_eq!(end - start, 1380, "the run time");
    rig.status_where("showing the title", |s| s.shown == Shown::Watching)
        .await;

    // nothing about files or folders, the library or the pictures
    let all = discord.everything_received();
    for never in ["SECRET-GROUP", ".mkv", "1080p", "/home", "buttons", "url"] {
        assert!(!all.contains(never), "{never:?} must never be sent: {all}");
    }
}

#[tokio::test]
async fn pausing_takes_the_clock_away_and_resuming_brings_it_back() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    rig.play(film(PlaybackState::Playing));
    discord.wait_until("playing", |s| s.frames.len() >= 2).await;

    rig.play(film(PlaybackState::Paused));
    discord.wait_until("paused", |s| s.frames.len() >= 3).await;
    let paused = discord.activities().last().unwrap().clone().unwrap();
    assert_eq!(paused["details"], "Tidewater Signals");
    assert_eq!(paused["state"], "Paused · S2 • E3 · Ice Watch 3");
    assert_eq!(paused["assets"]["large_image"], STILL, "the picture stays");
    assert!(
        paused.get("timestamps").is_none(),
        "a paused film is not counting anything"
    );

    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("playing again", |s| s.frames.len() >= 4)
        .await;
    let again = discord.activities().last().unwrap().clone().unwrap();
    assert!(again["timestamps"]["start"].is_i64());
    assert_eq!(again["state"], "Season 2 • Episode 3 · Ice Watch 3");

    // the player stopping is a return to browsing
    rig.play(PlayerSnapshot::default());
    discord
        .wait_until("browsing again", |s| s.frames.len() >= 5)
        .await;
    assert_eq!(
        details(discord.activities().last().unwrap()),
        "Exploring the NOIR universe"
    );
}

#[tokio::test]
async fn with_show_activity_off_nothing_about_the_film_is_ever_sent() {
    let mut settings = on();
    settings.discord.show_activity = false;
    let rig = Rig::new(settings);
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;

    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the generic line", |s| s.frames.len() >= 2)
        .await;
    rig.play(film(PlaybackState::Paused));
    rig.quiet().await;

    let last = discord.activities().last().unwrap().clone().unwrap();
    assert_eq!(last["details"], "A private screening");
    assert_eq!(last["state"], "Details kept private");
    assert_eq!(
        last["assets"],
        json!({ "large_image": "noir_logo", "large_text": "NOIR — Your personal cinematic library" }),
        "the logo, and no picture of what is on"
    );
    // pausing does not even show: the private card is the same while anything is playing
    assert_eq!(
        discord.activities().len(),
        2,
        "the library, then the private card once"
    );
    // everything that was said once the film started
    let said: String = discord.activities()[1..]
        .iter()
        .map(|a| a.as_ref().unwrap().to_string())
        .collect();
    let all = discord.everything_received();
    for never in [
        "Tidewater",
        "Ice Watch",
        "S02E03",
        "S2",
        "Season",
        "SECRET-GROUP",
        ".mkv",
        "Paused",
        "tmdb",
        "http",
        "ice-watch",
        "2020",
        "timestamps",
    ] {
        assert!(
            !said.contains(never),
            "{never:?} reached Discord although the title is private: {said}"
        );
    }
    // and in the whole conversation: no title, no file, no address of a picture
    for never in [
        "Tidewater",
        "Ice Watch",
        "SECRET-GROUP",
        ".mkv",
        "http",
        "tmdb",
    ] {
        assert!(!all.contains(never), "{never:?}: {all}");
    }
    rig.status_where("showing the generic line", |s| s.shown == Shown::Generic)
        .await;
}

#[tokio::test]
async fn showing_the_activity_can_be_switched_while_watching() {
    let mut settings = on();
    settings.discord.show_activity = false;
    let rig = Rig::new(settings);
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the generic line", |s| s.frames.len() >= 2)
        .await;

    rig.change(|s| s.discord.show_activity = true);
    discord
        .wait_until("the title", |s| s.frames.len() >= 3)
        .await;
    assert_eq!(
        details(discord.activities().last().unwrap()),
        "Tidewater Signals"
    );

    rig.change(|s| s.discord.show_activity = false);
    discord
        .wait_until("the generic line again", |s| s.frames.len() >= 4)
        .await;
    assert_eq!(
        details(discord.activities().last().unwrap()),
        "A private screening"
    );
}

#[tokio::test]
async fn switching_off_clears_the_profile_and_lets_go_of_discord() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| {
            s.frames
                .iter()
                .any(|f| f["args"]["activity"]["details"] == "Tidewater Signals")
        })
        .await;

    rig.change(|s| s.discord.enabled = false);
    discord
        .wait_until("the cleared line", |s| {
            s.frames
                .last()
                .is_some_and(|f| f["args"].get("activity").is_none())
        })
        .await;
    discord
        .wait_until("the connection to end", |s| s.ended >= 1)
        .await;
    assert_eq!(
        discord.activities().last().unwrap(),
        &None,
        "cleared: a SET_ACTIVITY with no activity"
    );
    let status = rig
        .status_where("disabled", |s| s.state == DiscordState::Disabled)
        .await;
    assert_eq!(status, DiscordStatus::default());

    // and it stays off: no new look, however long
    let connections = discord.connections();
    rig.quiet().await;
    assert_eq!(discord.connections(), connections);

    // switched on again mid-film, it shows the film at once
    rig.change(|s| s.discord.enabled = true);
    discord
        .wait_until("a second connection", |s| s.connections > connections)
        .await;
    discord
        .wait_until("the film again", |s| {
            s.frames
                .last()
                .is_some_and(|f| f["args"]["activity"]["details"] == "Tidewater Signals")
        })
        .await;
}

#[tokio::test]
async fn withdrawing_the_consent_clears_the_profile_and_disconnects() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;

    // `enabled` is left as it was: consent is the thing that was taken back
    rig.change(|s| s.discord.consent_given = false);
    discord
        .wait_until("the cleared line", |s| {
            s.frames
                .last()
                .is_some_and(|f| f["args"].get("activity").is_none())
        })
        .await;
    discord
        .wait_until("the connection to end", |s| s.ended >= 1)
        .await;
    rig.status_where("disabled", |s| s.state == DiscordState::Disabled)
        .await;
    let connections = discord.connections();
    rig.quiet().await;
    assert_eq!(discord.connections(), connections);
}

#[tokio::test]
async fn closing_noir_clears_the_profile_before_letting_go() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| {
            s.frames
                .iter()
                .any(|f| f["args"]["activity"]["details"] == "Tidewater Signals")
        })
        .await;

    rig.service.shutdown().await;
    // the clearing was written before `shutdown` returned; the fake reads it a moment later
    discord
        .wait_until("the cleared line", |s| {
            s.frames
                .last()
                .is_some_and(|f| f["args"].get("activity").is_none())
        })
        .await;
    discord
        .wait_until("the connection to end", |s| s.ended >= 1)
        .await;
    assert_eq!(
        discord.activities().last().unwrap(),
        &None,
        "the line was cleared, and it was the last thing said"
    );
    assert_eq!(rig.service.status().state, DiscordState::Disabled);
}

#[tokio::test]
async fn the_engine_stopping_is_the_same_as_closing_noir() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    rig.stop.cancel();
    discord
        .wait_until("the cleared line", |s| {
            s.frames
                .last()
                .is_some_and(|f| f["args"].get("activity").is_none())
        })
        .await;
    discord
        .wait_until("the connection to end", |s| s.ended >= 1)
        .await;
}

#[tokio::test]
async fn a_discord_that_starts_later_is_found_and_one_that_quits_is_looked_for_again() {
    let rig = Rig::new(on());
    // Discord is not running
    let status = rig
        .status_where("waiting", |s| s.state == DiscordState::Waiting)
        .await;
    let sentence = status.detail.unwrap();
    assert!(sentence.contains("not running"), "{sentence}");
    assert!(
        sentence.ends_with('.') && !sentence.contains("os error"),
        "a sentence, not an error code: {sentence}"
    );

    // it starts
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    rig.status_where("connected", |s| s.state == DiscordState::Connected)
        .await;

    // it quits
    discord.quit();
    rig.status_where("waiting again", |s| s.state == DiscordState::Waiting)
        .await;

    // it starts again, and the person is still watching
    rig.play(film(PlaybackState::Playing));
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the film", |s| {
            s.frames
                .iter()
                .any(|f| f["args"]["activity"]["details"] == "Tidewater Signals")
        })
        .await;
    assert_eq!(rig.service.status().state, DiscordState::Connected);
}

#[tokio::test]
async fn discord_closing_the_connection_is_waiting_not_an_error() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    discord.hang_up();
    let status = rig
        .status_where("a connection that was closed", |s| {
            s.detail.as_deref().is_some_and(|d| d.contains("closed"))
        })
        .await;
    assert_eq!(status.state, DiscordState::Waiting);
    // it comes back by itself: the fake is still listening
    discord
        .wait_until("a second connection", |s| s.connections >= 2)
        .await;
    rig.status_where("connected again", |s| s.state == DiscordState::Connected)
        .await;
}

#[tokio::test]
async fn a_ping_is_answered_with_the_same_bytes() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("a profile", |s| !s.frames.is_empty())
        .await;
    discord.ping(b"{\"n\":1}");
    discord.wait_until("a pong", |s| !s.pongs.is_empty()).await;
    assert_eq!(discord.pongs(), vec![b"{\"n\":1}".to_vec()]);
    // and the profile still follows the player afterwards
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| {
            s.frames
                .iter()
                .any(|f| f["args"]["activity"]["details"] == "Tidewater Signals")
        })
        .await;
}

#[tokio::test]
async fn a_refusal_is_an_error_with_a_sentence_and_is_retried_slowly() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script {
        refuse: true,
        ..Script::user("Kai")
    });
    let status = rig
        .status_where("an error", |s| s.state == DiscordState::Error)
        .await;
    let sentence = status.detail.unwrap();
    assert!(sentence.contains("did not accept"), "{sentence}");
    assert!(
        !sentence.contains("4000") && !sentence.contains("Invalid Client"),
        "Discord's own words stay out of it: {sentence}"
    );
    assert_eq!(status.user, None);

    // retried, with growing gaps (40, 80, 160, 160 ms …): a handful of tries in a second, not a hundred
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let tries = discord.connections();
    assert!((3..=14).contains(&tries), "{tries} tries in about a second");
}

#[tokio::test]
async fn something_that_is_not_speaking_discords_protocol_is_an_error() {
    let rig = Rig::new(on());
    let _impostor = rig.discord(Script {
        garbage: true,
        ..Script::user("Kai")
    });
    let status = rig
        .status_where("an error", |s| s.state == DiscordState::Error)
        .await;
    let sentence = status.detail.unwrap();
    assert!(sentence.contains("not speaking Discord"), "{sentence}");
}

#[tokio::test]
async fn an_endpoint_that_never_answers_is_an_error_after_the_time_allowed() {
    let rig = Rig::new(on());
    let silent = rig.discord(Script {
        silent: true,
        ..Script::user("Kai")
    });
    let status = rig
        .status_where("an error", |s| s.state == DiscordState::Error)
        .await;
    assert!(status.detail.unwrap().contains("did not answer"));
    assert!(silent.connections() >= 1);
    assert!(
        silent.activities().is_empty(),
        "nothing is sent to something that has not said hello"
    );
}

#[tokio::test]
async fn a_burst_of_changes_is_one_change_and_the_newest_state_wins() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the first profile", |s| !s.frames.is_empty())
        .await;

    // ten episodes in a row, with no await between them: far quicker than the gap
    for n in 1..=10 {
        rig.play(PlayerSnapshot {
            episode_label: Some(format!("S01E{n:02}")),
            episode_title: Some(format!("Part {n}")),
            presence: Some(facts(1, n)),
            ..film(PlaybackState::Playing)
        });
    }
    rig.quiet().await;
    let activities = discord.activities();
    assert_eq!(
        activities.len(),
        2,
        "the browsing line, then one change: {activities:#?}"
    );
    let last = activities.last().unwrap().clone().unwrap();
    assert_eq!(
        last["state"], "Season 1 • Episode 10 · Part 10",
        "the newest state, not the first of the burst"
    );
}

#[tokio::test]
async fn playing_on_is_not_a_change_but_seeking_is() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the first profile", |s| !s.frames.is_empty())
        .await;
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| s.frames.len() >= 2)
        .await;

    // two seconds of playing on, as the player reports it: once a second, a second further in
    for n in 1..=2 {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        rig.play(PlayerSnapshot {
            position: 125.4 + f64::from(n),
            ..film(PlaybackState::Playing)
        });
    }
    rig.quiet().await;
    assert_eq!(
        discord.activities().len(),
        2,
        "progress moves the film along, not the profile's clock"
    );

    // a jump to 20 minutes in is a seek: the clock changes
    rig.play(PlayerSnapshot {
        position: 1200.0,
        ..film(PlaybackState::Playing)
    });
    discord
        .wait_until("the seek", |s| s.frames.len() >= 3)
        .await;
    let seek = discord.activities().last().unwrap().clone().unwrap();
    let start = seek["timestamps"]["start"].as_i64().unwrap();
    let end = seek["timestamps"]["end"].as_i64().unwrap();
    assert_eq!(end - start, 1380);
    assert!(
        end - crate::util::now_secs() < 400,
        "180 s are left after a seek to 1200 s of 1380 s"
    );
}

#[tokio::test]
async fn the_status_is_told_to_the_windows_once_per_change_not_once_per_look() {
    let rig = Rig::new(on());
    // looking for Discord for a good while: several retries
    tokio::time::sleep(Duration::from_millis(700)).await;
    let told = rig.statuses();
    let states: Vec<_> = told.iter().map(|s| s.state).collect();
    assert_eq!(
        states,
        vec![DiscordState::Connecting, DiscordState::Waiting],
        "a window hears 'connecting' and 'waiting' once, not again for every look: {told:#?}"
    );
}

#[tokio::test]
async fn a_status_of_connected_names_the_user_and_the_name_is_kept_out_of_the_log() {
    use std::io::Write;

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
        type Writer = Sink;
        fn make_writer(&'a self) -> Sink {
            self.clone()
        }
    }

    let sink = Sink::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(sink.clone())
        .finish();
    // these tests run on one thread, so the task that is started below logs to this subscriber too
    let _guard = tracing::subscriber::set_default(subscriber);

    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Zaphod-Private-Name"));
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| {
            s.frames
                .iter()
                .any(|f| f["args"]["activity"]["details"] == "Tidewater Signals")
        })
        .await;
    let status = rig
        .status_where("connected", |s| s.state == DiscordState::Connected)
        .await;
    assert_eq!(
        status.user.as_deref(),
        Some("Zaphod-Private-Name"),
        "Settings may show it"
    );
    rig.service.shutdown().await;

    let log = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("connected to the Discord app"),
        "the log does say it connected: {log}"
    );
    for never in [
        "Zaphod",
        "Tidewater",
        "Ice Watch",
        "S02E03",
        "SECRET-GROUP",
        ".mkv",
        APP,
    ] {
        assert!(!log.contains(never), "{never:?} is in the log:\n{log}");
    }
}

#[tokio::test]
async fn only_a_picture_anyone_can_fetch_is_ever_named_and_otherwise_the_logo_is_the_picture() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the library", |s| !s.frames.is_empty())
        .await;

    // pictures that are not public addresses: a file on this computer, a server in the house, an
    // address with a token in it
    rig.play(PlayerSnapshot {
        presence: Some(PresenceFacts {
            pictures: vec![
                "file:///home/kai/Pictures/poster.jpg".into(),
                "http://192.168.1.20/poster.jpg".into(),
                "https://image.tmdb.org/t/p/w500/p.jpg?api_key=TOKEN-1234".into(),
            ],
            ..facts(2, 3)
        }),
        ..film(PlaybackState::Playing)
    });
    discord
        .wait_until("the film", |s| s.frames.len() >= 2)
        .await;
    let card = discord.activities().last().unwrap().clone().unwrap();
    assert_eq!(
        card["assets"],
        json!({
            "large_image": "noir_logo",
            "large_text": "NOIR — Your personal cinematic library",
        }),
        "no picture may be named: the logo is the picture, and there is no second logo in its corner"
    );
    assert_eq!(
        card["details"], "Tidewater Signals",
        "the words are not affected"
    );
    let all = discord.everything_received();
    for never in [
        "file:",
        "192.168",
        "api_key",
        "TOKEN-1234",
        "/home/kai",
        "http",
    ] {
        assert!(!all.contains(never), "{never:?} reached Discord: {all}");
    }

    // and when the next one is a good address, it is named
    rig.play(PlayerSnapshot {
        presence: Some(PresenceFacts {
            pictures: vec![
                "http://192.168.1.20/poster.jpg".into(),
                "https://image.tmdb.org/t/p/w500/poster-of-the-show.jpg".into(),
            ],
            ..facts(2, 4)
        }),
        episode_label: Some("S02E04".into()),
        episode_title: Some("Ice Watch 4".into()),
        ..film(PlaybackState::Playing)
    });
    discord
        .wait_until("the next episode", |s| s.frames.len() >= 3)
        .await;
    let card = discord.activities().last().unwrap().clone().unwrap();
    assert_eq!(
        card["assets"]["large_image"], "https://image.tmdb.org/t/p/w500/poster-of-the-show.jpg",
        "the first of the list that may be named"
    );
    assert_eq!(card["assets"]["small_image"], "noir_logo");
}

#[tokio::test]
async fn the_next_episode_changes_the_title_the_numbers_and_the_picture_in_one_change() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the library", |s| !s.frames.is_empty())
        .await;
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("episode 3", |s| s.frames.len() >= 2)
        .await;
    rig.play(PlayerSnapshot {
        episode_id: Some(8),
        episode_label: Some("S02E04".into()),
        episode_title: Some("Cold Front".into()),
        position: 0.0,
        presence: Some(PresenceFacts {
            pictures: vec!["https://image.tmdb.org/t/p/w300/cold-front.jpg".into()],
            ..facts(2, 4)
        }),
        ..film(PlaybackState::Playing)
    });
    discord
        .wait_until("episode 4", |s| s.frames.len() >= 3)
        .await;
    rig.quiet().await;
    let acts = discord.activities();
    assert_eq!(
        acts.len(),
        3,
        "the library, episode 3, episode 4: {acts:#?}"
    );
    let card = acts[2].clone().unwrap();
    assert_eq!(card["state"], "Season 2 • Episode 4 · Cold Front");
    assert_eq!(
        card["assets"]["large_image"],
        "https://image.tmdb.org/t/p/w300/cold-front.jpg"
    );
}

#[tokio::test]
async fn a_discord_that_refuses_the_rich_card_gets_the_plain_one_and_is_not_asked_twice() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script {
        strict: true,
        ..Script::user("Kai")
    });
    discord
        .wait_until("the library", |s| !s.frames.is_empty())
        .await;
    // the library card uses nothing new, so it is taken as it is
    assert_eq!(
        details(&discord.activities()[0]),
        "Exploring the NOIR universe"
    );

    rig.play(film(PlaybackState::Playing));
    // the rich card is refused ...
    discord
        .wait_until("the plain card", |s| s.frames.len() >= 3)
        .await;
    let acts = discord.activities();
    assert_eq!(
        acts[1].as_ref().unwrap()["type"],
        3,
        "the rich card was tried"
    );
    // ... and the plain one follows, at once
    let plain = acts[2].clone().unwrap();
    assert_eq!(plain["details"], "Tidewater Signals");
    assert_eq!(plain["state"], "S02E03 · Ice Watch 3");
    assert!(plain["timestamps"]["start"].is_i64());
    assert!(plain.get("type").is_none());
    assert!(!plain.to_string().contains("http"), "{plain}");
    assert_eq!(
        rig.service.status().state,
        DiscordState::Connected,
        "a refused card is not a broken connection"
    );
    rig.status_where("watching", |s| s.shown == Shown::Watching)
        .await;

    // it stays plain on this connection: a pause, and a resume, are sent plain and never refused
    rig.play(film(PlaybackState::Paused));
    discord
        .wait_until("the pause", |s| s.frames.len() >= 4)
        .await;
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the resume", |s| s.frames.len() >= 5)
        .await;
    rig.quiet().await;
    let acts = discord.activities();
    assert_eq!(acts.len(), 5, "{acts:#?}");
    assert_eq!(
        acts[3].as_ref().unwrap()["state"],
        "Paused · S02E03 · Ice Watch 3"
    );
    for (n, a) in acts.iter().enumerate().skip(2) {
        assert!(a.as_ref().unwrap().get("type").is_none(), "{n}: {a:?}");
    }
    let refused = acts
        .iter()
        .filter(|a| a.as_ref().unwrap().get("type").is_some())
        .count();
    assert_eq!(
        refused, 1,
        "the rich card was tried once, not again for every change"
    );

    // a new connection (Discord restarted, perhaps a newer one) is offered the rich card again
    discord.hang_up();
    discord
        .wait_until("the card again", |s| s.frames.len() >= 7)
        .await;
    let acts = discord.activities();
    assert_eq!(acts[5].as_ref().unwrap()["type"], 3, "{acts:#?}");
    assert!(acts[6].as_ref().unwrap().get("type").is_none(), "{acts:#?}");
}

#[tokio::test]
async fn a_discord_that_takes_the_rich_card_is_never_sent_the_plain_one() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the library", |s| !s.frames.is_empty())
        .await;
    rig.play(film(PlaybackState::Playing));
    rig.play(film(PlaybackState::Paused));
    rig.quiet().await;
    for a in discord.activities().into_iter().flatten() {
        assert_ne!(a["details"], "Browsing the library", "{a}");
        assert!(!a.to_string().contains("\"NOIR\""), "no plain tooltip: {a}");
    }
    assert_eq!(discord.connections(), 1);
}

#[tokio::test]
async fn the_library_clock_counts_from_the_moment_the_film_was_left() {
    let rig = Rig::new(on());
    let discord = rig.discord(Script::user("Kai"));
    discord
        .wait_until("the library", |s| !s.frames.is_empty())
        .await;
    let opened = discord.activities()[0].clone().unwrap()["timestamps"]["start"]
        .as_i64()
        .unwrap();
    rig.play(film(PlaybackState::Playing));
    discord
        .wait_until("the film", |s| s.frames.len() >= 2)
        .await;
    // a while of watching: the library's clock is not running
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let left = crate::util::now_secs();
    rig.play(PlayerSnapshot::default());
    discord
        .wait_until("the library again", |s| s.frames.len() >= 3)
        .await;
    let again = discord.activities()[2].clone().unwrap()["timestamps"]["start"]
        .as_i64()
        .unwrap();
    assert!(
        again >= left && again >= opened + 2,
        "the clock starts again when the film is left: opened {opened}, left {left}, now {again}"
    );
    // idle news that changes nothing is not a reason to say it again, or to move the clock
    rig.play(PlayerSnapshot::default());
    rig.quiet().await;
    assert_eq!(discord.activities().len(), 3);
}
