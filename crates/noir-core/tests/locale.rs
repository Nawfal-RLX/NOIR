//! The numeric-locale guard against the real C library and the real libmpv.
//!
//! These tests change the process's locale on purpose, so they have a test binary of their own (nothing
//! else shares the process) and take turns inside it (`serial`). They use `C.UTF-8` as the "user's
//! locale": glibc 2.35 and newer build it in, it is not `C`, and libmpv refuses it just as it refuses
//! `en_US.UTF-8` or `ar_SA.UTF-8`.
//!
//! The libmpv test needs libmpv: when it is missing the test *fails* with a message, unless
//! `NOIR_SKIP_PLAYBACK_TESTS=1` asks for it to be skipped (the same rule as the playback tests).

#![cfg(unix)]

use std::ffi::{c_int, CStr};
use std::sync::{Arc, Barrier, Mutex, MutexGuard, PoisonError};

use noir_core::locale::{self, Repair};
use noir_core::playback::{ffi::Api, Mpv};

/// A numeric locale that is not "C" and that exists on every glibc.
const HOSTILE: &CStr = c"C.UTF-8";

static SERIAL: Mutex<()> = Mutex::new(());

/// The process's locale is global: one test at a time.
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The locale name of one category, as the C library reports it.
fn category(which: c_int) -> String {
    // SAFETY: NULL asks for the current value; the string is copied at once and the tests take turns.
    let p = unsafe { libc::setlocale(which, std::ptr::null()) };
    assert!(!p.is_null());
    // SAFETY: a NUL-terminated string owned by the C library.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// Applies a locale to a category, the way a toolkit would; the test fails if the C library has no such locale.
fn apply(which: c_int, name: &CStr) {
    // SAFETY: a valid NUL-terminated string; the tests take turns.
    let p = unsafe { libc::setlocale(which, name.as_ptr()) };
    assert!(!p.is_null(), "this C library has no {name:?} locale");
}

/// Every category but the numeric one.
const OTHERS: [(c_int, &str); 5] = [
    (libc::LC_CTYPE, "LC_CTYPE"),
    (libc::LC_COLLATE, "LC_COLLATE"),
    (libc::LC_MONETARY, "LC_MONETARY"),
    (libc::LC_TIME, "LC_TIME"),
    (libc::LC_MESSAGES, "LC_MESSAGES"),
];

#[test]
fn start_up_sets_the_numeric_locale_once_and_never_again() {
    let _turn = serial();
    // something had applied the user's locale before the program's first line ran
    apply(libc::LC_NUMERIC, HOSTILE);
    assert_eq!(category(libc::LC_NUMERIC), "C.UTF-8");

    assert_eq!(locale::initialize(), Ok(()));
    assert_eq!(category(libc::LC_NUMERIC), "C");

    // a second call reports the first result and does not touch the locale again
    apply(libc::LC_NUMERIC, HOSTILE);
    assert_eq!(locale::initialize(), Ok(()));
    assert_eq!(
        category(libc::LC_NUMERIC),
        "C.UTF-8",
        "initialize() must run once; ensure_c_numeric() is the call that may repeat"
    );
    apply(libc::LC_NUMERIC, c"C");
}

#[test]
fn only_the_numeric_category_changes() {
    let _turn = serial();
    apply(libc::LC_ALL, HOSTILE);
    let before: Vec<String> = OTHERS.iter().map(|(c, _)| category(*c)).collect();
    assert!(before.iter().all(|n| n == "C.UTF-8"), "{before:?}");

    assert_eq!(
        locale::ensure_c_numeric(),
        Ok(Repair::Repaired {
            was: "C.UTF-8".into()
        })
    );

    assert_eq!(category(libc::LC_NUMERIC), "C");
    for ((c, name), was) in OTHERS.iter().zip(&before) {
        assert_eq!(&category(*c), was, "{name} must keep the user's locale");
    }
    apply(libc::LC_ALL, c"C");
}

#[test]
fn the_environment_is_never_touched() {
    let _turn = serial();
    let names = ["LANG", "LC_ALL", "LC_NUMERIC", "LC_CTYPE", "LC_MESSAGES"];
    for n in names {
        std::env::set_var(n, "ar_SA.UTF-8");
    }
    let snapshot = || {
        let mut all: Vec<_> = std::env::vars_os().collect();
        all.sort();
        all
    };
    let before = snapshot();

    apply(libc::LC_NUMERIC, HOSTILE);
    assert!(locale::ensure_c_numeric().is_ok());
    assert!(locale::ensure_c_numeric().is_ok());
    assert!(locale::initialize().is_ok());

    assert_eq!(
        snapshot(),
        before,
        "the guard only ever reads the environment"
    );
    for n in names {
        assert_eq!(std::env::var(n).as_deref(), Ok("ar_SA.UTF-8"), "{n}");
        std::env::remove_var(n);
    }
    apply(libc::LC_NUMERIC, c"C");
}

/// What GTK does inside `gtk_init`: apply the user's whole environment, `LC_NUMERIC` included.
#[test]
fn the_guard_puts_c_back_after_the_toolkit_applied_the_users_locale() {
    let _turn = serial();
    std::env::set_var("LC_ALL", "C.UTF-8");
    apply(libc::LC_ALL, c""); // setlocale(LC_ALL, ""): reads the environment, like the toolkit
    std::env::remove_var("LC_ALL");
    assert_eq!(category(libc::LC_NUMERIC), "C.UTF-8");

    let repairs = locale::repairs();
    assert_eq!(
        locale::ensure_c_numeric(),
        Ok(Repair::Repaired {
            was: "C.UTF-8".into()
        })
    );
    assert_eq!(category(libc::LC_NUMERIC), "C");
    assert_eq!(
        category(libc::LC_CTYPE),
        "C.UTF-8",
        "the user's text handling stays"
    );
    assert_eq!(locale::repairs(), repairs + 1);

    // already "C": a read, not a write
    assert_eq!(locale::ensure_c_numeric(), Ok(Repair::Unchanged));
    assert_eq!(locale::repairs(), repairs + 1);
    apply(libc::LC_ALL, c"C");
}

#[test]
fn threads_that_meet_a_changed_locale_repair_it_once() {
    let _turn = serial();
    apply(libc::LC_NUMERIC, HOSTILE);
    let repairs = locale::repairs();

    let start = Arc::new(Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                locale::ensure_c_numeric()
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();

    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let repaired = results
        .iter()
        .filter(|r| matches!(r, Ok(Repair::Repaired { .. })))
        .count();
    assert_eq!(repaired, 1, "{results:?}");
    assert_eq!(locale::repairs(), repairs + 1);
    assert_eq!(category(libc::LC_NUMERIC), "C");
}

/// Locales a desktop is likely to have. libmpv 0.37 refuses all of them, and accepts `C.UTF-8`, so
/// the test needs one of these (see `refused_by_libmpv`).
const USER_LOCALES: [&CStr; 8] = [
    c"en_US.UTF-8",
    c"en_US.utf8",
    c"en_GB.UTF-8",
    c"de_DE.UTF-8",
    c"fr_FR.UTF-8",
    c"ar_SA.UTF-8",
    c"ar_EG.UTF-8",
    c"es_ES.UTF-8",
];

/// Applies, to every category, the first user locale that this C library has and that libmpv refuses
/// (measured here, with the negative control: `mpv_create` on its own returns NULL).
fn refused_by_libmpv(api: &Api) -> Option<&'static CStr> {
    for name in USER_LOCALES {
        // SAFETY: a valid NUL-terminated string; the tests take turns.
        if unsafe { libc::setlocale(libc::LC_ALL, name.as_ptr()) }.is_null() {
            continue; // not installed on this machine
        }
        // SAFETY: plain call; NULL is the documented failure.
        let raw = unsafe { (api.create)() };
        if raw.is_null() {
            return Some(name);
        }
        // SAFETY: a core this test just created and never initialised.
        unsafe { (api.terminate_destroy)(raw) };
    }
    None
}

/// The real thing: libmpv itself, with a negative control (it must refuse the user's locale on its
/// own, or this test proves nothing) and the guarded creation that succeeds anyway.
#[test]
fn libmpv_refuses_a_non_c_numeric_locale_and_the_guarded_creation_does_not_care() {
    let skip = std::env::var("NOIR_SKIP_PLAYBACK_TESTS").is_ok_and(|v| v == "1");
    let api = match Api::load() {
        Ok(api) => Arc::new(api),
        Err(failure) => {
            if skip {
                eprintln!("libmpv test skipped on request ({})", failure.reason);
                return;
            }
            panic!(
                "this test needs libmpv ({}); install it or set NOIR_SKIP_PLAYBACK_TESTS=1",
                failure.reason
            );
        }
    };
    let _turn = serial();

    let Some(user_locale) = refused_by_libmpv(&api) else {
        apply(libc::LC_ALL, c"C");
        if skip {
            eprintln!(
                "libmpv test skipped on request (no installed locale is refused by this libmpv)"
            );
            return;
        }
        panic!(
            "negative control impossible: none of {USER_LOCALES:?} is installed and refused by this libmpv, \
             so the test would prove nothing. Generate one (sudo locale-gen en_US.UTF-8, or \
             `localedef -i en_US -f UTF-8 DIR/en_US.UTF-8` and run with LOCPATH=DIR), or set NOIR_SKIP_PLAYBACK_TESTS=1"
        );
    };
    // what the toolkit leaves behind: the user's locale in every category, and libmpv refusing it
    assert_eq!(category(libc::LC_NUMERIC), user_locale.to_str().unwrap());
    let text_locale = category(libc::LC_CTYPE);

    // the player's own creation path confirms the locale first, and works
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let options = [
        ("config", "no"),
        ("terminal", "no"),
        ("idle", "yes"),
        ("vo", "null"),
        ("ao", "null"),
        ("load-scripts", "no"),
    ];
    let mpv = Mpv::create(api.clone(), &options, tx)
        .expect("Mpv::create must succeed although the numeric locale was not C");
    assert_eq!(category(libc::LC_NUMERIC), "C");
    assert_eq!(
        category(libc::LC_CTYPE),
        text_locale,
        "only the numeric category may change"
    );
    drop(mpv);
    apply(libc::LC_ALL, c"C");
}
