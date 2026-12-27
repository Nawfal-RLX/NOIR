//! The player: what to play, where to resume, and what to remember.
//!
//! libmpv does the decoding and the timing. This service decides *which file* an episode is,
//! *where* to start, keeps a [`PlayerSnapshot`] the interface can render, and writes watch
//! progress itself (every few seconds, on pause and seek, and when playback ends or is left)
//! so history never depends on the interface remembering to report it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::json;
use sqlx::Row;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};

use crate::config::{Settings, SettingsStore};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::models::{
    EpisodeRef, PlaybackState, PlayerCommand, PlayerEnded, PlayerSnapshot, PlayerStatus,
    PresenceFacts, StreamInfoDto, TrackDto,
};
use crate::services::events::{Event, EventBus};
use crate::services::watch;
use crate::util::now_secs;

use super::diagnostics::{process_cpu, DisplayStats, FrameCounters, PlayerDiagnostics, VideoInfo};
use super::ffi::{Api, LoadFailure};
use super::mpv::{EndReason, Mpv, MpvEvent, Observed, Track};
use super::stream::{FrameHub, StreamAddress};

mod capture;

/// How often progress is written while playing.
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// Position updates reach the interface at most this often.
const EMIT_EVERY: Duration = Duration::from_millis(250);
/// How long `open` waits for a file to start before handing back the "loading" state.
const LOAD_WAIT: Duration = Duration::from_secs(10);
/// A saved position this close to the end is not resumed (the episode is over).
const NEAR_END_SECONDS: f64 = 10.0;

#[derive(Debug, Clone, Default)]
pub struct PlayerConfig {
    /// A video surface will be attached (the desktop shell). Without one the player runs
    /// headless: it decodes and keeps time, but shows and plays nothing.
    pub embedded: bool,
    /// Where a screenshot waits between being taken and being saved. `None`: a folder in the system's
    /// temporary directory. The engine points it into its own cache.
    pub capture_dir: Option<std::path::PathBuf>,
    /// An audio output for libmpv to use instead of choosing one itself (`None`, the normal case). The tests
    /// name `null`: on a computer with no sound card libmpv tries its outputs one after another and ends at the SDL
    /// one, and SDL's start-up and shut-down are not safe to run on two threads at once (two tests did, and one hung
    /// inside it).
    pub audio_output: Option<String>,
}

#[derive(Default)]
struct Surface {
    ready: bool,
    note: Option<String>,
}

/// The picture goes to the web page through a frame stream (see `stream`).
struct StreamSurface {
    address: StreamAddress,
    hub: Arc<FrameHub>,
}

/// How libmpv decodes, for the settings it is given before a film starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decoding {
    /// On the processor (`hwdec=no`).
    Software,
    /// On the graphics chip, frames staying there for the video output to draw (the setting as it is).
    Hardware,
    /// On the graphics chip, frames copied back to memory afterwards: what a picture that is read back
    /// into a web page needs. The setting is mapped to its `-copy` form.
    HardwareCopyBack,
}

/// The episode being played.
struct Session {
    episode_id: i64,
    media_id: i64,
    started_at: i64,
    start_position: f64,
    /// libmpv's playlist entry for this file; events about other entries are stale.
    entry: Option<i64>,
    /// libmpv announced the file.
    started: bool,
    loaded: bool,
    paused: bool,
    seek_pending: bool,
    /// The decoder in use has been written to the log (once per film, when its first picture is up).
    reported: bool,
    last_saved: Instant,
    /// mpv's own words about what went wrong.
    errors: Vec<String>,
}

struct Inner {
    mpv: Option<Arc<Mpv>>,
    session: Option<Session>,
    snap: PlayerSnapshot,
    last_emit: Instant,
}

#[derive(Debug, Clone, PartialEq)]
enum FinishKind {
    Ended,
    Failed(String),
}

struct Finish {
    session: Session,
    position: f64,
    duration: Option<f64>,
    kind: FinishKind,
}

#[derive(Default)]
struct Effect {
    /// The snapshot changed in a way the interface should hear about.
    emit: bool,
    /// Write progress now.
    save: bool,
    read_tracks: bool,
    /// The first picture of a film is up: say which decoder and output are in use.
    report_start: bool,
    finish: Option<Finish>,
}

/// The episode a play request resolved to.
struct Target {
    episode_id: i64,
    media_id: i64,
    season: i32,
    number: i32,
    episode_title: Option<String>,
    media_title: String,
    episodic: bool,
    /// What the Discord profile may say besides the title (see [`PresenceFacts`]).
    year: Option<i32>,
    anime: bool,
    pictures: Vec<String>,
    path: String,
    file_name: String,
    duration_hint: Option<f64>,
}

pub struct PlayerService {
    db: Db,
    settings: Arc<SettingsStore>,
    events: EventBus,
    config: PlayerConfig,
    runtime: tokio::runtime::Handle,
    inner: Mutex<Inner>,
    /// Serialises open, stop and shutdown.
    op: tokio::sync::Mutex<()>,
    /// Serialises writes of watch progress: a late autosave can never overwrite a final save.
    save_lock: tokio::sync::Mutex<()>,
    surface: Mutex<Surface>,
    /// Set when the picture is drawn by the web page (see [`PlayerService::set_stream_surface`]).
    stream: Mutex<Option<StreamSurface>>,
    /// The surface paints frames in software (see [`PlayerService::set_software_surface`]).
    software: AtomicBool,
    /// What the window side measures about drawing (see [`PlayerService::diagnostics`]).
    stats: Arc<DisplayStats>,
    api: Mutex<Option<Arc<Api>>>,
    closed: AtomicBool,
    /// A screenshot taken and not yet saved or thrown away (see `capture`).
    capture: Mutex<Option<capture::Pending>>,
    capture_seq: AtomicU64,
}

impl PlayerService {
    /// Must be called inside the tokio runtime that will run the player's background task.
    pub fn new(
        db: Db,
        settings: Arc<SettingsStore>,
        events: EventBus,
        config: PlayerConfig,
    ) -> Arc<Self> {
        let snap = idle_snapshot(&settings.get());
        Arc::new(Self {
            db,
            settings,
            events,
            config,
            runtime: tokio::runtime::Handle::current(),
            inner: Mutex::new(Inner {
                mpv: None,
                session: None,
                snap,
                last_emit: Instant::now(),
            }),
            op: tokio::sync::Mutex::new(()),
            save_lock: tokio::sync::Mutex::new(()),
            surface: Mutex::new(Surface::default()),
            stream: Mutex::new(None),
            software: AtomicBool::new(false),
            stats: Arc::new(DisplayStats::default()),
            api: Mutex::new(None),
            closed: AtomicBool::new(false),
            capture: Mutex::new(None),
            capture_seq: AtomicU64::new(0),
        })
    }

    // ------------------------------------------------------------------------------------
    // libmpv
    // ------------------------------------------------------------------------------------

    fn load_api(&self) -> std::result::Result<Arc<Api>, LoadFailure> {
        let mut slot = self.api.lock().unwrap();
        if let Some(api) = slot.as_ref() {
            return Ok(api.clone());
        }
        // not cached on failure: installing libmpv while NOIR runs makes the next call succeed
        let api = Arc::new(Api::load()?);
        info!(library = %api.library, client_api = %api.client_version(), "libmpv loaded");
        *slot = Some(api.clone());
        Ok(api)
    }

    /// The libmpv core, created on first use. The desktop shell calls this at start-up so the
    /// video surface can attach its render context before anything plays.
    pub fn ensure(self: &Arc<Self>) -> std::result::Result<Arc<Mpv>, LoadFailure> {
        if self.closed.load(Ordering::Acquire) {
            return Err(LoadFailure {
                reason: "the player has been shut down".into(),
                hint: "Restart NOIR.".into(),
            });
        }
        let mut inner = self.inner.lock().unwrap();
        if let Some(mpv) = &inner.mpv {
            return Ok(mpv.clone());
        }
        let api = self.load_api()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut options: Vec<(String, String)> = self
            .core_options()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        if let Some(output) = &self.config.audio_output {
            options.push(("ao".to_string(), output.clone()));
        }
        // an escape hatch for unusual graphics drivers: NOIR_MPV_OPTIONS="opengl-pbo=no,..."
        options.extend(extra_options(
            std::env::var("NOIR_MPV_OPTIONS").ok().as_deref(),
        ));
        let options: Vec<(&str, &str)> = options
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let mpv = Mpv::create(api, &options, tx).map_err(|reason| LoadFailure {
            reason,
            hint:
                "Check that libmpv matches this computer (a 64-bit build, version 0.34 or newer)."
                    .into(),
        })?;
        inner.mpv = Some(mpv.clone());
        drop(inner);
        self.runtime.spawn(pump(Arc::downgrade(self), rx));
        Ok(mpv)
    }

    fn core_options(&self) -> Vec<(&'static str, &'static str)> {
        let mut options = vec![
            ("config", "no"),
            ("idle", "yes"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("terminal", "no"),
            ("resume-playback", "no"),
            ("save-position-on-quit", "no"),
            ("ytdl", "no"),
            ("load-scripts", "no"),
            ("load-stats-overlay", "no"),
            // (spelt `load-osd-console` since libmpv 0.33; a Lua console otherwise starts with the core)
            ("load-osd-console", "no"),
            ("audio-display", "no"),
            ("keep-open", "no"),
            ("hr-seek", "yes"),
            ("audio-client-name", "NOIR"),
        ];
        if self.config.embedded {
            options.push(("vo", "libmpv"));
            // The window thread draws the frames and must never wait for their display time (see
            // the notes in `render`): libmpv then announces each frame when it is due.
            options.push(("video-timing-offset", "0"));
        } else {
            options.push(("vo", "null"));
            options.push(("ao", "null"));
            options.push(("hwdec", "no"));
        }
        options
    }

    /// The desktop shell draws the picture in software (the render API's `sw` mode) instead of
    /// through OpenGL. Frames then cannot come straight from a hardware decoder, so decoding
    /// stays on the CPU. Call before the first file is opened.
    pub fn set_software_surface(&self, software: bool) {
        self.software.store(software, Ordering::Release);
    }

    /// The desktop shell reports whether its video surface is up.
    pub fn set_surface(&self, ready: bool, note: Option<String>) {
        *self.surface.lock().unwrap() = Surface { ready, note };
    }

    /// The desktop shell draws the picture in the web page: libmpv's frames go to the page through
    /// `hub`'s server at `address`. Frames are read back into memory, so hardware decoding (if the
    /// setting allows it) copies them back. Call before the first file is opened.
    pub fn set_stream_surface(
        &self,
        address: StreamAddress,
        hub: Arc<FrameHub>,
        note: Option<String>,
    ) {
        *self.stream.lock().unwrap() = Some(StreamSurface { address, hub });
        self.software.store(true, Ordering::Release);
        self.set_surface(true, note);
    }

    /// The picture goes through a frame stream.
    fn streaming(&self) -> bool {
        self.stream.lock().unwrap().is_some()
    }

    /// A film is loaded and not paused.
    fn is_playing(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .session
            .as_ref()
            .is_some_and(|s| s.started && s.loaded && !s.paused)
    }

    /// Where the video surface records what it measures. Measuring starts with
    /// [`PlayerService::diagnostics`] (or `NOIR_DIAGNOSTICS=1`), not before.
    pub fn display_stats(&self) -> Arc<DisplayStats> {
        self.stats.clone()
    }

    /// How the picture is being drawn right now, in numbers. `sample` turns the window-side
    /// measuring on or off (it costs a little, so it is off until someone looks); `reset` starts
    /// those counters from zero.
    pub async fn diagnostics(
        self: &Arc<Self>,
        sample: Option<bool>,
        reset: bool,
    ) -> PlayerDiagnostics {
        if let Some(on) = sample {
            self.stats.set_on(on);
        }
        if reset {
            self.stats.clear();
        }
        let this = self.clone();
        let read = tokio::task::spawn_blocking(move || this.read_diagnostics()).await;
        read.unwrap_or_default()
    }

    fn read_diagnostics(&self) -> PlayerDiagnostics {
        let mut out = self.read_picture_diagnostics();
        out.cpu = process_cpu();
        out
    }

    /// Everything but the processor use (which walks `/proc` and is worth skipping when only the
    /// picture's own numbers are wanted).
    fn read_picture_diagnostics(&self) -> PlayerDiagnostics {
        let surface = {
            let s = self.surface.lock().unwrap();
            if !self.config.embedded || !s.ready {
                "none"
            } else if self.streaming() {
                "stream"
            } else if self.software.load(Ordering::Acquire) {
                "software"
            } else {
                "opengl"
            }
        };
        let (mpv, loaded) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.mpv.clone(),
                inner.session.as_ref().is_some_and(|s| s.loaded),
            )
        };
        let mut out = PlayerDiagnostics {
            surface: surface.into(),
            open: loaded,
            display: self.stats.read(),
            stream: self.stream.lock().unwrap().as_ref().map(|s| s.hub.read()),
            ..PlayerDiagnostics::default()
        };
        let Some(mpv) = mpv.filter(|_| loaded) else {
            return out;
        };
        out.frames = FrameCounters {
            dropped: mpv.get_i64("frame-drop-count"),
            decoder_dropped: mpv.get_i64("decoder-frame-drop-count"),
            mistimed: mpv.get_i64("mistimed-frame-count"),
            delayed: mpv.get_i64("vo-delayed-frame-count"),
        };
        let requested = if self.streaming() {
            // what was really put on the core (the `-copy` form of the setting)
            mpv.get_string("hwdec")
                .unwrap_or_else(|| self.settings.get().player.hardware_decoding)
        } else if self.software.load(Ordering::Acquire) {
            "no".to_string()
        } else {
            self.settings.get().player.hardware_decoding
        };
        out.video = Some(VideoInfo {
            codec: mpv
                .get_string("video-codec")
                .or_else(|| mpv.get_string("video-format")),
            width: mpv.get_i64("video-params/w"),
            height: mpv.get_i64("video-params/h"),
            container_fps: mpv.get_f64("container-fps"),
            estimated_fps: mpv.get_f64("estimated-vf-fps"),
            hwdec_requested: requested,
            hwdec_current: mpv.get_string("hwdec-current"),
            video_output: mpv.get_string("current-vo"),
            avsync: mpv.get_f64("avsync"),
        });
        out
    }

    /// Whether libmpv can be used, and how video reaches the screen.
    pub async fn status(self: &Arc<Self>) -> PlayerStatus {
        let stream = self.stream.lock().unwrap().as_ref().map(|s| StreamInfoDto {
            url: s.address.url.clone(),
            token: s.address.token.clone(),
        });
        let (surface, surface_note) = {
            let s = self.surface.lock().unwrap();
            if !self.config.embedded {
                (
                    "headless",
                    Some("No video window is attached in this mode, so playback runs without picture or sound.".to_string()),
                )
            } else if s.ready && stream.is_some() {
                ("stream", s.note.clone())
            } else if s.ready {
                ("native", s.note.clone())
            } else {
                ("none", s.note.clone())
            }
        };
        let this = self.clone();
        let core = tokio::task::spawn_blocking(move || {
            this.ensure()
                .map(|m| (m.version(), m.api().library.clone()))
        })
        .await
        .unwrap_or_else(|e| {
            Err(LoadFailure {
                reason: format!("the player check failed: {e}"),
                hint: String::new(),
            })
        });
        match core {
            Ok((version, library)) => PlayerStatus {
                available: true,
                version,
                library_path: Some(library),
                reason: None,
                install_hint: None,
                surface: surface.to_string(),
                surface_note,
                stream,
            },
            Err(f) => PlayerStatus {
                available: false,
                version: None,
                library_path: None,
                reason: Some(f.reason),
                install_hint: Some(f.hint).filter(|h| !h.is_empty()),
                surface: "none".into(),
                surface_note,
                stream: None,
            },
        }
    }

    fn mpv(self: &Arc<Self>) -> Result<Arc<Mpv>> {
        self.ensure()
            .map_err(|f| NoirError::MpvUnavailable(format!("{}. {}", f.reason, f.hint)))
    }

    // ------------------------------------------------------------------------------------
    // Playing
    // ------------------------------------------------------------------------------------

    /// Starts an episode. `start_at` of `None` resumes where the viewer stopped (when the
    /// setting allows it); `Some(0.0)` starts over.
    pub async fn open(
        self: &Arc<Self>,
        episode_id: i64,
        start_at: Option<f64>,
    ) -> Result<PlayerSnapshot> {
        let _op = self.op.lock().await;
        let mpv = self.mpv()?;
        if self.config.embedded {
            // libmpv would wait for a window that is not there: say so instead of stalling
            let surface = self.surface.lock().unwrap();
            if !surface.ready {
                return Err(NoirError::Playback(format!(
                    "The video window is not available, so there is nothing to show the picture in. {}",
                    surface
                        .note
                        .as_deref()
                        .unwrap_or("It may still be opening; try again in a moment.")
                )));
            }
        }
        let target = self.lookup(episode_id).await?;
        let on_disk = tokio::fs::metadata(&target.path).await;
        if !on_disk.map(|m| m.is_file()).unwrap_or(false) {
            return Err(NoirError::Playback(format!(
                "{} is not at its saved location any more. Scan the library again, or restore the file.",
                target.file_name
            )));
        }
        let (previous, next) = self.neighbours(&target).await?;
        let settings = self.settings.get();
        let (start, resumed_from) = self.start_position(&target, start_at, &settings).await?;

        // whatever was playing is saved and left behind first
        self.finalize_current().await;

        let mut snap = idle_snapshot(&settings);
        snap.state = PlaybackState::Loading;
        snap.episode_id = Some(target.episode_id);
        snap.media_id = Some(target.media_id);
        snap.media_title = Some(target.media_title.clone());
        snap.episode_label = target
            .episodic
            .then(|| episode_label(target.season, target.number));
        snap.episode_title = target.episode_title.clone();
        snap.presence = Some(PresenceFacts {
            season: target.episodic.then_some(target.season),
            episode: target.episodic.then_some(target.number),
            year: target.year,
            anime: target.anime,
            pictures: target.pictures.clone(),
        });
        snap.file_name = Some(target.file_name.clone());
        snap.position = start;
        snap.duration = target.duration_hint;
        snap.has_next = next.is_some();
        snap.has_previous = previous.is_some();
        snap.next = next;
        snap.previous = previous;
        snap.resumed_from = resumed_from;
        let session = Session {
            episode_id: target.episode_id,
            media_id: target.media_id,
            started_at: now_secs(),
            start_position: start,
            entry: None,
            started: false,
            loaded: false,
            paused: false,
            seek_pending: false,
            reported: false,
            last_saved: Instant::now(),
            errors: Vec::new(),
        };

        let this = self.clone();
        let path = target.path.clone();
        let loading = snap.clone();
        tokio::task::spawn_blocking(move || {
            this.begin_playback(&mpv, session, loading, start, &path, &settings)
        })
        .await
        .map_err(|e| NoirError::Playback(e.to_string()))??;

        self.emit_state(snap);
        Ok(self.wait_until_settled().await)
    }

    /// Installs the session and starts the file in one step. The interface's event pump is held
    /// off meanwhile, so no event of the new file can arrive before the session is able to
    /// recognise it by its playlist entry.
    fn begin_playback(
        &self,
        mpv: &Mpv,
        session: Session,
        snap: PlayerSnapshot,
        start: f64,
        path: &str,
        settings: &Settings,
    ) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        inner.snap = snap;
        inner.last_emit = Instant::now();
        inner.session = Some(session);
        let decoding = if !self.config.embedded {
            Decoding::Software
        } else if self.streaming() {
            Decoding::HardwareCopyBack
        } else if self.software.load(Ordering::Acquire) {
            Decoding::Software
        } else {
            Decoding::Hardware
        };
        apply_settings(mpv, settings, decoding);
        let started = mpv
            .set("start", &format!("{start:.3}"))
            .and_then(|()| mpv.command(&["loadfile", path, "replace"]));
        match started {
            Ok(()) => {
                let entry = mpv.get_i64("playlist/0/id");
                if let Some(s) = inner.session.as_mut() {
                    s.entry = entry;
                }
                Ok(())
            }
            Err(e) => {
                inner.session = None;
                inner.snap = idle_snapshot(settings);
                Err(NoirError::Playback(e))
            }
        }
    }

    async fn wait_until_settled(&self) -> PlayerSnapshot {
        let started = Instant::now();
        loop {
            let snap = self.snapshot();
            if snap.state != PlaybackState::Loading || started.elapsed() >= LOAD_WAIT {
                return snap;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The current state, with the position read fresh from the player.
    pub fn snapshot(&self) -> PlayerSnapshot {
        let (mut snap, mpv, loaded) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.snap.clone(),
                inner.mpv.clone(),
                inner.session.as_ref().is_some_and(|s| s.loaded),
            )
        };
        if loaded {
            if let Some(t) = mpv.and_then(|m| m.get_f64("time-pos")) {
                snap.position = t.max(0.0);
            }
        }
        snap
    }

    /// Stops playback and saves where the viewer was.
    pub async fn stop(self: &Arc<Self>) -> Result<PlayerSnapshot> {
        let _op = self.op.lock().await;
        self.finalize_current().await;
        let mpv = self.inner.lock().unwrap().mpv.clone();
        if let Some(mpv) = mpv {
            let _ = tokio::task::spawn_blocking(move || mpv.command(&["stop"])).await;
        }
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.snap = idle_snapshot(&self.settings.get());
            inner.snap.clone()
        };
        self.emit_state(snap.clone());
        Ok(snap)
    }

    /// Saves the last position and releases libmpv. The library keeps working afterwards.
    pub async fn shutdown(&self) {
        let _op = self.op.lock().await;
        self.closed.store(true, Ordering::Release);
        self.finalize_current().await;
        let mpv = self.inner.lock().unwrap().mpv.take();
        if let Some(mpv) = mpv {
            // destroying the core waits for its threads; keep that off the async workers
            let _ = tokio::task::spawn_blocking(move || drop(mpv)).await;
        }
    }

    /// Applies one transport command and returns the state it leads to.
    pub async fn command(self: &Arc<Self>, command: PlayerCommand) -> Result<PlayerSnapshot> {
        if matches!(command, PlayerCommand::Next | PlayerCommand::Previous) {
            let forward = matches!(command, PlayerCommand::Next);
            let target = {
                let inner = self.inner.lock().unwrap();
                if forward {
                    inner.snap.next.clone()
                } else {
                    inner.snap.previous.clone()
                }
            };
            let target = target.ok_or_else(|| {
                NoirError::Playback(
                    if forward {
                        "There is no next episode on this computer."
                    } else {
                        "There is no previous episode on this computer."
                    }
                    .into(),
                )
            })?;
            return self.open(target.episode_id, None).await;
        }
        let mpv = {
            let inner = self.inner.lock().unwrap();
            match (&inner.session, &inner.mpv) {
                (Some(_), Some(mpv)) => mpv.clone(),
                _ => return Err(NoirError::Playback("Nothing is playing.".into())),
            }
        };
        let aspect = match &command {
            PlayerCommand::SetAspect { aspect } => Some(normalize_aspect(aspect)?),
            _ => None,
        };
        let (cmd, asp) = (command.clone(), aspect.clone());
        tokio::task::spawn_blocking(move || run_command(&mpv, cmd, asp.as_deref()))
            .await
            .map_err(|e| NoirError::Playback(e.to_string()))?
            .map_err(NoirError::Playback)?;

        // answer with what the viewer asked for without waiting for mpv's own report
        let (snap, announce) = {
            let mut inner = self.inner.lock().unwrap();
            let mut announce = true;
            match &command {
                PlayerCommand::SetVolume { volume } => inner.snap.volume = volume.clamp(0.0, 130.0),
                PlayerCommand::SetMuted { muted } => inner.snap.muted = *muted,
                PlayerCommand::SetSpeed { speed } => inner.snap.speed = speed.clamp(0.25, 4.0),
                PlayerCommand::SetAspect { .. } => {
                    inner.snap.video_aspect = aspect.unwrap_or_else(|| "auto".into());
                }
                _ => announce = false,
            }
            (inner.snap.clone(), announce)
        };
        if announce {
            self.emit_state(snap.clone());
        }
        Ok(snap)
    }

    // ------------------------------------------------------------------------------------
    // What to play, where to start
    // ------------------------------------------------------------------------------------

    async fn lookup(&self, episode_id: i64) -> Result<Target> {
        let row = sqlx::query(
            // The pictures are only what NOIR has fetched successfully: an address that has been
            // downloaded is one that works. They are looked up here, with the file, so that nothing is
            // read while it plays.
            "SELECT e.id AS episode_id, e.media_item_id, e.season_number, e.episode_number,
                    e.title AS episode_title, e.duration_seconds, m.title AS media_title, m.category,
                    COALESCE(m.release_year, m.folder_year) AS release_year,
                    f.path, f.file_name,
                    (SELECT a.remote FROM artwork_cache a
                      WHERE a.cache_key = e.still_cache_key AND a.status IN ('ready', 'evicted')) AS still_remote,
                    (SELECT a.remote FROM seasons s
                       JOIN artwork_cache a ON a.cache_key = s.poster_cache_key AND a.status IN ('ready', 'evicted')
                      WHERE s.media_item_id = e.media_item_id AND s.season_number = e.season_number) AS season_poster_remote,
                    (SELECT a.remote FROM artwork_cache a
                      WHERE a.cache_key = m.poster_cache_key AND a.status IN ('ready', 'evicted')) AS poster_remote,
                    (SELECT a.remote FROM artwork_cache a
                      WHERE a.cache_key = m.backdrop_cache_key AND a.status IN ('ready', 'evicted')) AS backdrop_remote
               FROM episodes e
               JOIN media_items m ON m.id = e.media_item_id
               JOIN file_entries f ON f.episode_id = e.id AND f.status = 'present' AND f.role = 'episode'
              WHERE e.id = ?
              ORDER BY f.manual_override DESC, f.size DESC, f.id
              LIMIT 1",
        )
        .bind(episode_id)
        .fetch_optional(self.db.pool())
        .await?;
        let Some(r) = row else {
            let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM episodes WHERE id = ?")
                .bind(episode_id)
                .fetch_optional(self.db.pool())
                .await?;
            return Err(if exists.is_some() {
                NoirError::Playback(
                    "This episode has no file on this computer. It is listed because the metadata knows it.".into(),
                )
            } else {
                NoirError::not_found("episode")
            });
        };
        let category: String = r.get("category");
        let pictures: Vec<String> = [
            "still_remote",
            "season_poster_remote",
            "poster_remote",
            "backdrop_remote",
        ]
        .into_iter()
        .filter_map(|column| r.get::<Option<String>, _>(column))
        .filter(|url| !url.trim().is_empty())
        .collect();
        Ok(Target {
            episode_id: r.get("episode_id"),
            media_id: r.get("media_item_id"),
            season: r.get::<i64, _>("season_number") as i32,
            number: r.get::<i64, _>("episode_number") as i32,
            episode_title: r
                .get::<Option<String>, _>("episode_title")
                .filter(|t| !t.trim().is_empty()),
            media_title: r.get("media_title"),
            episodic: category == "series" || category == "anime",
            year: r
                .get::<Option<i64>, _>("release_year")
                .and_then(|y| i32::try_from(y).ok())
                .filter(|y| (1850..=2200).contains(y)),
            anime: category.starts_with("anime"),
            pictures,
            path: r.get("path"),
            file_name: r.get("file_name"),
            duration_hint: r
                .get::<Option<i64>, _>("duration_seconds")
                .filter(|d| *d > 0)
                .map(|d| d as f64),
        })
    }

    /// The episodes before and after this one among those with a file here.
    async fn neighbours(&self, t: &Target) -> Result<(Option<EpisodeRef>, Option<EpisodeRef>)> {
        if !t.episodic {
            return Ok((None, None));
        }
        let rows = sqlx::query(
            "SELECT e.id, e.season_number, e.episode_number, e.title
               FROM episodes e
              WHERE e.media_item_id = ?
                AND EXISTS (SELECT 1 FROM file_entries f WHERE f.episode_id = e.id AND f.status = 'present' AND f.role = 'episode')
              ORDER BY e.season_number, e.episode_number",
        )
        .bind(t.media_id)
        .fetch_all(self.db.pool())
        .await?;
        let in_specials = t.season == 0;
        let list: Vec<EpisodeRef> = rows
            .iter()
            .map(|r| EpisodeRef {
                episode_id: r.get("id"),
                season: r.get::<i64, _>("season_number") as i32,
                number: r.get::<i64, _>("episode_number") as i32,
                title: r
                    .get::<Option<String>, _>("title")
                    .filter(|t| !t.trim().is_empty()),
            })
            // the run is either the specials or the regular seasons, never a mix of the two
            .filter(|e| (e.season == 0) == in_specials)
            .collect();
        let Some(at) = list.iter().position(|e| e.episode_id == t.episode_id) else {
            return Ok((None, None));
        };
        let previous = at.checked_sub(1).and_then(|i| list.get(i)).cloned();
        let next = list.get(at + 1).cloned();
        Ok((previous, next))
    }

    /// Where playback starts, and the saved position it came from (if any).
    async fn start_position(
        &self,
        t: &Target,
        start_at: Option<f64>,
        settings: &Settings,
    ) -> Result<(f64, Option<f64>)> {
        if let Some(s) = start_at {
            return Ok((if s.is_finite() { s.max(0.0) } else { 0.0 }, None));
        }
        if !settings.player.resume_playback {
            return Ok((0.0, None));
        }
        let p = watch::progress_of(&self.db, t.episode_id).await?;
        let too_early = p.position_seconds < f64::from(settings.player.resume_min_seconds)
            || p.position_seconds < 1.0;
        let near_end = p
            .duration_seconds
            .or(t.duration_hint)
            .is_some_and(|d| d - p.position_seconds < NEAR_END_SECONDS);
        if p.watched || too_early || near_end {
            Ok((0.0, None))
        } else {
            Ok((p.position_seconds, Some(p.position_seconds)))
        }
    }

    // ------------------------------------------------------------------------------------
    // Remembering
    // ------------------------------------------------------------------------------------

    /// Writes where the viewer is now (while playing, on pause and after a seek).
    async fn save_current(&self) {
        let _guard = self.save_lock.lock().await;
        let req = {
            let inner = self.inner.lock().unwrap();
            inner
                .session
                .as_ref()
                .filter(|s| s.started && s.loaded)
                .map(|s| (s.episode_id, inner.snap.position, inner.snap.duration))
        };
        let Some((episode, position, duration)) = req else {
            return;
        };
        let threshold = self.settings.get().player.watched_threshold_percent;
        match watch::report_progress(&self.db, episode, position, duration, threshold, false).await
        {
            Ok(update) => {
                if let Some(s) = self.inner.lock().unwrap().session.as_mut() {
                    s.last_saved = Instant::now();
                }
                if update.newly_watched {
                    self.events.library_changed(vec![update.media_id], "watch");
                }
            }
            Err(e) => warn!("could not save watch progress: {e}"),
        }
    }

    async fn autosave(&self) {
        let due = {
            let inner = self.inner.lock().unwrap();
            inner.session.as_ref().is_some_and(|s| {
                s.started && s.loaded && !s.paused && s.last_saved.elapsed() >= SAVE_EVERY
            })
        };
        if due {
            self.save_current().await;
        }
    }

    /// Ends the session being played (stop, switch or shutdown): final progress and history.
    async fn finalize_current(&self) {
        // a picture of the film that is being left was not going to be saved
        self.discard_capture();
        let _guard = self.save_lock.lock().await;
        let (mpv, loaded) = {
            let inner = self.inner.lock().unwrap();
            match &inner.session {
                Some(s) => (inner.mpv.clone(), s.loaded),
                None => return,
            }
        };
        let fresh = if loaded {
            // the film is still open: its counters are the whole viewing's
            info!(
                "playback ended: {}",
                self.read_picture_diagnostics().summary()
            );
            mpv.and_then(|m| m.get_f64("time-pos"))
        } else {
            None
        };
        let taken = {
            let mut inner = self.inner.lock().unwrap();
            let position = fresh.map_or(inner.snap.position, |t| t.max(0.0));
            let duration = inner.snap.duration;
            inner.session.take().map(|s| (s, position, duration))
        };
        if let Some((session, position, duration)) = taken {
            self.write_final(&session, position, duration, false).await;
        }
    }

    /// Final progress, history, the "library changed" event and the remembered volume.
    async fn write_final(&self, s: &Session, position: f64, duration: Option<f64>, finished: bool) {
        let settings = self.settings.get();
        let threshold = settings.player.watched_threshold_percent;
        let position = if finished {
            duration.unwrap_or(position)
        } else {
            position
        };
        if s.loaded || finished {
            if let Err(e) = watch::report_progress(
                &self.db,
                s.episode_id,
                position,
                duration,
                threshold,
                finished,
            )
            .await
            {
                warn!("could not save watch progress: {e}");
            }
            let completed = finished
                || duration
                    .is_some_and(|d| d > 0.0 && position >= d * f64::from(threshold) / 100.0);
            if let Err(e) = watch::record_history(
                &self.db,
                s.episode_id,
                s.started_at,
                s.start_position,
                position,
                duration,
                completed,
            )
            .await
            {
                warn!("could not record the viewing: {e}");
            }
        }
        self.events.library_changed(vec![s.media_id], "watch");
        self.remember_levels(&settings).await;
    }

    /// Volume and mute persist as the viewer left them.
    async fn remember_levels(&self, settings: &Settings) {
        let (volume, muted) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.snap.volume.round().clamp(0.0, 130.0) as u8,
                inner.snap.muted,
            )
        };
        if volume != settings.player.volume || muted != settings.player.muted {
            let patch = json!({ "player": { "volume": volume, "muted": muted } });
            if let Err(e) = self.settings.update(patch).await {
                debug!("could not remember the volume: {e}");
            }
        }
    }

    /// The file played to its end, or failed: write the outcome and tell the interface.
    async fn finish(&self, f: Finish) {
        let _guard = self.save_lock.lock().await;
        let finished = f.kind == FinishKind::Ended;
        self.write_final(&f.session, f.position, f.duration, finished)
            .await;
        if finished {
            let next = self.inner.lock().unwrap().snap.next.clone();
            self.events.emit(Event::PlayerEnded(PlayerEnded {
                episode_id: f.session.episode_id,
                media_id: f.session.media_id,
                completed: true,
                next,
            }));
        }
    }

    // ------------------------------------------------------------------------------------
    // Events from libmpv
    // ------------------------------------------------------------------------------------

    async fn handle_event(self: &Arc<Self>, ev: MpvEvent) {
        if let MpvEvent::Log { level, text } = &ev {
            debug!(level = %level, "mpv: {text}");
        }
        let (fx, snap, mpv) = {
            let mut inner = self.inner.lock().unwrap();
            let fx = reduce(&mut inner, ev, Instant::now());
            let snap = fx.emit.then(|| inner.snap.clone());
            (fx, snap, inner.mpv.clone())
        };
        if let Some(snap) = snap {
            self.emit_state(snap);
        }
        if fx.read_tracks {
            self.refresh_tracks(mpv).await;
        }
        if fx.report_start {
            self.log_summary("playback started").await;
        }
        if fx.save {
            self.save_current().await;
        }
        if let Some(finish) = fx.finish {
            self.finish(finish).await;
        }
    }

    /// Writes how the film is decoded and drawn, and how it is going, to the log. Hardware
    /// decoding is only ever requested through the viewer's setting (`auto-safe` by default, which
    /// libmpv validates itself); this line says what it came to. Why a decoder was refused is in
    /// libmpv's own messages: run with `NOIR_MPV_LOG=v`.
    async fn log_summary(self: &Arc<Self>, what: &str) {
        let this = self.clone();
        if let Ok(line) =
            tokio::task::spawn_blocking(move || this.read_picture_diagnostics().summary()).await
        {
            info!("{what}: {line}");
        }
    }

    async fn refresh_tracks(&self, mpv: Option<Arc<Mpv>>) {
        let Some(mpv) = mpv else {
            return;
        };
        let tracks = tokio::task::spawn_blocking(move || mpv.tracks())
            .await
            .unwrap_or_default();
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            if inner.session.as_ref().map_or(true, |s| !s.started) {
                return;
            }
            inner.snap.audio_tracks = tracks_of(&tracks, "audio");
            inner.snap.subtitle_tracks = tracks_of(&tracks, "sub");
            inner.snap.clone()
        };
        self.emit_state(snap);
    }

    fn emit_state(&self, snap: PlayerSnapshot) {
        self.events.emit(Event::PlayerState(Box::new(snap)));
    }
}

/// `NOIR_DIAGNOSTICS=1` also writes a line about the picture's health every ten seconds of
/// playback (and starts the window-side measuring at launch): evidence for a stutter report.
const SUMMARY_EVERY_TICKS: u32 = 10;

fn diagnostics_requested() -> bool {
    std::env::var("NOIR_DIAGNOSTICS").is_ok_and(|v| !v.is_empty() && v != "0")
}

async fn pump(weak: Weak<PlayerService>, mut rx: UnboundedReceiver<MpvEvent>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let periodic = diagnostics_requested();
    let mut ticks = 0u32;
    loop {
        tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else { return };
                let Some(service) = weak.upgrade() else { return };
                service.handle_event(ev).await;
            }
            _ = tick.tick() => {
                let Some(service) = weak.upgrade() else { return };
                service.autosave().await;
                ticks = ticks.wrapping_add(1);
                if periodic && ticks % SUMMARY_EVERY_TICKS == 0 && service.is_playing() {
                    service.log_summary("playback").await;
                }
            }
        }
    }
}

// ----------------------------------------------------------------------------------------
// Pure parts (tested without libmpv)
// ----------------------------------------------------------------------------------------

fn idle_snapshot(s: &Settings) -> PlayerSnapshot {
    PlayerSnapshot {
        volume: f64::from(s.player.volume),
        muted: s.player.muted,
        speed: 1.0,
        video_aspect: "auto".into(),
        ..PlayerSnapshot::default()
    }
}

/// `S01E03`, or `E03` for specials: the same label the interface uses.
pub fn episode_label(season: i32, number: i32) -> String {
    if season > 0 {
        format!("S{season:02}E{number:02}")
    } else {
        format!("E{number:02}")
    }
}

fn tracks_of(tracks: &[Track], kind: &str) -> Vec<TrackDto> {
    tracks
        .iter()
        .filter(|t| t.kind == kind)
        .map(|t| TrackDto {
            id: t.id,
            title: t.title.clone(),
            lang: t.lang.clone(),
            codec: t.codec.clone(),
            default: t.default,
            external: t.external,
            selected: t.selected,
        })
        .collect()
}

/// `auto`, `fill`, or a ratio such as `16:9`, `2.35:1` or `1.78`.
fn normalize_aspect(raw: &str) -> Result<String> {
    let a = raw.trim().to_ascii_lowercase();
    if a == "auto" || a == "fill" {
        return Ok(a);
    }
    let number = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
    let ok = match a.split_once(':') {
        Some((w, h)) => number(w).is_some() && number(h).is_some(),
        None => number(&a).is_some(),
    };
    if ok && a.len() <= 12 {
        Ok(a)
    } else {
        Err(NoirError::invalid(format!(
            "`{raw}` is not a picture shape. Use auto, fill, or a ratio like 16:9."
        )))
    }
}

fn run_command(
    m: &Mpv,
    cmd: PlayerCommand,
    aspect: Option<&str>,
) -> std::result::Result<(), String> {
    match cmd {
        PlayerCommand::Pause => m.set("pause", "yes"),
        PlayerCommand::Resume => m.set("pause", "no"),
        PlayerCommand::Toggle => m.command(&["cycle", "pause"]),
        PlayerCommand::SeekRelative { seconds } => {
            m.command(&["seek", &format!("{seconds:.3}"), "relative+exact"])
        }
        PlayerCommand::SeekAbsolute { seconds } => m.command(&[
            "seek",
            &format!("{:.3}", seconds.max(0.0)),
            "absolute+exact",
        ]),
        PlayerCommand::SeekPercent { percent } => m.command(&[
            "seek",
            &format!("{:.3}", percent.clamp(0.0, 100.0)),
            "absolute-percent+exact",
        ]),
        PlayerCommand::SetVolume { volume } => {
            m.set("volume", &format!("{:.1}", volume.clamp(0.0, 130.0)))
        }
        PlayerCommand::SetMuted { muted } => m.set("mute", if muted { "yes" } else { "no" }),
        PlayerCommand::SetSpeed { speed } => {
            m.set("speed", &format!("{:.3}", speed.clamp(0.25, 4.0)))
        }
        PlayerCommand::SetAudio { id } => {
            m.set("aid", &id.map_or("no".to_string(), |i| i.to_string()))
        }
        PlayerCommand::SetSubtitle { id } => {
            m.set("sid", &id.map_or("no".to_string(), |i| i.to_string()))
        }
        PlayerCommand::SetAspect { .. } => {
            let (ratio, pan) = match aspect.unwrap_or("auto") {
                "auto" => ("-1", "0"),
                "fill" => ("-1", "1"),
                other => (other, "0"),
            };
            m.set("panscan", pan)?;
            m.set("video-aspect-override", ratio)
        }
        PlayerCommand::SubtitleDelay { seconds } => {
            m.command(&["add", "sub-delay", &format!("{seconds:.3}")])
        }
        PlayerCommand::FrameStep => m.command(&["frame-step"]),
        PlayerCommand::Next | PlayerCommand::Previous => Ok(()),
    }
}

/// Mesa's software rasterisers, which report themselves in `GL_RENDERER`.
pub fn is_software_renderer(renderer: &str) -> bool {
    let r = renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast", "software rasterizer"]
        .iter()
        .any(|n| r.contains(n))
}

/// `key=value,key=value` -> pairs; entries without a key or an `=` are skipped.
fn extra_options(text: Option<&str>) -> Vec<(String, String)> {
    text.unwrap_or_default()
        .split(',')
        .filter_map(|entry| {
            let (key, value) = entry.split_once('=')?;
            let (key, value) = (key.trim(), value.trim());
            (!key.is_empty() && !key.starts_with('-')).then(|| (key.to_string(), value.to_string()))
        })
        .collect()
}

/// The `hwdec` values to try, best first, for a picture that is read back into memory (see
/// [`Decoding::HardwareCopyBack`]): the viewer's setting in its `-copy` form, so that the graphics chip
/// decodes and the frames are copied back for libmpv's software renderer. `no` stays `no`.
pub(super) fn copy_back_choices(setting: &str) -> Vec<String> {
    let list: &[&str] = match setting {
        "no" => &["no"],
        "auto-safe" => &["auto-copy-safe", "auto-copy"],
        "auto" | "auto-copy" => &["auto-copy"],
        "vaapi" | "vaapi-copy" => &["vaapi-copy"],
        "nvdec" | "nvdec-copy" => &["nvdec-copy"],
        "vdpau" => &["vdpau-copy"],
        "videotoolbox" => &["videotoolbox-copy"],
        "d3d11va" => &["d3d11va-copy"],
        "dxva2" => &["dxva2-copy"],
        "vulkan" => &["vulkan-copy"],
        // anything else is not a setting NOIR offers: do not guess, decode on the processor
        _ => &["no"],
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

/// Puts the viewer's settings on the core before a film starts. Returns what libmpv refused.
pub(super) fn apply_settings(mpv: &Mpv, settings: &Settings, decoding: Decoding) -> Vec<String> {
    let p = &settings.player;
    let mut refused = Vec::new();
    let candidates: Vec<String> = match decoding {
        Decoding::Software => vec!["no".into()],
        Decoding::Hardware => vec![p.hardware_decoding.clone()],
        Decoding::HardwareCopyBack => copy_back_choices(&p.hardware_decoding),
    };
    // the first form this libmpv accepts wins; if it accepts none, the processor decodes
    let mut accepted = false;
    for hwdec in &candidates {
        match mpv.set("hwdec", hwdec) {
            Ok(()) => {
                accepted = true;
                break;
            }
            Err(e) => {
                warn!(name = "hwdec", value = %hwdec, "libmpv did not accept a setting: {e}");
                refused.push(format!("hwdec={hwdec} ({e})"));
            }
        }
    }
    if !accepted {
        let _ = mpv.set("hwdec", "no");
    }
    let pairs: [(&str, String); 13] = [
        ("alang", p.preferred_audio_languages.clone()),
        ("slang", p.preferred_subtitle_languages.clone()),
        (
            "sub-auto",
            if p.subtitle_auto_load { "fuzzy" } else { "no" }.to_string(),
        ),
        ("aid", "auto".to_string()),
        (
            "sid",
            if p.subtitles_default_on { "auto" } else { "no" }.to_string(),
        ),
        ("volume", p.volume.to_string()),
        ("mute", if p.muted { "yes" } else { "no" }.to_string()),
        ("speed", "1".to_string()),
        ("video-aspect-override", "-1".to_string()),
        ("panscan", "0".to_string()),
        ("sub-delay", "0".to_string()),
        ("pause", "no".to_string()),
        ("start", "0".to_string()),
    ];
    for (name, value) in pairs {
        if let Err(e) = mpv.set(name, &value) {
            // visible, because the picture or the sound then differs from what Settings says (a
            // hardware decoder this libmpv does not have, say); the player's statistics show the
            // decoder that is really in use
            warn!(name, value = %value, "libmpv did not accept a setting: {e}");
            refused.push(format!("{name}={value} ({e})"));
        }
    }
    refused
}

fn friendly_error(mpv_error: Option<&str>, logs: &[String]) -> String {
    let mut text = match mpv_error {
        Some(e) if !e.trim().is_empty() => format!("This file could not be played ({}).", e.trim()),
        _ => "This file could not be played.".to_string(),
    };
    if let Some(last) = logs.last() {
        text.push_str(&format!(" libmpv said: {last}"));
    }
    text
}

fn derive_state(session: &Session) -> PlaybackState {
    if !session.loaded {
        PlaybackState::Loading
    } else if session.paused {
        PlaybackState::Paused
    } else {
        PlaybackState::Playing
    }
}

/// Applies one libmpv event to the snapshot and says what has to happen next.
fn reduce(inner: &mut Inner, ev: MpvEvent, now: Instant) -> Effect {
    let mut fx = Effect::default();
    let Some(session) = inner.session.as_ref() else {
        return fx;
    };
    // until our file has started, everything that arrives belongs to the file before it
    if !session.started && !matches!(ev, MpvEvent::StartFile { .. } | MpvEvent::Log { .. }) {
        return fx;
    }

    // the end of the file takes the session with it
    if let MpvEvent::EndFile {
        entry,
        reason,
        error,
    } = &ev
    {
        if session.entry != Some(*entry) {
            return fx;
        }
        let kind = match reason {
            EndReason::Eof => FinishKind::Ended,
            EndReason::Error => {
                FinishKind::Failed(friendly_error(error.as_deref(), &session.errors))
            }
            // stopping and switching are finished where they are requested
            _ => return fx,
        };
        let session = inner.session.take().expect("checked above");
        let duration = inner.snap.duration;
        inner.snap.buffering = false;
        let position = match &kind {
            FinishKind::Ended => {
                let end = duration.unwrap_or(inner.snap.position);
                inner.snap.state = PlaybackState::Ended;
                inner.snap.position = end;
                end
            }
            FinishKind::Failed(message) => {
                inner.snap.state = PlaybackState::Error;
                inner.snap.error = Some(message.clone());
                inner.snap.position
            }
        };
        inner.last_emit = now;
        fx.emit = true;
        fx.finish = Some(Finish {
            session,
            position,
            duration,
            kind,
        });
        return fx;
    }

    let Inner {
        session,
        snap,
        last_emit,
        ..
    } = inner;
    let Some(session) = session.as_mut() else {
        return fx;
    };
    let mut throttled = false;
    match ev {
        MpvEvent::StartFile { entry } => {
            if session.entry == Some(entry) || (session.entry.is_none() && !session.started) {
                session.entry = Some(entry);
                session.started = true;
            }
        }
        MpvEvent::FileLoaded => {
            session.loaded = true;
            snap.state = derive_state(session);
            fx.emit = true;
            fx.read_tracks = true;
        }
        MpvEvent::Property(p) => match p {
            Observed::TimePos(Some(t)) => {
                snap.position = t.max(0.0);
                throttled = true;
                fx.emit = true;
            }
            Observed::TimePos(None) => {}
            Observed::Duration(Some(d)) if d > 0.0 => {
                snap.duration = Some(d);
                fx.emit = true;
            }
            Observed::Duration(_) => {}
            Observed::Pause(paused) => {
                let was = session.paused;
                session.paused = paused;
                if session.loaded {
                    snap.state = derive_state(session);
                }
                fx.emit = true;
                fx.save = paused && !was && session.loaded;
            }
            Observed::Volume(v) => {
                snap.volume = v;
                fx.emit = true;
            }
            Observed::Mute(m) => {
                snap.muted = m;
                fx.emit = true;
            }
            Observed::Speed(s) => {
                snap.speed = s;
                fx.emit = true;
            }
            Observed::PausedForCache(b) => {
                snap.buffering = b;
                fx.emit = true;
            }
            Observed::Seekable(b) => {
                snap.seekable = b;
                fx.emit = true;
            }
            Observed::HwdecCurrent(h) => {
                snap.hwdec_current = h;
                fx.emit = true;
            }
            Observed::SubDelay(d) => {
                snap.subtitle_delay = d;
                fx.emit = true;
            }
            Observed::Tracks => fx.read_tracks = session.loaded,
        },
        MpvEvent::Seek => session.seek_pending = true,
        MpvEvent::PlaybackRestart => {
            if session.loaded {
                fx.emit = true;
                if !session.reported {
                    session.reported = true;
                    fx.report_start = true;
                }
                if session.seek_pending {
                    session.seek_pending = false;
                    fx.save = true;
                }
            }
        }
        MpvEvent::Log { level, text } => {
            if (level == "error" || level == "fatal") && !text.is_empty() {
                session.errors.push(text);
                if session.errors.len() > 8 {
                    session.errors.remove(0);
                }
            }
        }
        MpvEvent::EndFile { .. } | MpvEvent::Shutdown => {}
    }
    if throttled {
        if now.duration_since(*last_emit) >= EMIT_EVERY {
            *last_emit = now;
        } else {
            fx.emit = false;
        }
    } else if fx.emit {
        *last_emit = now;
    }
    fx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_renderers_are_recognised_by_name() {
        for name in [
            "llvmpipe (LLVM 20.1.2, 256 bits)",
            "Mesa Software Rasterizer",
            "softpipe",
            "SWRAST",
        ] {
            assert!(is_software_renderer(name), "{name}");
        }
        for name in [
            "NVIDIA GeForce RTX 4070/PCIe/SSE2",
            "AMD Radeon RX 7800 XT (radeonsi, navi32)",
            "Mesa Intel(R) UHD Graphics 770 (ADL-S GT1)",
            "",
        ] {
            assert!(!is_software_renderer(name), "{name}");
        }
    }

    #[test]
    fn extra_mpv_options_are_parsed_leniently() {
        assert!(extra_options(None).is_empty());
        assert!(extra_options(Some("")).is_empty());
        assert_eq!(
            extra_options(Some("opengl-pbo=no, gpu-dumb-mode = yes")),
            vec![
                ("opengl-pbo".to_string(), "no".to_string()),
                ("gpu-dumb-mode".to_string(), "yes".to_string())
            ]
        );
        // no key, no value separator, or a command-line style flag: skipped
        assert_eq!(
            extra_options(Some("=x,novalue,--fs=yes,a=b=c")),
            vec![("a".to_string(), "b=c".to_string())]
        );
    }

    fn long_ago() -> Instant {
        Instant::now()
            .checked_sub(Duration::from_secs(60))
            .unwrap_or_else(Instant::now)
    }

    fn inner(entry: Option<i64>) -> Inner {
        Inner {
            mpv: None,
            session: Some(Session {
                episode_id: 1,
                media_id: 2,
                started_at: 0,
                start_position: 0.0,
                entry,
                started: false,
                loaded: false,
                paused: false,
                seek_pending: false,
                reported: false,
                last_saved: Instant::now(),
                errors: Vec::new(),
            }),
            snap: PlayerSnapshot {
                state: PlaybackState::Loading,
                ..idle_snapshot(&Settings::default())
            },
            last_emit: long_ago(),
        }
    }

    fn started_and_loaded(entry: i64) -> Inner {
        let mut i = inner(Some(entry));
        let now = Instant::now();
        reduce(&mut i, MpvEvent::StartFile { entry }, now);
        reduce(&mut i, MpvEvent::FileLoaded, now);
        i
    }

    #[test]
    fn events_of_the_previous_file_are_ignored_until_ours_starts() {
        let mut i = inner(Some(5));
        let now = Instant::now();
        let fx = reduce(
            &mut i,
            MpvEvent::Property(Observed::TimePos(Some(99.0))),
            now,
        );
        assert!(
            !fx.emit,
            "a position from the old file must not reach the screen"
        );
        assert_eq!(i.snap.position, 0.0);
        let fx = reduce(
            &mut i,
            MpvEvent::EndFile {
                entry: 4,
                reason: EndReason::Eof,
                error: None,
            },
            now,
        );
        assert!(
            fx.finish.is_none() && i.session.is_some(),
            "the old file's end is not ours"
        );
        // a start of another entry does not make the file ours either
        reduce(&mut i, MpvEvent::StartFile { entry: 4 }, now);
        assert!(!i.session.as_ref().unwrap().started);
        reduce(&mut i, MpvEvent::StartFile { entry: 5 }, now);
        assert!(i.session.as_ref().unwrap().started);
        let fx = reduce(
            &mut i,
            MpvEvent::Property(Observed::TimePos(Some(1.5))),
            now,
        );
        assert!(fx.emit);
        assert_eq!(i.snap.position, 1.5);
    }

    #[test]
    fn without_a_known_entry_the_first_start_is_taken() {
        let mut i = inner(None);
        reduce(&mut i, MpvEvent::StartFile { entry: 9 }, Instant::now());
        let s = i.session.as_ref().unwrap();
        assert!(s.started);
        assert_eq!(s.entry, Some(9));
    }

    #[test]
    fn the_end_of_the_file_finishes_the_session_once() {
        let mut i = started_and_loaded(5);
        let now = Instant::now();
        reduce(
            &mut i,
            MpvEvent::Property(Observed::Duration(Some(100.0))),
            now,
        );
        reduce(
            &mut i,
            MpvEvent::Property(Observed::TimePos(Some(97.0))),
            now,
        );
        let fx = reduce(
            &mut i,
            MpvEvent::EndFile {
                entry: 5,
                reason: EndReason::Eof,
                error: None,
            },
            now,
        );
        let finish = fx.finish.expect("EOF finishes the session");
        assert_eq!(finish.kind, FinishKind::Ended);
        assert_eq!(
            finish.position, 100.0,
            "the end of the file counts as its full length"
        );
        assert_eq!(finish.duration, Some(100.0));
        assert!(fx.emit);
        assert!(i.session.is_none());
        assert_eq!(i.snap.state, PlaybackState::Ended);
        // later events find no session
        let fx = reduce(
            &mut i,
            MpvEvent::Property(Observed::TimePos(Some(3.0))),
            now,
        );
        assert!(!fx.emit && fx.finish.is_none());
    }

    #[test]
    fn a_failed_file_reports_mpvs_reason_and_last_error() {
        let mut i = inner(Some(5));
        let now = Instant::now();
        reduce(&mut i, MpvEvent::StartFile { entry: 5 }, now);
        reduce(
            &mut i,
            MpvEvent::Log {
                level: "warn".into(),
                text: "ignored".into(),
            },
            now,
        );
        reduce(
            &mut i,
            MpvEvent::Log {
                level: "error".into(),
                text: "Failed to recognize file format.".into(),
            },
            now,
        );
        let fx = reduce(
            &mut i,
            MpvEvent::EndFile {
                entry: 5,
                reason: EndReason::Error,
                error: Some("unrecognized file format".into()),
            },
            now,
        );
        let finish = fx.finish.expect("an error finishes the session");
        let FinishKind::Failed(message) = finish.kind else {
            panic!("expected a failure");
        };
        assert!(message.contains("unrecognized file format"), "{message}");
        assert!(
            message.contains("Failed to recognize file format."),
            "{message}"
        );
        assert!(
            !message.contains("ignored"),
            "warnings are not shown to the viewer"
        );
        assert_eq!(i.snap.state, PlaybackState::Error);
        assert_eq!(i.snap.error.as_deref(), Some(message.as_str()));
    }

    #[test]
    fn stopping_and_quitting_are_finished_by_the_caller() {
        let mut i = started_and_loaded(5);
        for reason in [EndReason::Stop, EndReason::Quit, EndReason::Redirect] {
            let fx = reduce(
                &mut i,
                MpvEvent::EndFile {
                    entry: 5,
                    reason,
                    error: None,
                },
                Instant::now(),
            );
            assert!(fx.finish.is_none());
            assert!(i.session.is_some());
        }
    }

    #[test]
    fn position_updates_reach_the_interface_four_times_a_second_at_most() {
        let mut i = started_and_loaded(5);
        i.last_emit = long_ago();
        let t0 = Instant::now();
        let tick = |i: &mut Inner, at: Instant, pos: f64| {
            reduce(i, MpvEvent::Property(Observed::TimePos(Some(pos))), at).emit
        };
        assert!(tick(&mut i, t0, 1.0));
        assert!(!tick(&mut i, t0 + Duration::from_millis(40), 1.04));
        assert!(!tick(&mut i, t0 + Duration::from_millis(200), 1.2));
        assert!(tick(&mut i, t0 + Duration::from_millis(260), 1.26));
        assert_eq!(
            i.snap.position, 1.26,
            "dropped updates still advance the position"
        );
    }

    #[test]
    fn pausing_asks_for_one_save() {
        let mut i = started_and_loaded(5);
        let now = Instant::now();
        let fx = reduce(&mut i, MpvEvent::Property(Observed::Pause(true)), now);
        assert!(fx.save && fx.emit);
        assert_eq!(i.snap.state, PlaybackState::Paused);
        let fx = reduce(&mut i, MpvEvent::Property(Observed::Pause(true)), now);
        assert!(!fx.save, "pausing twice saves once");
        let fx = reduce(&mut i, MpvEvent::Property(Observed::Pause(false)), now);
        assert!(!fx.save);
        assert_eq!(i.snap.state, PlaybackState::Playing);
    }

    #[test]
    fn a_seek_is_saved_when_playback_restarts() {
        let mut i = started_and_loaded(5);
        let now = Instant::now();
        assert!(!reduce(&mut i, MpvEvent::Seek, now).save);
        assert!(reduce(&mut i, MpvEvent::PlaybackRestart, now).save);
        assert!(!reduce(&mut i, MpvEvent::PlaybackRestart, now).save);
    }

    #[test]
    fn tracks_are_only_read_once_the_file_is_loaded() {
        let mut i = inner(Some(5));
        let now = Instant::now();
        reduce(&mut i, MpvEvent::StartFile { entry: 5 }, now);
        assert!(!reduce(&mut i, MpvEvent::Property(Observed::Tracks), now).read_tracks);
        assert!(reduce(&mut i, MpvEvent::FileLoaded, now).read_tracks);
        assert!(reduce(&mut i, MpvEvent::Property(Observed::Tracks), now).read_tracks);
    }

    #[test]
    fn a_vanished_position_keeps_the_last_one() {
        let mut i = started_and_loaded(5);
        let now = Instant::now();
        reduce(
            &mut i,
            MpvEvent::Property(Observed::TimePos(Some(42.0))),
            now,
        );
        reduce(&mut i, MpvEvent::Property(Observed::TimePos(None)), now);
        assert_eq!(i.snap.position, 42.0);
    }

    #[test]
    fn labels_follow_the_interface() {
        assert_eq!(episode_label(1, 3), "S01E03");
        assert_eq!(episode_label(12, 104), "S12E104");
        assert_eq!(episode_label(0, 2), "E02");
    }

    #[test]
    fn picture_shapes_are_validated() {
        for ok in ["auto", "FILL", "16:9", "2.35:1", "1.78", " 4:3 "] {
            assert!(normalize_aspect(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "wide",
            "16:",
            ":9",
            "0:1",
            "-1",
            "16:9:1",
            "1e999",
            "$(rm -rf /)",
        ] {
            assert!(normalize_aspect(bad).is_err(), "{bad}");
        }
        assert_eq!(normalize_aspect(" 16:9 ").unwrap(), "16:9");
    }
}
