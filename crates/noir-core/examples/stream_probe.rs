//! The picture pipeline of the Windows player, with the real libmpv and a real video file, without the
//! web view: libmpv draws, the frame stream serves, and a client fetches the way the player page does.
//!
//! ```text
//! stream_probe <libmpv library or -> <video file> [seconds] [--serve] [--capture <folder>]
//! ```
//!
//! * `<libmpv library>` is the path of `libmpv-2.dll` (or `libmpv.so`); `-` means "look where NOIR
//!   looks", which is what the application does. On Windows the DLL search is hardened first, exactly
//!   as the application does it.
//! * Without `--serve` the probe checks, from the pictures it fetches itself, that
//!   1. libmpv loads, starts, and plays the file;
//!   2. pictures arrive, they are the film (colours, not a black rectangle), and they keep coming;
//!   3. a different size is honoured, while playing and while paused;
//!   4. the render context is freed and libmpv destroyed without a hang.
//!
//!   Exit status 0 when every check passes; one `PROBE` line per check.
//! * With `--capture <folder>` (and without `--serve`) it also does, once the film is paused, what the
//!   player's screenshot shortcut does (`playback/service/capture.rs`): asks libmpv for the frame on
//!   show with `screenshot-to-file … video`, as a PNG and as a JPEG, into the folder. It prints one
//!   `PROBE capture: file=… bytes=… position=… size=…` line per file; the test that drives it
//!   (`tests/stream/capture.test.mjs`) decodes the files and compares them with the film.
//! * With `--serve` it prints `PROBE stream <url> <token>` and keeps serving for `seconds` so another
//!   program (a browser engine, in the tests) can fetch the pictures. Audio is off in both modes.
//!
//! `scripts/windows/loader-security-test.sh`, `scripts/windows/stream-test.sh` and
//! `tests/stream` drive it. Not shipped.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use noir_core::playback::ffi::{harden_dll_search, Api};
use noir_core::playback::stream::{FrameClient, FrameStream, Picture, StreamConfig};
use noir_core::playback::{Mpv, RenderContext};

fn say(line: impl AsRef<str>) {
    println!("PROBE {}", line.as_ref());
}

fn fail(line: impl AsRef<str>) -> i32 {
    println!("PROBE FAIL {}", line.as_ref());
    1
}

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let serve = args.iter().any(|a| a == "--serve");
    // `--capture <folder>`: the folder is the argument after the flag, and is not a positional one
    let capture_at = args.iter().position(|a| a == "--capture");
    let capture_dir: Option<PathBuf> = capture_at.and_then(|i| args.get(i + 1)).map(PathBuf::from);
    if capture_at.is_some() && capture_dir.is_none() {
        eprintln!("--capture needs the folder for the pictures");
        return 2;
    }
    if capture_dir.is_some() && serve {
        eprintln!("--capture and --serve cannot be combined");
        return 2;
    }
    let positional: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && capture_at.map_or(true, |c| *i != c + 1))
        .map(|(_, a)| a)
        .collect();
    if positional.len() < 2 {
        eprintln!("usage: stream_probe <libmpv library or -> <video file> [seconds] [--serve] [--capture <folder>]");
        return 2;
    }
    let library = positional[0].as_str();
    let video = PathBuf::from(positional[1]);
    let seconds: u64 = positional.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
    if !video.is_file() {
        return fail(format!("{} is not a file", video.display()));
    }

    if let Err(e) = harden_dll_search() {
        say(format!("note: the DLL search could not be restricted: {e}"));
    }
    if let Err(e) = noir_core::locale::initialize() {
        return fail(format!("the numeric locale could not be set: {e}"));
    }
    if library != "-" {
        std::env::set_var("NOIR_LIBMPV", library);
    }
    let api = match Api::load() {
        Ok(api) => std::sync::Arc::new(api),
        Err(f) => return fail(format!("libmpv did not load: {} ({})", f.reason, f.hint)),
    };
    say(format!(
        "libmpv: LOADED {} (client API {})",
        api.library,
        api.client_version()
    ));

    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    // what the application's player sets for an embedded core, minus audio
    let options = [
        ("config", "no"),
        ("idle", "yes"),
        ("osc", "no"),
        ("osd-level", "0"),
        ("terminal", "no"),
        ("load-scripts", "no"),
        ("ytdl", "no"),
        ("keep-open", "yes"),
        ("vo", "libmpv"),
        ("video-timing-offset", "0.03"),
        ("ao", "null"),
        ("hwdec", "no"),
    ];
    let mpv: std::sync::Arc<Mpv> = match Mpv::create(api, &options, tx) {
        Ok(m) => m,
        Err(e) => return fail(format!("libmpv did not start: {e}")),
    };
    say(format!(
        "libmpv: started ({})",
        mpv.version().unwrap_or_else(|| "version unknown".into())
    ));
    let ctx = match RenderContext::software(&mpv) {
        Ok(c) => c,
        Err(e) => return fail(format!("no software render context: {e}")),
    };
    let stream = match FrameStream::start(ctx, &StreamConfig::from_env()) {
        Ok(s) => s,
        Err(e) => return fail(format!("the picture stream did not start: {e}")),
    };
    let address = stream.address();
    say(format!("stream {} {}", address.url, address.token));
    use std::io::Write;
    let _ = std::io::stdout().flush();

    let path = video.to_string_lossy().to_string();
    if let Err(e) = mpv.command(&["loadfile", &path, "replace"]) {
        return fail(format!("libmpv would not open the file: {e}"));
    }

    let code = if serve {
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            while events.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(100));
        }
        say("served until the time was up");
        0
    } else {
        check(
            &mpv,
            &address.url,
            &address.token,
            seconds,
            capture_dir.as_deref(),
            &mut events,
        )
    };

    // the order the application uses at exit: the render context first, then libmpv
    let started = Instant::now();
    if !stream.stop() {
        say("note: the stream had already stopped");
    }
    drop(stream);
    drop(mpv);
    say(format!(
        "shutdown: the render context and libmpv were released in {} ms",
        started.elapsed().as_millis()
    ));
    if code == 0 {
        say(if serve {
            "SERVED"
        } else {
            "PROBE PASSED: real frames were drawn, served, resized and shut down cleanly"
        }
        .trim_start_matches("PROBE "));
    }
    code
}

/// Fetches pictures until one satisfies `ok` (or `within` runs out).
fn wait_for(
    client: &mut FrameClient,
    size: (u32, u32),
    within: Duration,
    ok: impl Fn(&Picture) -> bool,
) -> Result<Picture, String> {
    let end = Instant::now() + within;
    let mut last = String::from("no picture arrived");
    while Instant::now() < end {
        match client.fetch(size.0, size.1, Duration::from_millis(500)) {
            Ok(Some(p)) => {
                if ok(&p) {
                    return Ok(p);
                }
                last = format!(
                    "a {}x{} picture with {} colours",
                    p.width,
                    p.height,
                    p.colours()
                );
            }
            Ok(None) => {}
            Err(e) => return Err(format!("the server failed: {e}")),
        }
    }
    Err(format!("timed out ({last})"))
}

fn check(
    mpv: &Mpv,
    url: &str,
    token: &str,
    seconds: u64,
    capture: Option<&Path>,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<noir_core::playback::mpv::MpvEvent>,
) -> i32 {
    let mut client = match FrameClient::new(url, token) {
        Ok(c) => c,
        Err(e) => return fail(format!("no client: {e}")),
    };

    // 1. the first picture is the film
    let first = match wait_for(&mut client, (640, 360), Duration::from_secs(20), |p| {
        p.colours() > 8
    }) {
        Ok(p) => p,
        Err(e) => return fail(format!("no picture of the film: {e}")),
    };
    say(format!(
        "picture: {}x{}, {} colours (a black rectangle would have 1)",
        first.width,
        first.height,
        first.colours()
    ));
    if (first.width, first.height) != (640, 360) {
        return fail(format!(
            "asked for 640x360, got {}x{}",
            first.width, first.height
        ));
    }

    // 2. they keep coming, and playback advances
    let begun = Instant::now();
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(first.seq);
    let mut colours = first.colours();
    while begun.elapsed() < Duration::from_secs(seconds) {
        while events.try_recv().is_ok() {}
        match client.fetch(640, 360, Duration::from_millis(500)) {
            Ok(Some(p)) => {
                colours = colours.max(p.colours());
                seen.insert(p.seq);
            }
            Ok(None) => {}
            Err(e) => return fail(format!("the server failed while playing: {e}")),
        }
    }
    let position = mpv.get_f64("time-pos").unwrap_or(0.0);
    say(format!(
        "playing: {} pictures in {} s, position {:.2} s",
        seen.len(),
        seconds,
        position
    ));
    if (seen.len() as u64) < seconds * 4 {
        return fail(format!("only {} pictures in {seconds} s", seen.len()));
    }
    if position < seconds as f64 * 0.5 {
        return fail(format!(
            "playback did not advance (position {position:.2} s)"
        ));
    }

    // 3. a new size is honoured, playing and paused
    match wait_for(&mut client, (800, 450), Duration::from_secs(5), |p| {
        (p.width, p.height) == (800, 450) && p.colours() > 8
    }) {
        Ok(_) => say("resize: 800x450 while playing"),
        Err(e) => return fail(format!("resize while playing: {e}")),
    }
    if let Err(e) = mpv.set("pause", "yes") {
        return fail(format!("pause: {e}"));
    }
    std::thread::sleep(Duration::from_millis(300));
    match wait_for(&mut client, (480, 270), Duration::from_secs(5), |p| {
        (p.width, p.height) == (480, 270) && p.colours() > 8
    }) {
        Ok(_) => say("resize: 480x270 while paused"),
        Err(e) => return fail(format!("resize while paused: {e}")),
    }

    // the counters agree with what the client saw
    match client.status() {
        Ok(s) => {
            say(format!(
                "stream counters: rendered {}, served {}, render errors {}, render mean {} ms",
                s["rendered"], s["served"], s["renderErrors"], s["renderMeanMs"]
            ));
            if s["renderErrors"] != 0 {
                return fail("libmpv reported failed draws");
            }
        }
        Err(e) => return fail(format!("status: {e}")),
    }

    // 4. (asked for with --capture) the frame on show can be saved, the way the screenshot shortcut does it
    if let Some(dir) = capture {
        return capture_frames(mpv, dir);
    }
    0
}

/// What the player's screenshot shortcut asks libmpv for (`playback/service/capture.rs`): the frame on show,
/// without subtitles or the on-screen display, written to a file. The film is paused when this runs, so the
/// frame is the one a person would be looking at. The program waits for the clock to stand still first, as the
/// player does, so the position it reports belongs to the picture it saves.
fn capture_frames(mpv: &Mpv, dir: &Path) -> i32 {
    let mut before = mpv.get_f64("time-pos");
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        std::thread::sleep(Duration::from_millis(25));
        let idle = mpv.get_flag("core-idle") != Some(false);
        let now = mpv.get_f64("time-pos");
        if idle && now == before {
            break;
        }
        before = now;
        if Instant::now() >= end {
            break;
        }
    }
    let Some(position) = before else {
        return fail("capture: the film has no position, so there is no frame to save");
    };
    let (Some(width), Some(height)) =
        (mpv.get_i64("video-params/w"), mpv.get_i64("video-params/h"))
    else {
        return fail("capture: libmpv does not know the size of the film's picture");
    };
    say(format!(
        "capture: paused at {position:.3} s, the film's picture is {width}x{height}"
    ));
    // what the program itself sees of the folder (letters outside ASCII are shown by number), and whether this
    // program, not libmpv, can write there: told apart, a folder name that arrived wrong is not blamed on libmpv
    let shown: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_string()
            } else {
                format!("<U+{:04X}>", c as u32)
            }
        })
        .collect();
    let can_write = std::fs::write(dir.join("probe-write.txt"), b"x").is_ok();
    say(format!(
        "capture: the folder is {shown} (a folder: {}, this program can write there: {can_write})",
        dir.is_dir()
    ));
    for name in ["frame.png", "frame.jpg"] {
        let file = dir.join(name);
        if name.ends_with(".jpg") {
            // as the player does: the default quality is visibly lossy on flat colour
            let _ = mpv.set("screenshot-jpeg-quality", "95");
        }
        let Some(target) = file.to_str() else {
            return fail(format!(
                "capture: the folder name is not text: {}",
                dir.display()
            ));
        };
        if let Err(e) = mpv.command(&["screenshot-to-file", target, "video"]) {
            return fail(format!("capture: libmpv could not write {name}: {e}"));
        }
        let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        if bytes == 0 {
            return fail(format!(
                "capture: libmpv reported success but {name} is missing or empty"
            ));
        }
        say(format!(
            "capture: file={name} bytes={bytes} position={position:.3} size={width}x{height}"
        ));
    }
    0
}
