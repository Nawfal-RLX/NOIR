//! Playback through libmpv (and only libmpv).
//!
//! * [`ffi`]: the C API bound at run time, so NOIR starts without libmpv installed;
//! * [`loader`] and [`pe`]: where libmpv is looked for (never on `PATH` or in the current folder
//!   on Windows) and, when it cannot be loaded, which DLL is missing;
//! * [`stream`]: the picture of a page-drawn player (Windows): libmpv's frames go to the web page, which paints them;
//! * [`mpv`]: a safe handle on one libmpv core and its event thread;
//! * [`render`]: the render API, which paints video into a surface the application owns;
//! * [`diagnostics`]: how well the picture is being drawn, in numbers;
//! * [`service`]: which file an episode is, where to resume, and what to remember.

pub mod diagnostics;
pub mod ffi;
pub mod loader;
pub mod mpv;
pub mod pe;
pub mod render;
pub mod service;
pub mod stream;

#[cfg(test)]
mod tests;

pub use diagnostics::{DisplayStats, PlayerDiagnostics};
pub use mpv::Mpv;
pub use render::{NativeDisplay, RenderContext};
pub use service::{is_software_renderer, PlayerConfig, PlayerService};
pub use stream::{FrameStream, StreamAddress, StreamConfig};
