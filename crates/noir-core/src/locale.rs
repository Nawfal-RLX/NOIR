//! The numeric locale libmpv insists on, and the guard that keeps it.
//!
//! # What goes wrong
//!
//! libmpv refuses to start in a process whose `LC_NUMERIC` category is not `"C"`:
//!
//! ```text
//! Non-C locale detected. This is not supported.
//! Call 'setlocale(LC_NUMERIC, "C");' in your code.
//! ```
//!
//! `mpv_create` prints that and returns NULL, so nothing plays. (Measured on libmpv 0.37: `en_US.UTF-8`,
//! `de_DE.UTF-8`, `fr_FR.UTF-8`, `ar_SA.UTF-8` and `ar_EG.UTF-8` are refused; `C`, `POSIX` and `C.UTF-8`
//! are accepted. The decimal separator is not what it looks at, since `en_US` has a point. libmpv's
//! documentation asks for exactly `"C"`, and that is what this module guarantees.) A process starts in the `C` locale and leaves it only when
//! something calls `setlocale(LC_ALL, "")`, which applies the user's environment (`LANG`, `LC_ALL`,
//! `LC_NUMERIC`). NOIR's own code never does, but **GTK does, inside `gtk_init`**, which Tauri runs
//! while it builds the window. So on a desktop whose session sets a locale, which is nearly every desktop, the numeric
//! category is already the user's by the time the player is created. `LC_NUMERIC=C ./noir` "worked"
//! only because that made the user's value `C`.
//!
//! # What this module does
//!
//! * [`initialize`] sets **only** `LC_NUMERIC` to `C`, once, at the very top of the program, before
//!   any thread or runtime exists. It never touches `LC_ALL`, `LC_CTYPE`, `LC_MESSAGES` or the
//!   others (so the user's language, text handling and the Arabic or English keyboard keep working),
//!   and it never touches the environment (`LANG`, `LC_ALL`, ... are only ever read by others).
//! * GTK then applies the user's locale to every category, `LC_NUMERIC` included. That is why a single
//!   call at start-up is not enough, and why [`ensure_c_numeric`] exists: the player calls it right before
//!   `mpv_create`, and the shell calls it once the window system is up. It looks at the category first and
//!   writes only when something changed it, under one lock, so it is cheap and never races itself.
//! * Both verify what they did: `setlocale`'s return value, and then the category read back.
//!   A failure is an [`Err`] that names what was found; the player turns it into an error message
//!   instead of a crash.
//!
//! `setlocale` changes process-wide state and is not thread-safe: it must not run in player
//! threads or callbacks, and nothing here does. The only callers are start-up, the shell's
//! `setup` hook (the main thread, before the first player exists) and `Mpv::create`.
//!
//! # Platforms
//!
//! * Unix: `libc::setlocale(libc::LC_NUMERIC, "C")`. (`LC_NUMERIC` is 1 in glibc.)
//! * Windows: the C runtime's own `setlocale`, where **`LC_NUMERIC` is 4**. The Linux constant must not
//!   be used there. A Windows C runtime starts in the `C` locale and nothing in NOIR changes
//!   it, so this is an explicit guarantee rather than a repair.

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// The only numeric locale libmpv accepts.
pub const REQUIRED: &str = "C";

/// Why the numeric locale could not be set to `C`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocaleError {
    /// `setlocale(LC_NUMERIC, "C")` returned NULL.
    Refused,
    /// The call succeeded, yet reading the category back gives something else.
    Unexpected { found: String },
    /// The category could not be read.
    Unreadable,
}

impl fmt::Display for LocaleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocaleError::Refused => write!(
                f,
                "the C runtime refused to set the numeric locale to \"{REQUIRED}\", which libmpv requires"
            ),
            LocaleError::Unexpected { found } => write!(
                f,
                "the numeric locale is \"{found}\" and could not be set to \"{REQUIRED}\", which libmpv requires"
            ),
            LocaleError::Unreadable => write!(
                f,
                "the numeric locale could not be read, so it cannot be confirmed to be \"{REQUIRED}\", which libmpv requires"
            ),
        }
    }
}

impl std::error::Error for LocaleError {}

/// What [`ensure_c_numeric`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repair {
    /// `LC_NUMERIC` was already `C`; nothing was written.
    Unchanged,
    /// Something (a toolkit applying the user's locale) had changed it; it is `C` again.
    Repaired { was: String },
}

/// `setlocale` is process-wide and not thread-safe: every call of this module goes through one lock.
static LOCK: Mutex<()> = Mutex::new(());
static INITIALIZED: OnceLock<Result<(), LocaleError>> = OnceLock::new();
static REPAIRS: AtomicUsize = AtomicUsize::new(0);

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets `LC_NUMERIC` to `C` and confirms it. Caller holds the lock.
fn apply() -> Result<(), LocaleError> {
    if sys::set_numeric_c().is_none() {
        return Err(LocaleError::Refused);
    }
    match sys::numeric() {
        Some(now) if now == REQUIRED => Ok(()),
        Some(found) => Err(LocaleError::Unexpected { found }),
        None => Err(LocaleError::Unreadable),
    }
}

/// Sets the numeric locale to `C`, **once** for the life of the process, as early as possible.
///
/// Call it first thing in `main`, before the async runtime and any thread exist. Further calls do
/// nothing and return the first call's result (they never touch the locale again). Only the numeric
/// category changes; the environment is not touched.
pub fn initialize() -> Result<(), LocaleError> {
    INITIALIZED
        .get_or_init(|| {
            let _guard = lock();
            apply()
        })
        .clone()
}

/// Makes sure `LC_NUMERIC` is `C` right now, and says whether it had to put it back.
///
/// Call it immediately before creating a libmpv core, and after anything that may have applied the
/// user's locale (the window toolkit's start-up). It reads first and writes only if the category
/// differs, so the usual call is a read.
pub fn ensure_c_numeric() -> Result<Repair, LocaleError> {
    let _guard = lock();
    match sys::numeric() {
        Some(now) if now == REQUIRED => Ok(Repair::Unchanged),
        was => {
            let was = was.unwrap_or_default();
            apply()?;
            REPAIRS.fetch_add(1, Ordering::Relaxed);
            Ok(Repair::Repaired { was })
        }
    }
}

/// How many times [`ensure_c_numeric`] had to put `C` back (for tests and diagnostics).
pub fn repairs() -> usize {
    REPAIRS.load(Ordering::Relaxed)
}

/// The current `LC_NUMERIC` name, as the C runtime reports it.
pub fn numeric_locale() -> Option<String> {
    let _guard = lock();
    sys::numeric()
}

#[cfg(unix)]
mod sys {
    use std::ffi::{c_char, CStr};

    fn read(p: *const c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: `setlocale` returns NULL or a NUL-terminated string that stays valid until the
        // next `setlocale` call; it is copied out immediately, under the module's lock.
        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    /// `setlocale(LC_NUMERIC, "C")`: the name it returns, or `None` if it refused.
    pub fn set_numeric_c() -> Option<String> {
        // SAFETY: a valid NUL-terminated string; the caller holds the lock that serialises
        // every `setlocale` call in this module.
        read(unsafe { libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr()) })
    }

    /// `setlocale(LC_NUMERIC, NULL)`: a query that changes nothing.
    pub fn numeric() -> Option<String> {
        // SAFETY: NULL asks for the current value; see above for the lock.
        read(unsafe { libc::setlocale(libc::LC_NUMERIC, std::ptr::null()) })
    }
}

#[cfg(windows)]
mod sys {
    pub use super::windows_crt::{numeric, set_numeric_c};
}

#[cfg(not(any(unix, windows)))]
mod sys {
    pub fn set_numeric_c() -> Option<String> {
        None
    }
    pub fn numeric() -> Option<String> {
        None
    }
}

/// The Microsoft C runtime's `setlocale`. It only needs `std`, so it is compiled (and checked by
/// the compiler) on every platform; it is *used* on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
mod windows_crt {
    use std::ffi::{c_char, c_int, CStr};

    /// `LC_NUMERIC` in the Microsoft C runtime's `<locale.h>` (`LC_ALL` 0, `LC_COLLATE` 1, `LC_CTYPE` 2,
    /// `LC_MONETARY` 3, `LC_NUMERIC` 4, `LC_TIME` 5). glibc numbers it 1: do not share the constant.
    pub const LC_NUMERIC: c_int = 4;

    extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }

    fn read(p: *const c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: NULL or a NUL-terminated string valid until the next `setlocale`; copied at once.
        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    pub fn set_numeric_c() -> Option<String> {
        // SAFETY: a valid NUL-terminated string; the caller serialises `setlocale` calls.
        read(unsafe { setlocale(LC_NUMERIC, c"C".as_ptr()) })
    }

    pub fn numeric() -> Option<String> {
        // SAFETY: NULL asks for the current value.
        read(unsafe { setlocale(LC_NUMERIC, std::ptr::null()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_names_what_it_found() {
        let e = LocaleError::Unexpected {
            found: "ar_SA.UTF-8".into(),
        };
        let text = e.to_string();
        assert!(
            text.contains("ar_SA.UTF-8") && text.contains("libmpv"),
            "{text}"
        );
        assert!(LocaleError::Refused.to_string().contains("refused"));
        assert!(LocaleError::Unreadable
            .to_string()
            .contains("could not be read"));
    }

    #[test]
    fn the_windows_runtime_numbers_the_category_its_own_way() {
        // glibc: 1. The Microsoft C runtime: 4. Using one platform's number on the other would set a different category.
        assert_eq!(windows_crt::LC_NUMERIC, 4);
    }
}
