//! The picture for a page that draws it itself.
//!
//! # Why this exists
//!
//! The first Windows build drew libmpv's frames into a small native window *behind* the web view and
//! relied on the transparent page to let them show through. On real Windows that gave audio and a
//! black picture: a window that is covered by a sibling window (the web view's own window, which
//! fills the whole client area) has its drawing clipped away by the window manager, and whether a
//! transparent WebView2 reveals anything behind it at all is up to Windows' compositor and the GPU
//! driver, not to NOIR. Nothing in that arrangement can be checked without a Windows desktop.
//!
//! So the picture no longer goes *around* the web view; it goes *through* it. libmpv still decodes,
//! converts, scales and draws every frame (subtitles included) with its render API in software mode,
//! and the page paints the result on a canvas under its own controls. Both halves are ordinary
//! code that runs, and is tested, anywhere.
//!
//! # The pieces
//!
//! * a **render thread** owns libmpv's render context. libmpv calls the update callback (on its own
//!   thread) when a frame is due; the render thread wakes, asks mpv to draw it at the size the page
//!   wants into a buffer, and puts the buffer in the *mailbox* of the [`FrameHub`]. Only the newest
//!   frame is kept: a page that is slow gets fewer frames, never a growing backlog;
//! * a **loopback server** ([`Server`]) on `127.0.0.1` hands the mailbox's frame to the page. The page
//!   asks `GET /frame?t=<token>&after=<seq>&w=<px>&h=<px>`; the answer comes when a frame newer than
//!   `after` exists (or `204` after a short wait). Asking is also how the page says how big the
//!   picture should be, so there is no second channel and a resize needs no extra message;
//! * every answer is `16` header bytes ([`FRAME_MAGIC`], sequence, width, height; little endian)
//!   followed by `width * height * 4` bytes of `rgb0` pixels, top row first: exactly what
//!   `texImage2D` wants.
//!
//! The port is chosen by the system, the address is loopback only, every request must carry the secret
//! token the page was given over Tauri's own IPC, the `Host` header must name the loopback address
//! (which is what stops DNS-rebinding), and a browser `Origin` must be NOIR's own or a local one.
//!
//! # Where the picture's size comes from
//!
//! The page sends its canvas size in device pixels. A window larger than [`StreamConfig::max_pixels`]
//! (1920x1080 by default) is rendered smaller, with the same shape, and the canvas scales it up:
//! at 24 frames a second the raw pixels of a 1080p picture are 200 MB/s through the loopback
//! connection, and a 4K picture would be four times that. A film is 1080p or less in nearly every
//! case, so nothing is lost where it matters.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;
use tracing::{debug, info, warn};

use super::render::{RenderContext, SOFTWARE_FORMAT_RGB};

/// The first four bytes of every frame: `NFRM`, read as a little-endian number.
pub const FRAME_MAGIC: u32 = 0x4D52_464E;
/// Magic, sequence number, width, height: four little-endian `u32`s before the pixels.
pub const HEADER_LEN: usize = 16;
/// Pictures are never rendered smaller than this (a page that is still laying itself out reports 0).
pub const MIN_EDGE: u32 = 16;
/// ... nor larger than this on either side.
pub const MAX_EDGE: u32 = 8192;
/// What a picture is limited to unless the configuration says otherwise: 1920 x 1080.
pub const DEFAULT_MAX_PIXELS: u32 = 1920 * 1080;
/// The hardest limit, whatever is configured: 4K. Keeps a mistaken request from allocating gigabytes.
pub const HARD_MAX_PIXELS: u32 = 3840 * 2160;

/// How long a request for a newer frame waits before it is answered with "nothing yet".
const DEFAULT_WAIT: Duration = Duration::from_millis(1000);
const MAX_WAIT: Duration = Duration::from_millis(3000);
/// A connection that sends nothing for this long is closed.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// A client that cannot take a frame in this long is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// How often a blocked thread looks at the stop flag.
const POLL_TICK: Duration = Duration::from_millis(200);
const MAX_HEAD: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 16;
/// "The page has not asked for a picture for this long" is worth a log line while frames are drawn.
const SILENCE_WARN: Duration = Duration::from_secs(5);

/// What the server and the render thread need to know before they start.
#[derive(Debug, Clone)]
pub struct StreamConfig {
    /// The largest picture, in pixels (width x height). See the module notes.
    pub max_pixels: u32,
}

impl Default for StreamConfig {
    fn default() -> Self {
        StreamConfig {
            max_pixels: DEFAULT_MAX_PIXELS,
        }
    }
}

impl StreamConfig {
    /// The defaults, adjusted by `NOIR_STREAM_MAX_PIXELS` (a number of pixels, e.g. `921600` for 720p).
    pub fn from_env() -> Self {
        let mut config = StreamConfig::default();
        if let Some(n) = std::env::var("NOIR_STREAM_MAX_PIXELS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
        {
            config.max_pixels = n.clamp(MIN_EDGE * MIN_EDGE, HARD_MAX_PIXELS);
        }
        config
    }
}

/// `width` x `height` as the picture will really be rendered: both sides within
/// [`MIN_EDGE`]..=[`MAX_EDGE`], and the area within `max_pixels` (the shape is kept when it is cut).
pub fn fit_pixels(width: u32, height: u32, max_pixels: u32) -> (u32, u32) {
    let max_pixels = max_pixels.clamp(MIN_EDGE * MIN_EDGE, HARD_MAX_PIXELS);
    let (w, h) = (
        width.clamp(MIN_EDGE, MAX_EDGE),
        height.clamp(MIN_EDGE, MAX_EDGE),
    );
    let area = u64::from(w) * u64::from(h);
    if area <= u64::from(max_pixels) {
        return (w, h);
    }
    let scale = (f64::from(max_pixels) / area as f64).sqrt();
    (
        ((f64::from(w) * scale).floor() as u32).max(MIN_EDGE),
        ((f64::from(h) * scale).floor() as u32).max(MIN_EDGE),
    )
}

/// One finished picture.
pub struct Frame {
    pub seq: u32,
    pub width: u32,
    pub height: u32,
    pixels: Vec<u8>,
    pool: Arc<Pool>,
}

impl Frame {
    /// `width * height * 4` bytes of `rgb0`, top row first.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The 16 bytes that precede the pixels on the wire.
    pub fn header(&self) -> [u8; HEADER_LEN] {
        encode_header(self.seq, self.width, self.height)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.pool.give(std::mem::take(&mut self.pixels));
    }
}

/// The header of a frame as it goes over the wire.
pub fn encode_header(seq: u32, width: u32, height: u32) -> [u8; HEADER_LEN] {
    let mut out = [0u8; HEADER_LEN];
    out[0..4].copy_from_slice(&FRAME_MAGIC.to_le_bytes());
    out[4..8].copy_from_slice(&seq.to_le_bytes());
    out[8..12].copy_from_slice(&width.to_le_bytes());
    out[12..16].copy_from_slice(&height.to_le_bytes());
    out
}

/// Reads a frame's header back: `(sequence, width, height)`. `None` when the bytes are not a frame.
pub fn decode_header(bytes: &[u8]) -> Option<(u32, u32, u32)> {
    if bytes.len() < HEADER_LEN {
        return None;
    }
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    if word(0) != FRAME_MAGIC {
        return None;
    }
    Some((word(4), word(8), word(12)))
}

/// A few spare pixel buffers, so that a frame every 40 ms does not mean a fresh multi-megabyte
/// allocation every 40 ms.
#[derive(Default)]
struct Pool {
    spare: Mutex<Vec<Vec<u8>>>,
}

impl Pool {
    const KEEP: usize = 4;

    fn take(&self, len: usize) -> Vec<u8> {
        let mut spare = self.spare.lock().unwrap();
        // a buffer of exactly the right size, if one is spare (sizes change only when the window does)
        if let Some(at) = spare.iter().position(|b| b.len() == len) {
            return spare.swap_remove(at);
        }
        drop(spare);
        vec![0u8; len]
    }

    fn give(&self, buffer: Vec<u8>) {
        if buffer.is_empty() {
            return;
        }
        let mut spare = self.spare.lock().unwrap();
        if spare.len() < Self::KEEP {
            spare.push(buffer);
        }
    }
}

/// Counters the log, the statistics panel and the tests read. Everything is a plain atomic: the render
/// thread and the connection threads never wait for each other to record something.
#[derive(Default)]
pub struct StreamStats {
    /// Pictures libmpv drew.
    pub rendered: AtomicU64,
    /// Draws libmpv refused.
    pub render_errors: AtomicU64,
    /// Pictures that went to the page.
    pub served: AtomicU64,
    /// Pictures that were replaced by a newer one before the page asked for them.
    pub superseded: AtomicU64,
    pub bytes_served: AtomicU64,
    /// Requests for a picture (`GET /frame`), answered or not.
    pub polls: AtomicU64,
    /// Requests that were answered with "nothing newer yet".
    pub empty_polls: AtomicU64,
    /// Requests that were refused (wrong token, wrong host, foreign origin ...).
    pub refused: AtomicU64,
    /// Pictures libmpv had ready while the page was not asking for any (it never has, or it stopped).
    pub unasked: AtomicU64,
    /// Connections accepted since the server started.
    pub connections: AtomicU64,
    /// Total and worst time libmpv took to draw one picture, in microseconds.
    render_total_us: AtomicU64,
    render_max_us: AtomicU64,
    /// Microseconds since the hub was created at which the page last asked for a picture (0: never).
    last_poll_us: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl StreamStats {
    fn record_render(&self, took: Duration) {
        let us = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        self.render_total_us.fetch_add(us, Ordering::Relaxed);
        self.render_max_us.fetch_max(us, Ordering::Relaxed);
    }

    fn set_error(&self, text: String) {
        *self.last_error.lock().unwrap() = Some(text);
    }
}

/// What [`StreamStats`] says, ready to serialise (the statistics panel and `GET /status`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDto {
    /// The width and height libmpv is drawing at (0 until the page has asked for a picture).
    pub width: u32,
    pub height: u32,
    pub rendered: u64,
    pub render_errors: u64,
    pub served: u64,
    pub superseded: u64,
    pub bytes_served: u64,
    pub polls: u64,
    pub empty_polls: u64,
    pub refused: u64,
    /// Pictures that were due while the page was not asking for any.
    pub unasked: u64,
    pub connections: u64,
    /// Mean and worst time libmpv took to draw a picture.
    pub render_mean_ms: f64,
    pub render_max_ms: f64,
    /// How long ago the page last asked for a picture, in seconds (`None`: it never has).
    pub last_poll_seconds_ago: Option<f64>,
    pub last_error: Option<String>,
}

/// The newest picture, the size it should have, and the flags that wake the render thread.
pub struct FrameHub {
    token: String,
    max_pixels: u32,
    created: Instant,
    pool: Arc<Pool>,
    stop: AtomicBool,
    seq: AtomicU32,
    /// The size the page asked for, already fitted to `max_pixels`.
    size: Mutex<Option<(u32, u32)>>,
    mailbox: Mutex<Option<Arc<Frame>>>,
    arrived: Condvar,
    wake: Mutex<Wake>,
    woken: Condvar,
    pub stats: StreamStats,
}

#[derive(Default)]
struct Wake {
    /// libmpv said a frame is due.
    update: bool,
    /// The size changed: draw again, even if the picture is paused.
    resize: bool,
}

impl FrameHub {
    pub fn new(config: &StreamConfig) -> io::Result<Arc<FrameHub>> {
        Ok(Arc::new(FrameHub {
            token: new_token()?,
            max_pixels: config
                .max_pixels
                .clamp(MIN_EDGE * MIN_EDGE, HARD_MAX_PIXELS),
            created: Instant::now(),
            pool: Arc::new(Pool::default()),
            stop: AtomicBool::new(false),
            seq: AtomicU32::new(0),
            size: Mutex::new(None),
            mailbox: Mutex::new(None),
            arrived: Condvar::new(),
            wake: Mutex::new(Wake::default()),
            woken: Condvar::new(),
            stats: StreamStats::default(),
        }))
    }

    /// The secret every request must carry.
    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Tells every thread that uses the hub to finish.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.woken.notify_all();
        self.arrived.notify_all();
    }

    /// The size the page wants, as it will be drawn (`None` until the page has asked).
    pub fn size(&self) -> Option<(u32, u32)> {
        *self.size.lock().unwrap()
    }

    /// The page asks for `width` x `height`. A new size throws the stale picture away and has the render
    /// thread draw again at once (so a paused picture follows a resized window).
    pub fn request_size(&self, width: u32, height: u32) {
        let fitted = fit_pixels(width, height, self.max_pixels);
        let mut size = self.size.lock().unwrap();
        if *size == Some(fitted) {
            return;
        }
        *size = Some(fitted);
        drop(size);
        *self.mailbox.lock().unwrap() = None;
        let mut wake = self.wake.lock().unwrap();
        wake.resize = true;
        drop(wake);
        self.woken.notify_one();
    }

    /// libmpv's update callback calls this (from its own thread): it only sets a flag.
    pub fn notify_update(&self) {
        let mut wake = self.wake.lock().unwrap();
        wake.update = true;
        drop(wake);
        self.woken.notify_one();
    }

    /// The newest frame, if there is one.
    pub fn latest(&self) -> Option<Arc<Frame>> {
        self.mailbox.lock().unwrap().clone()
    }

    /// Puts a drawn picture in the mailbox and wakes the connections waiting for one.
    fn publish(&self, width: u32, height: u32, pixels: Vec<u8>) {
        let mut seq = self.seq.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        if seq == 0 {
            // zero means "no picture yet" to a page that has not asked before
            seq = self.seq.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        }
        let frame = Arc::new(Frame {
            seq,
            width,
            height,
            pixels,
            pool: self.pool.clone(),
        });
        // the previous picture, if the page never fetched it, is simply dropped (and its buffer reused);
        // `answer_frame` counts the pictures a page missed from the gap in the sequence numbers
        *self.mailbox.lock().unwrap() = Some(frame);
        self.arrived.notify_all();
    }

    /// Waits until a frame other than `after` is in the mailbox (or `wait` has passed, or the hub stops).
    fn wait_newer(&self, after: u32, wait: Duration) -> Option<Arc<Frame>> {
        let deadline = Instant::now() + wait;
        let mut slot = self.mailbox.lock().unwrap();
        loop {
            if let Some(frame) = slot.as_ref() {
                if frame.seq != after {
                    return Some(frame.clone());
                }
            }
            if self.is_stopped() {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let tick = (deadline - now).min(POLL_TICK);
            slot = self.arrived.wait_timeout(slot, tick).unwrap().0;
        }
    }

    fn note_poll(&self) {
        let us = u64::try_from(self.created.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.stats.last_poll_us.store(us.max(1), Ordering::Relaxed);
        self.stats.polls.fetch_add(1, Ordering::Relaxed);
    }

    /// How long ago the page last asked for a picture.
    fn since_last_poll(&self) -> Option<Duration> {
        match self.stats.last_poll_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(
                self.created
                    .elapsed()
                    .saturating_sub(Duration::from_micros(us)),
            ),
        }
    }

    pub fn read(&self) -> StreamDto {
        let s = &self.stats;
        let rendered = s.rendered.load(Ordering::Relaxed);
        let (width, height) = self.size().unwrap_or((0, 0));
        StreamDto {
            width,
            height,
            rendered,
            render_errors: s.render_errors.load(Ordering::Relaxed),
            served: s.served.load(Ordering::Relaxed),
            superseded: s.superseded.load(Ordering::Relaxed),
            bytes_served: s.bytes_served.load(Ordering::Relaxed),
            polls: s.polls.load(Ordering::Relaxed),
            empty_polls: s.empty_polls.load(Ordering::Relaxed),
            refused: s.refused.load(Ordering::Relaxed),
            unasked: s.unasked.load(Ordering::Relaxed),
            connections: s.connections.load(Ordering::Relaxed),
            render_mean_ms: if rendered == 0 {
                0.0
            } else {
                round2(s.render_total_us.load(Ordering::Relaxed) as f64 / rendered as f64 / 1000.0)
            },
            render_max_ms: round2(s.render_max_us.load(Ordering::Relaxed) as f64 / 1000.0),
            last_poll_seconds_ago: self
                .since_last_poll()
                .map(|d| (d.as_secs_f64() * 10.0).round() / 10.0),
            last_error: s.last_error.lock().unwrap().clone(),
        }
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ----------------------------------------------------------------------------------------
// The secret
// ----------------------------------------------------------------------------------------

#[cfg(unix)]
fn os_random(buffer: &mut [u8]) -> io::Result<()> {
    std::fs::File::open("/dev/urandom")?.read_exact(buffer)
}

#[cfg(windows)]
fn os_random(buffer: &mut [u8]) -> io::Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let len = u32::try_from(buffer.len()).map_err(|_| io::Error::other("buffer too large"))?;
    // SAFETY: the buffer is valid for `len` bytes; a null algorithm handle with this flag asks for
    // the system's preferred generator.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status >= 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "the system's random generator failed (status {status:#x})"
        )))
    }
}

/// 128 random bits as 32 hex digits, from the operating system's generator.
fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    os_random(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Equal strings, in time that does not depend on where they differ.
fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ----------------------------------------------------------------------------------------
// The render thread
// ----------------------------------------------------------------------------------------

/// A render context that is moved to the thread that uses it afterwards.
struct Moved(RenderContext);
// SAFETY: libmpv's software render context is not tied to a thread. It is created on one thread,
// used on exactly one other for its whole life (and freed there), and never touched concurrently:
// `mpv_render_context_*` calls need to be serialised, which a single owner guarantees.
unsafe impl Send for Moved {}

fn render_loop(hub: Arc<FrameHub>, context: Moved) {
    let ctx = context.0;
    let mut silence = Silence::default();
    let mut first = true;
    loop {
        let resize = {
            let mut wake = hub.wake.lock().unwrap();
            while !wake.update && !wake.resize && !hub.is_stopped() {
                wake = hub.woken.wait_timeout(wake, POLL_TICK).unwrap().0;
            }
            if hub.is_stopped() {
                break;
            }
            wake.update = false;
            std::mem::take(&mut wake.resize)
        };
        // `mpv_render_context_update` must follow every notification, drawn or not
        let ready = ctx.frame_ready();
        if ready {
            silence.check(&hub);
        }
        let Some((width, height)) = hub.size() else {
            // nobody has asked for a picture yet: libmpv's frame is dropped, playback goes on
            if ready {
                hub.stats.unasked.fetch_add(1, Ordering::Relaxed);
            }
            continue;
        };
        if !(ready || resize) {
            continue;
        }
        let mut pixels = hub.pool.take(width as usize * height as usize * 4);
        let started = Instant::now();
        let drawn = ctx.render_software_as(
            SOFTWARE_FORMAT_RGB,
            width as usize,
            height as usize,
            width as usize * 4,
            &mut pixels,
        );
        hub.stats.record_render(started.elapsed());
        match drawn {
            Ok(()) => {
                // the size may have changed while mpv was drawing: that picture is the wrong size now
                if hub.size() != Some((width, height)) {
                    hub.pool.give(pixels);
                    continue;
                }
                hub.stats.rendered.fetch_add(1, Ordering::Relaxed);
                if first {
                    first = false;
                    info!(width, height, "the first picture is drawn");
                }
                hub.publish(width, height, pixels);
            }
            Err(e) => {
                hub.pool.give(pixels);
                let n = hub.stats.render_errors.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= 3 || n.is_power_of_two() {
                    warn!(error = %e, count = n, "libmpv could not draw a picture");
                }
                hub.stats.set_error(e);
            }
        }
    }
    // the render context is freed here, on the thread that used it, before libmpv itself is destroyed
    drop(ctx);
    debug!("the render thread has finished");
}

/// Notices the one situation in which the player looks black while everything else works: libmpv has
/// pictures due and the page is not fetching them (its code is not running, the connection is blocked,
/// the token is wrong ...). It is said in the log, once in a while, with the numbers that tell which.
#[derive(Default)]
struct Silence {
    /// The first picture that was due since the page last asked for one.
    since: Option<Instant>,
    warned: Option<Instant>,
}

impl Silence {
    fn check(&mut self, hub: &FrameHub) {
        let listening = hub
            .since_last_poll()
            .is_some_and(|quiet| quiet < Duration::from_secs(1));
        if listening {
            self.since = None;
            return;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        let overdue = since.elapsed() > SILENCE_WARN;
        let due = self
            .warned
            .map_or(true, |t| t.elapsed() > Duration::from_secs(30));
        if overdue && due {
            self.warned = Some(Instant::now());
            let d = hub.read();
            warn!(
                pictures_drawn = d.rendered,
                pictures_unasked = d.unasked,
                requests = d.polls,
                connections = d.connections,
                refused = d.refused,
                last_request_seconds_ago = d.last_poll_seconds_ago,
                "libmpv has pictures but the player page is not fetching them; the player will look black"
            );
        }
    }
}

// ----------------------------------------------------------------------------------------
// The server
// ----------------------------------------------------------------------------------------

/// The loopback server's handle: its address and the threads behind it.
pub struct Server {
    addr: SocketAddr,
    hub: Arc<FrameHub>,
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl Server {
    /// Binds `127.0.0.1` on a port the system chooses and starts answering.
    pub fn start(hub: Arc<FrameHub>) -> io::Result<Server> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let open = Arc::new(Mutex::new(0usize));
        let thread = {
            let hub = hub.clone();
            std::thread::Builder::new()
                .name("noir-frames-accept".into())
                .spawn(move || accept_loop(listener, hub, addr, open))?
        };
        Ok(Server {
            addr,
            hub,
            accept: Mutex::new(Some(thread)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://127.0.0.1:<port>`
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Stops answering and waits for the accepting thread (connection threads follow within a tick).
    pub fn stop(&self) {
        self.hub.stop();
        if let Some(thread) = self.accept.lock().unwrap().take() {
            // `accept` blocks: a connection to ourselves makes it return and see the stop flag
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
            let _ = thread.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(
    listener: TcpListener,
    hub: Arc<FrameHub>,
    addr: SocketAddr,
    open: Arc<Mutex<usize>>,
) {
    for incoming in listener.incoming() {
        if hub.is_stopped() {
            break;
        }
        let stream = match incoming {
            Ok(s) => s,
            Err(e) => {
                debug!(error = %e, "a connection could not be accepted");
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        hub.stats.connections.fetch_add(1, Ordering::Relaxed);
        {
            let mut n = open.lock().unwrap();
            if *n >= MAX_CONNECTIONS {
                // more than a page ever needs: refuse instead of piling up threads
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            *n += 1;
        }
        let (hub, open) = (hub.clone(), open.clone());
        let spawned = std::thread::Builder::new()
            .name("noir-frames-conn".into())
            .spawn({
                let open = open.clone();
                move || {
                    serve_connection(stream, &hub, addr.port());
                    *open.lock().unwrap() -= 1;
                }
            });
        if let Err(e) = spawned {
            warn!(error = %e, "a connection thread could not be started");
            *open.lock().unwrap() -= 1;
        }
    }
}

/// One parsed request. Only what the routes need.
#[derive(Debug, PartialEq)]
struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    host: Option<String>,
    origin: Option<String>,
    keep_alive: bool,
}

impl Request {
    fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = text.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Parses the head of a request (everything before the blank line). `Err` carries the status to answer.
fn parse_request(head: &str) -> Result<Request, u16> {
    let mut lines = head.split("\r\n");
    let line = lines.next().ok_or(400u16)?;
    let mut parts = line.split(' ');
    let (method, target, version) = (
        parts.next().ok_or(400u16)?,
        parts.next().ok_or(400u16)?,
        parts.next().ok_or(400u16)?,
    );
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err(400);
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };
    if !path.starts_with('/') {
        return Err(400);
    }
    let mut pairs = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        pairs.push((
            percent_decode(k).ok_or(400u16)?,
            percent_decode(v).ok_or(400u16)?,
        ));
    }
    let mut request = Request {
        method: method.to_string(),
        path: path.to_string(),
        query: pairs,
        host: None,
        origin: None,
        keep_alive: version != "HTTP/1.0",
    };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(400);
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "host" => request.host = Some(value.to_string()),
            "origin" => request.origin = Some(value.to_string()),
            "connection" => {
                let v = value.to_ascii_lowercase();
                if v.contains("close") {
                    request.keep_alive = false;
                } else if v.contains("keep-alive") {
                    request.keep_alive = true;
                }
            }
            // requests here never have a body
            "content-length" if value != "0" => return Err(400),
            "transfer-encoding" => return Err(400),
            _ => {}
        }
    }
    Ok(request)
}

/// Whether the page that sent the request is NOIR's own (or a local development page).
fn origin_allowed(origin: &str) -> bool {
    // `scheme://host[:port]`; the opaque origin of a sandboxed frame is the text "null"
    let rest = match origin.split_once("://") {
        Some(("http" | "https" | "tauri" | "app", rest)) => rest,
        _ => return false,
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "tauri.localhost" | "localhost" | "127.0.0.1" | "::1"
    )
}

fn host_allowed(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

struct Reply {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    /// The frame's header (sent before the body, which is the frame's pixels).
    head: Option<[u8; HEADER_LEN]>,
    body: Body,
}

enum Body {
    None,
    Bytes(Vec<u8>),
    Frame(Arc<Frame>),
}

impl Reply {
    fn plain(status: u16, reason: &'static str, text: &str) -> Reply {
        Reply {
            status,
            reason,
            content_type: "text/plain; charset=utf-8",
            head: None,
            body: Body::Bytes(text.as_bytes().to_vec()),
        }
    }

    fn empty(status: u16, reason: &'static str) -> Reply {
        Reply {
            status,
            reason,
            content_type: "text/plain",
            head: None,
            body: Body::None,
        }
    }

    fn len(&self) -> usize {
        let body = match &self.body {
            Body::None => 0,
            Body::Bytes(b) => b.len(),
            Body::Frame(f) => f.pixels().len(),
        };
        body + self.head.map_or(0, |h| h.len())
    }
}

fn write_reply(
    stream: &mut TcpStream,
    reply: &Reply,
    request: Option<&Request>,
    keep_alive: bool,
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: {}\r\n",
        reply.status,
        reply.reason,
        reply.content_type,
        reply.len(),
        if keep_alive { "keep-alive" } else { "close" }
    );
    // CORS: an answer is readable by the page that asked, and only when that page is allowed to
    if let Some(origin) = request
        .and_then(|r| r.origin.as_deref())
        .filter(|o| origin_allowed(o))
    {
        head.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, OPTIONS\r\nAccess-Control-Allow-Headers: *\r\nAccess-Control-Allow-Private-Network: true\r\nAccess-Control-Max-Age: 600\r\n"
        ));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if let Some(h) = reply.head {
        stream.write_all(&h)?;
    }
    match &reply.body {
        Body::None => {}
        Body::Bytes(b) => stream.write_all(b)?,
        Body::Frame(f) => stream.write_all(f.pixels())?,
    }
    stream.flush()
}

/// Reads one request head from `stream` (keeping any bytes after it in `buffer`). `Ok(None)`: the
/// client closed the connection, or the server is stopping.
fn read_head(
    stream: &mut TcpStream,
    buffer: &mut Vec<u8>,
    hub: &FrameHub,
) -> Result<Option<String>, u16> {
    let mut idle = Duration::ZERO;
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = buffer.drain(..end + 4).collect::<Vec<u8>>();
            return String::from_utf8(head[..end].to_vec())
                .map(Some)
                .map_err(|_| 400);
        }
        if buffer.len() > MAX_HEAD {
            return Err(431);
        }
        if hub.is_stopped() {
            return Ok(None);
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(None),
            Ok(n) => {
                idle = Duration::ZERO;
                buffer.extend_from_slice(&chunk[..n]);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                idle += POLL_TICK;
                if idle >= IDLE_TIMEOUT {
                    return Ok(None);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Ok(None),
        }
    }
}

/// Reads and throws away what the client still sends (briefly), so that closing the connection after an
/// error answer does not reset it before the client has read the answer.
fn drain(stream: &mut TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut sink = [0u8; 4096];
    let mut total = 0usize;
    while total < 256 * 1024 {
        match stream.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n,
        }
    }
}

fn serve_connection(mut stream: TcpStream, hub: &FrameHub, port: u16) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(POLL_TICK));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let mut buffer = Vec::with_capacity(2048);
    loop {
        let head = match read_head(&mut stream, &mut buffer, hub) {
            Ok(Some(head)) => head,
            Ok(None) => break,
            Err(status) => {
                let reason = if status == 431 {
                    "Request Header Fields Too Large"
                } else {
                    "Bad Request"
                };
                let _ = write_reply(
                    &mut stream,
                    &Reply::plain(status, reason, reason),
                    None,
                    false,
                );
                let _ = stream.shutdown(Shutdown::Write);
                drain(&mut stream);
                break;
            }
        };
        let request = match parse_request(&head) {
            Ok(r) => r,
            Err(status) => {
                let _ = write_reply(
                    &mut stream,
                    &Reply::plain(status, "Bad Request", "Bad request"),
                    None,
                    false,
                );
                let _ = stream.shutdown(Shutdown::Write);
                drain(&mut stream);
                break;
            }
        };
        let reply = answer(&request, hub, port);
        let keep = request.keep_alive && !hub.is_stopped();
        if write_reply(&mut stream, &reply, Some(&request), keep).is_err() {
            break;
        }
        if let Body::Frame(_) = reply.body {
            hub.stats.served.fetch_add(1, Ordering::Relaxed);
            hub.stats
                .bytes_served
                .fetch_add(reply.len() as u64, Ordering::Relaxed);
        }
        if !keep {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn answer(request: &Request, hub: &FrameHub, port: u16) -> Reply {
    let refuse = |why: &'static str| {
        hub.stats.refused.fetch_add(1, Ordering::Relaxed);
        debug!(why, path = %request.path, "a request for the picture was refused");
        Reply::plain(403, "Forbidden", "Forbidden")
    };
    if request.method == "OPTIONS" {
        // a browser's pre-flight; the CORS headers added by `write_reply` are the answer
        return match request.origin.as_deref() {
            Some(o) if !origin_allowed(o) => refuse("foreign origin"),
            _ => Reply::empty(204, "No Content"),
        };
    }
    if request.method != "GET" {
        return Reply::plain(405, "Method Not Allowed", "Method not allowed");
    }
    if !request
        .host
        .as_deref()
        .is_some_and(|h| host_allowed(h, port))
    {
        return refuse("host");
    }
    if let Some(origin) = request.origin.as_deref() {
        if !origin_allowed(origin) {
            return refuse("origin");
        }
    }
    if !request
        .param("t")
        .is_some_and(|t| same_secret(t, hub.token()))
    {
        return refuse("token");
    }
    match request.path.as_str() {
        "/frame" => answer_frame(request, hub),
        "/status" => {
            let json = serde_json::to_vec(&hub.read()).unwrap_or_default();
            Reply {
                status: 200,
                reason: "OK",
                content_type: "application/json",
                head: None,
                body: Body::Bytes(json),
            }
        }
        _ => Reply::plain(404, "Not Found", "Not found"),
    }
}

fn answer_frame(request: &Request, hub: &FrameHub) -> Reply {
    let number = |name: &str| request.param(name).and_then(|v| v.parse::<u32>().ok());
    let (Some(width), Some(height)) = (number("w"), number("h")) else {
        return Reply::plain(400, "Bad Request", "w and h are required");
    };
    let after = number("after").unwrap_or(0);
    let wait = number("wait")
        .map(|ms| Duration::from_millis(u64::from(ms)))
        .unwrap_or(DEFAULT_WAIT)
        .min(MAX_WAIT);
    hub.note_poll();
    hub.request_size(width, height);
    match hub.wait_newer(after, wait) {
        Some(frame) => {
            // frames that were drawn and replaced before anyone fetched them
            let gap = frame.seq.wrapping_sub(after).saturating_sub(1);
            if after != 0 && gap > 0 && gap < 1000 {
                hub.stats
                    .superseded
                    .fetch_add(u64::from(gap), Ordering::Relaxed);
            }
            Reply {
                status: 200,
                reason: "OK",
                content_type: "application/octet-stream",
                head: Some(frame.header()),
                body: Body::Frame(frame),
            }
        }
        None => {
            hub.stats.empty_polls.fetch_add(1, Ordering::Relaxed);
            Reply::empty(204, "No Content")
        }
    }
}

// ----------------------------------------------------------------------------------------
// The whole: render thread and server
// ----------------------------------------------------------------------------------------

/// Where the page finds its picture.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamAddress {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    /// The secret every request must carry.
    pub token: String,
}

/// The picture of a page-drawn player: libmpv's render context on its own thread and the server that
/// hands what it draws to the page.
pub struct FrameStream {
    hub: Arc<FrameHub>,
    server: Server,
    render: Mutex<Option<JoinHandle<()>>>,
}

impl FrameStream {
    /// Takes over `ctx` (a *software* render context), starts the render thread and the server.
    pub fn start(mut ctx: RenderContext, config: &StreamConfig) -> Result<FrameStream, String> {
        if !ctx.is_software() {
            return Err("the picture stream needs a software render context".into());
        }
        let hub = FrameHub::new(config)
            .map_err(|e| format!("the picture stream could not make its secret: {e}"))?;
        {
            let hub = hub.clone();
            ctx.on_update(move || hub.notify_update());
        }
        let server = Server::start(hub.clone())
            .map_err(|e| format!("the picture server could not start: {e}"))?;
        let render = {
            let hub = hub.clone();
            let moved = Moved(ctx);
            std::thread::Builder::new()
                .name("noir-frames-render".into())
                .spawn(move || render_loop(hub, moved))
                .map_err(|e| format!("the render thread could not start: {e}"))?
        };
        info!(
            address = %server.addr(),
            max_pixels = config.max_pixels,
            "the picture stream is listening on the loopback address"
        );
        Ok(FrameStream {
            hub,
            server,
            render: Mutex::new(Some(render)),
        })
    }

    pub fn address(&self) -> StreamAddress {
        StreamAddress {
            url: self.server.url(),
            token: self.hub.token().to_string(),
        }
    }

    pub fn hub(&self) -> &Arc<FrameHub> {
        &self.hub
    }

    /// Stops the server and the render thread, which frees libmpv's render context (so libmpv can then
    /// be destroyed). Safe to call more than once.
    pub fn stop(&self) -> bool {
        self.hub.stop();
        let thread = self.render.lock().unwrap().take();
        let stopped = thread.is_some();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
        self.server.stop();
        stopped
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        self.stop();
    }
}

// ----------------------------------------------------------------------------------------
// A client, for tests and the probe
// ----------------------------------------------------------------------------------------

/// One picture as a client sees it.
#[derive(Clone)]
pub struct Picture {
    pub seq: u32,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes of `rgb0`, top row first.
    pub pixels: Vec<u8>,
}

impl Picture {
    /// The red, green and blue bytes of the pixel at `x`, `y`.
    pub fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let at = (y as usize * self.width as usize + x as usize) * 4;
        [self.pixels[at], self.pixels[at + 1], self.pixels[at + 2]]
    }

    /// How many different colours the picture has (what tells a film from a black rectangle).
    pub fn colours(&self) -> usize {
        self.pixels
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2]])
            .collect::<std::collections::HashSet<_>>()
            .len()
    }
}

/// What the player page does, without the browser: asks the server for pictures over HTTP, with one
/// kept-alive connection. The tests and the `stream_probe` example check the whole server with it; the
/// page itself is tested separately, in a real browser engine.
pub struct FrameClient {
    addr: SocketAddr,
    token: String,
    after: u32,
    conn: Option<TcpStream>,
}

impl FrameClient {
    /// `url` is the address in [`StreamAddress::url`] (`http://127.0.0.1:<port>`).
    pub fn new(url: &str, token: &str) -> io::Result<FrameClient> {
        let addr = url
            .strip_prefix("http://")
            .and_then(|a| a.parse::<SocketAddr>().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a loopback address"))?;
        Ok(FrameClient {
            addr,
            token: token.to_string(),
            after: 0,
            conn: None,
        })
    }

    fn request(&mut self, target: &str, timeout: Duration) -> io::Result<(u16, Vec<u8>)> {
        // a kept-alive connection may have been closed by the server meanwhile: one fresh try
        for attempt in 0..2 {
            let fresh = self.conn.is_none();
            if fresh {
                let c = TcpStream::connect_timeout(&self.addr, Duration::from_secs(3))?;
                c.set_nodelay(true)?;
                self.conn = Some(c);
            }
            let conn = self.conn.as_mut().expect("connected above");
            conn.set_read_timeout(Some(timeout))?;
            let sent = conn.write_all(
                format!(
                    "GET {target} HTTP/1.1\r\nHost: {}\r\nOrigin: http://tauri.localhost\r\n\r\n",
                    self.addr
                )
                .as_bytes(),
            );
            let answer = sent.and_then(|()| read_answer(conn));
            match answer {
                Ok(a) => return Ok(a),
                Err(e) => {
                    self.conn = None;
                    if fresh || attempt == 1 {
                        return Err(e);
                    }
                }
            }
        }
        Err(io::Error::other("the server did not answer"))
    }

    /// Asks for a picture of `width` x `height` newer than the last one fetched. `Ok(None)`: nothing
    /// newer arrived within `wait`.
    pub fn fetch(
        &mut self,
        width: u32,
        height: u32,
        wait: Duration,
    ) -> io::Result<Option<Picture>> {
        let target = format!(
            "/frame?t={}&after={}&w={width}&h={height}&wait={}",
            self.token,
            self.after,
            wait.as_millis()
        );
        let (status, body) = self.request(&target, wait + Duration::from_secs(5))?;
        match status {
            204 => Ok(None),
            200 => {
                let (seq, w, h) = decode_header(&body)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a frame"))?;
                let pixels = body[HEADER_LEN..].to_vec();
                if pixels.len() != w as usize * h as usize * 4 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the picture is not as large as its header says",
                    ));
                }
                self.after = seq;
                Ok(Some(Picture {
                    seq,
                    width: w,
                    height: h,
                    pixels,
                }))
            }
            other => Err(io::Error::other(format!("the server answered {other}"))),
        }
    }

    /// The server's counters.
    pub fn status(&mut self) -> io::Result<serde_json::Value> {
        let target = format!("/status?t={}", self.token);
        let (status, body) = self.request(&target, Duration::from_secs(5))?;
        if status != 200 {
            return Err(io::Error::other(format!("the server answered {status}")));
        }
        serde_json::from_slice(&body).map_err(io::Error::other)
    }
}

/// Reads one complete answer: its status and body.
fn read_answer(stream: &mut TcpStream) -> io::Result<(u16, Vec<u8>)> {
    let mut raw = Vec::new();
    let mut chunk = vec![0u8; 256 * 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the connection closed",
            ));
        }
        raw.extend_from_slice(&chunk[..n]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..end]).to_string();
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no status line"))?;
        let length = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = raw[end + 4..].to_vec();
        while body.len() < length {
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the body ended early",
                ));
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(length);
        return Ok((status, body));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(
        addr: SocketAddr,
        target: &str,
        host: Option<&str>,
        origin: Option<&str>,
    ) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let host = host.map_or_else(|| addr.to_string(), str::to_string);
        let mut request = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        if let Some(o) = origin {
            request.push_str(&format!("Origin: {o}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        read_response(&mut stream)
    }

    fn read_response(stream: &mut TcpStream) -> (u16, Vec<(String, String)>, Vec<u8>) {
        read_response_with(stream, &mut Vec::new())
    }

    /// Like [`read_response`], for a connection that carries several responses in a row: what was read past
    /// the end of one response (the next one may already have arrived in the same read) stays in `carry`
    /// for the next call instead of being thrown away.
    fn read_response_with(
        stream: &mut TcpStream,
        carry: &mut Vec<u8>,
    ) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut chunk = [0u8; 65536];
        let end = loop {
            if let Some(end) = carry.windows(4).position(|w| w == b"\r\n\r\n") {
                break end;
            }
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "the connection closed before the headers ended");
            carry.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8(carry[..end].to_vec()).unwrap();
        let mut lines = head.split("\r\n");
        let status: u16 = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers: Vec<(String, String)> = lines
            .map(|l| {
                let (k, v) = l.split_once(':').unwrap();
                (k.trim().to_ascii_lowercase(), v.trim().to_string())
            })
            .collect();
        let length: Option<usize> = headers
            .iter()
            .find(|(k, _)| k == "content-length")
            .map(|(_, v)| v.parse().unwrap());
        carry.drain(..end + 4);
        let Some(length) = length else {
            // no length: whatever came with the head is the body
            return (status, headers, std::mem::take(carry));
        };
        while carry.len() < length {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "the body ended early");
            carry.extend_from_slice(&chunk[..n]);
        }
        let body: Vec<u8> = carry.drain(..length).collect();
        (status, headers, body)
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn serving() -> (Arc<FrameHub>, Server) {
        let hub = FrameHub::new(&StreamConfig {
            max_pixels: 64 * 64,
        })
        .unwrap();
        let server = Server::start(hub.clone()).unwrap();
        (hub, server)
    }

    /// A picture whose every pixel carries its own position, so a mix-up is visible.
    fn paint(width: u32, height: u32, tag: u8) -> Vec<u8> {
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[(i % 251) as u8, tag, (i / 7 % 253) as u8, 0xff]);
        }
        pixels
    }

    #[test]
    fn fitting_keeps_the_shape_and_the_limits() {
        assert_eq!(fit_pixels(1366, 860, DEFAULT_MAX_PIXELS), (1366, 860));
        assert_eq!(fit_pixels(0, 0, DEFAULT_MAX_PIXELS), (MIN_EDGE, MIN_EDGE));
        // the hardest limit holds whatever is asked for
        let (w, h) = fit_pixels(100_000, 100_000, u32::MAX);
        assert!(
            u64::from(w) * u64::from(h) <= u64::from(HARD_MAX_PIXELS),
            "{w}x{h}"
        );
        assert!(w >= MIN_EDGE && h >= MIN_EDGE);
        let (w, h) = fit_pixels(3840, 2160, DEFAULT_MAX_PIXELS);
        assert!(u64::from(w) * u64::from(h) <= u64::from(DEFAULT_MAX_PIXELS));
        let shape = |w: u32, h: u32| f64::from(w) / f64::from(h);
        assert!((shape(w, h) - shape(3840, 2160)).abs() < 0.01, "{w}x{h}");
        // a very wide strip keeps its shape too, and never goes below the minimum
        let (w, h) = fit_pixels(8192, 40, 1000);
        assert!(h >= MIN_EDGE && w <= MAX_EDGE, "{w}x{h}");
    }

    #[test]
    fn the_header_round_trips_and_refuses_other_bytes() {
        let h = encode_header(7, 1280, 720);
        assert_eq!(&h[0..4], b"NFRM");
        assert_eq!(decode_header(&h), Some((7, 1280, 720)));
        assert_eq!(decode_header(&h[..15]), None);
        let mut bad = h;
        bad[0] = b'X';
        assert_eq!(decode_header(&bad), None);
    }

    #[test]
    fn tokens_are_long_random_and_compared_whole() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert!(same_secret(&a, &a.clone()));
        assert!(!same_secret(&a, &b));
        assert!(!same_secret(&a, &a[..31]));
        assert!(!same_secret("", &a));
    }

    #[test]
    fn requests_are_parsed_and_the_odd_ones_refused() {
        let r = parse_request("GET /frame?t=abc&w=640&h=360&after=3 HTTP/1.1\r\nHost: 127.0.0.1:5\r\nOrigin: http://tauri.localhost\r\nConnection: keep-alive").unwrap();
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/frame");
        assert_eq!(r.param("w"), Some("640"));
        assert_eq!(r.param("t"), Some("abc"));
        assert_eq!(r.host.as_deref(), Some("127.0.0.1:5"));
        assert!(r.keep_alive);
        let r = parse_request("GET /x HTTP/1.0\r\nHost: a").unwrap();
        assert!(!r.keep_alive);
        let r = parse_request("GET /x?a=%41%20b HTTP/1.1\r\nHost: a\r\nConnection: close").unwrap();
        assert_eq!(r.param("a"), Some("A b"));
        assert!(!r.keep_alive);
        for bad in [
            "",
            "GET",
            "GET /x",
            "GET x HTTP/1.1",
            "GET /x HTTP/2.0",
            "GET /x HTTP/1.1 extra",
            "GET /x?a=%zz HTTP/1.1",
            "GET /x HTTP/1.1\r\nno colon here",
            "GET /x HTTP/1.1\r\nContent-Length: 5",
            "GET /x HTTP/1.1\r\nTransfer-Encoding: chunked",
        ] {
            assert!(parse_request(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn only_local_and_noir_origins_are_allowed() {
        for ok in [
            "http://tauri.localhost",
            "https://tauri.localhost",
            "tauri://localhost",
            "http://localhost:5173",
            "http://127.0.0.1:8080",
            "http://[::1]:3000",
        ] {
            assert!(origin_allowed(ok), "{ok}");
        }
        for bad in [
            "null",
            "",
            "https://evil.example",
            "http://tauri.localhost.evil.example",
            "http://evil.example/tauri.localhost",
            "http://127.0.0.1.evil.example",
            "file://localhost",
            "ftp://localhost",
        ] {
            assert!(!origin_allowed(bad), "{bad}");
        }
        assert!(host_allowed("127.0.0.1:80", 80));
        assert!(host_allowed("localhost:80", 80));
        assert!(!host_allowed("127.0.0.1:81", 80));
        assert!(!host_allowed("evil.example:80", 80));
        assert!(!host_allowed("127.0.0.1", 80));
    }

    #[test]
    fn a_frame_reaches_the_page_whole_and_in_order() {
        let (hub, server) = serving();
        let token = hub.token().to_string();
        // the page asks first (it sets the size), then a picture of that size is drawn
        let addr = server.addr();
        let target = format!("/frame?t={token}&w=32&h=16&after=0&wait=3000");
        let asker =
            std::thread::spawn(move || get(addr, &target, None, Some("http://tauri.localhost")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while hub.size().is_none() {
            assert!(Instant::now() < deadline, "the request never set a size");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(hub.size(), Some((32, 16)));
        let pixels = paint(32, 16, 9);
        hub.publish(32, 16, pixels.clone());
        let (status, headers, body) = asker.join().unwrap();
        assert_eq!(status, 200);
        assert_eq!(
            header(&headers, "access-control-allow-origin"),
            Some("http://tauri.localhost")
        );
        assert_eq!(header(&headers, "cache-control"), Some("no-store"));
        assert_eq!(
            header(&headers, "content-type"),
            Some("application/octet-stream")
        );
        assert_eq!(body.len(), HEADER_LEN + 32 * 16 * 4);
        assert_eq!(decode_header(&body), Some((1, 32, 16)));
        assert_eq!(&body[HEADER_LEN..], &pixels[..]);
        // The server counts a picture once it has finished writing it, which is a moment after the page has all of it,
        // so the counter is waited for rather than read at once (read at once, it was 0 on a busy machine).
        let counted = Instant::now() + Duration::from_secs(3);
        while hub.stats.served.load(Ordering::Relaxed) < 1 && Instant::now() < counted {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(hub.stats.served.load(Ordering::Relaxed), 1);
        server.stop();
    }

    #[test]
    fn a_page_that_is_up_to_date_waits_and_is_then_told_there_is_nothing() {
        let (hub, server) = serving();
        hub.request_size(32, 16);
        hub.publish(32, 16, paint(32, 16, 1));
        let latest = hub.latest().unwrap().seq;
        let started = Instant::now();
        let target = format!("/frame?t={}&w=32&h=16&after={latest}&wait=300", hub.token());
        let (status, _, body) = get(server.addr(), &target, None, None);
        assert_eq!(status, 204);
        assert!(body.is_empty());
        assert!(
            started.elapsed() >= Duration::from_millis(250),
            "it did not wait"
        );
        assert_eq!(hub.stats.empty_polls.load(Ordering::Relaxed), 1);
        server.stop();
    }

    #[test]
    fn the_newest_frame_wins_and_skipped_ones_are_counted() {
        let (hub, server) = serving();
        hub.request_size(32, 16);
        for tag in 1..=5 {
            hub.publish(32, 16, paint(32, 16, tag));
        }
        let target = format!("/frame?t={}&w=32&h=16&after=1", hub.token());
        let (status, _, body) = get(server.addr(), &target, None, None);
        assert_eq!(status, 200);
        let (seq, _, _) = decode_header(&body).unwrap();
        assert_eq!(seq, 5, "the page gets the newest picture, not a backlog");
        // frames 2, 3 and 4 were drawn and never fetched
        assert_eq!(hub.stats.superseded.load(Ordering::Relaxed), 3);
        server.stop();
    }

    #[test]
    fn a_new_size_throws_the_stale_picture_away_and_wakes_the_renderer() {
        let (hub, server) = serving();
        hub.request_size(32, 16);
        hub.publish(32, 16, paint(32, 16, 1));
        assert!(hub.latest().is_some());
        hub.request_size(48, 24);
        assert!(
            hub.latest().is_none(),
            "a picture of the old size must not be served"
        );
        assert_eq!(hub.size(), Some((48, 24)));
        assert!(hub.wake.lock().unwrap().resize);
        // asking for the same size again changes nothing
        hub.wake.lock().unwrap().resize = false;
        hub.request_size(48, 24);
        assert!(!hub.wake.lock().unwrap().resize);
        // and sizes beyond the configured area are cut down (this hub allows 64 x 64 pixels)
        hub.request_size(1000, 1000);
        let (w, h) = hub.size().unwrap();
        assert!(w * h <= 64 * 64, "{w}x{h}");
        server.stop();
    }

    #[test]
    fn requests_that_should_not_be_answered_are_refused() {
        let (hub, server) = serving();
        let addr = server.addr();
        let good = format!("/frame?t={}&w=32&h=16&wait=0", hub.token());
        // wrong or missing secret
        assert_eq!(
            get(addr, "/frame?t=nope&w=32&h=16&wait=0", None, None).0,
            403
        );
        assert_eq!(get(addr, "/frame?w=32&h=16&wait=0", None, None).0, 403);
        // another page's origin, even with the right secret
        assert_eq!(get(addr, &good, None, Some("https://evil.example")).0, 403);
        // a name that resolves to loopback but is not ours (DNS rebinding)
        assert_eq!(get(addr, &good, Some("evil.example"), None).0, 403);
        assert_eq!(get(addr, &good, Some("127.0.0.1"), None).0, 403);
        assert_eq!(hub.stats.refused.load(Ordering::Relaxed), 5);
        // nothing of that reached the renderer: no size was ever set
        assert_eq!(hub.size(), None);
        // the right request works, other paths and methods do not
        assert_eq!(get(addr, &good, None, None).0, 204);
        assert_eq!(
            get(addr, &format!("/other?t={}", hub.token()), None, None).0,
            404
        );
        assert_eq!(
            get(addr, &format!("/frame?t={}&h=16", hub.token()), None, None).0,
            400
        );
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(
            format!(
                "POST /frame?t={} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n",
                hub.token()
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(read_response(&mut s).0, 405);
        server.stop();
    }

    #[test]
    fn a_preflight_is_answered_for_our_pages_only() {
        let (_hub, server) = serving();
        let addr = server.addr();
        let ask = |origin: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(format!("OPTIONS /frame HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\nAccess-Control-Request-Method: GET\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
            read_response(&mut s)
        };
        let (status, headers, _) = ask("http://tauri.localhost");
        assert_eq!(status, 204);
        assert_eq!(
            header(&headers, "access-control-allow-origin"),
            Some("http://tauri.localhost")
        );
        assert_eq!(
            header(&headers, "access-control-allow-private-network"),
            Some("true")
        );
        let (status, headers, _) = ask("https://evil.example");
        assert_eq!(status, 403);
        assert!(header(&headers, "access-control-allow-origin").is_none());
        server.stop();
    }

    #[test]
    fn one_connection_serves_many_requests_and_odd_input_is_survived() {
        let (hub, server) = serving();
        let addr = server.addr();
        hub.request_size(32, 16);
        hub.publish(32, 16, paint(32, 16, 4));
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        for _ in 0..3 {
            s.write_all(
                format!(
                    "GET /status?t={} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
                    hub.token()
                )
                .as_bytes(),
            )
            .unwrap();
            let (status, headers, body) = read_response(&mut s);
            assert_eq!(status, 200);
            assert_eq!(header(&headers, "connection"), Some("keep-alive"));
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["width"], 32);
        }
        // two requests in one write (pipelining)
        let one = format!(
            "GET /status?t={} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
            hub.token()
        );
        s.write_all(format!("{one}{one}").as_bytes()).unwrap();
        // both answers can arrive in one read, so what is read past the first one is kept for the second
        let mut carry = Vec::new();
        assert_eq!(read_response_with(&mut s, &mut carry).0, 200);
        assert_eq!(read_response_with(&mut s, &mut carry).0, 200);
        // garbage and an enormous head are answered, not crashed on
        let mut g = TcpStream::connect(addr).unwrap();
        g.write_all(b"\x16\x03\x01 not http at all\r\n\r\n")
            .unwrap();
        assert_eq!(read_response(&mut g).0, 400);
        let mut big = TcpStream::connect(addr).unwrap();
        big.write_all(
            format!(
                "GET /x HTTP/1.1\r\nX-Pad: {}\r\n",
                "a".repeat(MAX_HEAD + 100)
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(read_response(&mut big).0, 431);
        // the server still works
        assert_eq!(
            get(addr, &format!("/status?t={}", hub.token()), None, None).0,
            200
        );
        server.stop();
    }

    #[test]
    fn stopping_ends_every_thread_promptly_even_with_a_waiting_request() {
        let (hub, server) = serving();
        let addr = server.addr();
        let token = hub.token().to_string();
        let waiter = std::thread::spawn(move || {
            get(
                addr,
                &format!("/frame?t={token}&w=32&h=16&wait=3000"),
                None,
                None,
            )
            .0
        });
        std::thread::sleep(Duration::from_millis(150));
        let started = Instant::now();
        server.stop();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stopping took {:?}",
            started.elapsed()
        );
        // the waiting request was answered ("nothing") rather than left hanging
        assert_eq!(waiter.join().unwrap(), 204);
        // and nothing listens any more
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_err());
        // stopping again is harmless
        server.stop();
    }

    #[test]
    fn spare_buffers_are_reused_and_the_pool_stays_small() {
        let pool = Pool::default();
        let a = pool.take(1024);
        let pointer = a.as_ptr();
        pool.give(a);
        let b = pool.take(1024);
        assert_eq!(b.as_ptr(), pointer, "the spare buffer was not reused");
        // a different size gets a fresh one
        let c = pool.take(2048);
        assert_eq!(c.len(), 2048);
        for _ in 0..10 {
            pool.give(vec![1u8; 16]);
        }
        assert!(pool.spare.lock().unwrap().len() <= Pool::KEEP);
    }
}
