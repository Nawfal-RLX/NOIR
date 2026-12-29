//! A safe handle on one libmpv core, and the thread that listens to it.
//!
//! The wrapper stays small on purpose: create with options, run commands, read and write
//! properties, and turn mpv's events into [`MpvEvent`]s on a channel. Everything about *what
//! to play and what to remember* lives in `service.rs`.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tokio::sync::mpsc::UnboundedSender;

use super::ffi::{
    self, Api, RawEvent, RawEventEndFile, RawEventLog, RawEventProperty, FORMAT_DOUBLE,
    FORMAT_FLAG, FORMAT_NONE, FORMAT_STRING,
};

/// Why a file stopped playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// The file played to its end.
    Eof,
    /// Someone asked for it to stop (including loading another file).
    Stop,
    /// The core is shutting down.
    Quit,
    /// The file could not be opened or decoded.
    Error,
    /// The entry turned out to be a playlist.
    Redirect,
    Unknown,
}

/// A property whose changes the player follows.
#[derive(Debug, Clone, PartialEq)]
pub enum Observed {
    TimePos(Option<f64>),
    Duration(Option<f64>),
    Pause(bool),
    Volume(f64),
    Mute(bool),
    Speed(f64),
    PausedForCache(bool),
    Seekable(bool),
    HwdecCurrent(Option<String>),
    SubDelay(f64),
    /// The list of audio, video and subtitle tracks changed; read it with [`Mpv::tracks`].
    Tracks,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MpvEvent {
    StartFile {
        entry: i64,
    },
    FileLoaded,
    EndFile {
        entry: i64,
        reason: EndReason,
        /// mpv's own wording of what went wrong, for [`EndReason::Error`].
        error: Option<String>,
    },
    Seek,
    PlaybackRestart,
    Property(Observed),
    Log {
        level: String,
        text: String,
    },
    Shutdown,
}

/// One entry of mpv's `track-list`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Track {
    /// `audio`, `video` or `sub`.
    pub kind: String,
    pub id: i64,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub default: bool,
    pub external: bool,
    pub selected: bool,
}

struct Handle(*mut c_void);
// SAFETY: libmpv's client API is thread safe for every call made here; the handle is only
// destroyed after the event thread has been joined (see `Mpv::drop`).
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

/// One libmpv core.
pub struct Mpv {
    api: Arc<Api>,
    handle: Handle,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Set while a render context exists; the core must not be destroyed before it is freed.
    render_alive: Arc<AtomicBool>,
    /// The start-up options libmpv refused (`name=value (why)`): an option that was misspelt, or
    /// that this libmpv does not have, does nothing, and nothing else says so.
    rejected: Vec<String>,
}

fn cstring(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| format!("`{}` contains a NUL byte", s.escape_debug()))
}

/// Properties to follow, with the format mpv should report them in.
const OBSERVED: &[(&str, c_int)] = &[
    ("time-pos", FORMAT_DOUBLE),
    ("duration", FORMAT_DOUBLE),
    ("pause", FORMAT_FLAG),
    ("volume", FORMAT_DOUBLE),
    ("mute", FORMAT_FLAG),
    ("speed", FORMAT_DOUBLE),
    ("paused-for-cache", FORMAT_FLAG),
    ("seekable", FORMAT_FLAG),
    ("hwdec-current", FORMAT_STRING),
    ("sub-delay", FORMAT_DOUBLE),
    ("track-list", FORMAT_NONE),
];

/// The libmpv message level to listen to: `NOIR_MPV_LOG`, if it names one, else `warn`.
fn log_level() -> String {
    const LEVELS: [&str; 9] = [
        "no", "fatal", "error", "warn", "info", "status", "v", "debug", "trace",
    ];
    std::env::var("NOIR_MPV_LOG")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| LEVELS.contains(&v.as_str()))
        .unwrap_or_else(|| "warn".into())
}

impl Mpv {
    /// Creates and initialises a core. `options` are applied first; one that mpv does not know
    /// is skipped (older libmpv builds lack some), anything else that fails is an error.
    pub fn create(
        api: Arc<Api>,
        options: &[(&str, &str)],
        events: UnboundedSender<MpvEvent>,
    ) -> Result<Arc<Mpv>, String> {
        // `mpv_create` returns NULL ("Non-C locale detected") unless the numeric locale is "C", and the
        // window toolkit applies the user's locale while it starts. So the category is confirmed here,
        // immediately before the call that depends on it, and put back if something changed it.
        match crate::locale::ensure_c_numeric() {
            Ok(crate::locale::Repair::Unchanged) => {}
            Ok(crate::locale::Repair::Repaired { was }) => tracing::info!(
                was = %was,
                "the numeric locale had been changed after start-up; it is \"C\" again, as libmpv requires"
            ),
            Err(e) => return Err(format!("libmpv cannot start: {e}")),
        }
        // SAFETY: plain call; a null result means mpv could not allocate its context.
        let raw = unsafe { (api.create)() };
        if raw.is_null() {
            return Err("libmpv could not create a player".into());
        }
        let mut mpv = Mpv {
            api: api.clone(),
            handle: Handle(raw),
            stop: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
            render_alive: Arc::new(AtomicBool::new(false)),
            rejected: Vec::new(),
        };
        for (name, value) in options {
            let (n, v) = (cstring(name)?, cstring(value)?);
            // SAFETY: `raw` is a live, not yet initialised handle; both strings are NUL terminated.
            let rc = unsafe { (api.set_option_string)(raw, n.as_ptr(), v.as_ptr()) };
            if rc < 0 {
                // -5 = option not found, -6 = invalid parameter for this build: not fatal, but
                // never silent (a misspelt option once went unnoticed because this was a debug line)
                mpv.rejected
                    .push(format!("{name}={value} ({})", api.error_text(rc)));
            }
        }
        if !mpv.rejected.is_empty() {
            tracing::warn!(
                options = %mpv.rejected.join(", "),
                "libmpv did not accept some start-up options and ignored them"
            );
        }
        // SAFETY: as above.
        let rc = unsafe { (api.initialize)(raw) };
        if rc < 0 {
            // `mpv` is dropped below, which destroys the half-built core
            return Err(format!("libmpv could not start: {}", api.error_text(rc)));
        }
        for (i, (name, format)) in OBSERVED.iter().enumerate() {
            let n = cstring(name)?;
            // SAFETY: the core is initialised; `n` outlives the call.
            let rc = unsafe { (api.observe_property)(raw, i as u64 + 1, n.as_ptr(), *format) };
            if rc < 0 {
                tracing::debug!(
                    property = name,
                    "libmpv cannot observe a property: {}",
                    api.error_text(rc)
                );
            }
        }
        // warnings and errors by default; `NOIR_MPV_LOG=v` (or `debug`, `trace`) while diagnosing
        let level = cstring(&log_level())?;
        // SAFETY: as above.
        unsafe { (api.request_log_messages)(raw, level.as_ptr()) };

        let mpv = Arc::new(mpv);
        let thread = {
            let api = api.clone();
            let stop = mpv.stop.clone();
            let handle = Handle(raw);
            std::thread::Builder::new()
                .name("noir-mpv-events".into())
                .spawn(move || run_events(&api, &handle, &stop, &events))
                .map_err(|e| format!("could not start the player's event thread: {e}"))?
        };
        *mpv.thread.lock().unwrap() = Some(thread);
        Ok(mpv)
    }

    pub fn api(&self) -> &Arc<Api> {
        &self.api
    }

    /// The raw handle, for the render API. Valid while this `Mpv` lives.
    pub fn raw(&self) -> *mut c_void {
        self.handle.0
    }

    /// The start-up options this libmpv refused, as `name=value (why)`. Empty when all took.
    pub fn rejected_options(&self) -> &[String] {
        &self.rejected
    }

    /// Shared flag the render context raises while it exists.
    pub fn render_flag(&self) -> Arc<AtomicBool> {
        self.render_alive.clone()
    }

    /// Runs an mpv command (`["seek", "10", "relative"]`).
    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<CString> = args.iter().map(|a| cstring(a)).collect::<Result<_, _>>()?;
        let mut pointers: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        pointers.push(ptr::null());
        // SAFETY: a NULL terminated array of NUL terminated strings that outlive the call.
        let rc = unsafe { (self.api.command)(self.handle.0, pointers.as_mut_ptr()) };
        self.check(rc, args.first().copied().unwrap_or("command"))
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let (n, v) = (cstring(name)?, cstring(value)?);
        // SAFETY: live handle, NUL terminated strings.
        let rc = unsafe { (self.api.set_property_string)(self.handle.0, n.as_ptr(), v.as_ptr()) };
        self.check(rc, name)
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = cstring(name).ok()?;
        // SAFETY: live handle; the returned string is copied and then released with mpv_free.
        unsafe {
            let p = (self.api.get_property_string)(self.handle.0, n.as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.api.free)(p.cast());
            Some(s)
        }
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let n = cstring(name).ok()?;
        let mut out: f64 = 0.0;
        // SAFETY: `out` is the 8 byte double mpv writes for FORMAT_DOUBLE.
        let rc = unsafe {
            (self.api.get_property)(
                self.handle.0,
                n.as_ptr(),
                FORMAT_DOUBLE,
                ptr::addr_of_mut!(out).cast(),
            )
        };
        (rc >= 0 && out.is_finite()).then_some(out)
    }

    pub fn get_flag(&self, name: &str) -> Option<bool> {
        let n = cstring(name).ok()?;
        let mut out: c_int = 0;
        // SAFETY: `out` is the int mpv writes for FORMAT_FLAG.
        let rc = unsafe {
            (self.api.get_property)(
                self.handle.0,
                n.as_ptr(),
                FORMAT_FLAG,
                ptr::addr_of_mut!(out).cast(),
            )
        };
        (rc >= 0).then_some(out != 0)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let n = cstring(name).ok()?;
        let mut out: i64 = 0;
        // SAFETY: `out` is the int64 mpv writes for FORMAT_INT64.
        let rc = unsafe {
            (self.api.get_property)(
                self.handle.0,
                n.as_ptr(),
                ffi::FORMAT_INT64,
                ptr::addr_of_mut!(out).cast(),
            )
        };
        (rc >= 0).then_some(out)
    }

    /// The current tracks, read through mpv's `track-list/N/...` properties.
    pub fn tracks(&self) -> Vec<Track> {
        let count = self.get_i64("track-list/count").unwrap_or(0).clamp(0, 256);
        (0..count)
            .filter_map(|i| {
                let p = |field: &str| format!("track-list/{i}/{field}");
                let text = |field: &str| self.get_string(&p(field)).filter(|s| !s.is_empty());
                Some(Track {
                    kind: text("type")?,
                    id: self.get_i64(&p("id"))?,
                    title: text("title"),
                    lang: text("lang"),
                    codec: text("codec"),
                    default: self.get_flag(&p("default")).unwrap_or(false),
                    external: self.get_flag(&p("external")).unwrap_or(false),
                    selected: self.get_flag(&p("selected")).unwrap_or(false),
                })
            })
            .collect()
    }

    pub fn version(&self) -> Option<String> {
        self.get_string("mpv-version")
    }

    fn check(&self, rc: c_int, what: &str) -> Result<(), String> {
        if rc >= 0 {
            Ok(())
        } else {
            Err(format!("{what}: {}", self.api.error_text(rc)))
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // SAFETY: the handle is live until `terminate_destroy` below.
        unsafe { (self.api.wakeup)(self.handle.0) };
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
        if self.render_alive.load(Ordering::Acquire) {
            // The video surface still owns a render context. mpv must not be destroyed before
            // it is freed (undefined behaviour), so stop the playback and give the core up to
            // the operating system instead.
            tracing::warn!(
                "the render context is still alive; leaving the libmpv core to process exit"
            );
            let _ = self.command(&["stop"]);
            return;
        }
        // SAFETY: the event thread has finished and no render context exists.
        unsafe { (self.api.terminate_destroy)(self.handle.0) };
    }
}

fn end_reason(code: c_int) -> EndReason {
    match code {
        ffi::END_EOF => EndReason::Eof,
        ffi::END_STOP => EndReason::Stop,
        ffi::END_QUIT => EndReason::Quit,
        ffi::END_ERROR => EndReason::Error,
        ffi::END_REDIRECT => EndReason::Redirect,
        _ => EndReason::Unknown,
    }
}

/// Reads a (name, format, data) property record from an event.
///
/// # Safety
/// `ev.data` must point at a `mpv_event_property` that stays valid for the call.
unsafe fn read_property(ev: &RawEvent) -> Option<Observed> {
    if ev.data.is_null() {
        return None;
    }
    // SAFETY: guaranteed by the caller.
    let p = unsafe { &*(ev.data as *const RawEventProperty) };
    if p.name.is_null() {
        return None;
    }
    // SAFETY: mpv hands out NUL terminated names.
    let name = unsafe { CStr::from_ptr(p.name) }.to_str().ok()?;
    let double = || {
        // SAFETY: format says the payload is a double.
        (p.format == FORMAT_DOUBLE && !p.data.is_null()).then(|| unsafe { *(p.data as *const f64) })
    };
    let flag = || {
        // SAFETY: format says the payload is an int flag.
        (p.format == FORMAT_FLAG && !p.data.is_null())
            .then(|| unsafe { *(p.data as *const c_int) } != 0)
    };
    let string = || {
        if p.format != FORMAT_STRING || p.data.is_null() {
            return None;
        }
        // SAFETY: format says the payload is a `char *`.
        let s = unsafe { *(p.data as *const *const c_char) };
        (!s.is_null()).then(|| unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
    };
    Some(match name {
        "time-pos" => Observed::TimePos(double()),
        "duration" => Observed::Duration(double()),
        "pause" => Observed::Pause(flag().unwrap_or(false)),
        "volume" => Observed::Volume(double()?),
        "mute" => Observed::Mute(flag().unwrap_or(false)),
        "speed" => Observed::Speed(double()?),
        "paused-for-cache" => Observed::PausedForCache(flag().unwrap_or(false)),
        "seekable" => Observed::Seekable(flag().unwrap_or(false)),
        "hwdec-current" => Observed::HwdecCurrent(string().filter(|s| s != "no" && !s.is_empty())),
        "sub-delay" => Observed::SubDelay(double()?),
        "track-list" => Observed::Tracks,
        _ => return None,
    })
}

fn run_events(api: &Api, handle: &Handle, stop: &AtomicBool, tx: &UnboundedSender<MpvEvent>) {
    while !stop.load(Ordering::Acquire) {
        // SAFETY: the handle is live until this thread has been joined. The returned event is
        // valid until the next call, and is copied out before then.
        let raw = unsafe { (api.wait_event)(handle.0, 0.25) };
        if raw.is_null() {
            continue;
        }
        // SAFETY: non-null, see above.
        let ev = unsafe { &*raw };
        let out = match ev.event_id {
            ffi::EVENT_NONE => None,
            ffi::EVENT_SHUTDOWN => Some(MpvEvent::Shutdown),
            ffi::EVENT_START_FILE => {
                let entry = if ev.data.is_null() {
                    0
                } else {
                    // SAFETY: start-file events carry an int64 playlist entry id.
                    unsafe { *(ev.data as *const i64) }
                };
                Some(MpvEvent::StartFile { entry })
            }
            ffi::EVENT_END_FILE if !ev.data.is_null() => {
                // SAFETY: end-file events carry an `mpv_event_end_file`.
                let e = unsafe { &*(ev.data as *const RawEventEndFile) };
                let reason = end_reason(e.reason);
                Some(MpvEvent::EndFile {
                    entry: e.playlist_entry_id,
                    reason,
                    error: (reason == EndReason::Error).then(|| api.error_text(e.error)),
                })
            }
            ffi::EVENT_FILE_LOADED => Some(MpvEvent::FileLoaded),
            ffi::EVENT_SEEK => Some(MpvEvent::Seek),
            ffi::EVENT_PLAYBACK_RESTART => Some(MpvEvent::PlaybackRestart),
            // SAFETY: property events carry an `mpv_event_property`.
            ffi::EVENT_PROPERTY_CHANGE => unsafe { read_property(ev) }.map(MpvEvent::Property),
            ffi::EVENT_LOG_MESSAGE if !ev.data.is_null() => {
                // SAFETY: log events carry an `mpv_event_log_message`.
                let l = unsafe { &*(ev.data as *const RawEventLog) };
                let text = if l.text.is_null() {
                    String::new()
                } else {
                    // SAFETY: NUL terminated text.
                    unsafe { CStr::from_ptr(l.text) }
                        .to_string_lossy()
                        .trim()
                        .to_string()
                };
                let level = if l.level.is_null() {
                    String::new()
                } else {
                    // SAFETY: NUL terminated level name.
                    unsafe { CStr::from_ptr(l.level) }
                        .to_string_lossy()
                        .into_owned()
                };
                Some(MpvEvent::Log { level, text })
            }
            _ => None,
        };
        let finished = ev.event_id == ffi::EVENT_SHUTDOWN;
        if let Some(out) = out {
            if tx.send(out).is_err() {
                return;
            }
        }
        if finished {
            return;
        }
    }
}
