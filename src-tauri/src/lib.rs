//! NOIR desktop shell.
//!
//! A deliberately thin layer over [`noir_core::Engine`]:
//!
//! * one IPC command, `noir_engine(command, args)`, that hands every request to the
//!   engine's dispatcher (the same one the headless dev server uses);
//! * the `noir://` protocol that serves artwork from the on-disk cache;
//! * a forwarder that turns engine events into window events;
//! * the native video surface libmpv renders into (see [`surface`]);
//! * the window's full-screen state as the window manager has it (see [`fullscreen`]);
//! * the file dialogs, as children of the window that is on screen (see [`dialogs`]).
//!
//! Everything else - scanning, metadata, watch tracking, playback logic - lives in
//! `noir-core`, where it is tested without a window.

mod dialogs;
mod fullscreen;
mod surface;

#[cfg(feature = "e2e")]
mod e2e;

use std::path::Path;
use std::sync::Arc;

use noir_core::config::AppPaths;
use noir_core::discord::DiscordOptions;
use noir_core::{Engine, EngineConfig, IpcError};
use percent_encoding::percent_decode_str;
use serde_json::Value;
use tauri::http::{header, Response, StatusCode};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tokio::sync::broadcast::error::RecvError;
use tracing::{error, info, warn};

/// What the window state keeps: the one engine of this process.
pub struct Shell {
    pub engine: Arc<Engine>,
}

/// Every request of the user interface: `invoke("noir_engine", { command, args })`.
/// A failure arrives as `{ code, message, retryable }`.
#[tauri::command]
async fn noir_engine(
    shell: State<'_, Shell>,
    command: String,
    args: Option<Value>,
) -> Result<Value, IpcError> {
    shell
        .engine
        .dispatch(&command, args.unwrap_or(Value::Null))
        .await
        .map_err(|e| e.to_ipc())
}

/// Where NOIR keeps its folders, in this order: `NOIR_DATA_DIR` (tests, scripts), portable mode (the
/// file `noir-portable.txt` beside the program: everything goes to `NOIR-Data` next to it), the
/// operating system's per-user locations.
fn app_paths() -> (AppPaths, &'static str) {
    if let Some(dir) = std::env::var_os("NOIR_DATA_DIR").filter(|v| !v.is_empty()) {
        return (AppPaths::under(Path::new(&dir)), "NOIR_DATA_DIR");
    }
    if let Some(portable) = noir_core::playback::ffi::exe_dir()
        .as_deref()
        .and_then(AppPaths::portable_beside)
    {
        return (portable, "portable mode");
    }
    (AppPaths::platform_default(), "the user's folders")
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error!("panic: {info}");
        default(info);
    }));
}

/// The cache key in the path of a `noir://` request.
///
/// The page builds its addresses with Tauri's `convertFileSrc("art/<key>", "noir")`, which
/// percent-encodes the whole path, so the request arrives as `/art%2F<key>`. Both that and
/// the plain `/art/<key>` are accepted. What the key may look like is for the engine to
/// judge (it accepts nothing but 32 lower-case hex digits).
fn artwork_key(path: &str) -> Option<String> {
    let decoded = percent_decode_str(path).decode_utf8().ok()?;
    let key = decoded.trim_start_matches('/').strip_prefix("art/")?;
    (!key.is_empty()).then(|| key.to_string())
}

/// An answer without a picture. The webview must not keep it: a picture that could not be had a
/// minute ago (the network was down, the file was being replaced) is asked for again the next
/// time the interface wants it, instead of being remembered as missing. (Only a real picture is
/// cached, for good: its key is a hash of its address.)
fn no_picture(status: StatusCode, retry_after: Option<&str>) -> Response<Vec<u8>> {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(seconds) = retry_after {
        builder = builder.header(header::RETRY_AFTER, seconds);
    }
    builder
        .body(Vec::new())
        .expect("a response made of constant parts")
}

/// `noir://localhost/art/<key>` -> the cached image (downloaded on demand).
///
/// Why a picture is not served is the engine's to say (it logs the kind of failure when the
/// download fails); what only this side can see is a file the cache lists but cannot be read.
async fn artwork_response(app: &AppHandle, path: &str) -> Response<Vec<u8>> {
    let Some(key) = artwork_key(path) else {
        return no_picture(StatusCode::NOT_FOUND, None);
    };
    let Some(shell) = app.try_state::<Shell>() else {
        return no_picture(StatusCode::SERVICE_UNAVAILABLE, Some("5"));
    };
    match shell.engine.artwork(&key).await {
        Ok(file) => match tokio::fs::read(&file.path).await {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, file.content_type)
                .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
                .body(bytes)
                .unwrap_or_else(|_| no_picture(StatusCode::INTERNAL_SERVER_ERROR, None)),
            Err(e) => {
                warn!(
                    kind = "cache_read",
                    key = %key,
                    file = %file.path.display(),
                    error = %e,
                    "a picture the cache lists could not be read"
                );
                // the engine looks at the file and, if it is gone or damaged, fetches the picture again
                if let Err(e) = shell.engine.artwork_report(&key).await {
                    warn!(key = %key, error = %e, "the cache could not check the picture");
                }
                no_picture(StatusCode::NOT_FOUND, None)
            }
        },
        Err(e) => match e.code() {
            "invalid_input" | "not_found" => no_picture(StatusCode::NOT_FOUND, None),
            // offline or postponed: the picture may well come later
            _ => no_picture(StatusCode::SERVICE_UNAVAILABLE, Some("30")),
        },
    }
}

/// Engine events become window events of the same (kebab-case) name.
fn forward_events(app: &AppHandle, engine: &Arc<Engine>) {
    let mut rx = engine.subscribe();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let Err(e) = app.emit(event.name(), event.payload()) {
                        warn!(event = event.name(), error = %e, "could not deliver an event");
                    }
                }
                // progress events are superseded by the next one: skipping is fine
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
}

#[cfg(not(feature = "e2e"))]
fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        noir_engine,
        fullscreen::window_is_fullscreen,
        dialogs::choose_save_path,
        dialogs::choose_folder
    ]
}

#[cfg(feature = "e2e")]
fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        noir_engine,
        fullscreen::window_is_fullscreen,
        dialogs::choose_save_path,
        dialogs::choose_folder,
        e2e::e2e_log
    ]
}

/// Where Discord is looked for. The end-to-end harness (feature `e2e`, never in a release) runs a Discord of
/// its own in a temporary directory and says where with `NOIR_DISCORD_IPC_DIR`, with quicker timings so a
/// test does not have to wait seconds.
fn discord_options() -> DiscordOptions {
    #[allow(unused_mut)]
    let mut options = DiscordOptions::system();
    #[cfg(feature = "e2e")]
    if let Some(dir) = std::env::var_os("NOIR_DISCORD_IPC_DIR").filter(|d| !d.is_empty()) {
        use noir_core::discord::{Endpoints, Pictures, Timing};
        use std::time::Duration;
        options.endpoints = Endpoints::only_in(dir);
        options.timing = Timing {
            retry_first: Duration::from_millis(200),
            retry_max: Duration::from_millis(800),
            min_gap: Duration::from_millis(300),
            ..Timing::default()
        };
        // the harness's own image server is on this computer: its pictures may be named to its Discord
        options.pictures = Pictures::with_loopback();
    }
    options
}

pub fn run() {
    // Windows: stop searching the current folder and PATH for DLLs before anything is loaded
    // (a no-op elsewhere). Reported once the log exists.
    let dll_search = noir_core::playback::ffi::harden_dll_search();

    // libmpv refuses to start unless the numeric locale is "C" (see `noir_core::locale`). Set that, and
    // nothing else, as the very first thing, once, before the async runtime starts a thread. The window
    // toolkit re-applies the user's locale while it starts, so the setup hook below and the player itself
    // confirm it again (the environment, the language and the keyboard layout are never touched).
    let locale = noir_core::locale::initialize();

    let (paths, paths_from) = app_paths();
    if let Err(e) = paths.ensure_dirs() {
        eprintln!("NOIR cannot create its folders: {e}");
    }
    let _log = noir_core::logging::init(&paths.logs_dir, "info", cfg!(debug_assertions));
    install_panic_hook();
    // Portable mode keeps the web view's own profile beside the program too (nothing is left on the
    // computer). WebView2 reads this variable when it creates its environment, before any window opens.
    #[cfg(windows)]
    if paths_from == "portable mode" {
        if let Some(dir) = noir_core::playback::ffi::exe_dir()
            .as_deref()
            .and_then(AppPaths::portable_webview_dir)
        {
            match std::fs::create_dir_all(&dir) {
                Ok(()) => std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &dir),
                Err(e) => eprintln!("NOIR cannot create {}: {e}", dir.display()),
            }
        }
    }
    info!(data = %paths.data_dir.display(), from = paths_from, "where NOIR keeps its data");
    if let Err(e) = dll_search {
        warn!(error = %e, "the DLL search path could not be restricted; libmpv is still loaded by full path");
    }
    match locale {
        Ok(()) => info!("numeric locale is \"C\", as libmpv requires; every other locale category is the user's"),
        Err(e) => warn!(error = %e, "playback will not start until this is resolved"),
    }

    let mut config = EngineConfig::new(paths, env!("CARGO_PKG_VERSION"));
    // the window carries a video surface (see `surface`) that libmpv renders into
    config.player.embedded = true;
    // Discord Rich Presence is looked for where Discord keeps its local endpoint, and only once the person
    // has said yes in Settings; until then nothing is connected to
    config.discord = Some(discord_options());
    let engine = match tauri::async_runtime::block_on(Engine::start(config)) {
        Ok(engine) => engine,
        Err(e) => {
            error!(error = %e, "the engine did not start");
            eprintln!("NOIR could not start: {e}");
            std::process::exit(1);
        }
    };

    let for_setup = engine.clone();
    let for_exit = engine.clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Shell { engine })
        .register_asynchronous_uri_scheme_protocol("noir", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let path = request.uri().path().to_string();
            tauri::async_runtime::spawn(async move {
                responder.respond(artwork_response(&app, &path).await);
            });
        })
        .invoke_handler(handler())
        .setup(move |app| {
            // GTK has just applied the user's locale to every category, `LC_NUMERIC` included
            match noir_core::locale::ensure_c_numeric() {
                Ok(noir_core::locale::Repair::Repaired { was }) => info!(
                    was = %was,
                    "the window toolkit applied the user's numeric locale; it is \"C\" again"
                ),
                Ok(noir_core::locale::Repair::Unchanged) => {}
                Err(e) => warn!(error = %e, "playback will not start until this is resolved"),
            }
            forward_events(app.handle(), &for_setup);
            fullscreen::follow(app.handle());
            surface::attach(app, &for_setup);
            #[cfg(feature = "e2e")]
            e2e::start(app);
            info!("NOIR window ready");
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("NOIR could not create its window");

    app.run(move |_app, event| match event {
        // libmpv's render context must be freed while the window's GL context still exists
        RunEvent::ExitRequested { .. } => surface::detach(),
        RunEvent::Exit => {
            surface::detach();
            tauri::async_runtime::block_on(for_exit.shutdown());
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::artwork_key;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn reads_the_key_of_a_plain_path() {
        assert_eq!(artwork_key(&format!("/art/{KEY}")).as_deref(), Some(KEY));
    }

    /// What `convertFileSrc("art/<key>", "noir")` really produces on Linux and macOS
    /// (`noir://localhost/art%2F<key>`): the artwork of the whole library depends on this.
    #[test]
    fn reads_the_key_when_tauri_encoded_the_slash() {
        assert_eq!(artwork_key(&format!("/art%2F{KEY}")).as_deref(), Some(KEY));
        assert_eq!(artwork_key(&format!("/art%2f{KEY}")).as_deref(), Some(KEY));
    }

    #[test]
    fn ignores_the_leading_slashes() {
        assert_eq!(artwork_key(&format!("art/{KEY}")).as_deref(), Some(KEY));
        assert_eq!(artwork_key(&format!("//art%2F{KEY}")).as_deref(), Some(KEY));
    }

    #[test]
    fn refuses_what_is_not_an_artwork_address() {
        for path in [
            "",
            "/",
            "/art",
            "/art/",
            "/art%2F",
            "/other/abc",
            "/artwork/abc",
            "/x/art/abc",
        ] {
            assert_eq!(artwork_key(path), None, "{path:?}");
        }
    }

    #[test]
    fn refuses_bytes_that_are_not_text() {
        assert_eq!(artwork_key("/art%2F%ff%fe"), None);
    }

    /// The shell passes the rest on as it is; the engine's key rule (32 hex digits) is what
    /// keeps a path trick like this one away from the disk.
    #[test]
    fn leaves_the_judging_of_the_key_to_the_engine() {
        assert_eq!(
            artwork_key("/art%2F..%2F..%2Fetc%2Fpasswd").as_deref(),
            Some("../../etc/passwd")
        );
        assert!(!noir_core::metadata::artwork::is_valid_key(
            "../../etc/passwd"
        ));
        assert!(noir_core::metadata::artwork::is_valid_key(KEY));
    }
}
