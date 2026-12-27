//! Playback against the real libmpv and real video files.
//!
//! The clips are made with ffmpeg (a few hundred kilobytes, generated once and reused). These
//! tests need libmpv and either ffmpeg or ready-made clips: when neither is there they *fail* with a
//! message saying so, unless `NOIR_SKIP_PLAYBACK_TESTS=1` explicitly asks for them to be skipped.
//!
//! `NOIR_TEST_CLIPS` names the folder that holds (or will hold) the clips. A Windows test run, which
//! has no ffmpeg of its own, points it at clips a Linux run generated (`scripts/windows/wine-test.sh`
//! does this).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::broadcast::{self, error::RecvError};

use super::ffi::Api;
use super::render::RenderContext;
use super::stream::{FrameClient, FrameStream, Picture, StreamConfig};
use super::{PlayerConfig, PlayerService};
use crate::config::{AppPaths, SettingsStore};
use crate::database::Db;
use crate::errors::NoirError;
use crate::models::{Category, PlaybackState, PlayerCommand, PlayerSnapshot};
use crate::services::events::{Event, EventBus};
use crate::services::{watch, Engine, EngineConfig};
use crate::testutil::{self, dead_endpoints, fast_http};

const WAIT: Duration = Duration::from_secs(20);

struct Clips {
    /// 30 seconds, two audio tracks (eng, jpn) and one subtitle track.
    rich: PathBuf,
    /// 6 seconds, one audio track.
    short: PathBuf,
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .output()
        .expect("ffmpeg runs");
    assert!(
        out.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Where the clips live: `NOIR_TEST_CLIPS`, else a fixed folder in the temporary directory.
fn clip_dir() -> PathBuf {
    std::env::var_os("NOIR_TEST_CLIPS")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("noir-playback-test-clips-v1"))
}

/// The clips, when both already exist.
fn existing_clips() -> Option<Clips> {
    let dir = clip_dir();
    let rich = dir.join("rich.mkv");
    let short = dir.join("short.mp4");
    (rich.metadata().map_or(0, |m| m.len()) > 1000
        && short.metadata().map_or(0, |m| m.len()) > 1000)
        .then_some(Clips { rich, short })
}

fn make_clips() -> Clips {
    if let Some(ready) = existing_clips() {
        return ready;
    }
    let dir = clip_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let rich = dir.join("rich.mkv");
    let short = dir.join("short.mp4");
    let srt = dir.join("rich.srt");
    std::fs::write(
        &srt,
        "1\n00:00:01,000 --> 00:00:05,000\nFirst line.\n\n2\n00:00:06,000 --> 00:00:09,000\nSecond line.\n",
    )
    .unwrap();
    let video = |secs: &str| format!("testsrc=duration={secs}:size=160x90:rate=24");
    let tone =
        |hz: &str, secs: &str| format!("sine=frequency={hz}:duration={secs}:sample_rate=22050");
    let (v30, a440, a660) = (video("30"), tone("440", "30"), tone("660", "30"));
    // written under a private name and renamed, so tests running at the same time never read half a file
    let tmp_rich = dir.join(format!("rich-{}.mkv", std::process::id()));
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &v30,
        "-f",
        "lavfi",
        "-i",
        &a440,
        "-f",
        "lavfi",
        "-i",
        &a660,
        "-i",
        srt.to_str().unwrap(),
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:a",
        "-map",
        "3:s",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-crf",
        "38",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "24",
        "-c:a",
        "aac",
        "-b:a",
        "48k",
        "-c:s",
        "srt",
        "-metadata:s:a:0",
        "language=eng",
        "-metadata:s:a:1",
        "language=jpn",
        "-metadata:s:s:0",
        "language=eng",
        tmp_rich.to_str().unwrap(),
    ]);
    std::fs::rename(&tmp_rich, &rich).unwrap();
    let (v6, a6) = (video("6"), tone("440", "6"));
    let tmp_short = dir.join(format!("short-{}.mp4", std::process::id()));
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &v6,
        "-f",
        "lavfi",
        "-i",
        &a6,
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-crf",
        "38",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "48k",
        "-shortest",
        tmp_short.to_str().unwrap(),
    ]);
    std::fs::rename(&tmp_short, &short).unwrap();
    Clips { rich, short }
}

/// `None` only when the tests were explicitly told to skip because libmpv or ffmpeg is missing.
fn clips() -> Option<&'static Clips> {
    static CLIPS: OnceLock<Option<Clips>> = OnceLock::new();
    CLIPS
        .get_or_init(|| {
            let skip = std::env::var("NOIR_SKIP_PLAYBACK_TESTS").is_ok_and(|v| v == "1");
            let mpv = Api::load().map(|_| ()).map_err(|f| f.reason);
            // ffmpeg is only needed to make the clips; ready-made ones are as good
            let clips_ready = existing_clips().is_some();
            let ffmpeg = clips_ready
                || Command::new("ffmpeg")
                    .arg("-version")
                    .output()
                    .is_ok_and(|o| o.status.success());
            if mpv.is_err() || !ffmpeg {
                let why = format!(
                    "libmpv: {mpv:?}, ffmpeg available: {ffmpeg}, clips in {}: {clips_ready}",
                    clip_dir().display()
                );
                if skip {
                    eprintln!("playback tests skipped on request ({why})");
                    return None;
                }
                panic!("the playback tests need libmpv and either ffmpeg or ready-made clips ({why}); install them or set NOIR_SKIP_PLAYBACK_TESTS=1");
            }
            Some(make_clips())
        })
        .as_ref()
}

struct Rig {
    db: Db,
    settings: Arc<SettingsStore>,
    events: EventBus,
    player: Arc<PlayerService>,
    media: i64,
    clips: &'static Clips,
    dir: TempDir,
}

impl Rig {
    async fn new() -> Option<Rig> {
        Self::with(PlayerConfig::default()).await
    }

    async fn with(mut config: PlayerConfig) -> Option<Rig> {
        let clips = clips()?;
        let dir = tempfile::tempdir().unwrap();
        // each rig keeps its screenshots in a folder of its own, so a test can see what is left behind
        config
            .capture_dir
            .get_or_insert_with(|| dir.path().join("captures"));
        // no sound is played here, and asking libmpv to find an output makes tests running side by side start
        // and stop SDL together (see `PlayerConfig::audio_output`)
        config
            .audio_output
            .get_or_insert_with(|| "null".to_string());
        let db = testutil::db().await;
        let settings = Arc::new(SettingsStore::load(&db).await.unwrap());
        let events = EventBus::new();
        let player = PlayerService::new(db.clone(), settings.clone(), events.clone(), config);
        let media = testutil::media(&db, "Night Shift", Some(2021), Category::Series).await;
        Some(Rig {
            db,
            settings,
            events,
            player,
            media,
            clips,
            dir,
        })
    }

    /// The pictures the engine is holding (taken, not yet saved or thrown away).
    fn held_pictures(&self) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.dir.path().join("captures"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        found.sort();
        found
    }

    /// An episode of the series whose file is a copy of `clip` (every file needs its own path).
    async fn episode_from(&self, season: i64, number: i64, clip: &Path) -> i64 {
        let id = testutil::episode(&self.db, self.media, season, number, false).await;
        let name = format!(
            "S{season:02}E{number:02}.{}",
            clip.extension().unwrap().to_str().unwrap()
        );
        let path = self.dir.path().join(&name);
        std::fs::copy(clip, &path).unwrap();
        self.point_at(id, &path, &name).await;
        id
    }

    async fn episode(&self, season: i64, number: i64) -> i64 {
        self.episode_from(season, number, &self.clips.rich).await
    }

    async fn point_at(&self, episode: i64, path: &Path, name: &str) {
        sqlx::query("UPDATE file_entries SET path = ?, file_name = ? WHERE episode_id = ?")
            .bind(path.to_str().unwrap())
            .bind(name)
            .bind(episode)
            .execute(self.db.pool())
            .await
            .unwrap();
    }

    async fn saved(&self, episode: i64, position: f64, duration: f64, watched: bool) {
        sqlx::query(
            "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, duration_seconds, watched, last_watched_at, play_count, updated_at)
             VALUES (?, ?, ?, ?, ?, 1, 0, 1)",
        )
        .bind(episode)
        .bind(self.media)
        .bind(position)
        .bind(duration)
        .bind(watched)
        .execute(self.db.pool())
        .await
        .unwrap();
    }

    /// Waits until the snapshot satisfies `done`.
    async fn until(&self, what: &str, done: impl Fn(&PlayerSnapshot) -> bool) -> PlayerSnapshot {
        let end = Instant::now() + WAIT;
        loop {
            let snap = self.player.snapshot();
            if done(&snap) {
                return snap;
            }
            assert!(
                Instant::now() < end,
                "timed out waiting for {what}; last state: {snap:#?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn command(&self, c: PlayerCommand) -> PlayerSnapshot {
        self.player.command(c).await.expect("command is accepted")
    }

    async fn end(self) {
        self.player.shutdown().await;
    }
}

async fn next_event(
    rx: &mut broadcast::Receiver<Arc<Event>>,
    name: &str,
    within: Duration,
) -> Option<Arc<Event>> {
    let end = Instant::now() + within;
    loop {
        let left = end.checked_duration_since(Instant::now())?;
        match tokio::time::timeout(left, rx.recv()).await {
            Ok(Ok(e)) if e.name() == name => return Some(e),
            Ok(Ok(_)) | Ok(Err(RecvError::Lagged(_))) => continue,
            _ => return None,
        }
    }
}

fn selected(tracks: &[crate::models::TrackDto]) -> Vec<i64> {
    tracks.iter().filter(|t| t.selected).map(|t| t.id).collect()
}

macro_rules! rig {
    () => {
        match Rig::new().await {
            Some(r) => r,
            None => return,
        }
    };
}

// ------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn libmpv_is_found_and_reports_how_video_will_reach_the_screen() {
    let rig = rig!();
    let status = rig.player.status().await;
    assert!(status.available, "{status:?}");
    assert!(
        status
            .version
            .as_deref()
            .is_some_and(|v| v.starts_with("mpv")),
        "{status:?}"
    );
    assert!(
        status
            .library_path
            .as_deref()
            .is_some_and(|p| p.contains("mpv")),
        "{status:?}"
    );
    assert_eq!(status.surface, "headless");
    assert!(status.reason.is_none() && status.install_hint.is_none());

    // the shell reports its surface; until then an embedded player has none
    let embedded = Rig::with(PlayerConfig {
        embedded: true,
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(embedded.player.status().await.surface, "none");
    // ... and it says so, instead of starting a film that has no window to appear in
    embedded
        .player
        .set_surface(false, Some("OpenGL could not start: no context".into()));
    let ep = embedded.episode(1, 1).await;
    let err = embedded.player.open(ep, None).await.unwrap_err();
    assert_eq!(err.code(), "playback");
    assert!(
        err.to_string().contains("video window") && err.to_string().contains("no context"),
        "{err}"
    );
    assert_eq!(embedded.player.snapshot().state, PlaybackState::Idle);
    embedded.player.set_surface(true, Some("OpenGL 4.5".into()));
    let s = embedded.player.status().await;
    assert_eq!(
        (s.surface.as_str(), s.surface_note.as_deref()),
        ("native", Some("OpenGL 4.5"))
    );
    embedded.end().await;
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_episode_plays_and_the_interface_hears_about_it() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    let mut rx = rig.events.subscribe();
    let snap = rig.player.open(ep, None).await.unwrap();
    assert_eq!(snap.state, PlaybackState::Playing, "{snap:#?}");
    assert_eq!(snap.episode_id, Some(ep));
    assert_eq!(snap.media_id, Some(rig.media));
    assert_eq!(snap.media_title.as_deref(), Some("Night Shift"));
    assert_eq!(snap.episode_label.as_deref(), Some("S01E01"));
    assert_eq!(snap.file_name.as_deref(), Some("S01E01.mkv"));
    assert!(snap.error.is_none() && snap.resumed_from.is_none());

    let moving = rig.until("the picture to run", |s| s.position > 0.6).await;
    let duration = moving.duration.expect("the duration is known");
    assert!((duration - 30.0).abs() < 0.5, "{duration}");
    assert!(moving.seekable);
    assert_eq!(moving.speed, 1.0);

    // the load announced the state; from now on only the position moves
    let mut saw_playing = false;
    while let Ok(e) = rx.try_recv() {
        saw_playing |= e.name() == "player-state" && e.payload()["state"] == "playing";
    }
    assert!(saw_playing, "no playing state was announced");
    let mut later = rig.events.subscribe();
    let mut states = 0;
    let end = Instant::now() + Duration::from_secs(2);
    while next_event(
        &mut later,
        "player-state",
        end.saturating_duration_since(Instant::now()),
    )
    .await
    .is_some()
    {
        states += 1;
    }
    assert!(
        (3..=12).contains(&states),
        "position updates must be throttled to about four a second, got {states} in 2 s"
    );
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transport_commands_take_effect() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("playback", |s| s.position > 0.3).await;

    rig.command(PlayerCommand::Pause).await;
    let paused = rig
        .until("pause", |s| s.state == PlaybackState::Paused)
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        (rig.player.snapshot().position - paused.position).abs() < 0.15,
        "the picture kept moving while paused"
    );

    rig.command(PlayerCommand::SeekAbsolute { seconds: 20.0 })
        .await;
    let at = rig
        .until("the seek", |s| s.position >= 19.9 && s.position < 22.0)
        .await;
    assert_eq!(at.state, PlaybackState::Paused, "seeking does not resume");
    rig.command(PlayerCommand::SeekRelative { seconds: -5.0 })
        .await;
    rig.until("the relative seek", |s| (14.8..16.5).contains(&s.position))
        .await;
    rig.command(PlayerCommand::SeekPercent { percent: 50.0 })
        .await;
    rig.until("the seek to the middle", |s| {
        (14.5..16.5).contains(&s.position)
    })
    .await;

    rig.command(PlayerCommand::Resume).await;
    rig.until("resume", |s| s.state == PlaybackState::Playing)
        .await;
    rig.command(PlayerCommand::Toggle).await;
    rig.until("toggle", |s| s.state == PlaybackState::Paused)
        .await;

    let s = rig.command(PlayerCommand::SetVolume { volume: 55.0 }).await;
    assert_eq!(s.volume, 55.0);
    rig.until("volume", |s| s.volume == 55.0).await;
    let s = rig
        .command(PlayerCommand::SetVolume { volume: 400.0 })
        .await;
    assert_eq!(s.volume, 130.0, "volume is capped");
    assert!(
        rig.command(PlayerCommand::SetMuted { muted: true })
            .await
            .muted
    );
    rig.until("mute", |s| s.muted).await;
    let s = rig.command(PlayerCommand::SetSpeed { speed: 2.0 }).await;
    assert_eq!(s.speed, 2.0);
    rig.until("speed", |s| s.speed == 2.0).await;
    assert_eq!(
        rig.command(PlayerCommand::SetSpeed { speed: 99.0 })
            .await
            .speed,
        4.0
    );

    assert_eq!(
        rig.command(PlayerCommand::SetAspect {
            aspect: "16:9".into()
        })
        .await
        .video_aspect,
        "16:9"
    );
    assert_eq!(
        rig.command(PlayerCommand::SetAspect {
            aspect: "fill".into()
        })
        .await
        .video_aspect,
        "fill"
    );
    assert_eq!(
        rig.command(PlayerCommand::SetAspect {
            aspect: "auto".into()
        })
        .await
        .video_aspect,
        "auto"
    );
    let err = rig
        .player
        .command(PlayerCommand::SetAspect {
            aspect: "wide".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_input");

    rig.command(PlayerCommand::SubtitleDelay { seconds: 0.5 })
        .await;
    let s = rig
        .until("the subtitle delay", |s| s.subtitle_delay == 0.5)
        .await;
    assert_eq!(s.subtitle_delay, 0.5);

    // A frame step asks libmpv to play one frame and pause again. With the headless output these tests use, libmpv
    // lets about one request in ten go by when it comes right after the seeks above (measured: 4 of 40 runs, and the
    // same on the December 16 code, so it is libmpv's own timing and not something a feature changed). The key is
    // pressed again, as a person would, and the second press always took effect in those runs.
    let before = rig.player.snapshot().position;
    for press in 1..=6 {
        rig.command(PlayerCommand::FrameStep).await;
        let end = Instant::now() + Duration::from_secs(3);
        while rig.player.snapshot().position <= before && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if rig.player.snapshot().position > before {
            break;
        }
        assert!(press < 6, "six frame steps in a row moved nothing");
    }
    rig.until("a frame step", |s| s.position > before).await;
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tracks_are_listed_and_can_be_switched() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    let snap = rig.player.open(ep, Some(0.0)).await.unwrap();
    let snap = if snap.audio_tracks.is_empty() {
        rig.until("the track list", |s| !s.audio_tracks.is_empty())
            .await
    } else {
        snap
    };
    let langs: Vec<_> = snap
        .audio_tracks
        .iter()
        .map(|t| t.lang.clone().unwrap_or_default())
        .collect();
    assert_eq!(langs, ["eng", "jpn"], "{snap:#?}");
    assert_eq!(snap.subtitle_tracks.len(), 1, "{snap:#?}");
    assert_eq!(snap.subtitle_tracks[0].lang.as_deref(), Some("eng"));
    assert_eq!(selected(&snap.audio_tracks), [snap.audio_tracks[0].id]);
    assert_eq!(
        selected(&snap.subtitle_tracks).len(),
        1,
        "subtitles are on by default (eng is preferred)"
    );

    let jpn = snap.audio_tracks[1].id;
    rig.command(PlayerCommand::SetAudio { id: Some(jpn) }).await;
    rig.until("the audio switch", |s| selected(&s.audio_tracks) == [jpn])
        .await;
    rig.command(PlayerCommand::SetSubtitle { id: None }).await;
    rig.until("subtitles off", |s| selected(&s.subtitle_tracks).is_empty())
        .await;
    let sub = snap.subtitle_tracks[0].id;
    rig.command(PlayerCommand::SetSubtitle { id: Some(sub) })
        .await;
    rig.until("subtitles on", |s| selected(&s.subtitle_tracks) == [sub])
        .await;
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn progress_is_saved_while_playing_and_when_stopped() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    let mut rx = rig.events.subscribe();
    rig.player.open(ep, Some(0.0)).await.unwrap();

    // nothing is written for the first seconds: opening a file is not watching it
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        watch::progress_of(&rig.db, ep)
            .await
            .unwrap()
            .position_seconds,
        0.0
    );

    // the periodic save (every five seconds of playing) picks the position up by itself
    let end = Instant::now() + Duration::from_secs(12);
    let saved = loop {
        let p = watch::progress_of(&rig.db, ep).await.unwrap();
        if p.position_seconds >= 5.0 {
            break p;
        }
        assert!(Instant::now() < end, "no periodic save happened");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(!saved.watched);
    assert!((saved.duration_seconds.unwrap() - 30.0).abs() < 0.5);

    // seeking and stopping saves the new position
    rig.command(PlayerCommand::SeekAbsolute { seconds: 14.0 })
        .await;
    rig.until("the seek", |s| s.position >= 13.9).await;
    let stopped = rig.player.stop().await.unwrap();
    assert_eq!(stopped.state, PlaybackState::Idle);
    assert_eq!(stopped.episode_id, None);
    let p = watch::progress_of(&rig.db, ep).await.unwrap();
    assert!((14.0..16.5).contains(&p.position_seconds), "{p:?}");
    assert!(!p.watched);
    let history: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM watch_history WHERE episode_id = ?")
            .bind(ep)
            .fetch_one(rig.db.pool())
            .await
            .unwrap();
    assert_eq!(history, 1, "one viewing is one history entry");
    let change = next_event(&mut rx, "library-changed", Duration::from_secs(1))
        .await
        .expect("the library is told");
    assert_eq!(change.payload()["reason"], "watch");
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn passing_the_watched_threshold_marks_the_episode_watched_at_once() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("playback", |s| s.position > 0.3).await;
    let mut rx = rig.events.subscribe();
    // 28 of 30 seconds is past the default 90 %
    rig.command(PlayerCommand::SeekAbsolute { seconds: 28.0 })
        .await;
    rig.until("the seek", |s| s.position >= 27.9).await;
    rig.command(PlayerCommand::Pause).await;
    let end = Instant::now() + WAIT;
    loop {
        if watch::progress_of(&rig.db, ep).await.unwrap().watched {
            break;
        }
        assert!(Instant::now() < end, "the episode never became watched");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let changed = next_event(&mut rx, "library-changed", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(changed.payload()["reason"], "watch");
    assert_eq!(changed.payload()["mediaIds"], json!([rig.media]));

    // a stricter threshold is honoured
    let ep2 = rig.episode(1, 2).await;
    rig.settings
        .update(json!({"player": {"watchedThresholdPercent": 100}}))
        .await
        .unwrap();
    rig.player.open(ep2, Some(0.0)).await.unwrap();
    rig.command(PlayerCommand::SeekAbsolute { seconds: 25.0 })
        .await;
    rig.until("the seek", |s| s.position >= 24.9).await;
    rig.player.stop().await.unwrap();
    assert!(!watch::progress_of(&rig.db, ep2).await.unwrap().watched);
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playing_to_the_end_completes_the_episode_and_offers_the_next() {
    let rig = rig!();
    let ep1 = rig.episode(1, 1).await;
    let ep2 = rig.episode(1, 2).await;
    let mut rx = rig.events.subscribe();
    rig.player.open(ep1, Some(0.0)).await.unwrap();
    rig.until("playback", |s| s.position > 0.3).await;
    rig.command(PlayerCommand::SeekAbsolute { seconds: 28.2 })
        .await;

    let ended = next_event(&mut rx, "player-ended", Duration::from_secs(15))
        .await
        .expect("the end is announced");
    let p = ended.payload();
    assert_eq!(p["episodeId"], ep1);
    assert_eq!(p["mediaId"], rig.media);
    assert_eq!(p["completed"], true);
    assert_eq!(p["next"]["episodeId"], ep2);

    let snap = rig.player.snapshot();
    assert_eq!(snap.state, PlaybackState::Ended);
    let progress = watch::progress_of(&rig.db, ep1).await.unwrap();
    assert!(progress.watched);
    assert_eq!(
        progress.position_seconds, 0.0,
        "a finished episode starts over next time"
    );
    assert_eq!(progress.play_count, 1);
    let (n, completed): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(MAX(completed), 0) FROM watch_history WHERE episode_id = ?",
    )
    .bind(ep1)
    .fetch_one(rig.db.pool())
    .await
    .unwrap();
    assert_eq!((n, completed), (1, 1));

    // the end of one episode does not make the next one "watched" or started
    assert!(!watch::progress_of(&rig.db, ep2).await.unwrap().watched);
    // and the next episode really plays when asked for
    let next = rig.player.open(ep2, None).await.unwrap();
    assert_eq!(next.state, PlaybackState::Playing);
    assert_eq!(next.episode_label.as_deref(), Some("S01E02"));
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playback_resumes_where_the_viewer_stopped_unless_told_otherwise() {
    let rig = rig!();
    let resume = rig.episode(1, 1).await;
    rig.saved(resume, 18.0, 30.0, false).await;
    let snap = rig.player.open(resume, None).await.unwrap();
    assert_eq!(snap.resumed_from, Some(18.0));
    let at = rig
        .until("the resumed picture", |s| s.position >= 17.9)
        .await;
    assert!(at.position < 21.0, "{}", at.position);

    // asking for the start overrides it
    let snap = rig.player.open(resume, Some(0.0)).await.unwrap();
    assert_eq!(snap.resumed_from, None);
    assert!(rig.player.snapshot().position < 3.0);
    // an explicit position is honoured too
    rig.player.open(resume, Some(20.0)).await.unwrap();
    rig.until("the explicit start", |s| s.position >= 19.9)
        .await;

    // the setting can be turned off
    let off = rig.episode(1, 2).await;
    rig.saved(off, 18.0, 30.0, false).await;
    rig.settings
        .update(json!({"player": {"resumePlayback": false}}))
        .await
        .unwrap();
    let snap = rig.player.open(off, None).await.unwrap();
    assert_eq!(snap.resumed_from, None);
    assert!(rig.player.snapshot().position < 3.0);
    rig.settings
        .update(json!({"player": {"resumePlayback": true}}))
        .await
        .unwrap();

    // watched, almost finished and barely started episodes begin at the start
    for (number, position, watched) in [(3, 18.0, true), (4, 28.0, false), (5, 8.0, false)] {
        let ep = rig.episode(1, number).await;
        rig.saved(ep, position, 30.0, watched).await;
        let snap = rig.player.open(ep, None).await.unwrap();
        assert_eq!(snap.resumed_from, None, "episode {number}");
        assert!(rig.player.snapshot().position < 3.0, "episode {number}");
    }
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn switching_episodes_saves_the_first_and_finds_its_neighbours() {
    let rig = rig!();
    let ep1 = rig.episode(1, 1).await;
    let ep2 = rig.episode(1, 2).await;
    let special = rig.episode(0, 1).await;
    let snap = rig.player.open(ep1, Some(0.0)).await.unwrap();
    assert!(!snap.has_previous && snap.has_next);
    assert_eq!(
        snap.next.as_ref().map(|e| e.episode_id),
        Some(ep2),
        "specials are not 'next'"
    );
    assert_eq!(snap.previous, None);

    rig.command(PlayerCommand::SeekAbsolute { seconds: 18.0 })
        .await;
    rig.until("the seek", |s| s.position >= 17.9).await;
    let next = rig.command(PlayerCommand::Next).await;
    assert_eq!(next.episode_id, Some(ep2));
    assert_eq!(next.episode_label.as_deref(), Some("S01E02"));
    assert!(next.has_previous && !next.has_next);
    assert_eq!(next.previous.as_ref().map(|e| e.episode_id), Some(ep1));
    let saved = watch::progress_of(&rig.db, ep1).await.unwrap();
    assert!((18.0..20.5).contains(&saved.position_seconds), "{saved:?}");

    let err = rig.player.command(PlayerCommand::Next).await.unwrap_err();
    assert_eq!(
        err.code(),
        "playback",
        "there is nothing after the last episode"
    );

    let back = rig.command(PlayerCommand::Previous).await;
    assert_eq!(back.episode_id, Some(ep1));
    assert!(
        back.resumed_from.is_some_and(|p| (18.0..20.5).contains(&p)),
        "{back:#?}"
    );

    // inside the specials there are no neighbours outside them
    let sp = rig.player.open(special, Some(0.0)).await.unwrap();
    assert_eq!(sp.episode_label.as_deref(), Some("E01"));
    assert!(!sp.has_next && !sp.has_previous);
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_snapshot_knows_where_the_episode_sits_and_which_pictures_may_stand_for_it() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    // the pictures as the artwork cache holds them: the episode's still, the season's poster, the series'
    // poster (its file was evicted, its address is still good) and backdrop (never fetched)
    let now = crate::util::now_secs();
    for (key, remote, status) in [
        (
            "k-still",
            "https://image.tmdb.org/t/p/w300/still.jpg",
            "ready",
        ),
        (
            "k-season",
            "https://image.tmdb.org/t/p/w500/season.jpg",
            "ready",
        ),
        (
            "k-poster",
            "https://image.tmdb.org/t/p/w500/poster.jpg",
            "evicted",
        ),
        (
            "k-back",
            "https://image.tmdb.org/t/p/w1280/backdrop.jpg",
            "pending",
        ),
    ] {
        sqlx::query(
            "INSERT INTO artwork_cache(cache_key, provider, kind, variant, remote, status, created_at)
             VALUES (?, 'tmdb', 'x', 'w', ?, ?, ?)",
        )
        .bind(key)
        .bind(remote)
        .bind(status)
        .bind(now)
        .execute(rig.db.pool())
        .await
        .unwrap();
    }
    sqlx::query("UPDATE episodes SET still_cache_key = 'k-still' WHERE id = ?")
        .bind(ep)
        .execute(rig.db.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO seasons(media_item_id, season_number, poster_cache_key, created_at, updated_at)
         VALUES (?, 1, 'k-season', ?, ?)",
    )
    .bind(rig.media)
    .bind(now)
    .bind(now)
    .execute(rig.db.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE media_items SET poster_cache_key = 'k-poster', backdrop_cache_key = 'k-back' WHERE id = ?")
        .bind(rig.media)
        .execute(rig.db.pool())
        .await
        .unwrap();

    let snap = rig.player.open(ep, None).await.unwrap();
    let facts = snap.presence.clone().expect("what the profile may say");
    assert_eq!((facts.season, facts.episode), (Some(1), Some(1)));
    assert_eq!(facts.year, Some(2021));
    assert!(!facts.anime);
    assert_eq!(
        facts.pictures,
        vec![
            "https://image.tmdb.org/t/p/w300/still.jpg",
            "https://image.tmdb.org/t/p/w500/season.jpg",
            "https://image.tmdb.org/t/p/w500/poster.jpg",
        ],
        "the episode's own still first, then the season's poster, then the series'; a picture that was never fetched is not listed"
    );
    // the page is told none of it
    let wire = serde_json::to_value(&snap).unwrap();
    assert!(wire.get("presence").is_none(), "{wire}");
    assert!(!wire.to_string().contains("tmdb"), "{wire}");

    // a film has no season and no episode, and an anime film says so
    for (title, year, category, anime) in [
        ("A Quiet Film", 2019, Category::Movie, false),
        ("A Quiet Anime Film", 2016, Category::AnimeMovie, true),
    ] {
        let film = testutil::media(&rig.db, title, Some(year), category).await;
        let id = testutil::episode(&rig.db, film, 1, 1, false).await;
        let path = rig.dir.path().join(format!("{year}.mkv"));
        std::fs::copy(&rig.clips.rich, &path).unwrap();
        rig.point_at(id, &path, &format!("{year}.mkv")).await;
        let snap = rig.player.open(id, None).await.unwrap();
        assert_eq!(snap.media_title.as_deref(), Some(title));
        assert!(snap.episode_label.is_none(), "{snap:#?}");
        let facts = snap.presence.clone().expect("what the profile may say");
        assert_eq!((facts.season, facts.episode), (None, None), "{title}");
        assert_eq!(
            (facts.year, facts.anime),
            (Some(year as i32), anime),
            "{title}"
        );
        assert!(
            facts.pictures.is_empty(),
            "no artwork rows, no pictures: {facts:?}"
        );
    }
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_cannot_be_played_is_explained_and_changes_nothing() {
    let rig = rig!();
    // not in the library
    let err = rig.player.open(987_654, None).await.unwrap_err();
    assert_eq!(err.code(), "not_found");

    // known to the metadata but without a file
    let ghost = testutil::provider_episode(&rig.db, rig.media, 1, 9, "Never Downloaded").await;
    let err = rig.player.open(ghost, None).await.unwrap_err();
    assert_eq!(err.code(), "playback");
    assert!(err.to_string().contains("no file"), "{err}");

    // a file that disappeared since the last scan
    let gone = testutil::episode(&rig.db, rig.media, 1, 2, false).await;
    rig.point_at(gone, &rig.dir.path().join("missing.mkv"), "missing.mkv")
        .await;
    let err = rig.player.open(gone, None).await.unwrap_err();
    assert!(matches!(err, NoirError::Playback(_)));
    assert!(
        err.to_string()
            .contains("missing.mkv is not at its saved location"),
        "{err}"
    );
    assert_eq!(rig.player.snapshot().state, PlaybackState::Idle);

    // a file that is not a video
    let bad = rig.dir.path().join("broken.mkv");
    std::fs::write(&bad, b"this is certainly not matroska").unwrap();
    let broken = testutil::episode(&rig.db, rig.media, 1, 3, false).await;
    rig.point_at(broken, &bad, "broken.mkv").await;
    let snap = rig.player.open(broken, None).await.unwrap();
    assert_eq!(snap.state, PlaybackState::Error, "{snap:#?}");
    let message = snap.error.expect("the viewer is told what happened");
    assert!(message.contains("could not be played"), "{message}");
    let progress = watch::progress_of(&rig.db, broken).await.unwrap();
    assert_eq!((progress.position_seconds, progress.watched), (0.0, false));

    // and playing something good afterwards works
    let ok = rig.episode(1, 4).await;
    assert_eq!(
        rig.player.open(ok, None).await.unwrap().state,
        PlaybackState::Playing
    );
    assert!(rig.player.snapshot().error.is_none());
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_volume_is_remembered_and_idle_commands_are_refused() {
    let rig = rig!();
    let err = rig.player.command(PlayerCommand::Pause).await.unwrap_err();
    assert_eq!(err.code(), "playback");
    assert!(err.to_string().contains("Nothing is playing"), "{err}");

    let ep = rig.episode_from(1, 1, &rig.clips.short).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.command(PlayerCommand::SetVolume { volume: 40.0 }).await;
    rig.command(PlayerCommand::SetMuted { muted: true }).await;
    rig.player.stop().await.unwrap();
    let s = rig.settings.get();
    assert_eq!((s.player.volume, s.player.muted), (40, true));

    // the next file starts at the remembered level
    let next = rig.player.open(ep, Some(0.0)).await.unwrap();
    assert_eq!((next.volume, next.muted), (40.0, true));
    let err = rig.player.stop().await.map(|s| s.state);
    assert_eq!(err.unwrap(), PlaybackState::Idle);
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutting_down_saves_the_position_and_refuses_new_work() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.command(PlayerCommand::SeekAbsolute { seconds: 16.0 })
        .await;
    rig.until("the seek", |s| s.position >= 15.9).await;
    rig.player.shutdown().await;
    let p = watch::progress_of(&rig.db, ep).await.unwrap();
    assert!((16.0..18.5).contains(&p.position_seconds), "{p:?}");
    let err = rig.player.open(ep, None).await.unwrap_err();
    assert_eq!(err.code(), "mpv_unavailable");
}

/// A misspelt option is skipped by libmpv without a word (`load-console` was one: the option is
/// called `load-osd-console`, and a Lua console started with every player). Every option the
/// player sets itself must therefore be one this libmpv knows, and the settings it applies per
/// film must be accepted too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_option_the_player_sets_is_one_libmpv_accepts() {
    for embedded in [false, true] {
        let Some(rig) = Rig::with(PlayerConfig {
            embedded,
            ..Default::default()
        })
        .await
        else {
            return;
        };
        let mpv = rig.player.ensure().expect("libmpv starts");
        assert!(
            mpv.rejected_options().is_empty(),
            "libmpv refused start-up options (embedded: {embedded}): {:?}",
            mpv.rejected_options()
        );
        // what is applied each time a film opens, with the default settings
        let settings = rig.settings.get();
        for hwdec in ["no", settings.player.hardware_decoding.as_str()] {
            let mut s = settings.clone();
            s.player.hardware_decoding = hwdec.to_string();
            let refused =
                super::service::apply_settings(&mpv, &s, super::service::Decoding::Hardware);
            assert!(
                refused.is_empty(),
                "libmpv refused settings (hwdec {hwdec}): {refused:?}"
            );
        }
        rig.end().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_render_api_draws_real_video_frames() {
    let Some(rig) = Rig::with(PlayerConfig {
        embedded: true,
        ..Default::default()
    })
    .await
    else {
        return;
    };
    let mpv = rig.player.ensure().expect("libmpv starts");
    let mut ctx = RenderContext::software(&mpv).expect("a software render context");
    // this test is the window: it owns the surface mpv draws into
    rig.player.set_surface(true, Some("software".into()));
    let updates = Arc::new(AtomicUsize::new(0));
    let counter = updates.clone();
    ctx.on_update(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(2.0)).await.unwrap();

    // draw the way a window does: whenever mpv says a frame is ready
    let (w, h) = (320usize, 180usize);
    let mut pixels = vec![0u8; w * h * 4];
    let end = Instant::now() + Duration::from_secs(10);
    let mut drawn = 0;
    let mut colours = 0;
    while Instant::now() < end && colours < 24 {
        if ctx.frame_ready() {
            ctx.render_software(w, h, w * 4, &mut pixels)
                .expect("a frame is drawn");
            drawn += 1;
            let mut seen = std::collections::HashSet::new();
            for px in pixels.chunks_exact(4) {
                seen.insert([px[0], px[1], px[2]]);
            }
            colours = seen.len();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        updates.load(Ordering::SeqCst) > 0,
        "mpv never announced a frame"
    );
    assert!(drawn > 0, "no frame was ready");
    assert!(
        colours >= 24,
        "the frame holds {colours} colours: that is not the test picture"
    );
    assert!(
        ctx.render_software(w, h, w * 4 - 1, &mut pixels).is_err(),
        "a too narrow stride is refused"
    );
    assert!(
        ctx.render_software(w, h, w * 4, &mut pixels[..100])
            .is_err(),
        "a too small buffer is refused"
    );
    drop(ctx);
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_engine_exposes_the_player_commands() {
    if clips().is_none() {
        return;
    }
    for name in [
        "player_status",
        "player_open",
        "player_command",
        "player_snapshot",
        "player_diagnostics",
        "player_stop",
    ] {
        assert!(crate::COMMANDS.contains(&name), "{name} is not a command");
    }
    let base = tempfile::tempdir().unwrap();
    let mut config = EngineConfig::new(AppPaths::under(base.path()), "9.9.9-test");
    config.endpoints = Some(dead_endpoints());
    config.http = Some(fast_http());
    config.start_workers = false;
    config.load_dotenv = false;
    config.use_environment = false;
    config.paths.ensure_dirs().unwrap();
    let engine = Engine::start_with_db(config, Db::open_in_memory().await.unwrap())
        .await
        .unwrap();

    let status = engine
        .dispatch("player_status", serde_json::Value::Null)
        .await
        .unwrap();
    assert_eq!(status["available"], true);
    assert_eq!(status["surface"], "headless");
    let err = engine
        .dispatch("player_open", json!({"episodeId": 42}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "not_found");
    let err = engine
        .dispatch("player_command", json!({"command": {"type": "pause"}}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "playback");
    let err = engine
        .dispatch("player_command", json!({"command": {"type": "levitate"}}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_input");
    let idle = engine
        .dispatch("player_snapshot", serde_json::Value::Null)
        .await
        .unwrap();
    assert_eq!(idle["state"], "idle");
    assert_eq!(idle["speed"], 1.0);
    assert_eq!(idle["videoAspect"], "auto");
    engine.shutdown().await;
}

// ------------------------------------------------------------------------------------------
// The picture of a page-drawn player (Windows): libmpv draws, the page fetches. These run the
// real libmpv, the real render thread and the real loopback server; the browser half is tested
// in a real browser engine (tests/stream).
// ------------------------------------------------------------------------------------------

/// A clip of the standard SMPTE colour bars: seven vertical bars across the top (grey, yellow, cyan,
/// green, magenta, red, blue), so that colour order, orientation and the picture's very content can be
/// told apart from any other picture.
fn bars_clip() -> PathBuf {
    let dir = clip_dir();
    let path = dir.join("bars.mp4");
    if path.metadata().map_or(0, |m| m.len()) > 1000 {
        return path;
    }
    std::fs::create_dir_all(&dir).unwrap();
    let tmp = dir.join(format!("bars-{}.mp4", std::process::id()));
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "smptebars=duration=20:size=640x360:rate=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=20:sample_rate=22050",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-crf",
        "16",
        "-pix_fmt",
        "yuv420p",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-colorspace",
        "bt709",
        "-c:a",
        "aac",
        "-b:a",
        "48k",
        "-shortest",
        tmp.to_str().unwrap(),
    ]);
    std::fs::rename(&tmp, &path).unwrap();
    path
}

/// A player the way the desktop shell sets one up on Windows: an embedded core whose software render
/// context belongs to a frame stream, and the stream reported to the player as its surface.
struct Streaming {
    rig: Rig,
    stream: FrameStream,
}

impl Streaming {
    async fn start(max_pixels: u32) -> Option<Streaming> {
        let rig = Rig::with(PlayerConfig {
            embedded: true,
            ..Default::default()
        })
        .await?;
        let mpv = rig.player.ensure().expect("libmpv starts");
        let ctx = RenderContext::software(&mpv).expect("a software render context");
        let stream =
            FrameStream::start(ctx, &StreamConfig { max_pixels }).expect("the stream starts");
        rig.player
            .set_stream_surface(stream.address(), stream.hub().clone(), Some("test".into()));
        Some(Streaming { rig, stream })
    }

    fn page(&self) -> FrameClient {
        let a = self.stream.address();
        FrameClient::new(&a.url, &a.token).expect("a client")
    }

    /// Fetches pictures of `w` x `h` until `done` accepts one (at most `within`).
    ///
    /// A page only hears of pictures newer than the last it had. A paused film draws nothing new, so a picture
    /// that is already the right one (a change that was drawn before this call began) would never come again:
    /// after a quiet second a fresh client asks, as a page that has just opened does, and is given the current
    /// picture.
    fn until(
        &self,
        page: &mut FrameClient,
        (w, h): (u32, u32),
        within: Duration,
        done: impl Fn(&Picture) -> bool,
    ) -> Picture {
        let end = Instant::now() + within;
        let mut last: Option<Picture> = None;
        let mut heard = Instant::now();
        while Instant::now() < end {
            if let Some(p) = page
                .fetch(w, h, Duration::from_millis(500))
                .expect("the server answers")
            {
                heard = Instant::now();
                if done(&p) {
                    return p;
                }
                last = Some(p);
            } else if heard.elapsed() >= Duration::from_secs(1) {
                *page = self.page();
                heard = Instant::now();
            }
        }
        match last {
            Some(p) => panic!(
                "no acceptable picture within {within:?}; the last was {}x{} with {} colours",
                p.width,
                p.height,
                p.colours()
            ),
            None => panic!("no picture at all within {within:?}"),
        }
    }

    async fn end(self) {
        // the render context must be freed before libmpv is destroyed, as the shell does at exit
        assert!(self.stream.stop(), "the render thread had already stopped");
        self.rig.end().await;
    }
}

/// `true` when the pixel is strongly red, green, blue as the three flags say (a bar of the test card is
/// 75 % of full intensity, so "strong" is anything above 110 and "weak" anything below 70).
fn looks_like(rgb: [u8; 3], strong: [bool; 3]) -> bool {
    rgb.iter()
        .zip(strong)
        .all(|(v, s)| if s { *v > 110 } else { *v < 70 })
}

/// The seven bars of the test card, left to right, as (red, green, blue) strength.
const BARS: [[bool; 3]; 7] = [
    [true, true, true],   // grey (75 %)
    [true, true, false],  // yellow
    [false, true, true],  // cyan
    [false, true, false], // green
    [true, false, true],  // magenta
    [true, false, false], // red
    [false, false, true], // blue
];

fn assert_bars(p: &Picture) {
    for (i, strong) in BARS.iter().enumerate() {
        let x = (p.width as f64 * (i as f64 + 0.5) / 7.0) as u32;
        let y = (p.height as f64 * 0.30) as u32;
        let rgb = p.rgb(x, y);
        assert!(
            looks_like(rgb, *strong),
            "bar {i} at ({x},{y}) is {rgb:?}, expected strong channels {strong:?} (red, green, blue): \
             the colours are in the wrong order, or this is not the test card"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_page_gets_the_real_picture_in_the_right_colours_and_orientation() {
    let Some(s) = Streaming::start(1920 * 1080).await else {
        return;
    };
    let ep = s.rig.episode_from(1, 1, &bars_clip()).await;
    let mut page = s.page();
    // the page asks for 640x360 pictures; mpv starts the film when the stream is listening
    let snap = s.rig.player.open(ep, Some(1.0)).await.unwrap();
    assert_eq!(snap.state, PlaybackState::Playing, "{snap:#?}");
    let first = s.until(&mut page, (640, 360), Duration::from_secs(10), |p| {
        p.colours() > 8
    });
    assert_eq!((first.width, first.height), (640, 360));
    assert_eq!(first.pixels.len(), 640 * 360 * 4);
    // red is red, left is left, top is top
    assert_bars(&first);
    // the picture moves on: more, different pictures keep coming while the film plays
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(first.seq);
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end && seen.len() < 20 {
        if let Some(p) = page.fetch(640, 360, Duration::from_millis(500)).unwrap() {
            assert_bars(&p);
            seen.insert(p.seq);
        }
    }
    assert!(
        seen.len() >= 20,
        "only {} pictures in 4 seconds",
        seen.len()
    );
    // the numbers say the same
    let stats = page.status().unwrap();
    assert!(stats["rendered"].as_u64().unwrap() >= 20, "{stats}");
    assert!(stats["served"].as_u64().unwrap() >= 20, "{stats}");
    assert_eq!(stats["renderErrors"], 0, "{stats}");
    assert_eq!(
        (stats["width"].as_u64(), stats["height"].as_u64()),
        (Some(640), Some(360))
    );
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_picture_follows_the_page_size_even_while_paused() {
    let Some(s) = Streaming::start(1920 * 1080).await else {
        return;
    };
    let ep = s.rig.episode_from(1, 1, &bars_clip()).await;
    let mut page = s.page();
    s.rig.player.open(ep, Some(2.0)).await.unwrap();
    s.until(&mut page, (320, 180), Duration::from_secs(10), |p| {
        p.colours() > 8
    });
    s.rig.command(PlayerCommand::Pause).await;
    s.rig
        .until("the pause", |snap| snap.state == PlaybackState::Paused)
        .await;
    // a window that is made larger or smaller, one after another, with nothing playing
    for (w, h) in [(480u32, 270u32), (1000, 300), (200, 400), (1280, 720)] {
        let p = s.until(&mut page, (w, h), Duration::from_secs(5), |p| {
            (p.width, p.height) == (w, h)
        });
        assert_eq!(p.pixels.len(), (w * h * 4) as usize);
        assert!(p.colours() > 8, "{w}x{h}: the paused picture is blank");
        // mpv keeps the film's own shape: the test card (16:9) is letterboxed in a shape that is not,
        // and the part of it that is drawn is still the card
        let rgb = p.rgb(p.width / 2, p.height / 2);
        assert!(rgb.iter().any(|c| *c > 0) || p.colours() > 8);
    }
    assert_eq!(s.rig.player.snapshot().state, PlaybackState::Paused);
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_size_beyond_the_limit_is_rendered_smaller_in_the_same_shape() {
    let Some(s) = Streaming::start(640 * 360).await else {
        return;
    };
    let ep = s.rig.episode_from(1, 1, &bars_clip()).await;
    let mut page = s.page();
    s.rig.player.open(ep, Some(1.0)).await.unwrap();
    // a 1920x1080 window gets a picture of 16:9 with no more than 640x360 pixels
    let p = s.until(&mut page, (1920, 1080), Duration::from_secs(10), |p| {
        p.colours() > 8
    });
    assert!(
        u64::from(p.width) * u64::from(p.height) <= 640 * 360,
        "{}x{}",
        p.width,
        p.height
    );
    assert!((f64::from(p.width) / f64::from(p.height) - 16.0 / 9.0).abs() < 0.02);
    assert_bars(&p);
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subtitles_are_drawn_into_the_picture_and_can_be_turned_off() {
    let Some(s) = Streaming::start(1920 * 1080).await else {
        return;
    };
    let ep = s.rig.episode(1, 1).await; // the rich clip: a subtitle line from 1 s to 5 s
    let mut page = s.page();
    s.rig.player.open(ep, Some(2.0)).await.unwrap();
    s.rig.command(PlayerCommand::Pause).await;
    s.rig
        .until("the pause", |snap| snap.state == PlaybackState::Paused)
        .await;
    let size = (640, 360);
    // the subtitle track is selected by default: text is in the lower part of the picture
    s.until(&mut page, size, Duration::from_secs(10), |p| {
        p.colours() > 8
    });
    s.rig
        .command(PlayerCommand::SetSubtitle { id: Some(1) })
        .await;
    let with_text = s.until(&mut page, size, Duration::from_secs(5), |p| {
        bright_pixels(p) > 100
    });
    s.rig.command(PlayerCommand::SetSubtitle { id: None }).await;
    let without = s.until(&mut page, size, Duration::from_secs(5), |p| {
        bright_pixels(p) < bright_pixels(&with_text)
    });
    assert!(
        bright_pixels(&with_text) > bright_pixels(&without) + 50,
        "subtitles on: {} bright pixels in the lower part, off: {}",
        bright_pixels(&with_text),
        bright_pixels(&without)
    );
    s.end().await;
}

/// White-ish pixels in the lower fifth of the picture: where a subtitle is drawn.
fn bright_pixels(p: &Picture) -> usize {
    let from = p.height * 4 / 5;
    let mut n = 0;
    for y in from..p.height {
        for x in 0..p.width {
            let rgb = p.rgb(x, y);
            if rgb.iter().all(|c| *c > 200) {
                n += 1;
            }
        }
    }
    n
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playback_does_not_stall_when_the_page_never_asks_for_a_picture() {
    let Some(s) = Streaming::start(1920 * 1080).await else {
        return;
    };
    let ep = s.rig.episode(1, 1).await;
    s.rig.player.open(ep, Some(0.0)).await.unwrap();
    // nobody fetches anything for a while: the film must still run (a black picture is bad enough,
    // a frozen film would be worse), and the server must say that pictures were due and unasked
    s.rig
        .until("the film to run for two seconds", |snap| {
            snap.position > 2.0
        })
        .await;
    let stats = s.stream.hub().read();
    assert!(stats.unasked > 10, "{stats:?}");
    assert_eq!(
        stats.rendered, 0,
        "nothing should be drawn for nobody: {stats:?}"
    );
    // and the first request starts the pictures at once
    let mut page = s.page();
    let p = s.until(&mut page, (320, 180), Duration::from_secs(5), |p| {
        p.colours() > 8
    });
    assert_eq!((p.width, p.height), (320, 180));
    s.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_player_reports_the_stream_as_its_surface_and_decodes_with_copy_back() {
    let Some(s) = Streaming::start(1920 * 1080).await else {
        return;
    };
    let status = s.rig.player.status().await;
    assert_eq!(status.surface, "stream");
    let info = status
        .stream
        .expect("the status carries the stream address");
    assert!(info.url.starts_with("http://127.0.0.1:"), "{}", info.url);
    assert_eq!(info.token.len(), 32);
    assert_eq!(info.url, s.stream.address().url);

    let ep = s.rig.episode(1, 1).await;
    let mut page = s.page();
    s.rig.player.open(ep, Some(1.0)).await.unwrap();
    s.until(&mut page, (320, 180), Duration::from_secs(10), |p| {
        p.colours() > 8
    });
    let d = s.rig.player.diagnostics(None, false).await;
    assert_eq!(d.surface, "stream");
    let stream = d.stream.expect("the statistics carry the stream's numbers");
    assert!(stream.rendered > 0 && stream.served > 0, "{stream:?}");
    // hardware decoding is never read straight back from the graphics chip into a frame that is
    // drawn in memory: whatever the setting, the form libmpv was given is a copy-back one or `no`
    let video = d.video.expect("a film is open");
    assert!(
        video.hwdec_requested == "no" || video.hwdec_requested.contains("copy"),
        "{video:?}"
    );
    s.end().await;
}

#[test]
fn hardware_decoding_settings_map_to_their_copy_back_forms() {
    use super::service::copy_back_choices as choices;
    assert_eq!(choices("no"), ["no"]);
    assert_eq!(choices("auto-safe"), ["auto-copy-safe", "auto-copy"]);
    assert_eq!(choices("auto"), ["auto-copy"]);
    assert_eq!(choices("auto-copy"), ["auto-copy"]);
    assert_eq!(choices("d3d11va"), ["d3d11va-copy"]);
    assert_eq!(choices("dxva2"), ["dxva2-copy"]);
    assert_eq!(choices("nvdec"), ["nvdec-copy"]);
    assert_eq!(choices("vaapi-copy"), ["vaapi-copy"]);
    // nothing NOIR does not offer is guessed at
    assert_eq!(choices("rm -rf /"), ["no"]);
    assert_eq!(choices(""), ["no"]);
}

// ------------------------------------------------------------------------------------------
// Pictures of the film
// ------------------------------------------------------------------------------------------

/// Width and height from a PNG's header, after checking it is one.
fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "not a PNG");
    let be = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (be(16), be(20))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_capture_pauses_on_the_frame_and_saves_exactly_that_picture() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    // 2.5 s in: the subtitle track has a line on screen from 1 s to 5 s
    rig.until("the film to run", |s| s.position > 2.5).await;

    let shot = rig.player.capture_frame().await.unwrap();
    assert!(shot.was_playing, "{shot:?}");
    assert_eq!((shot.width, shot.height), (160, 90), "the film's own size");
    assert_eq!(shot.format, "png");
    assert!(
        shot.suggested_name
            .starts_with("Night Shift - S01E01 - 00-00-0")
            && shot.suggested_name.ends_with(".png"),
        "{}",
        shot.suggested_name
    );
    assert_eq!(
        shot.directory, "",
        "nothing saved yet: no remembered folder"
    );

    // the film stopped where the picture is, and stays there
    let paused = rig
        .until("the film to be paused", |s| {
            s.state == PlaybackState::Paused
        })
        .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let later = rig.player.snapshot();
    assert_eq!(later.state, PlaybackState::Paused);
    assert!(
        (later.position - paused.position).abs() < 0.001,
        "the clock moved while paused: {} -> {}",
        paused.position,
        later.position
    );
    assert!(
        (shot.position - later.position).abs() < 0.05,
        "the capture is of {} s, the film stopped at {} s",
        shot.position,
        later.position
    );

    // the engine holds one PNG of the film's size, and nothing else
    let held = rig.held_pictures();
    assert_eq!(held.len(), 1, "{held:?}");
    let png = std::fs::read(&held[0]).unwrap();
    assert_eq!(png_size(&png), (160, 90));

    // saving: the same bytes arrive at the place chosen, the engine's copy is gone, the film plays on
    let folder = rig.dir.path().join("Pictures");
    std::fs::create_dir(&folder).unwrap();
    let dest = folder.join("frame.png");
    let out = rig
        .player
        .finish_capture(&shot.token, Some(dest.to_str().unwrap()))
        .await
        .unwrap();
    assert!(out.saved && out.resumed, "{out:?}");
    assert_eq!(out.path, dest.to_string_lossy());
    assert_eq!(out.file_name, "frame.png");
    assert_eq!(out.bytes, png.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), png);
    assert!(rig.held_pictures().is_empty());
    assert_eq!(
        rig.settings.get().screenshot.last_directory,
        folder.to_string_lossy(),
        "the folder is remembered for the next Save dialog"
    );
    let playing = rig
        .until("the film to play on", |s| {
            s.state == PlaybackState::Playing && s.position > paused.position + 0.5
        })
        .await;
    assert!(playing.error.is_none());
    // the next capture offers the remembered folder
    let again = rig.player.capture_frame().await.unwrap();
    assert_eq!(again.directory, folder.to_string_lossy());
    rig.player.finish_capture(&again.token, None).await.unwrap();
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_the_dialog_resumes_the_film_and_leaves_nothing_behind() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("the film to run", |s| s.position > 1.0).await;
    let shot = rig.player.capture_frame().await.unwrap();
    assert_eq!(rig.held_pictures().len(), 1);
    let stopped_at = rig
        .until("a pause", |s| s.state == PlaybackState::Paused)
        .await
        .position;

    let out = rig.player.finish_capture(&shot.token, None).await.unwrap();
    assert!(!out.saved && out.resumed, "{out:?}");
    assert!(out.path.is_empty() && out.file_name.is_empty() && out.bytes == 0);
    assert!(rig.held_pictures().is_empty());
    rig.until("the film to play on", |s| {
        s.state == PlaybackState::Playing && s.position > stopped_at + 0.5
    })
    .await;
    // the same capture cannot be finished twice
    let err = rig
        .player
        .finish_capture(&shot.token, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no longer waiting"), "{err}");
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_film_that_was_already_paused_stays_paused() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("the film to run", |s| s.position > 1.0).await;
    rig.command(PlayerCommand::Pause).await;
    rig.until("a pause", |s| s.state == PlaybackState::Paused)
        .await;

    let shot = rig.player.capture_frame().await.unwrap();
    assert!(!shot.was_playing);
    let dest = rig.dir.path().join("p.png");
    let out = rig
        .player
        .finish_capture(&shot.token, Some(dest.to_str().unwrap()))
        .await
        .unwrap();
    assert!(out.saved && !out.resumed, "{out:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(rig.player.snapshot().state, PlaybackState::Paused);
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_picture_is_the_film_alone_without_subtitles_and_the_reported_time_names_its_frame() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    let snap = rig.until("the film to run", |s| s.position > 0.5).await;
    let sub = snap
        .subtitle_tracks
        .iter()
        .find(|t| t.selected)
        .expect("the subtitle track is on by default")
        .id;

    // 3 s in, exactly, paused: the line "First line." is on screen (1 s to 5 s)
    rig.command(PlayerCommand::SeekAbsolute { seconds: 3.0 })
        .await;
    rig.command(PlayerCommand::Pause).await;
    rig.until("the seek to land", |s| {
        s.state == PlaybackState::Paused && (s.position - 3.0).abs() < 0.05
    })
    .await;

    let with_subs = rig.player.capture_frame().await.unwrap();
    let a = std::fs::read(&rig.held_pictures()[0]).unwrap();
    rig.player
        .finish_capture(&with_subs.token, None)
        .await
        .unwrap();

    rig.command(PlayerCommand::SetSubtitle { id: None }).await;
    rig.until("the subtitles to go", |s| {
        !s.subtitle_tracks.iter().any(|t| t.selected)
    })
    .await;
    let without = rig.player.capture_frame().await.unwrap();
    let b = std::fs::read(&rig.held_pictures()[0]).unwrap();
    rig.player
        .finish_capture(&without.token, None)
        .await
        .unwrap();
    assert_eq!(
        a, b,
        "the picture with subtitles on is not the picture without: they were burned in"
    );
    rig.command(PlayerCommand::SetSubtitle { id: Some(sub) })
        .await;

    // a frame later is another picture; going back to the reported time gives the first one again
    rig.command(PlayerCommand::FrameStep).await;
    rig.command(PlayerCommand::FrameStep).await;
    rig.command(PlayerCommand::FrameStep).await;
    // stepping is libmpv's own work, not finished when the command returns
    rig.until("three frames to step", |s| {
        s.position > with_subs.position + 0.1
    })
    .await;
    let moved = rig.player.capture_frame().await.unwrap();
    let c = std::fs::read(&rig.held_pictures()[0]).unwrap();
    rig.player.finish_capture(&moved.token, None).await.unwrap();
    assert_ne!(a, c, "three frames later must be a different picture");
    assert!(
        moved.position > with_subs.position,
        "{moved:?} {with_subs:?}"
    );

    rig.command(PlayerCommand::SeekAbsolute {
        seconds: with_subs.position,
    })
    .await;
    rig.until("the seek back to land", |s| {
        (s.position - with_subs.position).abs() < 0.05
    })
    .await;
    let back = rig.player.capture_frame().await.unwrap();
    let d = std::fs::read(&rig.held_pictures()[0]).unwrap();
    rig.player.finish_capture(&back.token, None).await.unwrap();
    assert_eq!(
        a, d,
        "the reported time ({} s) is not the frame that was captured",
        with_subs.position
    );
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_to_capture_is_an_answer_not_a_hang() {
    let rig = rig!();
    let err = rig.player.capture_frame().await.unwrap_err();
    assert_eq!(err.code(), "playback");
    assert!(err.to_string().contains("Nothing is playing"), "{err}");
    assert!(rig.held_pictures().is_empty());
    let err = rig.player.finish_capture("nope", None).await.unwrap_err();
    assert!(err.to_string().contains("no longer waiting"), "{err}");
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_token_changes_nothing_and_a_second_capture_replaces_the_first() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("the film to run", |s| s.position > 1.0).await;
    let first = rig.player.capture_frame().await.unwrap();
    assert!(first.was_playing);

    let err = rig
        .player
        .finish_capture("not-the-token", None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no longer waiting"), "{err}");
    assert_eq!(
        rig.held_pictures().len(),
        1,
        "a stranger's token must not touch the picture"
    );

    // the first was never finished; the second takes its place and still owes the film its resuming
    let second = rig.player.capture_frame().await.unwrap();
    assert_ne!(first.token, second.token);
    assert!(
        second.was_playing,
        "the film had been playing before the first capture paused it"
    );
    assert_eq!(rig.held_pictures().len(), 1);
    assert!(rig.player.finish_capture(&first.token, None).await.is_err());
    let out = rig
        .player
        .finish_capture(&second.token, None)
        .await
        .unwrap();
    assert!(out.resumed);
    rig.until("the film to play", |s| s.state == PlaybackState::Playing)
        .await;
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_the_film_discards_the_picture_that_was_waiting() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("the film to run", |s| s.position > 1.0).await;
    let shot = rig.player.capture_frame().await.unwrap();
    assert_eq!(rig.held_pictures().len(), 1);
    rig.player.stop().await.unwrap();
    assert!(rig.held_pictures().is_empty());
    let err = rig
        .player
        .finish_capture(&shot.token, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no longer waiting"), "{err}");
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_save_still_resumes_and_says_what_went_wrong() {
    let rig = rig!();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("the film to run", |s| s.position > 1.0).await;
    let shot = rig.player.capture_frame().await.unwrap();
    let stopped_at = rig
        .until("a pause", |s| s.state == PlaybackState::Paused)
        .await
        .position;

    let nowhere = rig.dir.path().join("no-such-folder").join("x.png");
    let err = rig
        .player
        .finish_capture(&shot.token, Some(nowhere.to_str().unwrap()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("does not exist"), "{err}");
    assert!(
        rig.held_pictures().is_empty(),
        "a failed save leaves no file behind"
    );
    assert!(!nowhere.exists());
    rig.until("the film to play on", |s| {
        s.state == PlaybackState::Playing && s.position > stopped_at + 0.5
    })
    .await;
    assert_eq!(
        rig.settings.get().screenshot.last_directory,
        "",
        "a folder that did not work is not remembered"
    );
    rig.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jpeg_is_a_choice_and_a_picture_is_never_saved_under_the_wrong_name() {
    let rig = rig!();
    rig.settings
        .update(json!({ "screenshot": { "format": "jpg" } }))
        .await
        .unwrap();
    let ep = rig.episode(1, 1).await;
    rig.player.open(ep, Some(0.0)).await.unwrap();
    rig.until("the film to run", |s| s.position > 1.0).await;
    let shot = rig.player.capture_frame().await.unwrap();
    assert_eq!(shot.format, "jpg");
    assert!(
        shot.suggested_name.ends_with(".jpg"),
        "{}",
        shot.suggested_name
    );
    // typing a different extension in the dialog does not make the file something else
    let asked = rig.dir.path().join("mine.png");
    let out = rig
        .player
        .finish_capture(&shot.token, Some(asked.to_str().unwrap()))
        .await
        .unwrap();
    assert_eq!(out.file_name, "mine.png.jpg");
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF], "a JPEG");
    assert!(!asked.exists());
    rig.end().await;
}
