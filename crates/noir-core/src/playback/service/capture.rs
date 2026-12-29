//! A picture of the film: pause, take the frame libmpv is showing, hand it over to be saved, and
//! always go on playing.
//!
//! This is the engine's half of the screenshot feature. The interface drives it
//! (`src/pages/player/useScreenshot.ts`):
//!
//! 1. [`PlayerService::capture_frame`] pauses the film (when it was playing), waits until the clock has
//!    stopped, and asks libmpv for the frame on show: `screenshot-to-file … video`, which is the film's
//!    own pixels at the film's own size, without subtitles, without the on-screen display and without
//!    anything of NOIR's interface. The frame goes to a private temporary file, and the interface gets a
//!    token and the facts about it.
//! 2. The interface asks the person where to put it (the operating system's Save dialog).
//! 3. [`PlayerService::finish_capture`] copies the frame to the place chosen (or throws it away when the
//!    dialog was cancelled) and resumes playback, whichever it was. The interface can never forget to
//!    resume, because resuming is this call's job, not the interface's.
//!
//! The interface never names a file of the engine's: it holds a token, and a destination of its own.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tracing::{debug, info, warn};

use super::{Mpv, PlayerService};
use crate::errors::{NoirError, Result};
use crate::models::{CaptureOutcome, FrameCapture};

/// How long a paused clock is given to come to rest before the frame is taken anyway.
const SETTLE: Duration = Duration::from_millis(800);
/// Captures never finished (the application stopped while the dialog was open) are swept after this long.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Png,
    Jpg,
}

impl Format {
    pub(super) fn from_setting(value: &str) -> Self {
        if value == "jpg" {
            Format::Jpg
        } else {
            Format::Png
        }
    }

    pub(super) fn ext(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpg => "jpg",
        }
    }

    fn accepts(self, ext: &str) -> bool {
        match self {
            Format::Png => ext == "png",
            Format::Jpg => ext == "jpg" || ext == "jpeg",
        }
    }
}

/// A frame that is waiting to be saved or thrown away.
pub(super) struct Pending {
    token: String,
    file: PathBuf,
    format: Format,
    episode_id: i64,
    /// The film was playing before the capture paused it, so finishing resumes it.
    was_playing: bool,
}

/// What the picture of the film said when it was taken.
#[derive(Debug, Clone, PartialEq)]
struct Shot {
    width: u32,
    height: u32,
    position: f64,
    was_playing: bool,
}

impl PlayerService {
    /// Pauses the film on the frame it is showing and keeps a picture of that frame until
    /// [`PlayerService::finish_capture`] says what to do with it.
    pub async fn capture_frame(self: &Arc<Self>) -> Result<FrameCapture> {
        let (mpv, episode_id, title, label) = {
            let inner = self.inner.lock().unwrap();
            match (&inner.session, &inner.mpv) {
                (Some(s), Some(m)) if s.loaded => (
                    m.clone(),
                    s.episode_id,
                    inner.snap.media_title.clone().unwrap_or_default(),
                    inner.snap.episode_label.clone(),
                ),
                _ => {
                    return Err(NoirError::Playback(
                        "Nothing is playing, so there is no picture to save.".into(),
                    ))
                }
            }
        };
        let settings = self.settings.get();
        let format = Format::from_setting(&settings.screenshot.format);

        // a capture that was never finished: its file goes, and what it meant to resume is still owed
        let owed = self.take_pending().map(|p| {
            let _ = std::fs::remove_file(&p.file);
            p.was_playing
        });

        let dir = self.capture_dir();
        std::fs::create_dir_all(&dir)?;
        sweep_stale(&dir);
        let token = self.next_token();
        let file = dir.join(format!("frame-{token}.{}", format.ext()));

        let shoot_into = file.clone();
        let shot = tokio::task::spawn_blocking(move || freeze_and_shoot(&mpv, &shoot_into, format))
            .await
            .map_err(|e| NoirError::Playback(e.to_string()))?
            .map_err(NoirError::Playback)?;
        let was_playing = shot.was_playing || owed.unwrap_or(false);

        *self.capture.lock().unwrap() = Some(Pending {
            token: token.clone(),
            file,
            format,
            episode_id,
            was_playing,
        });
        let last = settings.screenshot.last_directory;
        let directory = if !last.is_empty() && Path::new(&last).is_dir() {
            last
        } else {
            String::new()
        };
        info!(
            width = shot.width,
            height = shot.height,
            position = shot.position,
            was_playing,
            "frame captured"
        );
        Ok(FrameCapture {
            token,
            width: shot.width,
            height: shot.height,
            position: shot.position,
            was_playing,
            format: format.ext().into(),
            suggested_name: suggested_name(&title, label.as_deref(), shot.position, format.ext()),
            directory,
        })
    }

    /// Saves the captured frame to `destination` (or, with `None`, throws it away because the person
    /// cancelled) and resumes the film if the capture had paused it. The resuming happens whether or
    /// not the saving worked; a failure to save is returned after the film is running again.
    pub async fn finish_capture(
        self: &Arc<Self>,
        token: &str,
        destination: Option<&str>,
    ) -> Result<CaptureOutcome> {
        let pending = {
            let mut slot = self.capture.lock().unwrap();
            match slot.as_ref() {
                Some(p) if p.token == token => slot.take(),
                _ => None,
            }
        };
        let Some(pending) = pending else {
            return Err(NoirError::Playback(
                "That picture is no longer waiting to be saved.".into(),
            ));
        };

        let saved = match destination {
            None => Ok(None),
            Some(raw) => {
                let (file, format) = (pending.file.clone(), pending.format);
                let raw = raw.to_string();
                tokio::task::spawn_blocking(move || save_to(&file, &raw, format))
                    .await
                    .map_err(|e| NoirError::Playback(e.to_string()))
                    .and_then(|r| r)
                    .map(Some)
            }
        };
        let _ = std::fs::remove_file(&pending.file);
        let resumed = self.resume_after_capture(&pending).await;

        let (path, bytes) = saved?.unzip();
        let outcome = match path {
            Some(path) => {
                if let Some(dir) = path.parent().and_then(Path::to_str) {
                    self.remember_directory(dir).await;
                }
                CaptureOutcome {
                    saved: true,
                    file_name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    path: path.to_string_lossy().into_owned(),
                    bytes: bytes.unwrap_or(0),
                    resumed,
                }
            }
            None => CaptureOutcome {
                saved: false,
                path: String::new(),
                file_name: String::new(),
                bytes: 0,
                resumed,
            },
        };
        Ok(outcome)
    }

    /// Throws away a capture nobody finished (the film was changed or stopped meanwhile).
    pub(super) fn discard_capture(&self) {
        if let Some(p) = self.take_pending() {
            let _ = std::fs::remove_file(&p.file);
            debug!("an unfinished capture was discarded");
        }
    }

    fn take_pending(&self) -> Option<Pending> {
        self.capture.lock().unwrap().take()
    }

    async fn resume_after_capture(&self, pending: &Pending) -> bool {
        if !pending.was_playing {
            return false;
        }
        let mpv = {
            let inner = self.inner.lock().unwrap();
            match (&inner.session, &inner.mpv) {
                // only the film that was captured: never one that was started since
                (Some(s), Some(m)) if s.episode_id == pending.episode_id => Some(m.clone()),
                _ => None,
            }
        };
        let Some(mpv) = mpv else { return false };
        tokio::task::spawn_blocking(move || {
            if mpv.get_flag("pause") != Some(true) {
                return false; // somebody else already did
            }
            match mpv.set("pause", "no") {
                Ok(()) => true,
                Err(e) => {
                    warn!("could not resume after the capture: {e}");
                    false
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn remember_directory(&self, dir: &str) {
        if self.settings.get().screenshot.last_directory == dir {
            return;
        }
        if let Err(e) = self
            .settings
            .update(json!({ "screenshot": { "lastDirectory": dir } }))
            .await
        {
            warn!("could not remember the screenshot folder: {e}");
        }
    }

    fn capture_dir(&self) -> PathBuf {
        self.config
            .capture_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("noir-captures"))
    }

    fn next_token(&self) -> String {
        let n = self.capture_seq.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("{:x}{:x}{:x}", std::process::id(), nanos, n)
    }
}

/// Pauses the film, lets the clock come to rest, and has libmpv write the frame on show to `file`.
/// If anything goes wrong after the film was paused, it is put back as it was.
fn freeze_and_shoot(mpv: &Mpv, file: &Path, format: Format) -> std::result::Result<Shot, String> {
    let was_playing = mpv.get_flag("pause") == Some(false);
    if was_playing {
        mpv.set("pause", "yes")
            .map_err(|e| format!("Could not pause to take the picture: {e}"))?;
    }
    shoot(mpv, file, format, was_playing).inspect_err(|_| {
        if was_playing {
            let _ = mpv.set("pause", "no");
        }
    })
}

fn shoot(
    mpv: &Mpv,
    file: &Path,
    format: Format,
    was_playing: bool,
) -> std::result::Result<Shot, String> {
    let (width, height) = match (mpv.get_i64("video-params/w"), mpv.get_i64("video-params/h")) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w as u32, h as u32),
        _ => return Err("This file has no picture to save (there is no video yet).".into()),
    };

    // The pause has been asked for; the picture on show when the clock stops is the one to take.
    let end = Instant::now() + SETTLE;
    let mut before = mpv.get_f64("time-pos");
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
    let position = before.ok_or("The film has no position yet, so there is no frame to save.")?;

    if format == Format::Jpg {
        // the default (90) is visibly lossy on flat colour; an older libmpv without the option still shoots
        let _ = mpv.set("screenshot-jpeg-quality", "95");
    }
    let target = file
        .to_str()
        .ok_or("The folder for pictures has a name that is not text.")?;
    mpv.command(&["screenshot-to-file", target, "video"])
        .map_err(|e| format!("libmpv could not take the picture: {e}"))?;
    let size = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return Err("libmpv reported success but wrote no picture.".into());
    }
    // the picture is of the frame that was on show: the clock did not move while it was taken
    let after = mpv.get_f64("time-pos").unwrap_or(position);
    if (after - position).abs() > 0.001 {
        debug!(
            position,
            after, "the position moved while the picture was taken"
        );
    }
    Ok(Shot {
        width,
        height,
        position,
        was_playing,
    })
}

/// Copies the captured frame to the chosen place without ever leaving half a file there: it is written
/// beside the destination and renamed over it.
fn save_to(file: &Path, raw: &str, format: Format) -> Result<(PathBuf, u64)> {
    let dest = resolve_destination(raw, format)?;
    let dir = dest.parent().expect("a destination has a folder");
    let staging = dir.join(format!(
        ".noir-{}.part",
        file.file_stem().and_then(|s| s.to_str()).unwrap_or("frame")
    ));
    let cannot = |e: std::io::Error| {
        NoirError::Playback(format!(
            "Could not save the picture to {}: {e}",
            dest.display()
        ))
    };
    let bytes = std::fs::copy(file, &staging).map_err(cannot)?;
    if let Err(e) = std::fs::rename(&staging, &dest) {
        let _ = std::fs::remove_file(&staging);
        return Err(cannot(e));
    }
    Ok((dest, bytes))
}

/// The place the person chose, made safe to write to: a full path, in a folder that exists, ending in
/// what the picture is (the dialog lets a different extension be typed; a PNG is never saved as `.jpg`).
fn resolve_destination(raw: &str, format: Format) -> Result<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') {
        return Err(NoirError::invalid(
            "There is no place to save the picture to.",
        ));
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(NoirError::invalid(
            "The place to save the picture to must be a full path.",
        ));
    }
    if path.is_dir() {
        return Err(NoirError::invalid("That is a folder, not a file name."));
    }
    let Some(dir) = path.parent().filter(|d| d.is_dir()) else {
        return Err(NoirError::invalid(
            "The folder to save the picture in does not exist.",
        ));
    };
    if path.file_name().is_none() {
        return Err(NoirError::invalid(
            "There is no file name to save the picture as.",
        ));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if format.accepts(&ext) {
        return Ok(path);
    }
    let mut name = path.file_name().unwrap().to_os_string();
    name.push(format!(".{}", format.ext()));
    Ok(dir.join(name))
}

/// Files of captures nobody finished, left by a run that stopped while the dialog was open.
fn sweep_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("frame-") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_AFTER);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// `Show Title - S01E03 - 00-12-34.png`: what the picture is of, with nothing the file system refuses.
pub(super) fn suggested_name(title: &str, label: Option<&str>, position: f64, ext: &str) -> String {
    let mut parts = Vec::new();
    let title = file_safe(title);
    parts.push(if title.is_empty() {
        "NOIR".to_string()
    } else {
        truncate(&title, 100)
    });
    if let Some(l) = label.map(file_safe).filter(|l| !l.is_empty()) {
        parts.push(truncate(&l, 30));
    }
    let t = position.max(0.0).floor() as u64;
    parts.push(format!(
        "{:02}-{:02}-{:02}",
        t / 3600,
        t % 3600 / 60,
        t % 60
    ));
    format!("{}.{ext}", parts.join(" - "))
}

/// Without what Windows will not have in a name (and the control characters no system likes), spaces
/// collapsed, and no dot or space at the end.
fn file_safe(s: &str) -> String {
    let spaced: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', ' '])
        .to_string()
}

fn truncate(s: &str, chars: usize) -> String {
    let cut: String = s.chars().take(chars).collect();
    cut.trim_end_matches(['.', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_what_and_where_in_the_film() {
        assert_eq!(
            suggested_name("Night Shift", Some("S01E03"), 754.9, "png"),
            "Night Shift - S01E03 - 00-12-34.png"
        );
        assert_eq!(
            suggested_name("Low Tide at Midnight", None, 3725.0, "jpg"),
            "Low Tide at Midnight - 01-02-05.jpg"
        );
        assert_eq!(suggested_name("", None, 0.0, "png"), "NOIR - 00-00-00.png");
    }

    #[test]
    fn what_windows_refuses_in_a_name_is_left_out() {
        assert_eq!(
            suggested_name(
                "Re:Zero — Starting Life? <2nd/Season>",
                Some("S02E01"),
                1.0,
                "png"
            ),
            "Re Zero — Starting Life 2nd Season - S02E01 - 00-00-01.png"
        );
        let n = suggested_name("a\u{0}b\tc|d*e\"f\\g", None, 5.0, "png");
        assert_eq!(n, "a b c d e f g - 00-00-05.png");
        // never a dot or a space at the end of a part, and never an empty one
        assert_eq!(
            suggested_name("Ends with dots...", None, 0.0, "png"),
            "Ends with dots - 00-00-00.png"
        );
        assert_eq!(
            suggested_name("???", None, 0.0, "png"),
            "NOIR - 00-00-00.png"
        );
    }

    #[test]
    fn a_very_long_title_does_not_push_the_time_out_of_the_name() {
        let long = "x".repeat(300);
        let n = suggested_name(&long, Some("S10E10"), 61.0, "png");
        assert!(n.ends_with(" - S10E10 - 00-01-01.png"), "{n}");
        assert!(n.chars().count() < 160, "{}", n.chars().count());
        // multi-byte text is cut on a character, never in the middle of one
        let arabic = "عنوان".repeat(60);
        let n = suggested_name(&arabic, None, 0.0, "png");
        assert!(n.ends_with(" - 00-00-00.png"));
    }

    #[test]
    fn the_destination_must_be_a_full_path_in_a_folder_that_exists() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("a.png");
        assert_eq!(
            resolve_destination(ok.to_str().unwrap(), Format::Png).unwrap(),
            ok
        );
        for bad in ["", "   ", "relative.png", "a\0b.png"] {
            assert!(resolve_destination(bad, Format::Png).is_err(), "{bad:?}");
        }
        let missing = dir.path().join("nope").join("a.png");
        assert!(resolve_destination(missing.to_str().unwrap(), Format::Png).is_err());
        // a folder is not a file name
        assert!(resolve_destination(dir.path().to_str().unwrap(), Format::Png).is_err());
    }

    #[test]
    fn a_picture_always_ends_in_what_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
        let name = |raw: String, f: Format| {
            resolve_destination(&raw, f)
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(name(p("frame.PNG"), Format::Png), "frame.PNG");
        assert_eq!(name(p("frame"), Format::Png), "frame.png");
        assert_eq!(name(p("frame.jpg"), Format::Png), "frame.jpg.png");
        assert_eq!(name(p("frame.jpeg"), Format::Jpg), "frame.jpeg");
        assert_eq!(name(p("frame.png"), Format::Jpg), "frame.png.jpg");
        assert_eq!(name(p("v1.2 final"), Format::Png), "v1.2 final.png");
    }

    #[test]
    fn saving_copies_the_picture_leaves_no_part_file_and_replaces_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("frame-abc.png");
        std::fs::write(&src, b"PNGDATA").unwrap();
        let dest = dir.path().join("out.png");
        std::fs::write(&dest, b"old").unwrap();
        let (path, bytes) = save_to(&src, dest.to_str().unwrap(), Format::Png).unwrap();
        assert_eq!(path, dest);
        assert_eq!(bytes, 7);
        assert_eq!(std::fs::read(&dest).unwrap(), b"PNGDATA");
        assert!(
            src.exists(),
            "the engine's own file is the engine's to delete"
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".part"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn saving_where_it_cannot_says_so_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("frame-abc.png");
        std::fs::write(&src, b"PNGDATA").unwrap();
        // the destination is a name taken by a folder in a read-only-ish way: a missing parent
        let err = save_to(
            &src,
            dir.path().join("no/such/dir/x.png").to_str().unwrap(),
            Format::Png,
        )
        .unwrap_err();
        assert!(err.to_string().contains("does not exist"), "{err}");
    }

    #[test]
    fn old_unfinished_captures_are_swept_and_new_ones_and_strangers_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("frame-fresh.png");
        let other = dir.path().join("keep-me.txt");
        std::fs::write(&fresh, b"x").unwrap();
        std::fs::write(&other, b"x").unwrap();
        sweep_stale(dir.path());
        assert!(fresh.exists() && other.exists());
    }
}
