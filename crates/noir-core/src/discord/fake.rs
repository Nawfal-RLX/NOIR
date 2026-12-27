//! A Discord that lives in the tests: it listens where the real one does, greets the way the real one does,
//! answers what it is told, and writes down every byte it was given.
//!
//! On Unix it listens on a socket called `discord-ipc-0` in a temporary directory; on Windows, on a named
//! pipe of the same name under a prefix of its own (so that tests that run side by side never meet).
//!
//! It is written from the documented framing, not copied from a real client, which is also the limit of what
//! it proves: the real Discord has never been asked.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{split, AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use super::protocol::{encode, read_frame, write_frame, OP_CLOSE, OP_FRAME, OP_PING, OP_PONG};
use super::Endpoints;

/// Where a fake Discord is, and what a service under test has to be told to find it.
pub struct Place {
    #[cfg(unix)]
    dir: tempfile::TempDir,
    #[cfg(windows)]
    prefix: String,
}

impl Place {
    pub fn new() -> Self {
        #[cfg(unix)]
        {
            Self {
                dir: tempfile::TempDir::new().expect("a temporary directory"),
            }
        }
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            Self {
                prefix: format!(
                    r"\\.\pipe\noir-test-{}-{}-discord-ipc-",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ),
            }
        }
    }

    pub fn endpoints(&self) -> Endpoints {
        #[cfg(unix)]
        {
            Endpoints {
                dirs: vec![self.dir.path().to_path_buf()],
                pipe_prefix: String::new(),
            }
        }
        #[cfg(windows)]
        {
            Endpoints {
                dirs: Vec::new(),
                pipe_prefix: self.prefix.clone(),
            }
        }
    }
}

/// How the fake behaves towards whoever connects.
#[derive(Debug, Clone, Default)]
pub struct Script {
    /// The name it greets with.
    pub user: String,
    /// Reads the greeting and never answers.
    pub silent: bool,
    /// Answers the greeting with a frame whose length is absurd, as something that is not Discord might.
    pub garbage: bool,
    /// Closes the connection after the greeting, as Discord does for an application it does not know.
    pub refuse: bool,
    /// Answers a `SET_ACTIVITY` that uses anything newer than the plain card (an activity type, or a
    /// picture that is an address) with Discord's "invalid payload" error, as a Discord that does not
    /// take them would, and every other command as usual.
    pub strict: bool,
}

impl Script {
    pub fn user(name: &str) -> Self {
        Self {
            user: name.to_string(),
            ..Self::default()
        }
    }
}

/// Everything the fake was told.
#[derive(Debug, Default)]
pub struct Seen {
    pub connections: u32,
    /// The greetings, as JSON.
    pub handshakes: Vec<Value>,
    /// Every frame after the greeting that carried JSON, in order.
    pub frames: Vec<Value>,
    /// The payload bytes of everything it received, greeting included, for "this never appears" checks.
    pub raw: Vec<u8>,
    /// The payloads of the pongs it received.
    pub pongs: Vec<Vec<u8>>,
    /// Connections that ended.
    pub ended: u32,
}

#[derive(Debug, Clone)]
enum Control {
    Ping(Vec<u8>),
    HangUp,
}

pub struct FakeDiscord {
    seen: Arc<Mutex<Seen>>,
    control: broadcast::Sender<Control>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    #[cfg(unix)]
    path: std::path::PathBuf,
}

impl FakeDiscord {
    /// Starts listening at the place's first endpoint (`discord-ipc-0`).
    pub fn start(place: &Place, script: Script) -> Self {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (control, _) = broadcast::channel(16);
        let tasks: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();

        #[cfg(unix)]
        let (path, accept) = {
            let path = place.dir.path().join("discord-ipc-0");
            let _ = std::fs::remove_file(&path);
            let listener =
                tokio::net::UnixListener::bind(&path).expect("the fake Discord can listen");
            let (seen, control, tasks) = (seen.clone(), control.clone(), tasks.clone());
            let accept = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        return;
                    };
                    admit(stream, &script, &seen, &control, &tasks);
                }
            });
            (path, accept)
        };

        #[cfg(windows)]
        let accept = {
            use tokio::net::windows::named_pipe::ServerOptions;
            let name = format!("{}0", place.prefix);
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&name)
                .expect("the fake Discord can listen");
            let (seen, control, tasks) = (seen.clone(), control.clone(), tasks.clone());
            tokio::spawn(async move {
                loop {
                    if server.connect().await.is_err() {
                        return;
                    }
                    let connected = server;
                    // the next client needs an instance to find, so it is made before this one is served
                    server = match ServerOptions::new().create(&name) {
                        Ok(next) => next,
                        Err(_) => return,
                    };
                    admit(connected, &script, &seen, &control, &tasks);
                }
            })
        };

        tasks.lock().unwrap().push(accept);
        Self {
            seen,
            control,
            tasks,
            #[cfg(unix)]
            path,
        }
    }

    pub fn connections(&self) -> u32 {
        self.seen.lock().unwrap().connections
    }

    pub fn handshakes(&self) -> Vec<Value> {
        self.seen.lock().unwrap().handshakes.clone()
    }

    pub fn pongs(&self) -> Vec<Vec<u8>> {
        self.seen.lock().unwrap().pongs.clone()
    }

    /// Every `SET_ACTIVITY` in order: the activity, or `None` where the line was cleared.
    pub fn activities(&self) -> Vec<Option<Value>> {
        self.seen
            .lock()
            .unwrap()
            .frames
            .iter()
            .filter(|f| f["cmd"] == "SET_ACTIVITY")
            .map(|f| f["args"].get("activity").cloned())
            .collect()
    }

    /// The `SET_ACTIVITY` frames themselves (to look at `pid` and `nonce`).
    pub fn commands(&self) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .frames
            .iter()
            .filter(|f| f["cmd"] == "SET_ACTIVITY")
            .cloned()
            .collect()
    }

    /// All the bytes it was ever given, as text.
    pub fn everything_received(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap().raw).into_owned()
    }

    pub fn ping(&self, payload: &[u8]) {
        let _ = self.control.send(Control::Ping(payload.to_vec()));
    }

    /// Ends the connection from Discord's side, as Discord closing it does.
    pub fn hang_up(&self) {
        let _ = self.control.send(Control::HangUp);
    }

    /// Discord quits: nothing listens any more, and every connection is gone.
    pub fn quit(self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.path);
    }

    /// Waits (at most five seconds) until what was seen satisfies `condition`.
    pub async fn wait_until(&self, what: &str, condition: impl Fn(&Seen) -> bool) {
        for _ in 0..500 {
            if condition(&self.seen.lock().unwrap()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "the fake Discord never saw {what}: {:#?}",
            self.seen.lock().unwrap()
        );
    }
}

fn admit<S>(
    stream: S,
    script: &Script,
    seen: &Arc<Mutex<Seen>>,
    control: &broadcast::Sender<Control>,
    tasks: &Arc<Mutex<Vec<JoinHandle<()>>>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    seen.lock().unwrap().connections += 1;
    let handler = tokio::spawn(serve(
        stream,
        script.clone(),
        seen.clone(),
        control.subscribe(),
    ));
    tasks.lock().unwrap().push(handler);
}

async fn serve<S>(
    stream: S,
    script: Script,
    seen: Arc<Mutex<Seen>>,
    mut control: broadcast::Receiver<Control>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut read, mut write) = split(stream);
    // the greeting
    let Ok(hello) = read_frame(&mut read).await else {
        seen.lock().unwrap().ended += 1;
        return;
    };
    {
        let mut s = seen.lock().unwrap();
        s.raw.extend_from_slice(&hello.payload);
        s.handshakes.push(hello.json().unwrap_or(Value::Null));
    }
    if script.silent {
        std::future::pending::<()>().await;
    }
    if script.garbage {
        let mut bad = Vec::new();
        bad.extend_from_slice(&1u32.to_le_bytes());
        bad.extend_from_slice(&u32::MAX.to_le_bytes());
        let _ = write.write_all(&bad).await;
        let _ = write.flush().await;
        seen.lock().unwrap().ended += 1;
        return;
    }
    if script.refuse {
        let _ = write_frame(
            &mut write,
            OP_CLOSE,
            &json!({ "code": 4000, "message": "Invalid Client ID" }),
        )
        .await;
        seen.lock().unwrap().ended += 1;
        return;
    }
    let ready = json!({
        "cmd": "DISPATCH",
        "evt": "READY",
        "nonce": null,
        "data": { "v": 1, "config": {}, "user": { "id": "1", "username": script.user, "global_name": null } },
    });
    if write_frame(&mut write, OP_FRAME, &ready).await.is_err() {
        seen.lock().unwrap().ended += 1;
        return;
    }

    // a task reads, so that a frame is never cut in half by something else being ready first; it goes
    // when this connection does (a connection is only closed when both halves of it are gone)
    let (tx, mut frames) = mpsc::channel(32);
    let _reader = Reaper(tokio::spawn(async move {
        loop {
            let frame = read_frame(&mut read).await;
            let failed = frame.is_err();
            if tx.send(frame).await.is_err() || failed {
                return;
            }
        }
    }));
    let mut control_open = true;
    loop {
        tokio::select! {
            frame = frames.recv() => match frame {
                Some(Ok(frame)) => {
                    seen.lock().unwrap().raw.extend_from_slice(&frame.payload);
                    match frame.op {
                        OP_PONG => seen.lock().unwrap().pongs.push(frame.payload),
                        OP_FRAME => {
                            let Some(json) = frame.json() else { continue };
                            let nonce = json["nonce"].clone();
                            let command = json["cmd"].clone();
                            let refused = script.strict && uses_newer_fields(&json);
                            seen.lock().unwrap().frames.push(json);
                            let answer = if refused {
                                json!({
                                    "cmd": command,
                                    "evt": "ERROR",
                                    "data": { "code": 4000, "message": "Invalid Payload" },
                                    "nonce": nonce,
                                })
                            } else {
                                json!({ "cmd": command, "evt": null, "data": {}, "nonce": nonce })
                            };
                            if write_frame(&mut write, OP_FRAME, &answer).await.is_err() {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                _ => break,
            },
            order = control.recv(), if control_open => match order {
                Ok(Control::Ping(payload)) => {
                    if write.write_all(&encode(OP_PING, &payload)).await.is_err() {
                        break;
                    }
                }
                Ok(Control::HangUp) => {
                    let _ = write_frame(&mut write, OP_CLOSE, &json!({ "code": 1000, "message": "bye" })).await;
                    break;
                }
                // the test is over with the fake: there will be no more orders
                Err(broadcast::error::RecvError::Closed) => control_open = false,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
            },
        }
    }
    seen.lock().unwrap().ended += 1;
}

/// Whether a command is a `SET_ACTIVITY` with a field the plain card never had.
fn uses_newer_fields(command: &Value) -> bool {
    let activity = &command["args"]["activity"];
    activity.get("type").is_some()
        || ["large_image", "small_image"].iter().any(|key| {
            activity["assets"][*key]
                .as_str()
                .is_some_and(|v| v.starts_with("http"))
        })
}

/// Ends a task when dropped, so that cancelling a connection really closes it.
struct Reaper(JoinHandle<()>);

impl Drop for Reaper {
    fn drop(&mut self) {
        self.0.abort();
    }
}
