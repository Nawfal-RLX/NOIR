//! Loads libmpv exactly the way NOIR does on Windows, and says what happened.
//!
//! ```text
//! win_loader_probe.exe [--no-harden] [--chdir DIR] [--path-prepend DIR]
//!                      [--naive NAME] [--report NAME]...
//! ```
//!
//! * `--no-harden`      skip `harden_dll_search()` (what `run()` calls first), for the control runs
//! * `--chdir DIR`      make DIR the current folder first: where an attacker would plant a file
//! * `--path-prepend D` put DIR first on `PATH`: the other place Windows' default search reads
//! * `--naive NAME`     `LoadLibraryW(NAME)` with Windows' *default* search (the unsafe way) instead of
//!   NOIR's loader; the control that shows an attack works when nothing guards against it
//! * `--report NAME`    afterwards say whether NAME is loaded in this process, and from where
//!
//! It prints `PROBE ...` lines and exits 0 when libmpv loaded, 1 when it did not, 2 on bad usage.
//! `scripts/windows/loader-security-test.sh` drives it under Wine. Not shipped.

#[cfg(not(windows))]
fn main() {
    eprintln!("win_loader_probe is a Windows program (run it with Wine on Linux).");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    std::process::exit(probe::run());
}

#[cfg(windows)]
mod probe {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use noir_core::playback::ffi::{harden_dll_search, Api};
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleW, LoadLibraryW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn loaded_from(name: &str) -> Option<String> {
        let w = wide(name);
        // SAFETY: a NUL-terminated name; the answer is only a module handle (or null).
        let module = unsafe { GetModuleHandleW(w.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        // SAFETY: the buffer is as long as the length passed.
        let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        Some(
            OsString::from_wide(&buf[..n.min(buf.len())])
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub fn run() -> i32 {
        let mut args = std::env::args().skip(1);
        let (mut harden, mut naive) = (true, None::<String>);
        let (mut chdir, mut path_prepend) = (None::<String>, None::<String>);
        let mut report: Vec<String> = Vec::new();
        while let Some(a) = args.next() {
            match a.as_str() {
                "--no-harden" => harden = false,
                "--chdir" => chdir = args.next(),
                "--path-prepend" => path_prepend = args.next(),
                "--naive" => naive = args.next(),
                "--report" => report.extend(args.next()),
                other => {
                    eprintln!("PROBE usage error: unknown argument {other}");
                    return 2;
                }
            }
        }

        if harden {
            match harden_dll_search() {
                Ok(()) => println!(
                    "PROBE harden: ok (current folder and PATH are no longer searched for DLLs)"
                ),
                Err(e) => println!("PROBE harden: WARNING {e}"),
            }
        } else {
            println!("PROBE harden: skipped (control run)");
        }
        if let Some(dir) = &chdir {
            match std::env::set_current_dir(dir) {
                Ok(()) => println!("PROBE current folder: {dir}"),
                Err(e) => {
                    eprintln!("PROBE cannot enter {dir}: {e}");
                    return 2;
                }
            }
        }
        if let Some(dir) = &path_prepend {
            let old = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![std::path::PathBuf::from(dir)];
            paths.extend(std::env::split_paths(&old));
            std::env::set_var("PATH", std::env::join_paths(paths).expect("PATH"));
            println!("PROBE PATH starts with: {dir}");
        }

        let status = if let Some(name) = naive {
            let w = wide(&name);
            // SAFETY: loading a library runs its initialiser; this is the point of the control.
            let h = unsafe { LoadLibraryW(w.as_ptr()) };
            println!(
                "PROBE naive LoadLibrary({name}): {}",
                if h.is_null() { "not loaded" } else { "LOADED" }
            );
            i32::from(h.is_null())
        } else {
            let exe = std::env::current_exe().ok();
            println!(
                "PROBE program: {}",
                exe.as_ref()
                    .map_or_else(|| "?".into(), |p| p.display().to_string())
            );
            match Api::load() {
                Ok(api) => {
                    println!(
                        "PROBE libmpv: LOADED from {} (client API {})",
                        api.library,
                        api.client_version()
                    );
                    0
                }
                Err(f) => {
                    println!("PROBE libmpv: FAILED: {}", f.reason);
                    println!("PROBE hint: {}", f.hint);
                    1
                }
            }
        };
        for name in report {
            match loaded_from(&name) {
                Some(path) => println!("PROBE module {name}: loaded from {path}"),
                None => println!("PROBE module {name}: not loaded"),
            }
        }
        status
    }
}
