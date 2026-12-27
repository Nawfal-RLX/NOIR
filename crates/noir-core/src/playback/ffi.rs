//! The parts of libmpv's C API that NOIR uses, bound at run time.
//!
//! libmpv is not linked: the library is opened (`dlopen` / `LoadLibrary`) the first time the
//! player is needed. NOIR therefore starts, scans and shows the library on a computer that has
//! no libmpv, and explains exactly what is missing when something is played.
//!
//! Layouts and constants follow `mpv/client.h`, `mpv/render.h` and `mpv/render_gl.h`
//! (client API 2.x, mpv 0.35 and newer).

use std::ffi::{c_char, c_double, c_int, c_ulong, c_void, CStr};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

use libloading::Library;

use super::loader::{self, Candidate, Platform, Search};

// --- formats (mpv_format) ------------------------------------------------------------------
pub const FORMAT_NONE: c_int = 0;
pub const FORMAT_STRING: c_int = 1;
pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_DOUBLE: c_int = 5;

// --- events (mpv_event_id) -----------------------------------------------------------------
pub const EVENT_NONE: c_int = 0;
pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_LOG_MESSAGE: c_int = 2;
pub const EVENT_START_FILE: c_int = 6;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_SEEK: c_int = 20;
pub const EVENT_PLAYBACK_RESTART: c_int = 21;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

// --- why a file ended (mpv_end_file_reason) ------------------------------------------------
pub const END_EOF: c_int = 0;
pub const END_STOP: c_int = 2;
pub const END_QUIT: c_int = 3;
pub const END_ERROR: c_int = 4;
pub const END_REDIRECT: c_int = 5;

// --- render API (mpv_render_param_type) ----------------------------------------------------
pub const RENDER_API_TYPE: c_int = 1;
pub const RENDER_OPENGL_INIT_PARAMS: c_int = 2;
pub const RENDER_OPENGL_FBO: c_int = 3;
pub const RENDER_FLIP_Y: c_int = 4;
pub const RENDER_X11_DISPLAY: c_int = 8;
pub const RENDER_WL_DISPLAY: c_int = 9;
pub const RENDER_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const RENDER_SW_SIZE: c_int = 17;
pub const RENDER_SW_FORMAT: c_int = 18;
pub const RENDER_SW_STRIDE: c_int = 19;
pub const RENDER_SW_POINTER: c_int = 20;
/// `mpv_render_context_update` result bit: a new frame is ready.
pub const UPDATE_FRAME: u64 = 1;

#[repr(C)]
pub struct RawEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct RawEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct RawEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct RawEventLog {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

#[repr(C)]
pub struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

pub type GetProcAddress = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
pub type UpdateCallback = unsafe extern "C" fn(*mut c_void);

#[repr(C)]
pub struct OpenglInitParams {
    pub get_proc_address: Option<GetProcAddress>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct OpenglFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

/// The render API: optional, so a libmpv build without it can still play headless.
pub struct RenderApi {
    pub create: unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut RenderParam) -> c_int,
    pub set_update_callback: unsafe extern "C" fn(*mut c_void, Option<UpdateCallback>, *mut c_void),
    pub update: unsafe extern "C" fn(*mut c_void) -> u64,
    pub render: unsafe extern "C" fn(*mut c_void, *mut RenderParam) -> c_int,
    pub free: unsafe extern "C" fn(*mut c_void),
}

/// Every libmpv function the player calls, plus the library that keeps them alive.
pub struct Api {
    /// Held for as long as the process lives: it is never unloaded (`dlclose` / `FreeLibrary`), not even
    /// when the last `Api` is dropped.
    ///
    /// libmpv runs threads of its own, among them one per built-in Lua script, and such a thread is still
    /// executing its last instructions when `mpv_terminate_destroy` returns. Unmapping the library at that
    /// moment sends the thread back into code that is no longer there, and the process dies with a
    /// segmentation fault (found as a rare crash of the test suite, which loads libmpv once per test; the
    /// `libmpv_stays_loaded` tests reproduce it in seconds). The application loads the library once and
    /// keeps it anyway, so nothing is lost by making that a rule.
    _lib: ManuallyDrop<Library>,
    /// The library that was loaded (a path where the system tells us, else its name).
    pub library: String,
    pub client_api_version: unsafe extern "C" fn() -> c_ulong,
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub free: unsafe extern "C" fn(*mut c_void),
    pub create: unsafe extern "C" fn() -> *mut c_void,
    pub initialize: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut c_void),
    pub set_option_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    pub command: unsafe extern "C" fn(*mut c_void, *mut *const c_char) -> c_int,
    pub set_property_string:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    pub get_property_string: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
    pub get_property: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int,
    pub observe_property: unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut c_void, c_double) -> *mut RawEvent,
    pub wakeup: unsafe extern "C" fn(*mut c_void),
    pub request_log_messages: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    pub render: Option<RenderApi>,
}

/// Why libmpv could not be used, and what to do about it.
#[derive(Debug, Clone)]
pub struct LoadFailure {
    pub reason: String,
    pub hint: String,
}

/// The folder that holds the running program (where NOIR's own libraries live on Windows).
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Closes the ways a program can be made to load a library it did not mean to: on Windows, the
/// current folder and `PATH` stop being searched for DLLs (for every later load in this process,
/// the web view's and the graphics driver's included). Call it first thing in `main`. Elsewhere it
/// does nothing. An `Err` is a warning, not a stop: the player still loads libmpv by full path.
pub fn harden_dll_search() -> Result<(), String> {
    #[cfg(windows)]
    if !win::harden() {
        return Err(format!(
            "SetDefaultDllDirectories failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// Where the system actually found the library (Linux: from the process's memory map).
fn resolved_path(name: &str) -> String {
    if !cfg!(target_os = "linux") {
        return name.to_string();
    }
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
        return name.to_string();
    };
    maps.lines()
        .filter_map(|l| l.split_whitespace().nth(5))
        .find(|p| p.contains("libmpv"))
        .map(str::to_string)
        .unwrap_or_else(|| name.to_string())
}

unsafe fn get<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, libloading::Error> {
    // SAFETY: the caller names the symbol's real C signature through `T`.
    Ok(unsafe { *lib.get::<T>(name)? })
}

/// Opens one library: by full path on Windows (with an explicit search policy), by the system's own
/// rules elsewhere.
fn open(candidate: &Candidate) -> Result<Library, libloading::Error> {
    match candidate {
        // SAFETY (both arms): loading a library runs its initialisers; libmpv's are benign.
        Candidate::Name(name) => unsafe { Library::new(name) },
        Candidate::Path(path) => open_path(path),
    }
}

#[cfg(windows)]
fn open_path(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::windows::{
        Library as Win, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    };
    // The library's own imports are looked for in its folder, the application's folder and the
    // system folder (plus folders added on purpose), and nowhere else: not the current folder, not PATH.
    // SAFETY: as above.
    unsafe {
        Win::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map(Library::from)
}

#[cfg(not(windows))]
fn open_path(path: &Path) -> Result<Library, libloading::Error> {
    // SAFETY: as above.
    unsafe { Library::new(path) }
}

/// Why a library that exists could not be opened, in words that say what to do.
fn explain_open_failure(candidate: &Candidate, os_error: &str, exe: Option<&Path>) -> String {
    match candidate {
        Candidate::Path(path) if cfg!(windows) => {
            #[cfg(windows)]
            let (system, extra) = (win::system_dir(), win::fallback_dirs());
            #[cfg(not(windows))]
            let (system, extra): (Option<PathBuf>, Vec<PathBuf>) = (None, Vec::new());
            let folders = loader::dependency_folders(path, exe, system.as_deref(), &extra);
            loader::explain(path, os_error, &loader::diagnose(path, &folders))
        }
        other => format!("{}: {os_error}", other.describe()),
    }
}

#[cfg(windows)]
mod win {
    //! The parts of the Windows API that decide which DLLs are loaded.
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock, PoisonError};

    use windows_sys::Win32::System::LibraryLoader::{
        AddDllDirectory, SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    /// Application folder + system folder + folders added on purpose; no current folder, no PATH.
    pub fn harden() -> bool {
        // SAFETY: a plain call with a documented flag value.
        unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) != 0 }
    }

    pub fn system_dir() -> Option<PathBuf> {
        let mut buf = [0u16; 520];
        // SAFETY: the buffer is as long as the length passed.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
    }

    static ADDED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static PREPARED: OnceLock<()> = OnceLock::new();

    /// Folders added to the DLL search path on purpose.
    pub fn fallback_dirs() -> Vec<PathBuf> {
        ADDED.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Libmpv imports the Vulkan loader (`vulkan-1.dll`), which a graphics driver installs; a computer
    /// with no such driver (a virtual machine, say) would not be able to load libmpv at all. NOIR
    /// draws video in software and does not need Vulkan, so when the system has no loader, a stand-in
    /// that reports "no Vulkan here" (`fallback\vulkan-1.dll`, next to NOIR) is put on the search path.
    /// A real loader is never shadowed: the folder is added only when the system folder has none.
    pub fn prepare(exe: Option<&Path>) {
        PREPARED.get_or_init(|| {
            let Some(exe) = exe else { return };
            let has_system_loader = system_dir().is_some_and(|d| d.join("vulkan-1.dll").is_file());
            let fallback = exe.join("fallback");
            if !has_system_loader && fallback.join("vulkan-1.dll").is_file() {
                let wide: Vec<u16> = fallback.as_os_str().encode_wide().chain(Some(0)).collect();
                // SAFETY: a NUL-terminated wide string that outlives the call.
                if !unsafe { AddDllDirectory(wide.as_ptr()) }.is_null() {
                    ADDED.lock().unwrap_or_else(PoisonError::into_inner).push(fallback);
                    tracing::info!("this computer has no Vulkan loader; NOIR's stand-in is used so libmpv can load (video is drawn in software)");
                }
            }
        });
    }
}

impl Api {
    /// Opens libmpv and binds every function. The first place that works wins (see [`loader`]).
    pub fn load() -> Result<Api, LoadFailure> {
        let exe = exe_dir();
        let var = std::env::var_os("NOIR_LIBMPV").filter(|v| !v.is_empty());
        let list = loader::candidates(&Search {
            platform: Platform::current(),
            exe_dir: exe.as_deref(),
            override_var: var.as_deref(),
        });
        Self::load_from(&list, exe.as_deref())
    }

    /// Opens libmpv from an explicit list of places (the tests' way in; `load` builds the real list).
    pub fn load_from(list: &[Candidate], exe: Option<&Path>) -> Result<Api, LoadFailure> {
        let platform = Platform::current();
        #[cfg(windows)]
        win::prepare(exe);
        let mut absent: Vec<&Path> = Vec::new();
        let mut failure: Option<String> = None;
        for candidate in list {
            // a file that is not there is not an error to explain; one that is there and will not load is
            if let Candidate::Path(path) = candidate {
                if !path.is_file() {
                    absent.push(path);
                    continue;
                }
            }
            match open(candidate) {
                Ok(lib) => match Self::bind(lib, &candidate.describe()) {
                    Ok(api) => return Ok(api),
                    Err(missing) => {
                        failure = Some(format!(
                            "{} is not a usable libmpv: {missing}",
                            candidate.describe()
                        ))
                    }
                },
                Err(e) => failure = Some(explain_open_failure(candidate, &e.to_string(), exe)),
            }
        }
        let detail = failure.or_else(|| {
            let folder = absent.first().and_then(|p| p.parent())?;
            let names: Vec<String> = absent
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect();
            Some(format!(
                "none of {} exists in {}",
                names.join(", "),
                folder.display()
            ))
        });
        Err(LoadFailure {
            reason: format!(
                "libmpv could not be loaded{}",
                detail.map(|d| format!(" ({d})")).unwrap_or_default()
            ),
            hint: loader::install_hint(platform, exe),
        })
    }

    fn bind(lib: Library, name: &str) -> Result<Api, String> {
        // SAFETY: every `get` below names a documented libmpv function with its C signature.
        unsafe {
            let m = |e: libloading::Error| e.to_string();
            let render = match (
                get(&lib, b"mpv_render_context_create\0"),
                get(&lib, b"mpv_render_context_set_update_callback\0"),
                get(&lib, b"mpv_render_context_update\0"),
                get(&lib, b"mpv_render_context_render\0"),
                get(&lib, b"mpv_render_context_free\0"),
            ) {
                (Ok(create), Ok(set_update_callback), Ok(update), Ok(render), Ok(free)) => {
                    Some(RenderApi {
                        create,
                        set_update_callback,
                        update,
                        render,
                        free,
                    })
                }
                _ => None,
            };
            Ok(Api {
                client_api_version: get(&lib, b"mpv_client_api_version\0").map_err(m)?,
                error_string: get(&lib, b"mpv_error_string\0").map_err(m)?,
                free: get(&lib, b"mpv_free\0").map_err(m)?,
                create: get(&lib, b"mpv_create\0").map_err(m)?,
                initialize: get(&lib, b"mpv_initialize\0").map_err(m)?,
                terminate_destroy: get(&lib, b"mpv_terminate_destroy\0").map_err(m)?,
                set_option_string: get(&lib, b"mpv_set_option_string\0").map_err(m)?,
                command: get(&lib, b"mpv_command\0").map_err(m)?,
                set_property_string: get(&lib, b"mpv_set_property_string\0").map_err(m)?,
                get_property_string: get(&lib, b"mpv_get_property_string\0").map_err(m)?,
                get_property: get(&lib, b"mpv_get_property\0").map_err(m)?,
                observe_property: get(&lib, b"mpv_observe_property\0").map_err(m)?,
                wait_event: get(&lib, b"mpv_wait_event\0").map_err(m)?,
                wakeup: get(&lib, b"mpv_wakeup\0").map_err(m)?,
                request_log_messages: get(&lib, b"mpv_request_log_messages\0").map_err(m)?,
                render,
                library: resolved_path(name),
                _lib: ManuallyDrop::new(lib),
            })
        }
    }

    /// `mpv_error_string` as owned text.
    pub fn error_text(&self, code: c_int) -> String {
        // SAFETY: mpv returns a static NUL-terminated string for any code.
        let p = unsafe { (self.error_string)(code) };
        if p.is_null() {
            return format!("error {code}");
        }
        // SAFETY: non-null and NUL-terminated, see above.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    /// `2.2` for client API 2.2.
    pub fn client_version(&self) -> String {
        // SAFETY: plain function without arguments.
        let v = unsafe { (self.client_api_version)() };
        format!("{}.{}", v >> 16, v & 0xffff)
    }
}
