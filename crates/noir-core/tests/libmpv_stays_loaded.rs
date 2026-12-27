//! libmpv's library must never be unloaded while the process lives.
//!
//! libmpv starts threads of its own, one per built-in Lua script among them, and such a thread is still running
//! its last instructions when `mpv_terminate_destroy` returns. If the library is unmapped at that moment, the thread
//! goes back into code that is gone and the process dies of a segmentation fault (the kernel log names the thread:
//! `lua/auto_profil`). It was found as a rare crash of the unit-test process, which loads libmpv once per test and so
//! lets the last handle go between tests. `playback::ffi::Api` therefore never unloads the library.
//!
//! This file is a test binary of its own on purpose. The library is unmapped only when *no* handle to it is open, which
//! in the big unit-test process happens now and then, by chance; here it happens every time.
//!
//! The first test reads the process's memory map and, without the rule, fails every time. The second is the crash
//! itself, a loop that gives the race many chances; the race is a matter of timing, so without the rule that test dies of
//! the segmentation fault in most runs and not in all of them (the first test is the one that never misses).
//!
//! The tests are skipped, with a note, on a computer that has no libmpv.

use std::sync::{Arc, Mutex};

use noir_core::playback::ffi::Api;
use noir_core::playback::mpv::Mpv;

/// The player's own start-up options for a core with no window and no sound (what the test rigs use).
const OPTIONS: &[(&str, &str)] = &[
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
    ("load-osd-console", "no"),
    ("audio-display", "no"),
    ("keep-open", "no"),
    ("hr-seek", "yes"),
    ("audio-client-name", "NOIR"),
    ("vo", "null"),
    ("ao", "null"),
    ("hwdec", "no"),
];

/// How often each of the two workers of the second test loads, starts, destroys and lets go of libmpv. The crash is a
/// matter of timing (a thread of libmpv has to be caught in its last instructions at the moment the library goes), so
/// the rounds are many. Measured with the rule taken out: 200 rounds in all died of the segmentation fault in 9 of 15
/// runs, 1500 rounds (2 x 750) in 12 of 12.
const ROUNDS_PER_WORKER: usize = 750;

/// One test at a time: the first one reads which libraries are mapped, so no other test may hold libmpv open then.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn load() -> Option<Api> {
    noir_core::locale::initialize().expect("the numeric locale can be set");
    match Api::load() {
        Ok(api) => Some(api),
        Err(failure) => {
            eprintln!("skipped: libmpv is not available here ({})", failure.reason);
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn libmpv_is_mapped() -> bool {
    std::fs::read_to_string("/proc/self/maps")
        .expect("the process can read its own memory map")
        // `libmpv.so.2`; not just "libmpv", which this test program's own file name contains
        .contains("libmpv.so")
}

#[cfg(target_os = "linux")]
#[test]
fn the_library_is_still_loaded_after_the_last_handle_to_it_is_dropped() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(api) = load() else { return };
    assert!(
        libmpv_is_mapped(),
        "libmpv is loaded while the handle is held"
    );
    drop(api);
    assert!(
        libmpv_is_mapped(),
        "libmpv was unloaded when the last handle to it was dropped: a thread of a core that was just \
         destroyed can still be running in it"
    );
}

#[test]
fn cores_can_be_created_and_destroyed_over_and_over_with_the_handle_released_each_time() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    if load().is_none() {
        return;
    }
    // two threads, like the unit-test process; every round loads the library afresh and lets go of it again
    let workers: Vec<_> = (0..2)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..ROUNDS_PER_WORKER {
                    let api = Arc::new(Api::load().expect("libmpv loads"));
                    let (events, _unread) = tokio::sync::mpsc::unbounded_channel();
                    let mpv = Mpv::create(api, OPTIONS, events).expect("libmpv starts");
                    drop(mpv);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("no worker died");
    }
}
