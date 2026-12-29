//! Where libmpv is looked for, and how a failure to load it is explained.
//!
//! # Windows: nothing is searched
//!
//! `LoadLibrary("libmpv-2.dll")` looks in the application folder, the system folders, **the current
//! folder and every folder of `PATH`**. Any program that can write to one of those can have its own
//! `libmpv-2.dll` loaded into NOIR ("DLL planting"). So on Windows NOIR never hands Windows a bare
//! name. It looks for one file, at a full path, in the folder that holds `NOIR.exe`:
//!
//! 1. `NOIR_LIBMPV`, if set (an absolute path; a bare file name means "in the NOIR folder");
//! 2. `libmpv-2.dll`, `mpv-2.dll`, `libmpv.dll`, `mpv-1.dll` in the NOIR folder.
//!
//! and loads it with an explicit search policy (see `ffi`): the library's own imports are found in its
//! own folder, the NOIR folder and the system folder, never in the current folder or on `PATH`.
//!
//! # Linux and macOS
//!
//! The system's loader resolves the usual library names; there is no application-local search.
//!
//! The functions here are pure (they take what they need as arguments) so every platform's rules are
//! tested on every platform.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::pe;

/// The file names Windows builds of libmpv have been published under, most common first.
pub const WINDOWS_NAMES: [&str; 4] = ["libmpv-2.dll", "mpv-2.dll", "libmpv.dll", "mpv-1.dll"];
const MACOS_NAMES: [&str; 4] = [
    "libmpv.2.dylib",
    "libmpv.dylib",
    "/opt/homebrew/lib/libmpv.dylib",
    "/usr/local/lib/libmpv.dylib",
];
const UNIX_NAMES: [&str; 3] = ["libmpv.so.2", "libmpv.so.1", "libmpv.so"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Unix,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Unix
        }
    }
}

/// One place libmpv may be loaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Candidate {
    /// The file at this full path. The only kind on Windows: the loader never searches there.
    Path(PathBuf),
    /// A name the system's loader resolves (Linux and macOS).
    Name(String),
}

impl Candidate {
    /// For messages.
    pub fn describe(&self) -> String {
        match self {
            Candidate::Path(p) => p.display().to_string(),
            Candidate::Name(n) => n.clone(),
        }
    }
}

/// Everything the list of places depends on.
#[derive(Debug, Clone, Copy)]
pub struct Search<'a> {
    pub platform: Platform,
    /// The folder that holds the NOIR executable.
    pub exe_dir: Option<&'a Path>,
    /// The value of `NOIR_LIBMPV`, if it is set and not empty.
    pub override_var: Option<&'a OsStr>,
}

/// `C:\x`, `C:/x`, `\\server\share` and `\\?\C:\x` are absolute on Windows, whatever the machine this
/// code runs on (so the rule can be tested everywhere).
pub fn is_windows_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    let drive = b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/');
    drive || path.starts_with("\\\\")
}

/// The places to try, in order.
pub fn candidates(search: &Search<'_>) -> Vec<Candidate> {
    let mut list = Vec::new();
    match search.platform {
        Platform::Windows => {
            if let Some(custom) = search
                .override_var
                .map(|v| v.to_string_lossy().into_owned())
            {
                if is_windows_absolute(&custom) {
                    list.push(Candidate::Path(PathBuf::from(custom)));
                } else if let Some(dir) = search.exe_dir {
                    // a bare name or a relative path is relative to NOIR's folder, never to the
                    // current folder, which is whatever the program that started NOIR was doing
                    list.push(Candidate::Path(dir.join(custom)));
                }
            }
            if let Some(dir) = search.exe_dir {
                for name in WINDOWS_NAMES {
                    let path = dir.join(name);
                    if !list.contains(&Candidate::Path(path.clone())) {
                        list.push(Candidate::Path(path));
                    }
                }
            }
        }
        Platform::MacOs | Platform::Unix => {
            if let Some(custom) = search.override_var {
                list.push(Candidate::Name(custom.to_string_lossy().into_owned()));
            }
            let names: &[&str] = if search.platform == Platform::MacOs {
                &MACOS_NAMES
            } else {
                &UNIX_NAMES
            };
            list.extend(names.iter().map(|n| Candidate::Name((*n).to_string())));
        }
    }
    list
}

/// What to do about a missing libmpv.
pub fn install_hint(platform: Platform, exe_dir: Option<&Path>) -> String {
    match platform {
        Platform::Windows => {
            let folder = exe_dir.map_or_else(|| "NOIR's folder".to_string(), |d| d.display().to_string());
            format!(
                "NOIR looks for libmpv-2.dll in its own folder ({folder}). Reinstalling NOIR puts it back. \
                 You can also use another libmpv build: copy its libmpv-2.dll there, or set NOIR_LIBMPV to its full path."
            )
        }
        Platform::MacOs => "Install it with Homebrew: brew install mpv".into(),
        Platform::Unix => "Install libmpv with your package manager: Debian or Ubuntu: sudo apt install libmpv2. Fedora: sudo dnf install mpv-libs. Arch: sudo pacman -S mpv.".into(),
    }
}

/// The folders Windows searches for the imports of a library that was loaded by full path with
/// `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS`: the library's own folder, the
/// application folder, the system folder, and any folder added with `AddDllDirectory` (`extra`).
/// The current folder and `PATH` are not among them.
pub fn dependency_folders(
    library: &Path,
    exe_dir: Option<&Path>,
    system_dir: Option<&Path>,
    extra: &[PathBuf],
) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut add = |p: Option<&Path>| {
        if let Some(p) = p {
            if !folders.iter().any(|f| f == p) {
                folders.push(p.to_path_buf());
            }
        }
    };
    add(library.parent());
    add(exe_dir);
    add(system_dir);
    for e in extra {
        add(Some(e));
    }
    folders
}

/// Is there a file called `name` in `dir`? Windows file names ignore case, so this does too.
fn file_in(dir: &Path, name: &str) -> bool {
    if dir.join(name).is_file() {
        return true;
    }
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
    })
}

/// What is wrong with a library that could not be loaded, as far as its headers can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diagnosis {
    /// The file is not a usable Windows library.
    NotALibrary(String),
    /// It is built for another kind of processor than this program.
    WrongMachine {
        library: &'static str,
        program: &'static str,
    },
    /// These imports are not in any folder Windows searches.
    MissingImports(Vec<String>),
    /// Nothing in the headers explains it.
    Unknown,
}

/// Looks at `library`'s headers and says why Windows may have refused it.
pub fn diagnose(library: &Path, folders: &[PathBuf]) -> Diagnosis {
    let info = match pe::read_file(library) {
        Ok(info) => info,
        Err(e) => return Diagnosis::NotALibrary(e.to_string()),
    };
    let program = if cfg!(target_arch = "x86_64") {
        Some((pe::PeInfo::MACHINE_X64, "64-bit x86-64"))
    } else if cfg!(target_arch = "x86") {
        Some((pe::PeInfo::MACHINE_X86, "32-bit x86"))
    } else if cfg!(target_arch = "aarch64") {
        Some((pe::PeInfo::MACHINE_ARM64, "ARM64"))
    } else {
        None
    };
    if let Some((machine, name)) = program {
        if info.machine != machine {
            return Diagnosis::WrongMachine {
                library: info.machine_name(),
                program: name,
            };
        }
    }
    let gone = pe::missing(&info, |name| folders.iter().any(|d| file_in(d, name)));
    if gone.is_empty() {
        Diagnosis::Unknown
    } else {
        Diagnosis::MissingImports(gone)
    }
}

/// A sentence for a user about the libraries a build of libmpv cannot start without.
fn about_missing(missing: &[String]) -> String {
    let lower: Vec<String> = missing.iter().map(|m| m.to_ascii_lowercase()).collect();
    let any = |f: &dyn Fn(&str) -> bool| lower.iter().any(|m| f(m));
    if any(&|m| m.starts_with("vulkan-1")) {
        return " vulkan-1.dll is the Vulkan loader; the graphics driver installs it (updating the graphics driver provides it).".into();
    }
    if any(&|m| m.starts_with("vcruntime") || m.starts_with("msvcp") || m.starts_with("concrt")) {
        return " Those belong to the Microsoft Visual C++ Redistributable (https://aka.ms/vs/17/release/vc_redist.x64.exe).".into();
    }
    if any(&|m| {
        m.starts_with("av")
            || m.starts_with("sw")
            || m.starts_with("libass")
            || m.starts_with("lib")
    }) {
        return " This libmpv was built to need companion libraries next to it; use a self-contained build (like the one NOIR is installed with) or put those files in the same folder.".into();
    }
    String::new()
}

/// The sentence the player shows when `library` exists but could not be loaded.
pub fn explain(library: &Path, os_error: &str, diagnosis: &Diagnosis) -> String {
    let name = library.file_name().map_or_else(
        || library.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    match diagnosis {
        Diagnosis::NotALibrary(why) => format!("{name} at {} is not usable: {why}", library.display()),
        Diagnosis::WrongMachine { library: lib, program } => format!(
            "{name} at {} is a {lib} library, and this copy of NOIR is {program}: they cannot work together. \
             Use a {program} build of libmpv.",
            library.display()
        ),
        Diagnosis::MissingImports(list) => format!(
            "{name} at {} cannot be loaded: it needs {} which {} not on this computer.{}",
            library.display(),
            list.join(", "),
            if list.len() == 1 { "is" } else { "are" },
            about_missing(list)
        ),
        Diagnosis::Unknown => format!("{name} at {} could not be loaded ({os_error})", library.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win<'a>(exe_dir: Option<&'a Path>, var: Option<&'a OsStr>) -> Vec<Candidate> {
        candidates(&Search {
            platform: Platform::Windows,
            exe_dir,
            override_var: var,
        })
    }

    #[test]
    fn windows_looks_only_next_to_the_executable_at_full_paths() {
        let dir = Path::new("C:\\Program Files\\NOIR");
        let list = win(Some(dir), None);
        let expect: Vec<_> = WINDOWS_NAMES
            .iter()
            .map(|n| Candidate::Path(dir.join(n)))
            .collect();
        assert_eq!(list, expect);
        // never a bare name: a bare name would make Windows search the current folder and PATH
        assert!(list.iter().all(|c| matches!(c, Candidate::Path(_))));
    }

    #[test]
    fn the_override_comes_first_and_an_absolute_one_is_taken_as_it_is() {
        let dir = Path::new("C:\\NOIR");
        let list = win(Some(dir), Some(OsStr::new("D:\\tools\\libmpv-2.dll")));
        assert_eq!(
            list[0],
            Candidate::Path(PathBuf::from("D:\\tools\\libmpv-2.dll"))
        );
        assert_eq!(list.len(), 1 + WINDOWS_NAMES.len());
        let unc = win(Some(dir), Some(OsStr::new("\\\\nas\\share\\libmpv-2.dll")));
        assert_eq!(
            unc[0],
            Candidate::Path(PathBuf::from("\\\\nas\\share\\libmpv-2.dll"))
        );
    }

    #[test]
    fn a_relative_override_is_relative_to_noirs_folder_not_the_current_folder() {
        let dir = Path::new("C:\\NOIR");
        for var in ["libmpv-2.dll", "lib\\libmpv-2.dll", ".\\x.dll", "..\\x.dll"] {
            let list = win(Some(dir), Some(OsStr::new(var)));
            assert_eq!(list[0], Candidate::Path(dir.join(var)), "{var}");
        }
    }

    #[test]
    fn without_a_known_folder_windows_has_nothing_to_try_and_never_falls_back_to_a_search() {
        assert!(win(None, None).is_empty());
        assert!(win(None, Some(OsStr::new("libmpv-2.dll"))).is_empty());
        // an absolute override still works
        assert_eq!(win(None, Some(OsStr::new("C:\\a\\b.dll"))).len(), 1);
    }

    #[test]
    fn an_override_that_repeats_a_default_is_listed_once() {
        let dir = Path::new("C:\\NOIR");
        let list = win(Some(dir), Some(OsStr::new("libmpv-2.dll")));
        assert_eq!(list.len(), WINDOWS_NAMES.len());
    }

    #[test]
    fn linux_and_macos_use_the_systems_names() {
        let linux = candidates(&Search {
            platform: Platform::Unix,
            exe_dir: None,
            override_var: Some(OsStr::new("/opt/mpv/libmpv.so")),
        });
        assert_eq!(linux[0], Candidate::Name("/opt/mpv/libmpv.so".into()));
        assert!(linux.contains(&Candidate::Name("libmpv.so.2".into())));
        let mac = candidates(&Search {
            platform: Platform::MacOs,
            exe_dir: None,
            override_var: None,
        });
        assert!(mac.contains(&Candidate::Name("libmpv.2.dylib".into())));
    }

    #[test]
    fn what_counts_as_an_absolute_windows_path() {
        for yes in [
            "C:\\a",
            "c:/a",
            "Z:\\",
            "\\\\server\\share\\x",
            "\\\\?\\C:\\x",
        ] {
            assert!(is_windows_absolute(yes), "{yes}");
        }
        for no in [
            "a.dll",
            ".\\a.dll",
            "\\a.dll",
            "C:a.dll",
            "/usr/lib/x.so",
            "",
            "C:",
        ] {
            assert!(!is_windows_absolute(no), "{no}");
        }
    }

    #[test]
    fn the_folders_for_imports_leave_out_the_current_folder_and_path() {
        let root = PathBuf::from("app");
        let lib = root.join("libmpv-2.dll");
        let (system, extra) = (PathBuf::from("system"), PathBuf::from("extra"));
        let folders = dependency_folders(
            &lib,
            Some(&root),
            Some(&system),
            std::slice::from_ref(&extra),
        );
        // the library's folder is also the application's: listed once
        assert_eq!(folders, vec![root, system, extra]);
        assert!(!folders
            .iter()
            .any(|f| f == Path::new(".") || f == Path::new("")));
    }

    #[test]
    fn the_hints_name_the_right_remedy() {
        let hint = |names: &[&str]| {
            about_missing(&names.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert!(hint(&["vulkan-1.dll"]).contains("graphics driver"));
        assert!(hint(&["VCRUNTIME140.dll"]).contains("Visual C++"));
        assert!(hint(&["avcodec-61.dll", "libass-9.dll"]).contains("self-contained"));
        assert!(hint(&["something.dll"]).is_empty());
    }

    #[test]
    fn the_explanations_say_what_to_do() {
        let lib = Path::new("C:\\NOIR\\libmpv-2.dll");
        let one = explain(
            lib,
            "os error 126",
            &Diagnosis::MissingImports(vec!["vulkan-1.dll".into()]),
        );
        assert!(
            one.contains("libmpv-2.dll")
                && one.contains("vulkan-1.dll")
                && one.contains("is not on this computer"),
            "{one}"
        );
        let many = explain(
            lib,
            "os error 126",
            &Diagnosis::MissingImports(vec!["a.dll".into(), "b.dll".into()]),
        );
        assert!(
            many.contains("a.dll, b.dll") && many.contains("are not on this computer"),
            "{many}"
        );
        let machine = explain(
            lib,
            "os error 193",
            &Diagnosis::WrongMachine {
                library: "32-bit x86",
                program: "64-bit x86-64",
            },
        );
        assert!(
            machine.contains("32-bit x86") && machine.contains("64-bit x86-64"),
            "{machine}"
        );
        assert!(explain(lib, "os error 5", &Diagnosis::Unknown).contains("os error 5"));
        assert!(explain(
            lib,
            "",
            &Diagnosis::NotALibrary("it does not start with MZ".into())
        )
        .contains("not usable"));
    }

    #[test]
    fn diagnosing_a_real_file_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        // not a library at all
        let junk = dir.path().join("libmpv-2.dll");
        std::fs::write(&junk, b"this is text").unwrap();
        assert!(matches!(
            diagnose(&junk, &[dir.path().to_path_buf()]),
            Diagnosis::NotALibrary(_)
        ));
        // a file that is not there
        assert!(matches!(
            diagnose(&dir.path().join("none.dll"), &[]),
            Diagnosis::NotALibrary(_)
        ));
    }

    #[test]
    fn file_names_are_compared_without_regard_to_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AVCODEC-61.dll"), b"x").unwrap();
        assert!(file_in(dir.path(), "avcodec-61.dll"));
        assert!(file_in(dir.path(), "AVCODEC-61.dll"));
        assert!(!file_in(dir.path(), "avformat-61.dll"));
    }
}
