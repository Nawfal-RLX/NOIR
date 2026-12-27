//! Where Discord listens on this computer, and connecting to it.
//!
//! Discord's desktop app owns a local endpoint called `discord-ipc-0` (and `-1` ... `-9` when more than one
//! Discord runs): a Unix socket in the person's runtime directory, or a named pipe on Windows. Nothing here
//! goes over the network.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};

/// Discord takes the first free one of `discord-ipc-0` ... `discord-ipc-9`.
const SLOTS: u32 = 10;

/// A socket that has not answered by then is not Discord's, or Discord is stuck.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// A connection to Discord, whichever way it was made.
pub type BoxStream = Box<dyn Stream>;

/// The places Discord's endpoints may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// Directories that may hold `discord-ipc-N` sockets (Unix).
    pub dirs: Vec<PathBuf>,
    /// A pipe is called this followed by the number (Windows): `\\.\pipe\discord-ipc-`.
    pub pipe_prefix: String,
}

/// One endpoint to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Socket(PathBuf),
    Pipe(String),
}

impl Endpoints {
    /// Where Discord puts them: the runtime directory (also below its Flatpak and Snap names), then the
    /// temporary directories older versions used.
    pub fn system() -> Self {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut add = |dir: PathBuf| {
            if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        };
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        if let Some(run) = var("XDG_RUNTIME_DIR") {
            add(run.clone());
            add(run.join("app").join("com.discordapp.Discord"));
            add(run.join("snap.discord"));
        }
        for name in ["TMPDIR", "TMP", "TEMP"] {
            if let Some(dir) = var(name) {
                add(dir);
            }
        }
        add(PathBuf::from("/tmp"));
        Self {
            dirs,
            pipe_prefix: r"\\.\pipe\discord-ipc-".to_string(),
        }
    }

    /// Only this directory, for a program that runs a Discord of its own (the test harnesses). On Windows
    /// the endpoints are pipes, which have no directory: this changes nothing there.
    pub fn only_in(dir: impl Into<PathBuf>) -> Self {
        Self {
            dirs: vec![dir.into()],
            pipe_prefix: r"\\.\pipe\discord-ipc-".to_string(),
        }
    }

    /// Everything worth trying, in order.
    pub fn targets(&self) -> Vec<Target> {
        let mut out = Vec::new();
        #[cfg(unix)]
        for dir in &self.dirs {
            for n in 0..SLOTS {
                out.push(Target::Socket(dir.join(format!("discord-ipc-{n}"))));
            }
        }
        #[cfg(windows)]
        for n in 0..SLOTS {
            out.push(Target::Pipe(format!("{}{n}", self.pipe_prefix)));
        }
        out
    }
}

pub async fn connect(target: &Target) -> io::Result<BoxStream> {
    match tokio::time::timeout(CONNECT_TIMEOUT, open(target)).await {
        Ok(result) => result,
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "no answer")),
    }
}

#[cfg(unix)]
async fn open(target: &Target) -> io::Result<BoxStream> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let Target::Socket(path) = target else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    // A shared directory (the temporary one) lets anyone put a socket of this name there. NOIR hands what
    // is being watched to whatever listens, so it only talks to a socket that belongs to the person
    // running it. (A symbolic link is fine: Flatpak users make one to reach Discord's.)
    let meta = tokio::fs::metadata(path).await?;
    if !meta.file_type().is_socket() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a socket"));
    }
    if !trusted_owner(meta.uid(), effective_uid()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the socket belongs to someone else",
        ));
    }
    Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
}

#[cfg(unix)]
fn trusted_owner(owner: u32, me: u32) -> bool {
    owner == me
}

#[cfg(unix)]
fn effective_uid() -> u32 {
    // SAFETY: `geteuid` takes no arguments, touches no memory and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(windows)]
async fn open(target: &Target) -> io::Result<BoxStream> {
    use tokio::net::windows::named_pipe::ClientOptions;
    // all instances of the pipe are busy for a moment: wait for one
    const ERROR_PIPE_BUSY: i32 = 231;
    let Target::Pipe(name) = target else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    let mut attempt = 0;
    loop {
        match ClientOptions::new().open(name) {
            Ok(client) => return Ok(Box::new(client)),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 5 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_endpoints_per_place() {
        let e = Endpoints {
            dirs: vec![PathBuf::from("/run/user/1000"), PathBuf::from("/tmp")],
            pipe_prefix: r"\\.\pipe\discord-ipc-".into(),
        };
        let targets = e.targets();
        #[cfg(unix)]
        {
            assert_eq!(targets.len(), 20);
            assert_eq!(
                targets[0],
                Target::Socket(PathBuf::from("/run/user/1000/discord-ipc-0"))
            );
            assert_eq!(
                targets[9],
                Target::Socket(PathBuf::from("/run/user/1000/discord-ipc-9"))
            );
            assert_eq!(
                targets[10],
                Target::Socket(PathBuf::from("/tmp/discord-ipc-0"))
            );
        }
        #[cfg(windows)]
        {
            assert_eq!(targets.len(), 10);
            assert_eq!(targets[0], Target::Pipe(r"\\.\pipe\discord-ipc-0".into()));
            assert_eq!(targets[9], Target::Pipe(r"\\.\pipe\discord-ipc-9".into()));
        }
    }

    #[test]
    fn the_system_endpoints_are_the_documented_ones() {
        let e = Endpoints::system();
        assert_eq!(e.pipe_prefix, r"\\.\pipe\discord-ipc-");
        assert!(e.dirs.contains(&PathBuf::from("/tmp")));
        let unique: std::collections::HashSet<_> = e.dirs.iter().collect();
        assert_eq!(unique.len(), e.dirs.len(), "no place twice");
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::net::UnixListener as StdListener;

        #[test]
        fn only_the_persons_own_sockets_are_trusted() {
            assert!(trusted_owner(1000, 1000));
            assert!(!trusted_owner(0, 1000));
            assert!(!trusted_owner(1001, 1000));
        }

        #[tokio::test]
        async fn a_socket_that_is_there_connects_and_one_that_is_not_does_not() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("discord-ipc-0");
            let missing = connect(&Target::Socket(path.clone())).await.err().unwrap();
            assert_eq!(missing.kind(), io::ErrorKind::NotFound);
            let listener = StdListener::bind(&path).unwrap();
            assert!(connect(&Target::Socket(path.clone())).await.is_ok());
            drop(listener);
            // the file is left behind by a Discord that crashed: connecting is refused, not hung
            let stale = connect(&Target::Socket(path)).await.err().unwrap();
            assert_eq!(stale.kind(), io::ErrorKind::ConnectionRefused);
        }

        #[tokio::test]
        async fn something_that_is_not_a_socket_is_not_connected_to() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("discord-ipc-0");
            std::fs::write(&path, b"not a socket").unwrap();
            let err = connect(&Target::Socket(path)).await.err().unwrap();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }

        #[tokio::test]
        async fn a_symbolic_link_to_a_socket_is_followed() {
            let dir = tempfile::tempdir().unwrap();
            let real = dir.path().join("real");
            let link = dir.path().join("discord-ipc-0");
            let _listener = StdListener::bind(&real).unwrap();
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(connect(&Target::Socket(link)).await.is_ok());
        }

        /// Needs the right to give a file to someone else, so it is only run as root (the sandbox the
        /// tests were written in is root; a developer's account usually is not).
        #[tokio::test]
        async fn a_socket_of_another_user_is_refused() {
            if effective_uid() != 0 {
                eprintln!(
                    "skipped: not running as root, so a socket of another user cannot be made"
                );
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("discord-ipc-0");
            let _listener = StdListener::bind(&path).unwrap();
            std::os::unix::fs::chown(&path, Some(12345), Some(12345)).unwrap();
            let err = connect(&Target::Socket(path)).await.err().unwrap();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }
    }
}
