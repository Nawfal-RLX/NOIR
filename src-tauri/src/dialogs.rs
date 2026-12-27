//! The file dialogs: where a picture of the film goes, and which folder holds a library.
//!
//! The page asks for each through one command and gets a path back, or `None` when the person cancelled.
//!
//! **Why this is not the dialog plugin's own `save()` / `open()` from the page.** On Linux the plugin draws its dialogs
//! through `rfd`, and `rfd`'s GTK backend takes no parent window: the dialog is a window of its own that has nothing to do
//! with NOIR's. A window manager that keeps a full-screen window on top and hides every window that is not *transient for
//! it* never shows such a dialog - i3 does exactly that by default (`popup_during_fullscreen smart`). Then the film is
//! paused, the interface is hidden, and the dialog that would end all that is somewhere nobody can see it (this was found
//! by `scripts/dev/real-window-screenshot.mjs`, which runs the real thing under i3). So on Linux the dialogs are built here
//! with GTK itself, as **modal children of the NOIR window**, which is what a window manager looks for to show them above
//! it. On Windows and macOS the plugin's native dialogs are used, with the NOIR window as their owner.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use tauri::{Manager, WebviewWindow};

/// What the page asks of the "Save" dialog.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    pub title: String,
    /// The name offered in the dialog.
    pub file_name: String,
    /// The folder to open in. Empty or missing: the person's pictures folder.
    #[serde(default)]
    pub directory: Option<String>,
    /// `png` or `jpg`: what the dialog's filter offers.
    pub format: String,
}

/// What the page asks of the "choose a folder" dialog.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRequest {
    pub title: String,
    #[serde(default)]
    pub directory: Option<String>,
}

/// The "Save" dialog for a picture of the film. `None`: cancelled.
#[tauri::command]
pub async fn choose_save_path(
    window: WebviewWindow,
    request: SaveRequest,
) -> Result<Option<String>, String> {
    let folder = start_folder(&window, request.directory.as_deref());
    platform::save(&window, request, folder).await
}

/// The "choose a folder" dialog. `None`: cancelled.
#[tauri::command]
pub async fn choose_folder(
    window: WebviewWindow,
    request: FolderRequest,
) -> Result<Option<String>, String> {
    let folder = start_folder(&window, request.directory.as_deref());
    platform::folder(&window, request, folder).await
}

/// The folder a dialog opens in: the one asked for if it is there, else the person's pictures, else their home.
fn start_folder(window: &WebviewWindow, wanted: Option<&str>) -> Option<PathBuf> {
    let paths = window.path();
    first_folder(wanted, [paths.picture_dir().ok(), paths.home_dir().ok()])
}

/// The first of `wanted` and then `fallbacks` that is a folder that exists.
fn first_folder(
    wanted: Option<&str>,
    fallbacks: impl IntoIterator<Item = Option<PathBuf>>,
) -> Option<PathBuf> {
    wanted
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(fallbacks.into_iter().flatten())
        .find(|p| p.is_dir())
}

/// A path the page can carry: dialogs answer with `PathBuf`, the page speaks JSON.
fn text(path: &Path) -> Result<String, String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        "That place has a name NOIR cannot handle (it is not valid text). Choose another place."
            .to_string()
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Linux: GTK, as modal children of the NOIR window
// ---------------------------------------------------------------------------------------------------------------
#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use gtk::prelude::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tokio::sync::oneshot;
    use tracing::warn;

    pub async fn save(
        window: &WebviewWindow,
        request: SaveRequest,
        folder: Option<PathBuf>,
    ) -> Result<Option<String>, String> {
        ask(window, move |top| {
            let dialog = gtk::FileChooserDialog::with_buttons(
                Some(&request.title),
                Some(top),
                gtk::FileChooserAction::Save,
                &[
                    ("_Cancel", gtk::ResponseType::Cancel),
                    ("_Save", gtk::ResponseType::Accept),
                ],
            );
            dialog.set_do_overwrite_confirmation(true);
            if let Some(folder) = &folder {
                dialog.set_current_folder(folder);
            }
            dialog.set_current_name(&request.file_name);
            let filter = gtk::FileFilter::new();
            if request.format == "jpg" {
                filter.set_name(Some("JPEG image"));
                filter.add_pattern("*.jpg");
                filter.add_pattern("*.jpeg");
            } else {
                filter.set_name(Some("PNG image"));
                filter.add_pattern("*.png");
            }
            dialog.add_filter(filter);
            dialog
        })
        .await
    }

    pub async fn folder(
        window: &WebviewWindow,
        request: FolderRequest,
        folder: Option<PathBuf>,
    ) -> Result<Option<String>, String> {
        ask(window, move |top| {
            let dialog = gtk::FileChooserDialog::with_buttons(
                Some(&request.title),
                Some(top),
                gtk::FileChooserAction::SelectFolder,
                &[
                    ("_Cancel", gtk::ResponseType::Cancel),
                    ("_Choose", gtk::ResponseType::Accept),
                ],
            );
            dialog.set_create_folders(true);
            if let Some(folder) = &folder {
                dialog.set_current_folder(folder);
            }
            dialog
        })
        .await
    }

    /// Builds the dialog on the GTK thread, makes it a modal child of the NOIR window, shows it, and waits for the answer.
    /// Whatever ends it - Save, Cancel, Escape, the window manager's close button, NOIR's own window going away - is an
    /// answer, so the page is never left waiting.
    async fn ask<B>(window: &WebviewWindow, build: B) -> Result<Option<String>, String>
    where
        B: FnOnce(&gtk::ApplicationWindow) -> gtk::FileChooserDialog + Send + 'static,
    {
        let (tx, rx) = oneshot::channel::<Result<Option<String>, String>>();
        let main = window.clone();
        window
            .run_on_main_thread(move || {
                let answer = Rc::new(RefCell::new(Some(tx)));
                let finish = {
                    let answer = answer.clone();
                    move |result: Result<Option<String>, String>| {
                        if let Some(tx) = answer.borrow_mut().take() {
                            let _ = tx.send(result);
                        }
                    }
                };
                let top = match main.gtk_window() {
                    Ok(top) => top,
                    Err(e) => {
                        warn!(error = %e, "the window of the dialog could not be reached");
                        finish(Err(
                            "The dialog could not be opened over the NOIR window.".into()
                        ));
                        return;
                    }
                };
                let dialog = build(&top);
                dialog.set_modal(true);
                dialog.set_destroy_with_parent(true);
                dialog.set_transient_for(Some(&top));
                dialog.set_default_response(gtk::ResponseType::Accept);
                dialog.connect_response(move |dialog, response| {
                    let chosen = match (response, dialog.filename()) {
                        (gtk::ResponseType::Accept, Some(path)) => text(&path).map(Some),
                        _ => Ok(None),
                    };
                    // Ending a dialog is `destroy`, not `close`: `close` of a dialog answers `DeleteEvent` again, here.
                    // SAFETY: the dialog is ours, nothing else keeps a reference that is used afterwards.
                    unsafe { dialog.destroy() };
                    finish(chosen);
                });
                // `show_all` and nothing more. Not `present()`: that asks the window manager to *activate* a window that is
                // already on screen, and i3 answers by taking the window the dialog belongs to out of full screen -
                // for good, it is not put back when the dialog closes (i3 4.23; a plain GTK window and dialog without
                // any NOIR code do the same, see docs/SCREENSHOTS.md). A window that is simply shown gets the keyboard
                // focus from the window manager anyway, and its parent keeps its state.
                dialog.show_all();
            })
            .map_err(|e| e.to_string())?;
        rx.await
            .map_err(|_| "The dialog went away without an answer.".to_string())?
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Windows, macOS: the plugin's native dialogs, owned by the NOIR window
// ---------------------------------------------------------------------------------------------------------------
#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;
    use tauri_plugin_dialog::{DialogExt, FilePath};
    use tokio::sync::oneshot;

    pub async fn save(
        window: &WebviewWindow,
        request: SaveRequest,
        folder: Option<PathBuf>,
    ) -> Result<Option<String>, String> {
        let mut dialog = window
            .dialog()
            .file()
            .set_parent(window)
            .set_title(request.title)
            .set_file_name(request.file_name);
        dialog = if request.format == "jpg" {
            dialog.add_filter("JPEG image", &["jpg", "jpeg"])
        } else {
            dialog.add_filter("PNG image", &["png"])
        };
        if let Some(folder) = folder {
            dialog = dialog.set_directory(folder);
        }
        let (tx, rx) = oneshot::channel::<Option<FilePath>>();
        dialog.save_file(move |chosen| {
            let _ = tx.send(chosen);
        });
        answer(rx).await
    }

    pub async fn folder(
        window: &WebviewWindow,
        request: FolderRequest,
        folder: Option<PathBuf>,
    ) -> Result<Option<String>, String> {
        let mut dialog = window
            .dialog()
            .file()
            .set_parent(window)
            .set_title(request.title);
        if let Some(folder) = folder {
            dialog = dialog.set_directory(folder);
        }
        let (tx, rx) = oneshot::channel::<Option<FilePath>>();
        dialog.pick_folder(move |chosen| {
            let _ = tx.send(chosen);
        });
        answer(rx).await
    }

    async fn answer(rx: oneshot::Receiver<Option<FilePath>>) -> Result<Option<String>, String> {
        let chosen = rx
            .await
            .map_err(|_| "The dialog went away without an answer.".to_string())?;
        chosen
            .map(|path| {
                path.into_path()
                    .map_err(|e| e.to_string())
                    .and_then(|path| text(&path))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("noir-dialogs-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_dialog_opens_where_it_was_asked_to_when_that_place_is_there() {
        let wanted = folder("wanted");
        let pictures = folder("pictures");
        let got = first_folder(wanted.to_str(), [Some(pictures.clone())]);
        assert_eq!(got, Some(wanted.clone()));
        std::fs::remove_dir_all(&wanted).unwrap();
        std::fs::remove_dir_all(&pictures).unwrap();
    }

    #[test]
    fn it_falls_back_to_the_next_place_that_exists_and_never_to_one_that_does_not() {
        let home = folder("home");
        let gone = std::env::temp_dir().join(format!("noir-dialogs-{}-gone", std::process::id()));
        // asked for a folder that is gone, the pictures folder is gone too: the home folder
        let got = first_folder(
            gone.to_str(),
            [Some(gone.clone()), None, Some(home.clone())],
        );
        assert_eq!(got, Some(home.clone()));
        // nothing exists at all: no folder (the dialog then opens where the system wants)
        assert_eq!(
            first_folder(gone.to_str(), [Some(gone.clone()), None]),
            None
        );
        assert_eq!(first_folder(None, []), None);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn an_empty_or_blank_folder_is_no_request_at_all() {
        let home = folder("blank");
        assert_eq!(
            first_folder(Some(""), [Some(home.clone())]),
            Some(home.clone())
        );
        assert_eq!(
            first_folder(Some("   "), [Some(home.clone())]),
            Some(home.clone())
        );
        // a file is not a folder
        let file = home.join("a-file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            first_folder(file.to_str(), [Some(home.clone())]),
            Some(home.clone())
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_path_that_is_not_text_is_refused_in_words_and_not_garbled() {
        assert_eq!(text(Path::new("/a/b.png")).unwrap(), "/a/b.png");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bad = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff.png"));
            assert!(text(bad).unwrap_err().contains("cannot handle"));
        }
    }

    #[test]
    fn the_requests_read_what_the_page_sends() {
        let save: SaveRequest = serde_json::from_str(
            r#"{"title":"Save Screenshot","fileName":"A - S01E01 - 00-00-09.png","directory":null,"format":"png"}"#,
        )
        .unwrap();
        assert_eq!(save.file_name, "A - S01E01 - 00-00-09.png");
        assert!(save.directory.is_none());
        let again: SaveRequest = serde_json::from_str(
            r#"{"title":"t","fileName":"n.jpg","format":"jpg","directory":"/x"}"#,
        )
        .unwrap();
        assert_eq!(again.directory.as_deref(), Some("/x"));
        let folder: FolderRequest = serde_json::from_str(r#"{"title":"Choose"}"#).unwrap();
        assert!(folder.directory.is_none());
    }
}
