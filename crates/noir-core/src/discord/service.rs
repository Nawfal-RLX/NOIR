//! The connection to the Discord app, for as long as the person wants it, and not a moment longer.
//!
//! One background task owns everything. It reads three things: the settings (is it on, may the title be
//! named), the player's state (the engine's event stream) and what Discord says. It writes two things: the
//! profile (`SET_ACTIVITY`) and the status the Settings screen shows.
//!
//! * **Off means off.** While the setting is off, or the consent is not given, the task looks at nothing and
//!   opens nothing: no endpoint is listed, no socket is touched.
//! * **On means looking, politely.** When Discord is not there, NOIR looks again after a few seconds, then
//!   less often (never more rarely than [`Timing::retry_max`]), and the first look after switching on is
//!   at once. A look is a few dozen `stat` calls in the person's own runtime and temporary directories.
//! * **The profile follows the player**, changing at most once every [`Timing::min_gap`] (Discord allows
//!   about five changes in twenty seconds); the newest state always wins, and the bar Discord draws is
//!   not "changed" by playback moving along, only by a seek, a pause, a speed change or another episode.
//! * **A card Discord will not take is not insisted on.** The card is the rich one ([`Look::Rich`]); if
//!   Discord answers it with an error, the rest of that connection uses the plain one ([`Look::Plain`]),
//!   sent once more at once. Every new connection starts with the rich card again.
//! * **Clearing.** Switching off, withdrawing the consent, losing the settings or closing NOIR clears the
//!   line first. (And Discord clears it by itself when the process is gone: the `pid` it is filed under.)
//! * **Nothing about the person is kept or logged**: the user name Discord greets NOIR with is held in memory
//!   for the Settings screen, and the title, the episode and the file are never written to the log.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{split, WriteHalf};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

use super::activity::{activity_json, presence_with, Look, Pictures, Presence};
use super::protocol::{self, Frame, OP_CLOSE, OP_FRAME, OP_HANDSHAKE, OP_PING, OP_PONG};
use super::transport::{self, BoxStream, Endpoints};
use super::{DiscordState, DiscordStatus, Shown, APPLICATION_ID};
use crate::config::Settings;
use crate::services::events::{Event, EventBus};
use crate::util::now_secs;

/// What the person has asked for: the two settings this module looks at, with the consent folded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiscordConfig {
    /// Connect at all. Only ever true when the person consented *and* switched it on.
    pub enabled: bool,
    /// Name the title and the episode (otherwise "A private screening").
    pub show_activity: bool,
}

impl DiscordConfig {
    pub fn from_settings(settings: &Settings) -> Self {
        let d = &settings.discord;
        Self {
            // checked here as well as in `Settings::sanitize`: a settings value that skipped that step
            // still cannot make NOIR connect
            enabled: d.enabled && d.consent_given,
            show_activity: d.show_activity,
        }
    }
}

/// How long things take. The defaults are for people; the tests use short ones.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Before looking for Discord again, the first time. It doubles up to `retry_max`.
    pub retry_first: Duration,
    pub retry_max: Duration,
    /// How long Discord has to answer the greeting.
    pub handshake: Duration,
    /// The least time between two changes of the profile.
    pub min_gap: Duration,
    /// How long to wait for the line to be cleared when closing.
    pub clear_grace: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            retry_first: Duration::from_secs(5),
            retry_max: Duration::from_secs(15),
            handshake: Duration::from_secs(5),
            min_gap: Duration::from_secs(4),
            clear_grace: Duration::from_millis(750),
        }
    }
}

pub struct DiscordOptions {
    pub endpoints: Endpoints,
    /// The Discord application this is shown as.
    pub application_id: String,
    pub timing: Timing,
    /// Which pictures may be named to Discord.
    pub pictures: Pictures,
}

impl DiscordOptions {
    /// Where Discord really is, as the application NOIR is registered as.
    pub fn system() -> Self {
        Self {
            endpoints: Endpoints::system(),
            application_id: APPLICATION_ID.to_string(),
            timing: Timing::default(),
            pictures: Pictures::public_only(),
        }
    }
}

struct Shared {
    status: Mutex<DiscordStatus>,
    events: EventBus,
}

impl Shared {
    fn get(&self) -> DiscordStatus {
        self.status.lock().unwrap().clone()
    }

    /// Records the status and tells the windows, when it is not what they were told already.
    fn set(&self, next: DiscordStatus) {
        {
            let mut current = self.status.lock().unwrap();
            if *current == next {
                return;
            }
            *current = next.clone();
        }
        self.events.emit(Event::Discord(next));
    }

    fn set_shown(&self, shown: Shown) {
        let mut next = self.get();
        next.shown = shown;
        self.set(next);
    }
}

fn status(state: DiscordState, detail: Option<&str>) -> DiscordStatus {
    DiscordStatus {
        state,
        detail: detail.map(str::to_string),
        user: None,
        shown: Shown::None,
    }
}

pub struct DiscordService {
    shared: Arc<Shared>,
    stop: CancellationToken,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl DiscordService {
    /// Starts the task. It does nothing visible until the settings say so; it follows `settings` and the
    /// player's state on `events` from then on, and ends when `stop` is cancelled or [`Self::shutdown`] is
    /// called (clearing the profile first).
    pub fn start(
        options: DiscordOptions,
        settings: watch::Receiver<Settings>,
        events: EventBus,
        stop: &CancellationToken,
    ) -> Arc<Self> {
        let shared = Arc::new(Shared {
            status: Mutex::new(DiscordStatus::default()),
            events: events.clone(),
        });
        let stop = stop.child_token();
        let cfg = DiscordConfig::from_settings(&settings.borrow());
        let runner = Runner {
            opts: options,
            shared: shared.clone(),
            settings,
            player: events.subscribe(),
            stop: stop.clone(),
            cfg,
            latest: None,
            nonce: 0,
            look: Look::Rich,
            rich_nonce: None,
        };
        let task = tokio::spawn(runner.run());
        Arc::new(Self {
            shared,
            stop,
            task: Mutex::new(Some(task)),
        })
    }

    pub fn status(&self) -> DiscordStatus {
        self.shared.get()
    }

    /// Clears the profile, closes the connection and ends the task.
    pub async fn shutdown(&self) {
        self.stop.cancel();
        let task = self.task.lock().unwrap().take();
        if let Some(task) = task {
            // clearing the line has its own limit; this one only keeps a stuck task from holding anything up
            let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        }
    }
}

/// Why a connection is over, or could not be made.
enum Fail {
    /// Nothing is listening: Discord is not running (or not reachable). The ordinary case.
    NotRunning,
    /// Discord was there and ended the connection (it was closed, or it quit).
    Lost,
    /// Discord answered, and would not have NOIR.
    Refused,
    /// Something answered that is not speaking Discord's protocol.
    NotDiscord,
    /// Something answered, and then nothing more.
    Silent,
}

impl Fail {
    fn status(&self) -> DiscordStatus {
        match self {
            Fail::NotRunning => status(
                DiscordState::Waiting,
                Some("Discord is not running, or its local connection cannot be reached. NOIR keeps looking."),
            ),
            Fail::Lost => status(
                DiscordState::Waiting,
                Some("Discord closed the connection. NOIR keeps looking."),
            ),
            Fail::Refused => status(
                DiscordState::Error,
                Some("Discord did not accept the connection. NOIR tries again now and then."),
            ),
            Fail::NotDiscord => status(
                DiscordState::Error,
                Some("Something answered at Discord's address that is not speaking Discord's protocol. NOIR tries again now and then."),
            ),
            Fail::Silent => status(
                DiscordState::Error,
                Some("Discord did not answer. NOIR tries again now and then."),
            ),
        }
    }
}

/// A connection that has said hello.
struct Conn {
    writer: WriteHalf<BoxStream>,
    frames: mpsc::Receiver<io::Result<Frame>>,
    reader: JoinHandle<()>,
    user: Option<String>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

enum Wake {
    Stop,
    /// The settings changed (the new config is in `Runner::cfg`).
    Settings,
    Elapsed,
}

enum Ended {
    Stop,
    Settings,
    Lost(Fail),
}

struct Runner {
    opts: DiscordOptions,
    shared: Arc<Shared>,
    settings: watch::Receiver<Settings>,
    player: broadcast::Receiver<Arc<Event>>,
    stop: CancellationToken,
    cfg: DiscordConfig,
    /// The last `PlayerState` event and the second it came in: kept while Discord is off too, so that
    /// switching it on mid-film is right. The profile's clock is worked out from *that* second, not from
    /// whenever the profile is next looked at, so a player that falls quiet cannot make the clock run away.
    latest: Option<(Arc<Event>, i64)>,
    nonce: u64,
    /// The card in use on this connection: the rich one until Discord refuses it.
    look: Look,
    /// The nonce of the last rich card sent, so that an error can be told to be about it.
    rich_nonce: Option<u64>,
}

/// What a frame from Discord changed.
enum Reaction {
    Nothing,
    /// The rich card was refused: the plain one is used from now on, and must be sent.
    FellBack,
}

impl Runner {
    async fn run(mut self) {
        self.run_until_stopped().await;
        // whatever ended the task, the Settings screen is not left saying "connected"
        self.shared.set(DiscordStatus::default());
    }

    async fn run_until_stopped(&mut self) {
        let timing = self.opts.timing;
        let mut delay = timing.retry_first;
        loop {
            if self.stop.is_cancelled() {
                return;
            }
            if !self.cfg.enabled {
                self.shared.set(DiscordStatus::default());
                match self.idle().await {
                    Wake::Stop => return,
                    _ => {
                        delay = timing.retry_first;
                        continue;
                    }
                }
            }

            // "Connecting" is for the first look; looking again keeps saying what was said before
            if self.shared.get().state == DiscordState::Disabled {
                self.shared.set(status(DiscordState::Connecting, None));
            }
            match self.dial().await {
                Ok(conn) => {
                    delay = timing.retry_first;
                    let mut greeted = status(DiscordState::Connected, None);
                    greeted.user = conn.user.clone();
                    self.shared.set(greeted);
                    match self.session(conn).await {
                        Ended::Stop => return,
                        Ended::Settings => continue,
                        Ended::Lost(why) => self.shared.set(why.status()),
                    }
                }
                Err(why) => self.shared.set(why.status()),
            }

            match self.pause(delay).await {
                Wake::Stop => return,
                Wake::Settings => delay = timing.retry_first,
                Wake::Elapsed => delay = (delay * 2).min(timing.retry_max),
            }
        }
    }

    /// Reads the settings again; true when what this module looks at is now different.
    fn settings_changed(&mut self) -> bool {
        let next = DiscordConfig::from_settings(&self.settings.borrow_and_update());
        let changed = next != self.cfg;
        self.cfg = next;
        changed
    }

    fn remember(&mut self, event: Arc<Event>) {
        if matches!(*event, Event::PlayerState(_)) {
            self.latest = Some((event, now_secs()));
        }
    }

    /// Off: wait until it is switched on, keeping an eye on the player so the first look is right.
    async fn idle(&mut self) -> Wake {
        loop {
            tokio::select! {
                _ = self.stop.cancelled() => return Wake::Stop,
                changed = self.settings.changed() => {
                    if changed.is_err() {
                        return Wake::Stop;
                    }
                    self.settings_changed();
                    if self.cfg.enabled {
                        return Wake::Settings;
                    }
                }
                event = self.player.recv() => match event {
                    Ok(e) => self.remember(e),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Wake::Stop,
                },
            }
        }
    }

    /// Waiting to look again; a change of the settings cuts it short.
    async fn pause(&mut self, delay: Duration) -> Wake {
        let sleep = tokio::time::sleep(delay);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = self.stop.cancelled() => return Wake::Stop,
                _ = &mut sleep => return Wake::Elapsed,
                changed = self.settings.changed() => {
                    if changed.is_err() {
                        return Wake::Stop;
                    }
                    // any other setting (the volume, the theme) is none of this module's business
                    if self.settings_changed() {
                        return Wake::Settings;
                    }
                }
                event = self.player.recv() => match event {
                    Ok(e) => self.remember(e),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Wake::Stop,
                },
            }
        }
    }

    /// Looks for Discord at each of its endpoints and says hello to the first that answers.
    async fn dial(&mut self) -> Result<Conn, Fail> {
        let mut worst = Fail::NotRunning;
        for target in self.opts.endpoints.targets() {
            if self.stop.is_cancelled() {
                return Err(Fail::NotRunning);
            }
            let stream = match transport::connect(&target).await {
                Ok(stream) => stream,
                Err(e) => {
                    // not there, not a socket, someone else's: the ordinary ways of "Discord is not here"
                    debug!(kind = ?e.kind(), "nothing usable at a Discord endpoint");
                    continue;
                }
            };
            match self.greet(stream).await {
                Ok(conn) => return Ok(conn),
                Err(why) => worst = why,
            }
        }
        Err(worst)
    }

    /// The greeting: `{"v":1,"client_id":…}`, then Discord's `READY` with the name it knows the person by.
    async fn greet(&mut self, stream: BoxStream) -> Result<Conn, Fail> {
        let (mut reader, mut writer) = split(stream);
        let hello = json!({ "v": 1, "client_id": self.opts.application_id });
        let timing = self.opts.timing;
        let sent = tokio::time::timeout(
            timing.handshake,
            protocol::write_frame(&mut writer, OP_HANDSHAKE, &hello),
        )
        .await;
        match sent {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(Fail::Lost),
            Err(_) => return Err(Fail::Silent),
        }

        let ready = tokio::time::timeout(timing.handshake, async {
            loop {
                let frame =
                    protocol::read_frame(&mut reader)
                        .await
                        .map_err(|e| match e.kind() {
                            io::ErrorKind::InvalidData => Fail::NotDiscord,
                            _ => Fail::Lost,
                        })?;
                match frame.op {
                    OP_PING => {
                        let _ = protocol::write_raw(&mut writer, OP_PONG, &frame.payload).await;
                    }
                    OP_CLOSE => return Err(Fail::Refused),
                    OP_FRAME => {
                        let Some(json) = frame.json() else {
                            return Err(Fail::NotDiscord);
                        };
                        match json.get("evt").and_then(Value::as_str) {
                            Some("READY") => return Ok(user_of(&json)),
                            Some("ERROR") => return Err(Fail::Refused),
                            _ => {}
                        }
                    }
                    _ => return Err(Fail::NotDiscord),
                }
            }
        })
        .await;
        let user = match ready {
            Ok(Ok(user)) => user,
            Ok(Err(why)) => return Err(why),
            Err(_) => return Err(Fail::Silent),
        };

        // from here on a task reads, so that waiting for Discord never holds up the profile
        let (tx, frames) = mpsc::channel(16);
        let reader = tokio::spawn(async move {
            loop {
                let frame = protocol::read_frame(&mut reader).await;
                let failed = frame.is_err();
                if tx.send(frame).await.is_err() || failed {
                    return;
                }
            }
        });
        info!("connected to the Discord app on this computer");
        Ok(Conn {
            writer,
            frames,
            reader,
            user,
        })
    }

    /// What the profile should say now. (How long the library has been open is for [`Self::session`] to
    /// say: it knows when this connection began and when the last film ended.)
    fn want(&self) -> Presence {
        let Some((event, at)) = &self.latest else {
            return Presence::Browsing { since: now_secs() };
        };
        match &**event {
            Event::PlayerState(snapshot) => {
                presence_with(snapshot, self.cfg.show_activity, *at, self.opts.pictures)
            }
            _ => Presence::Browsing { since: *at },
        }
    }

    /// One `SET_ACTIVITY`; with no presence it clears the line.
    async fn send(&mut self, conn: &mut Conn, presence: Option<&Presence>) -> io::Result<()> {
        self.nonce += 1;
        let mut args = json!({ "pid": std::process::id() });
        if let Some(p) = presence {
            args["activity"] = activity_json(p, self.look);
            self.rich_nonce = (self.look == Look::Rich).then_some(self.nonce);
        }
        let command =
            json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": self.nonce.to_string() });
        protocol::write_frame(&mut conn.writer, OP_FRAME, &command).await
    }

    /// Clears the line, within the time allowed. Best effort: Discord clears it itself when we are gone.
    async fn clear(&mut self, conn: &mut Conn) {
        let grace = self.opts.timing.clear_grace;
        let _ = tokio::time::timeout(grace, self.send(conn, None)).await;
        self.shared.set_shown(Shown::None);
    }

    async fn session(&mut self, mut conn: Conn) -> Ended {
        let min_gap = self.opts.timing.min_gap;
        // every connection starts with the full card: it may be another Discord than the last
        self.look = Look::Rich;
        self.rich_nonce = None;
        // what the profile says (as far as we know), and when it last changed
        let mut shown: Option<Presence> = None;
        let mut last_sent: Option<Instant> = None;
        // since when the library has been open to itself: since this connection began, or since the last
        // film was left (that is what the clock beside "Exploring the NOIR universe" counts)
        let mut browsing_since = now_secs();
        let mut was_browsing = true;
        loop {
            let mut want = self.want();
            match &mut want {
                Presence::Browsing { since } => {
                    if !was_browsing {
                        browsing_since = now_secs();
                    }
                    was_browsing = true;
                    *since = browsing_since;
                }
                _ => was_browsing = false,
            }
            let wanted_change = shown.as_ref().map_or(true, |s| !s.same_as(&want));
            let due = if wanted_change {
                Some(last_sent.map_or_else(Instant::now, |t| t + min_gap))
            } else {
                None
            };
            if let Some(at) = due {
                if at <= Instant::now() {
                    if self.send(&mut conn, Some(&want)).await.is_err() {
                        return Ended::Lost(Fail::Lost);
                    }
                    self.shared.set_shown(want.shown());
                    shown = Some(want);
                    last_sent = Some(Instant::now());
                    continue;
                }
            }
            let wake_at = due.unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));

            tokio::select! {
                _ = self.stop.cancelled() => {
                    self.clear(&mut conn).await;
                    return Ended::Stop;
                }
                changed = self.settings.changed() => {
                    if changed.is_err() {
                        self.clear(&mut conn).await;
                        return Ended::Stop;
                    }
                    self.settings_changed();
                    if !self.cfg.enabled {
                        self.clear(&mut conn).await;
                        return Ended::Settings;
                    }
                }
                event = self.player.recv() => match event {
                    Ok(e) => self.remember(e),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        self.clear(&mut conn).await;
                        return Ended::Stop;
                    }
                },
                _ = tokio::time::sleep_until(wake_at), if due.is_some() => {}
                frame = conn.frames.recv() => match frame {
                    None | Some(Err(_)) => return Ended::Lost(Fail::Lost),
                    Some(Ok(frame)) => match self.on_frame(&mut conn, frame).await {
                        Ok(Reaction::Nothing) => {}
                        // what is on the profile is not what was meant: say it again, the plain way
                        Ok(Reaction::FellBack) => shown = None,
                        Err(why) => return Ended::Lost(why),
                    },
                },
            }
        }
    }

    async fn on_frame(&mut self, conn: &mut Conn, frame: Frame) -> Result<Reaction, Fail> {
        match frame.op {
            OP_PING => protocol::write_raw(&mut conn.writer, OP_PONG, &frame.payload)
                .await
                .map(|()| Reaction::Nothing)
                .map_err(|_| Fail::Lost),
            OP_CLOSE => Err(Fail::Lost),
            OP_FRAME => {
                // Discord answers every command; only a refusal is worth a word, and only in the log, with
                // its code and none of what NOIR sent.
                if let Some(json) = frame.json() {
                    if json.get("evt").and_then(Value::as_str) == Some("ERROR") {
                        let code = json.pointer("/data/code").and_then(Value::as_i64);
                        let nonce = json
                            .get("nonce")
                            .and_then(Value::as_str)
                            .and_then(|n| n.parse::<u64>().ok());
                        if self.look == Look::Rich && nonce.is_some() && nonce == self.rich_nonce {
                            self.look = Look::Plain;
                            self.rich_nonce = None;
                            info!(?code, "Discord did not take the rich card; the plain one is used on this connection");
                            return Ok(Reaction::FellBack);
                        }
                        debug!(?code, "Discord refused a change of the profile");
                    }
                }
                Ok(Reaction::Nothing)
            }
            _ => Ok(Reaction::Nothing),
        }
    }
}

/// The name Discord greets NOIR with: one clean line, kept for the Settings screen only.
fn user_of(ready: &Value) -> Option<String> {
    let user = ready.pointer("/data/user")?;
    let name = ["global_name", "username"]
        .iter()
        .filter_map(|k| user.get(*k).and_then(Value::as_str))
        .find(|s| !s.trim().is_empty())?;
    let clean: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    let clean = clean.trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_discord_gives_is_one_clean_short_line() {
        let ready =
            |user: Value| json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "user": user } });
        assert_eq!(
            user_of(&ready(
                json!({ "username": "kai", "global_name": "Kai R." })
            )),
            Some("Kai R.".into())
        );
        assert_eq!(
            user_of(&ready(json!({ "username": "kai", "global_name": "  " }))),
            Some("kai".into())
        );
        assert_eq!(
            user_of(&ready(json!({ "username": "ka\u{7}\ni" }))),
            Some("kai".into())
        );
        assert_eq!(
            user_of(&ready(json!({ "username": "x".repeat(500) })))
                .unwrap()
                .chars()
                .count(),
            64
        );
        assert_eq!(user_of(&ready(json!({}))), None);
        assert_eq!(user_of(&json!({ "evt": "READY" })), None);
    }

    #[test]
    fn the_config_needs_the_consent_as_well_as_the_switch() {
        let mut s = Settings::default();
        assert_eq!(
            DiscordConfig::from_settings(&s),
            DiscordConfig {
                enabled: false,
                show_activity: true
            }
        );
        // a value that skipped `sanitize`: on, without consent
        s.discord.enabled = true;
        assert!(!DiscordConfig::from_settings(&s).enabled);
        s.discord.consent_given = true;
        assert!(DiscordConfig::from_settings(&s).enabled);
        s.discord.show_activity = false;
        assert!(!DiscordConfig::from_settings(&s).show_activity);
    }

    fn runner(settings: watch::Receiver<Settings>) -> Runner {
        let events = EventBus::new();
        let cfg = DiscordConfig::from_settings(&settings.borrow());
        Runner {
            cfg,
            opts: DiscordOptions {
                endpoints: Endpoints {
                    dirs: Vec::new(),
                    pipe_prefix: String::new(),
                },
                application_id: "1".into(),
                timing: Timing::default(),
                pictures: Pictures::public_only(),
            },
            shared: Arc::new(Shared {
                status: Mutex::new(DiscordStatus::default()),
                events: events.clone(),
            }),
            player: events.subscribe(),
            stop: CancellationToken::new(),
            settings,
            latest: None,
            nonce: 0,
            look: Look::Rich,
            rich_nonce: None,
        }
    }

    #[tokio::test]
    async fn a_change_of_some_other_setting_is_not_a_change_for_discord() {
        let (tx, rx) = watch::channel(Settings::default());
        let mut runner = runner(rx);
        tx.send_modify(|s| s.player.volume = 33);
        assert!(
            !runner.settings_changed(),
            "the volume is none of Discord's business"
        );
        tx.send_modify(|s| s.appearance.theme = "amoled".into());
        assert!(!runner.settings_changed());
        tx.send_modify(|s| s.discord.consent_given = true);
        assert!(!runner.settings_changed(), "consent alone connects nothing");
        assert!(!runner.cfg.enabled);
        tx.send_modify(|s| s.discord.enabled = true);
        assert!(runner.settings_changed());
        assert!(runner.cfg.enabled);
        tx.send_modify(|s| s.discord.show_activity = false);
        assert!(
            runner.settings_changed(),
            "naming the title or not is a change"
        );
    }

    #[tokio::test]
    async fn the_clock_is_worked_out_from_the_moment_the_player_spoke() {
        use crate::models::{PlaybackState, PlayerSnapshot};
        let (_tx, rx) = watch::channel(Settings::default());
        let mut runner = runner(rx);
        let snapshot = PlayerSnapshot {
            state: PlaybackState::Playing,
            media_title: Some("Tidewater Signals".into()),
            position: 100.0,
            duration: Some(1000.0),
            ..Default::default()
        };
        // heard 40 seconds ago; the player has said nothing since
        let heard = now_secs() - 40;
        runner.latest = Some((Arc::new(Event::PlayerState(Box::new(snapshot))), heard));
        let Presence::Watching { started, ends, .. } = runner.want() else {
            panic!("a title is playing");
        };
        assert_eq!(
            started,
            Some(heard - 100),
            "100 s into the film at the moment it was heard"
        );
        assert_eq!(ends, Some(heard - 100 + 1000));
    }

    #[test]
    fn the_defaults_are_gentle_with_discord() {
        let t = Timing::default();
        // five changes in twenty seconds is what Discord allows
        assert!(t.min_gap * 5 >= Duration::from_secs(20));
        assert!(t.retry_first <= t.retry_max);
        assert!(
            t.retry_max <= Duration::from_secs(60),
            "found again within a minute of Discord starting"
        );
    }
}
