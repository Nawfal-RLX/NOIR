//! NOIR core engine: everything except the window system.
//!
//! The desktop shell (`src-tauri`) and the optional headless dev server are thin
//! adapters over [`Engine`].

pub mod config;
pub mod database;
pub mod discord;
pub mod errors;
pub mod library;
pub mod locale;
pub mod logging;
pub mod metadata;
pub mod models;
pub mod playback;
pub mod services;
pub mod util;

#[cfg(test)]
pub(crate) mod testutil;

pub use errors::{IpcError, NoirError, Result};
pub use services::{Engine, EngineConfig, COMMANDS};
