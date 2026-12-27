//! How well the player is drawing, in numbers.
//!
//! Two sources feed it. libmpv keeps its own counters (frames dropped, mistimed, delayed ...), and
//! [`DisplayStats`] holds what the desktop shell's video surface measures on the window side: how
//! long libmpv takes to draw a frame, how often and how long the window is painted, how late the
//! main loop runs. Nothing is measured unless somebody asked for it ([`DisplayStats::set_on`]),
//! so a normal playback pays for none of this.
//!
//! Besides the interface (a statistics panel in the player), this is what the real-window
//! performance tests read, so that "smooth" is a number and not an impression.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;

/// One frame at 60 Hz, 30 Hz and 20 Hz: the three lines a slow step is counted against.
const FRAME_60_NS: u64 = 16_700_000;
const FRAME_30_NS: u64 = 33_400_000;
const FRAME_20_NS: u64 = 50_000_000;

/// Count, total, worst case and slow cases of a series of durations. Lock free: the video surface
/// records from whichever thread it happens to be on and never waits for anyone.
#[derive(Default)]
pub struct Timing {
    count: AtomicU64,
    total_ns: AtomicU64,
    max_ns: AtomicU64,
    over_16: AtomicU64,
    over_33: AtomicU64,
    over_50: AtomicU64,
}

impl Timing {
    pub fn record(&self, took: Duration) {
        let ns = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.total_ns.fetch_add(ns, Ordering::Relaxed);
        self.max_ns.fetch_max(ns, Ordering::Relaxed);
        if ns > FRAME_60_NS {
            self.over_16.fetch_add(1, Ordering::Relaxed);
        }
        if ns > FRAME_30_NS {
            self.over_33.fetch_add(1, Ordering::Relaxed);
        }
        if ns > FRAME_20_NS {
            self.over_50.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Counts an event that has no duration (the number is all there is to say).
    pub fn tick(&self) {
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn read(&self) -> TimingDto {
        let count = self.count.load(Ordering::Relaxed);
        let total_ns = self.total_ns.load(Ordering::Relaxed);
        let ms = |ns: u64| ns as f64 / 1_000_000.0;
        TimingDto {
            count,
            total_ms: round(ms(total_ns)),
            mean_ms: if count == 0 {
                0.0
            } else {
                round(ms(total_ns) / count as f64)
            },
            max_ms: round(ms(self.max_ns.load(Ordering::Relaxed))),
            over16: self.over_16.load(Ordering::Relaxed),
            over33: self.over_33.load(Ordering::Relaxed),
            over50: self.over_50.load(Ordering::Relaxed),
        }
    }

    fn clear(&self) {
        for counter in [
            &self.count,
            &self.total_ns,
            &self.max_ns,
            &self.over_16,
            &self.over_33,
            &self.over_50,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
    }
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Something that wants to hear when the measuring is switched on or off.
type SwitchListener = Box<dyn Fn(bool) + Send + Sync>;

/// What the window side of the player measures, shared between the video surface (which fills it)
/// and the player service (which reports it).
#[derive(Default)]
pub struct DisplayStats {
    on: AtomicBool,
    /// Told when the measuring is switched on or off (the window starts or stops its probes).
    on_switch: Mutex<Option<SwitchListener>>,
    /// Time inside libmpv's render call (it can wait for the frame's display time in there).
    pub render: Timing,
    /// The video widget being drawn by the toolkit, whether or not there is a new frame.
    pub video_draw: Timing,
    /// The page (the web view above the video) being drawn into the window.
    pub page_draw: Timing,
    /// A whole paint cycle of the window: everything drawn for one display frame.
    pub paint: Timing,
    /// How late a timer on the main loop runs: a main loop that is busy is a window that stutters.
    pub main_loop_lag: Timing,
}

impl DisplayStats {
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    pub fn set_on(&self, on: bool) {
        if self.on.swap(on, Ordering::Relaxed) != on {
            if let Some(told) = self.on_switch.lock().unwrap().as_ref() {
                told(on);
            }
        }
    }

    /// `told` runs (on whichever thread switches it) whenever the measuring goes on or off.
    pub fn on_switch(&self, told: impl Fn(bool) + Send + Sync + 'static) {
        *self.on_switch.lock().unwrap() = Some(Box::new(told));
    }

    pub fn clear(&self) {
        self.render.clear();
        self.video_draw.clear();
        self.page_draw.clear();
        self.paint.clear();
        self.main_loop_lag.clear();
    }

    pub fn read(&self) -> DisplayDto {
        DisplayDto {
            sampling: self.is_on(),
            render: self.render.read(),
            video_draw: self.video_draw.read(),
            page_draw: self.page_draw.read(),
            paint: self.paint.read(),
            main_loop_lag: self.main_loop_lag.read(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingDto {
    pub count: u64,
    pub total_ms: f64,
    pub mean_ms: f64,
    pub max_ms: f64,
    /// How many were slower than one frame at 60 Hz, 30 Hz and 20 Hz.
    pub over16: u64,
    pub over33: u64,
    pub over50: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayDto {
    /// The window side is being measured (the numbers below stay at zero otherwise).
    pub sampling: bool,
    pub render: TimingDto,
    pub video_draw: TimingDto,
    pub page_draw: TimingDto,
    pub paint: TimingDto,
    pub main_loop_lag: TimingDto,
}

/// libmpv's own counters for the file that is playing (all counted since the file started).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameCounters {
    /// Frames the video output threw away because it was late.
    pub dropped: Option<i64>,
    /// Frames the decoder threw away because it could not keep up.
    pub decoder_dropped: Option<i64>,
    /// Frames shown at the wrong time.
    pub mistimed: Option<i64>,
    /// Frames the video output handed over late.
    pub delayed: Option<i64>,
}

/// What is being played and how it is decoded.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub codec: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    /// The frame rate the file says it has.
    pub container_fps: Option<f64>,
    /// The frame rate libmpv is actually delivering.
    pub estimated_fps: Option<f64>,
    /// The `hwdec` setting in effect.
    pub hwdec_requested: String,
    /// The decoder in use: `no` for the CPU, otherwise the hardware API (`vaapi`, `nvdec` ...).
    pub hwdec_current: Option<String>,
    pub video_output: Option<String>,
    /// How far the picture is ahead of the sound, in seconds.
    pub avsync: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuUse {
    pub name: String,
    pub ms: u64,
}

/// Processor time the application has used so far (not a percentage: two readings and a clock
/// make one).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessCpu {
    /// The whole application process.
    pub total_ms: u64,
    /// The busiest threads of it, most first (the GTK thread carries the application's name).
    pub threads: Vec<CpuUse>,
    /// Everything the application started (the web content process above all).
    pub children_ms: u64,
    pub children: Vec<CpuUse>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerDiagnostics {
    /// `stream` (drawn in memory, shown by the page) | `opengl` | `software` (a native surface behind the
    /// page, Linux) | `none` (no surface, as when the player runs headless).
    pub surface: String,
    /// A file is open.
    pub open: bool,
    pub video: Option<VideoInfo>,
    pub frames: FrameCounters,
    pub display: DisplayDto,
    pub cpu: ProcessCpu,
    /// How the picture reaches the page (surface `stream` only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<super::stream::StreamDto>,
}

impl PlayerDiagnostics {
    /// The picture's whole story in one line for the log: what plays, which decoder really
    /// decodes it, where it is drawn, and how it is going.
    pub fn summary(&self) -> String {
        fn n<T: std::fmt::Display>(v: Option<T>) -> String {
            v.map_or_else(|| "?".into(), |v| v.to_string())
        }
        let mut parts = Vec::new();
        if let Some(v) = &self.video {
            let size = match (v.width, v.height) {
                (Some(w), Some(h)) => format!("{w}x{h}"),
                _ => "?".into(),
            };
            let fps = v
                .container_fps
                .filter(|f| *f > 0.0)
                .map_or_else(String::new, |f| format!(" @{f:.2} fps"));
            parts.push(format!(
                "{} {size}{fps}",
                v.codec.as_deref().unwrap_or("video")
            ));
            // `hwdec-current` is absent for software decoding
            let decoder = v
                .hwdec_current
                .as_deref()
                .filter(|h| !h.is_empty() && *h != "no");
            parts.push(match decoder {
                Some(h) => format!("decoder hardware ({h}), setting {}", v.hwdec_requested),
                None => format!("decoder software, setting {}", v.hwdec_requested),
            });
            parts.push(format!(
                "output {}, surface {}",
                v.video_output.as_deref().unwrap_or("?"),
                self.surface
            ));
        } else {
            parts.push(format!("no video open, surface {}", self.surface));
        }
        let f = &self.frames;
        parts.push(format!(
            "frames dropped {} (decoder {}), mistimed {}, delayed {}",
            n(f.dropped),
            n(f.decoder_dropped),
            n(f.mistimed),
            n(f.delayed)
        ));
        if let Some(s) = &self.stream {
            // how the picture reaches the page: drawn by libmpv, handed out, thrown away unseen, turned down
            parts.push(format!(
                "stream {}x{}: drawn {} (mean {:.1} ms, max {:.0}), served {}, superseded {}, refused {}, errors {}",
                s.width,
                s.height,
                s.rendered,
                s.render_mean_ms,
                s.render_max_ms,
                s.served,
                s.superseded,
                s.refused,
                s.render_errors
            ));
        }
        if self.display.sampling {
            let t = |x: &TimingDto| {
                format!(
                    "{:.1} ms (max {:.0}, {} samples)",
                    x.mean_ms, x.max_ms, x.count
                )
            };
            parts.push(format!("mpv draw {}", t(&self.display.render)));
            parts.push(format!("window paint {}", t(&self.display.paint)));
            parts.push(format!("ui thread lag {}", t(&self.display.main_loop_lag)));
        }
        parts.join(" | ")
    }
}

// ---- processor time -------------------------------------------------------------------------

/// Linux counts processor time in 1/100 s, whatever the kernel's own tick is.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const CLOCK_TICKS_PER_SECOND: u64 = 100;

/// `(name, process id of the parent, ticks of user and system time)` from the text of a
/// `/proc/<pid>/stat` or `/proc/<pid>/task/<tid>/stat` file.
pub fn parse_stat(text: &str) -> Option<(String, u32, u64)> {
    // the name is in parentheses and may itself contain spaces and parentheses
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let name = text.get(open + 1..close)?.to_string();
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // after the name: state, ppid, pgrp, session, tty, tpgid, flags, minflt, cminflt, majflt,
    // cmajflt, utime, stime
    let ppid = rest.get(1)?.parse().ok()?;
    let utime: u64 = rest.get(11)?.parse().ok()?;
    let stime: u64 = rest.get(12)?.parse().ok()?;
    Some((name, ppid, utime + stime))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn ticks_to_ms(ticks: u64) -> u64 {
    ticks * 1000 / CLOCK_TICKS_PER_SECOND
}

/// Processor time of this process, its threads and the processes it started (Linux; elsewhere
/// everything is zero).
pub fn process_cpu() -> ProcessCpu {
    #[cfg(target_os = "linux")]
    {
        linux_cpu()
    }
    #[cfg(not(target_os = "linux"))]
    {
        ProcessCpu::default()
    }
}

#[cfg(target_os = "linux")]
fn linux_cpu() -> ProcessCpu {
    use std::collections::HashMap;
    use std::fs;

    let me = std::process::id();
    let mut out = ProcessCpu::default();

    if let Some((_, _, ticks)) = fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|t| parse_stat(&t))
    {
        out.total_ms = ticks_to_ms(ticks);
    }

    // threads: merge by name (a pool of workers reads as one line)
    let mut threads: HashMap<String, u64> = HashMap::new();
    if let Ok(dir) = fs::read_dir("/proc/self/task") {
        for entry in dir.flatten() {
            let path = entry.path().join("stat");
            if let Some((name, _, ticks)) =
                fs::read_to_string(path).ok().and_then(|t| parse_stat(&t))
            {
                *threads.entry(name).or_default() += ticks;
            }
        }
    }
    out.threads = top(threads);

    // the processes below this one: one pass over /proc for parents, then walk down
    let mut parent_of: HashMap<u32, (u32, String, u64)> = HashMap::new();
    if let Ok(dir) = fs::read_dir("/proc") {
        for entry in dir.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some((name, ppid, ticks)) = fs::read_to_string(entry.path().join("stat"))
                .ok()
                .and_then(|t| parse_stat(&t))
            {
                parent_of.insert(pid, (ppid, name, ticks));
            }
        }
    }
    let mut below: HashMap<String, u64> = HashMap::new();
    let mut total = 0;
    for (pid, (_, name, ticks)) in &parent_of {
        if *pid != me && descends_from(*pid, me, &parent_of) {
            *below.entry(name.clone()).or_default() += ticks;
            total += ticks;
        }
    }
    out.children_ms = ticks_to_ms(total);
    out.children = top(below);
    out
}

#[cfg(target_os = "linux")]
fn descends_from(
    mut pid: u32,
    ancestor: u32,
    table: &std::collections::HashMap<u32, (u32, String, u64)>,
) -> bool {
    // a process tree is shallow; the bound only guards against a table that loops
    for _ in 0..16 {
        match table.get(&pid) {
            Some((ppid, _, _)) if *ppid == ancestor => return true,
            Some((ppid, _, _)) if *ppid > 1 => pid = *ppid,
            _ => return false,
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn top(by_name: std::collections::HashMap<String, u64>) -> Vec<CpuUse> {
    let mut list: Vec<CpuUse> = by_name
        .into_iter()
        .map(|(name, ticks)| CpuUse {
            name,
            ms: ticks_to_ms(ticks),
        })
        .filter(|u| u.ms > 0)
        .collect();
    list.sort_by(|a, b| b.ms.cmp(&a.ms).then_with(|| a.name.cmp(&b.name)));
    list.truncate(8);
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_names_the_decoder_that_is_really_in_use() {
        let mut d = PlayerDiagnostics {
            surface: "opengl".into(),
            open: true,
            video: Some(VideoInfo {
                codec: Some("H.264 / AVC".into()),
                width: Some(1920),
                height: Some(1080),
                container_fps: Some(23.976),
                hwdec_requested: "auto-safe".into(),
                hwdec_current: Some("vaapi".into()),
                video_output: Some("libmpv".into()),
                ..VideoInfo::default()
            }),
            frames: FrameCounters {
                dropped: Some(2),
                decoder_dropped: Some(0),
                mistimed: None,
                delayed: Some(1),
            },
            ..PlayerDiagnostics::default()
        };
        let line = d.summary();
        assert!(line.contains("H.264 / AVC 1920x1080 @23.98 fps"), "{line}");
        assert!(
            line.contains("decoder hardware (vaapi), setting auto-safe"),
            "{line}"
        );
        assert!(line.contains("output libmpv, surface opengl"), "{line}");
        assert!(
            line.contains("frames dropped 2 (decoder 0), mistimed ?, delayed 1"),
            "{line}"
        );
        // not measuring: no timings in the line
        assert!(!line.contains("window paint"), "{line}");

        // software decoding is said to be software, whether mpv reports `no` or nothing
        for current in [None, Some("no".to_string()), Some(String::new())] {
            d.video.as_mut().unwrap().hwdec_current = current;
            let line = d.summary();
            assert!(
                line.contains("decoder software, setting auto-safe"),
                "{line}"
            );
        }

        d.display.sampling = true;
        d.display.paint = TimingDto {
            count: 10,
            total_ms: 40.0,
            mean_ms: 4.0,
            max_ms: 9.0,
            ..TimingDto::default()
        };
        let line = d.summary();
        assert!(
            line.contains("window paint 4.0 ms (max 9, 10 samples)"),
            "{line}"
        );

        let idle = PlayerDiagnostics {
            surface: "none".into(),
            ..PlayerDiagnostics::default()
        };
        assert!(idle.summary().starts_with("no video open, surface none"));
    }

    #[test]
    fn the_summary_carries_the_counters_of_the_picture_stream() {
        let mut d = PlayerDiagnostics {
            surface: "stream".into(),
            open: true,
            video: Some(VideoInfo::default()),
            ..PlayerDiagnostics::default()
        };
        // without counters (no stream running) the line has no such part
        assert!(!d.summary().contains("stream 0x0"), "{}", d.summary());
        assert!(!d.summary().contains("superseded"), "{}", d.summary());

        d.stream = Some(crate::playback::stream::StreamDto {
            width: 960,
            height: 540,
            rendered: 292,
            served: 243,
            superseded: 48,
            refused: 1,
            render_errors: 2,
            render_mean_ms: 5.91,
            render_max_ms: 18.77,
            ..Default::default()
        });
        let line = d.summary();
        assert!(line.contains("surface stream"), "{line}");
        assert!(
            line.contains(
                "stream 960x540: drawn 292 (mean 5.9 ms, max 19), served 243, superseded 48, refused 1, errors 2"
            ),
            "{line}"
        );
    }

    #[test]
    fn timing_counts_totals_and_the_slow_ones() {
        let t = Timing::default();
        for ms in [2, 10, 20, 40, 80] {
            t.record(Duration::from_millis(ms));
        }
        let r = t.read();
        assert_eq!(r.count, 5);
        assert_eq!(r.total_ms, 152.0);
        assert_eq!(r.mean_ms, 30.4);
        assert_eq!(r.max_ms, 80.0);
        assert_eq!((r.over16, r.over33, r.over50), (3, 2, 1));
        t.clear();
        assert_eq!(t.read(), TimingDto::default());
    }

    #[test]
    fn the_window_is_told_when_the_measuring_changes() {
        let s = DisplayStats::default();
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        s.on_switch(move |on| log.lock().unwrap().push(on));
        s.set_on(true);
        s.set_on(true);
        s.set_on(false);
        s.set_on(false);
        assert_eq!(*seen.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn an_empty_timing_has_no_mean() {
        let r = Timing::default().read();
        assert_eq!((r.count, r.mean_ms, r.max_ms), (0, 0.0, 0.0));
    }

    #[test]
    fn ticks_are_counted_without_a_duration() {
        let t = Timing::default();
        t.tick();
        t.tick();
        assert_eq!(t.read().count, 2);
        assert_eq!(t.read().total_ms, 0.0);
    }

    #[test]
    fn sampling_is_off_until_asked_for() {
        let s = DisplayStats::default();
        assert!(!s.is_on());
        s.set_on(true);
        assert!(s.read().sampling);
        s.render.record(Duration::from_millis(3));
        s.clear();
        assert_eq!(s.read().render.count, 0);
        assert!(s.is_on(), "clearing the numbers does not stop the sampling");
    }

    #[test]
    fn a_stat_line_is_read_even_when_the_name_has_spaces_and_brackets() {
        let line =
            "4242 (Web Content (x)) S 1 4242 4242 0 -1 4194560 100 0 0 0 120 30 0 0 20 0 9 0 5 1 2";
        let (name, ppid, ticks) = parse_stat(line).unwrap();
        assert_eq!(name, "Web Content (x)");
        assert_eq!(ppid, 1);
        assert_eq!(ticks, 150);
        assert_eq!(parse_stat("garbage"), None);
        assert_eq!(parse_stat("1 (short) S 1"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_has_used_some_processor_time() {
        // burn a little so the figure is not zero on a fast machine
        let mut x = 0u64;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(60) {
            x = x.wrapping_add(1);
        }
        std::hint::black_box(x);
        let cpu = process_cpu();
        assert!(cpu.total_ms > 0, "{cpu:?}");
        assert!(!cpu.threads.is_empty(), "{cpu:?}");
    }
}
