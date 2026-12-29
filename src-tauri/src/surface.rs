//! How libmpv's picture reaches the screen.
//!
//! There are two ways, and the first one is what every platform uses unless it is told otherwise:
//!
//! * **The page paints it** (`stream`). libmpv decodes, converts, scales and draws every frame
//!   (subtitles included) with its render API in software mode, a loopback server hands the frames
//!   to the player page, and the page paints them on a canvas under its own controls. The window
//!   is an ordinary opaque web view: no second surface, no see-through page. On **Windows** this is
//!   the only way (a child window under a transparent WebView2 cannot be relied on: the web view's
//!   own window covers the whole client area, so what a sibling draws there is clipped away or
//!   composed over, and the film stays black while the sound plays). On **Linux** it is the default
//!   since the second flicker report (docs/FLICKER.md), see below.
//! * **A native surface behind the page** (Linux only, `NOIR_VIDEO_SURFACE=native|gl|software`).
//!   libmpv paints into a `GtkGLArea` (OpenGL) or a `GtkDrawingArea` (Cairo) that sits *behind* a
//!   transparent web view in the same window, and the film shows through wherever the page leaves
//!   its background clear.
//!
//! ## Why Linux no longer does the second thing by default
//!
//! A window that holds a `GtkGLArea` is no longer painted by GTK in the ordinary way. GDK creates a
//! GL "paint context" for the whole top-level window (`gdk_window_create_gl_context`) and from then
//! on composes *every* repaint of it with OpenGL: the repainted region is uploaded as a texture and
//! the frame is swapped (or blitted into the front buffer) using the driver's buffer-age report to
//! decide what is stale. On a real GPU, under X11, without a compositing manager (i3 with no
//! picom, for one), with an alpha visual, that path shows whole-window black frames now and then;
//! so does a transparent GTK3 web view with WebKit's DMABuf renderer (WebKit bug 272364). NOIR needed
//! both for the native surface and paid for them on every screen, not only the player. The canvas
//! route needs neither, so the window stays what every other web view is. See `docs/FLICKER.md`.
//!
//! `NOIR_VIDEO_SURFACE` picks the route: `stream` (the default), `native` (a native surface, GL on
//! a real driver and software otherwise), `gl`, `software` (a native surface of that kind), `off`.
//!
//! Other platforms report that they have no video surface yet; the library, metadata and watch
//! tracking work there, and playback says so instead of pretending.

use std::sync::Arc;

use noir_core::Engine;
use tauri::App;

/// A native surface that was asked for by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forced {
    /// OpenGL, even where the driver looks like a software renderer.
    Gl,
    /// Cairo, whatever the graphics chip could do.
    Software,
}

/// Which way the picture reaches the screen (see the module notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// libmpv draws in memory and the player page paints it.
    Stream,
    /// A native surface behind the page (Linux). `None`: OpenGL on a real driver, Cairo otherwise.
    Native(Option<Forced>),
    /// No picture at all.
    Off,
}

impl Route {
    /// The route `NOIR_VIDEO_SURFACE` asks for; anything unknown (or nothing) is the stream.
    pub fn from_env() -> Route {
        Route::parse(std::env::var("NOIR_VIDEO_SURFACE").ok().as_deref())
    }

    pub fn parse(value: Option<&str>) -> Route {
        match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("off" | "none" | "no") => Route::Off,
            Some("native") => Route::Native(None),
            Some("gl" | "opengl") => Route::Native(Some(Forced::Gl)),
            Some("software" | "cairo") => Route::Native(Some(Forced::Software)),
            // "stream", "auto", "" and whatever else: the route that has no moving parts in the window
            _ => Route::Stream,
        }
    }
}

/// Starts the picture: the stream, or the native surface behind the main window's web view, and
/// tells the player which one there is.
pub fn attach(app: &mut App, engine: &Arc<Engine>) {
    #[cfg(any(target_os = "linux", windows))]
    match Route::from_env() {
        Route::Off => {
            engine.player().set_surface(
                false,
                Some("The video surface is turned off (NOIR_VIDEO_SURFACE=off).".into()),
            );
            if let Some(window) = tauri::Manager::get_webview_window(app, "main") {
                reveal(&window);
            }
        }
        #[cfg(target_os = "linux")]
        Route::Native(forced) => linux::attach(app, engine, forced),
        _ => stream_surface::attach(app, engine),
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        engine.player().set_surface(
            false,
            Some("This build has no video surface for this operating system yet.".into()),
        );
        if let Some(window) = tauri::Manager::get_webview_window(app, "main") {
            reveal(&window);
        }
    }
}

/// The window starts hidden (see `tauri.conf.json`) so the surface can be built around the web
/// view before anything is on screen; this is what shows it.
pub fn reveal(window: &tauri::WebviewWindow) {
    if let Err(e) = window.show() {
        tracing::warn!(error = %e, "the window could not be shown");
    }
    let _ = window.set_focus();
}

/// Frees the render context while its graphics context still exists (the application is exiting).
pub fn detach() {
    #[cfg(any(target_os = "linux", windows))]
    stream_surface::detach();
    #[cfg(target_os = "linux")]
    linux::detach();
}

#[cfg(any(target_os = "linux", windows))]
mod stream_surface {
    //! The picture libmpv draws in memory, served to the player page (a canvas) over loopback.
    use std::sync::{Arc, Mutex};

    use noir_core::playback::{FrameStream, RenderContext, StreamConfig};
    use noir_core::Engine;
    use tauri::{App, Manager};
    use tracing::{info, warn};

    /// The running stream; stopped (render context freed) before libmpv is destroyed.
    static STREAM: Mutex<Option<FrameStream>> = Mutex::new(None);

    pub fn attach(app: &mut App, engine: &Arc<Engine>) {
        let Some(window) = app.get_webview_window("main") else {
            warn!("there is no main window to show the picture in");
            return;
        };
        if let Err(reason) = install(engine) {
            warn!(%reason, "the picture stream could not be set up");
            engine.player().set_surface(false, Some(reason));
        }
        super::reveal(&window);
    }

    fn install(engine: &Arc<Engine>) -> Result<(), String> {
        let player = engine.player();
        let mpv = player.ensure().map_err(|f| f.reason)?;
        let mut ctx = RenderContext::software(&mpv)?;
        ctx.set_stats(player.display_stats());
        let config = StreamConfig::from_env();
        let stream = FrameStream::start(ctx, &config)?;
        let note =
            "The picture is drawn by libmpv in memory and shown on the player page.".to_string();
        info!(
            max_pixels = config.max_pixels,
            port_url = %stream.address().url,
            "picture stream ready"
        );
        player.set_stream_surface(stream.address(), stream.hub().clone(), Some(note));
        *STREAM.lock().unwrap() = Some(stream);
        Ok(())
    }

    /// Stops the stream: frees libmpv's render context (before libmpv is destroyed) and the server.
    pub fn detach() {
        let stream = STREAM.lock().unwrap().take();
        if let Some(stream) = stream {
            if stream.stop() {
                info!("picture stream stopped");
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::{Cell, RefCell};
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use gtk::cairo;
    use gtk::gdk::prelude::*;
    use gtk::glib;
    use gtk::prelude::*;
    use libloading::Library;
    use noir_core::playback::diagnostics::Timing;
    use noir_core::playback::{is_software_renderer, DisplayStats, NativeDisplay, RenderContext};
    use noir_core::Engine;
    use tauri::{App, Manager, WebviewWindow};
    use tracing::{debug, info, warn};
    use webkit2gtk::WebViewExt;

    use super::Forced;

    const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
    const GL_RENDERER: u32 = 0x1F01;
    const GL_VERSION: u32 = 0x1F02;

    type ProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type CurrentContext = unsafe extern "C" fn() -> *mut c_void;

    /// Resolves OpenGL functions for whichever backend GTK created its context with: GLX
    /// (`glXGetProcAddressARB`) on X11, EGL (`eglGetProcAddress`) on Wayland. libepoxy, which GTK
    /// uses internally, keeps its own loader private, so the two system libraries are asked
    /// directly; GLVND installs both under these names.
    struct GlLoader {
        _libraries: Vec<Library>,
        glx_proc: Option<ProcAddress>,
        glx_current: Option<CurrentContext>,
        egl_proc: Option<ProcAddress>,
        egl_current: Option<CurrentContext>,
        /// The context of the area is an EGL one (decided when the area is realized).
        egl: AtomicBool,
    }

    impl GlLoader {
        fn open() -> Result<Self, String> {
            let mut libraries = Vec::new();
            // SAFETY: GTK has these libraries loaded (through libepoxy) or can load them; the
            // symbols have the documented C signatures.
            let (glx_proc, glx_current) = unsafe {
                match Library::new("libGL.so.1") {
                    Ok(lib) => {
                        let proc = lib
                            .get::<ProcAddress>(b"glXGetProcAddressARB\0")
                            .ok()
                            .map(|f| *f);
                        let current = lib
                            .get::<CurrentContext>(b"glXGetCurrentContext\0")
                            .ok()
                            .map(|f| *f);
                        libraries.push(lib);
                        (proc, current)
                    }
                    Err(_) => (None, None),
                }
            };
            // SAFETY: as above.
            let (egl_proc, egl_current) = unsafe {
                match Library::new("libEGL.so.1") {
                    Ok(lib) => {
                        let proc = lib
                            .get::<ProcAddress>(b"eglGetProcAddress\0")
                            .ok()
                            .map(|f| *f);
                        let current = lib
                            .get::<CurrentContext>(b"eglGetCurrentContext\0")
                            .ok()
                            .map(|f| *f);
                        libraries.push(lib);
                        (proc, current)
                    }
                    Err(_) => (None, None),
                }
            };
            if glx_proc.is_none() && egl_proc.is_none() {
                return Err("neither libGL.so.1 nor libEGL.so.1 could be loaded".into());
            }
            Ok(Self {
                _libraries: libraries,
                glx_proc,
                glx_current,
                egl_proc,
                egl_current,
                egl: AtomicBool::new(false),
            })
        }

        /// Called with the area's context current: which API does it belong to?
        fn detect(&self) -> &'static str {
            let is_current = |f: Option<CurrentContext>| {
                // SAFETY: both functions only read the calling thread's current context.
                f.is_some_and(|f| !unsafe { f() }.is_null())
            };
            let glx = is_current(self.glx_current);
            let egl = !glx && is_current(self.egl_current);
            self.egl.store(egl, Ordering::Release);
            if egl {
                "EGL"
            } else {
                "GLX"
            }
        }

        /// The address of a GL function of the current context, or null.
        fn lookup(&self, name: *const c_char) -> *mut c_void {
            let egl_first = self.egl.load(Ordering::Acquire);
            let order = if egl_first {
                [self.egl_proc, self.glx_proc]
            } else {
                [self.glx_proc, self.egl_proc]
            };
            for f in order.into_iter().flatten() {
                // SAFETY: a context is current whenever this is called (realize and render
                // handlers, and mpv's calls from inside them); `name` is NUL terminated.
                let address = unsafe { f(name) };
                if !address.is_null() {
                    return address;
                }
            }
            ptr::null_mut()
        }

        fn function(&self, name: &str) -> *mut c_void {
            let name = CString::new(name).expect("function names have no NUL");
            self.lookup(name.as_ptr())
        }

        /// The framebuffer GTK wants the frame drawn into.
        fn framebuffer(&self) -> i32 {
            let f = self.function("glGetIntegerv");
            if f.is_null() {
                return 0;
            }
            // SAFETY: `glGetIntegerv(GLenum, GLint *)`.
            let get: unsafe extern "C" fn(u32, *mut i32) = unsafe { std::mem::transmute(f) };
            let mut fbo = 0;
            // SAFETY: a context is current, `fbo` is one GLint.
            unsafe { get(GL_FRAMEBUFFER_BINDING, &mut fbo) };
            fbo
        }

        fn string(&self, which: u32) -> Option<String> {
            let f = self.function("glGetString");
            if f.is_null() {
                return None;
            }
            // SAFETY: `const GLubyte *glGetString(GLenum)`.
            let get: unsafe extern "C" fn(u32) -> *const c_char = unsafe { std::mem::transmute(f) };
            // SAFETY: a context is current; the result is a static NUL terminated string or null.
            let p = unsafe { get(which) };
            // SAFETY: non-null, see above.
            (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        }

        fn describe(&self, api: &str) -> String {
            match (self.string(GL_RENDERER), self.string(GL_VERSION)) {
                (Some(r), Some(v)) => format!("OpenGL {v} on {r} ({api})"),
                (Some(r), None) => format!("OpenGL on {r} ({api})"),
                _ => format!("OpenGL ({api})"),
            }
        }
    }

    unsafe extern "C" fn get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
        // SAFETY: `ctx` is the `GlLoader` that `on_realize` passed in; it outlives the render context.
        let gl = unsafe { &*(ctx as *const GlLoader) };
        gl.lookup(name)
    }

    /// What the picture is painted with.
    enum Surface {
        /// A `GtkGLArea`: libmpv renders with OpenGL.
        Gl { area: gtk::GLArea, loader: GlLoader },
        /// A `GtkDrawingArea`: libmpv renders into memory and Cairo paints the frame.
        Software {
            area: gtk::DrawingArea,
            /// Reused between frames; replaced when the window changes size.
            frame: RefCell<Option<cairo::ImageSurface>>,
            why: String,
        },
    }

    impl Surface {
        fn widget(&self) -> gtk::Widget {
            match self {
                Surface::Gl { area, .. } => area.clone().upcast(),
                Surface::Software { area, .. } => area.clone().upcast(),
            }
        }
    }

    struct Shared {
        surface: Surface,
        render: RefCell<Option<RenderContext>>,
        engine: Arc<Engine>,
        stats: Arc<DisplayStats>,
    }

    thread_local! {
        /// Lives on the GTK thread, the only one that may touch the area.
        static SHARED: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
    }

    pub fn attach(app: &mut App, engine: &Arc<Engine>, forced: Option<Forced>) {
        let Some(window) = app.get_webview_window("main") else {
            warn!("there is no main window to put the video surface in");
            return;
        };
        let engine = engine.clone();
        let handle = window.clone();
        let started = window.with_webview(move |platform| {
            if let Err(reason) = install(&handle, &platform.inner(), &engine, forced) {
                warn!(%reason, "the video surface could not be set up");
                engine.player().set_surface(false, Some(reason));
            }
            super::reveal(&handle);
        });
        if let Err(e) = started {
            warn!(error = %e, "the video surface could not be set up");
            super::reveal(&window);
        }
    }

    enum Choice {
        Gl(GlLoader),
        Software(String),
    }

    /// Opens a throw-away OpenGL context and asks what is behind it. A window of its own that is
    /// never shown does the asking: the real one must stay unrealized until the surface is in
    /// place (a web view that is realized, moved and realized again stops painting).
    fn probe(loader: &GlLoader) -> Result<String, String> {
        let window = gtk::Window::new(gtk::WindowType::Popup);
        window.set_default_size(16, 16);
        window.realize();
        let result = (|| {
            let gdk_window = window.window().ok_or("the test window has no surface")?;
            let context = gdk_window
                .create_gl_context()
                .map_err(|e| e.message().to_string())?;
            context.realize().map_err(|e| e.message().to_string())?;
            context.make_current();
            loader.detect();
            let renderer = loader.string(GL_RENDERER).unwrap_or_default();
            gtk::gdk::GLContext::clear_current();
            Ok(renderer)
        })();
        // SAFETY: the window was created here and nothing else refers to it.
        unsafe { window.destroy() };
        result
    }

    /// OpenGL on a real driver, software drawing otherwise (`forced` is `NOIR_VIDEO_SURFACE`).
    fn choose(forced: Option<Forced>) -> Choice {
        if forced == Some(Forced::Software) {
            return Choice::Software("it was chosen with NOIR_VIDEO_SURFACE".into());
        }
        let loader = match GlLoader::open() {
            Ok(loader) => loader,
            Err(e) => return Choice::Software(format!("OpenGL is not available ({e})")),
        };
        match probe(&loader) {
            Ok(renderer) if forced != Some(Forced::Gl) && is_software_renderer(&renderer) => {
                Choice::Software(format!(
                    "OpenGL on this computer is a software renderer ({renderer})"
                ))
            }
            Ok(_) => Choice::Gl(loader),
            Err(e) => Choice::Software(format!("OpenGL could not start ({e})")),
        }
    }

    /// WebKit's DMABuf renderer is the only one that keeps the alpha channel of a page. With it
    /// switched off (the variable set to anything but `0`) the transparent parts of the page are
    /// painted black, which would hide the film.
    fn dmabuf_renderer_disabled() -> bool {
        std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").is_ok_and(|v| v != "0")
    }

    /// Runs on the GTK thread.
    fn install(
        window: &WebviewWindow,
        webview: &webkit2gtk::WebView,
        engine: &Arc<Engine>,
        forced: Option<Forced>,
    ) -> Result<(), String> {
        if dmabuf_renderer_disabled() && forced.is_none() {
            return Err(
                "WEBKIT_DISABLE_DMABUF_RENDERER is set, and in that mode the web view paints a solid \
                 background over the picture. Start NOIR without it (or set NOIR_VIDEO_SURFACE=gl or \
                 =software to try anyway)."
                    .into(),
            );
        }
        let vbox = window.default_vbox().map_err(|e| e.to_string())?;
        let top = window.gtk_window().map_err(|e| e.to_string())?;
        // The window needs an alpha channel for the web view's transparent parts to let the film
        // through. This only works while the window is not realized yet.
        let visual = WidgetExt::screen(&top)
            .and_then(|screen| screen.rgba_visual())
            .ok_or("This display cannot draw a transparent window, so the picture cannot be shown behind the page.")?;
        top.set_visual(Some(&visual));
        top.set_app_paintable(true);

        let surface = match choose(forced) {
            Choice::Gl(loader) => {
                let area = gtk::GLArea::new();
                area.set_has_depth_buffer(false);
                // draw only when mpv has a frame (or the area is resized); the page repainting
                // above does not make the film render again
                area.set_auto_render(false);
                Surface::Gl { area, loader }
            }
            Choice::Software(why) => Surface::Software {
                area: gtk::DrawingArea::new(),
                frame: RefCell::new(None),
                why,
            },
        };
        let widget = surface.widget();
        widget.set_hexpand(true);
        widget.set_vexpand(true);
        widget.set_can_focus(false);

        let shared = Rc::new(Shared {
            surface,
            render: RefCell::new(None),
            engine: engine.clone(),
            stats: engine.player().display_stats(),
        });
        connect(&shared);
        measure(&shared.stats, &shared.surface, &widget, webview, &top);

        // The web view moves into an overlay above the surface and turns transparent. Nothing past
        // this point can fail: the web view is out of its box for as short a time as possible.
        let overlay = gtk::Overlay::new();
        vbox.remove(webview);
        overlay.add(&widget);
        overlay.add_overlay(webview);
        webview.set_background_color(&gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
        vbox.pack_start(&overlay, true, true, 0);
        overlay.show_all();
        webview.grab_focus();

        SHARED.with(|slot| *slot.borrow_mut() = Some(shared));
        info!("video surface installed behind the web view");
        Ok(())
    }

    fn connect(shared: &Rc<Shared>) {
        let weak = Rc::downgrade(shared);
        match &shared.surface {
            Surface::Gl { area, .. } => {
                area.connect_realize({
                    let weak = weak.clone();
                    move |_| {
                        if let Some(s) = weak.upgrade() {
                            on_realize_gl(&s);
                        }
                    }
                });
                area.connect_unrealize({
                    let weak = weak.clone();
                    move |_| {
                        if let Some(s) = weak.upgrade() {
                            release(&s);
                        }
                    }
                });
                area.connect_render(move |area, _gl| {
                    if let Some(s) = weak.upgrade() {
                        render_gl(&s, area);
                    }
                    glib::Propagation::Stop
                });
            }
            Surface::Software { area, .. } => {
                area.connect_realize({
                    let weak = weak.clone();
                    move |_| {
                        if let Some(s) = weak.upgrade() {
                            on_realize_software(&s);
                        }
                    }
                });
                area.connect_unrealize({
                    let weak = weak.clone();
                    move |_| {
                        if let Some(s) = weak.upgrade() {
                            release(&s);
                        }
                    }
                });
                area.connect_draw(move |area, cr| {
                    if let Some(s) = weak.upgrade() {
                        draw_software(&s, area, cr);
                    }
                    glib::Propagation::Stop
                });
            }
        }
    }

    // ---- measuring --------------------------------------------------------------------------

    /// Hooks that time how the window is drawn. They read the clock only while the statistics are
    /// on (`player_diagnostics`, or `NOIR_DIAGNOSTICS=1`), so a normal playback pays nothing.
    fn measure(
        stats: &Arc<DisplayStats>,
        surface: &Surface,
        video: &gtk::Widget,
        page: &webkit2gtk::WebView,
        window: &gtk::ApplicationWindow,
    ) {
        // the software surface times its own drawing (its handler is the one that draws)
        if matches!(surface, Surface::Gl { .. }) {
            time_draws(stats, video, |s| &s.video_draw);
        }
        time_draws(stats, page.upcast_ref(), |s| &s.page_draw);
        window.connect_realize({
            let stats = stats.clone();
            move |w| {
                if let Some(clock) = w.frame_clock() {
                    time_paints(&stats, &clock);
                }
            }
        });
        stats.on_switch(|on| {
            glib::MainContext::default().invoke(move || watch_main_loop(on));
        });
        if std::env::var("NOIR_DIAGNOSTICS").is_ok_and(|v| !v.is_empty() && v != "0") {
            stats.set_on(true);
        }
    }

    /// Times each drawing of `widget` (`draw` runs the class handler last, so a handler connected
    /// the ordinary way sees the start and one connected `after` sees the end).
    fn time_draws(
        stats: &Arc<DisplayStats>,
        widget: &gtk::Widget,
        which: fn(&DisplayStats) -> &Timing,
    ) {
        let started: Rc<Cell<Option<Instant>>> = Rc::default();
        widget.connect_draw({
            let (stats, started) = (stats.clone(), started.clone());
            move |_, _| {
                started.set(stats.is_on().then(Instant::now));
                glib::Propagation::Proceed
            }
        });
        let stats = stats.clone();
        widget.connect_local("draw", true, move |_| {
            if let Some(at) = started.take() {
                which(&stats).record(at.elapsed());
            }
            Some(false.to_value())
        });
    }

    /// Times each paint cycle of the window: everything drawn for one display frame.
    fn time_paints(stats: &Arc<DisplayStats>, clock: &gtk::gdk::FrameClock) {
        let started: Rc<Cell<Option<Instant>>> = Rc::default();
        clock.connect_before_paint({
            let (stats, started) = (stats.clone(), started.clone());
            move |_| started.set(stats.is_on().then(Instant::now))
        });
        let stats = stats.clone();
        clock.connect_after_paint(move |_| {
            if let Some(at) = started.take() {
                stats.paint.record(at.elapsed());
            }
        });
    }

    thread_local! {
        static LAG_PROBE: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    }

    /// A quick timer on the main loop whose lateness says how busy the loop is. Runs only while
    /// the statistics are on.
    fn watch_main_loop(on: bool) {
        LAG_PROBE.with(|slot| {
            let mut slot = slot.borrow_mut();
            if !on {
                if let Some(id) = slot.take() {
                    id.remove();
                }
                return;
            }
            if slot.is_some() {
                return;
            }
            const PERIOD: Duration = Duration::from_millis(8);
            let mut due = Instant::now() + PERIOD;
            let id = glib::timeout_add_local(PERIOD, move || {
                let now = Instant::now();
                // the stats of the one engine: found again through the shared surface
                SHARED.with(|s| {
                    if let Some(shared) = s.borrow().as_ref() {
                        shared
                            .stats
                            .main_loop_lag
                            .record(now.saturating_duration_since(due));
                    }
                });
                due = now + PERIOD;
                glib::ControlFlow::Continue
            });
            *slot = Some(id);
        });
    }

    fn fail(s: &Shared, reason: String) {
        warn!(%reason, "the video surface is not available");
        s.engine.player().set_surface(false, Some(reason));
    }

    /// How a frame announced by mpv (on its own thread) reaches the area that draws it.
    #[derive(Clone)]
    enum Wake {
        Gl(glib::SendWeakRef<gtk::GLArea>),
        Software(glib::SendWeakRef<gtk::DrawingArea>),
    }

    impl Wake {
        /// On the GTK thread.
        fn request(&self) {
            match self {
                Wake::Gl(area) => {
                    if let Some(area) = area.upgrade() {
                        area.queue_render();
                    }
                }
                Wake::Software(area) => {
                    if let Some(area) = area.upgrade() {
                        area.queue_draw();
                    }
                }
            }
        }
    }

    /// mpv calls back on its own thread for every frame: hop to the GTK thread, once per burst,
    /// and draw there.
    fn hook_updates(ctx: &mut RenderContext, wake: Wake) {
        let queued = Arc::new(AtomicBool::new(false));
        ctx.on_update(move || {
            if queued.swap(true, Ordering::AcqRel) {
                return;
            }
            let (wake, queued) = (wake.clone(), queued.clone());
            glib::MainContext::default().invoke(move || {
                queued.store(false, Ordering::Release);
                wake.request();
            });
        });
    }

    // ---- OpenGL -----------------------------------------------------------------------------

    fn on_realize_gl(s: &Rc<Shared>) {
        let Surface::Gl { area, loader } = &s.surface else {
            return;
        };
        area.make_current();
        if let Some(e) = area.error() {
            return fail(s, format!("OpenGL could not start: {}", e.message()));
        }
        let player = s.engine.player();
        let mpv = match player.ensure() {
            Ok(mpv) => mpv,
            Err(f) => return fail(s, f.reason),
        };
        let api = loader.detect();
        let user = (loader as *const GlLoader).cast_mut().cast::<c_void>();
        match RenderContext::opengl(&mpv, get_proc_address, user, native_display()) {
            Ok(mut ctx) => {
                ctx.set_stats(s.stats.clone());
                hook_updates(&mut ctx, Wake::Gl(area.downgrade().into()));
                *s.render.borrow_mut() = Some(ctx);
                let note = loader.describe(api);
                info!(%note, "video surface ready");
                player.set_software_surface(false);
                player.set_surface(true, Some(note));
            }
            Err(e) => fail(s, e),
        }
    }

    /// The connection to the window system, which libmpv wants for hardware decoding (see
    /// [`NativeDisplay`]). The getters live in GDK's backend libraries, which are already loaded;
    /// they are looked up by name so that a GTK without one of the backends still works.
    fn native_display() -> NativeDisplay {
        use glib::translate::ToGlibPtr;

        let Some(display) = gdk::Display::default() else {
            return NativeDisplay::Unknown;
        };
        let (symbol, wayland): (&[u8], bool) = match display.type_().name() {
            "GdkX11Display" => (b"gdk_x11_display_get_xdisplay\0", false),
            "GdkWaylandDisplay" => (b"gdk_wayland_display_get_wl_display\0", true),
            _ => return NativeDisplay::Unknown,
        };
        // SAFETY: the program's own symbol table holds the symbols of the libraries it is linked
        // with; both getters are plain C functions that take the GdkDisplay and return the
        // window system's handle, which GDK keeps alive until the display is closed.
        unsafe {
            let this = libloading::os::unix::Library::this();
            let Ok(getter) =
                this.get::<unsafe extern "C" fn(*mut gdk::ffi::GdkDisplay) -> *mut c_void>(symbol)
            else {
                return NativeDisplay::Unknown;
            };
            let raw = getter(display.to_glib_none().0);
            match (raw.is_null(), wayland) {
                (true, _) => NativeDisplay::Unknown,
                (false, true) => NativeDisplay::Wayland(raw),
                (false, false) => NativeDisplay::X11(raw),
            }
        }
    }

    fn render_gl(s: &Shared, area: &gtk::GLArea) {
        let Surface::Gl { loader, .. } = &s.surface else {
            return;
        };
        let render = s.render.borrow();
        let Some(ctx) = render.as_ref() else {
            return;
        };
        let scale = area.scale_factor().max(1);
        let (w, h) = (
            area.allocated_width() * scale,
            area.allocated_height() * scale,
        );
        if w <= 0 || h <= 0 {
            return;
        }
        // take the pending frame notification; the frame is drawn either way
        let _ = ctx.frame_ready();
        if let Err(e) = ctx.render_gl(loader.framebuffer(), w, h, true) {
            debug!(error = %e, "a frame was not drawn");
        }
    }

    // ---- software ---------------------------------------------------------------------------

    fn on_realize_software(s: &Rc<Shared>) {
        let Surface::Software { area, why, .. } = &s.surface else {
            return;
        };
        let player = s.engine.player();
        let mpv = match player.ensure() {
            Ok(mpv) => mpv,
            Err(f) => return fail(s, f.reason),
        };
        // frames are read back into memory, so they cannot stay on a hardware decoder
        player.set_software_surface(true);
        match RenderContext::software(&mpv) {
            Ok(mut ctx) => {
                ctx.set_stats(s.stats.clone());
                hook_updates(&mut ctx, Wake::Software(area.downgrade().into()));
                *s.render.borrow_mut() = Some(ctx);
                let note = format!("The picture is drawn in software: {why}.");
                info!(%note, "video surface ready");
                player.set_surface(true, Some(note));
            }
            Err(e) => fail(s, e),
        }
    }

    /// Records how long it lives, while the statistics are on.
    struct Stopwatch<'a> {
        timing: &'a Timing,
        started: Option<Instant>,
    }

    impl<'a> Stopwatch<'a> {
        fn start(stats: &DisplayStats, timing: &'a Timing) -> Self {
            Self {
                timing,
                started: stats.is_on().then(Instant::now),
            }
        }
    }

    impl Drop for Stopwatch<'_> {
        fn drop(&mut self) {
            if let Some(at) = self.started {
                self.timing.record(at.elapsed());
            }
        }
    }

    fn draw_software(s: &Shared, area: &gtk::DrawingArea, cr: &cairo::Context) {
        let Surface::Software { frame, .. } = &s.surface else {
            return;
        };
        let _timed = Stopwatch::start(&s.stats, &s.stats.video_draw);
        let scale = area.scale_factor().max(1);
        let (w, h) = (
            area.allocated_width() * scale,
            area.allocated_height() * scale,
        );
        // black behind the picture, and while nothing plays
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
        if w <= 0 || h <= 0 {
            return;
        }
        let render = s.render.borrow();
        let Some(ctx) = render.as_ref() else {
            return;
        };
        let mut slot = frame.borrow_mut();
        let resized = slot
            .as_ref()
            .map_or(true, |f| f.width() != w || f.height() != h);
        if resized {
            *slot = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h).ok();
        }
        let Some(surface) = slot.as_mut() else {
            return;
        };
        // This handler also runs whenever something above the picture is redrawn (the controls,
        // say), and drawing a frame in software is real work: libmpv draws only when it has a new
        // frame or the size changed, and every other time the picture from last time is painted.
        if ctx.frame_ready() || resized {
            let stride = surface.stride() as usize;
            // Cairo's RGB24 is blue, green, red, unused in memory: libmpv's "bgr0"
            let drawn = match surface.data() {
                Ok(mut pixels) => ctx.render_software(w as usize, h as usize, stride, &mut pixels),
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = drawn {
                debug!(error = %e, "a frame was not drawn");
                return;
            }
            surface.mark_dirty();
        }
        let _ = cr.save();
        cr.scale(1.0 / f64::from(scale), 1.0 / f64::from(scale));
        if cr.set_source_surface(&*surface, 0.0, 0.0).is_ok() {
            let _ = cr.paint();
        }
        let _ = cr.restore();
    }

    // ---- shutdown ---------------------------------------------------------------------------

    /// Frees the render context (with the area's GL context current, for OpenGL), before libmpv
    /// is destroyed.
    fn release(s: &Shared) {
        if s.render.borrow().is_none() {
            return;
        }
        if let Surface::Gl { area, .. } = &s.surface {
            area.make_current();
        }
        s.render.borrow_mut().take();
        s.engine
            .player()
            .set_surface(false, Some("The video surface is closed.".into()));
        info!("video surface released");
    }

    pub fn detach() {
        SHARED.with(|slot| {
            if let Some(shared) = slot.borrow().as_ref() {
                release(shared);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Forced, Route};

    #[test]
    fn the_picture_goes_through_the_page_unless_something_else_is_asked_for() {
        for nothing in [
            None,
            Some(""),
            Some("  "),
            Some("stream"),
            Some("STREAM"),
            Some("auto"),
            Some("anything else"),
        ] {
            assert_eq!(Route::parse(nothing), Route::Stream, "{nothing:?}");
        }
    }

    #[test]
    fn the_native_surface_is_opt_in_by_name() {
        assert_eq!(Route::parse(Some("native")), Route::Native(None));
        assert_eq!(Route::parse(Some(" Native ")), Route::Native(None));
        assert_eq!(Route::parse(Some("gl")), Route::Native(Some(Forced::Gl)));
        assert_eq!(
            Route::parse(Some("OpenGL")),
            Route::Native(Some(Forced::Gl))
        );
        assert_eq!(
            Route::parse(Some("software")),
            Route::Native(Some(Forced::Software))
        );
        assert_eq!(
            Route::parse(Some("cairo")),
            Route::Native(Some(Forced::Software))
        );
    }

    #[test]
    fn the_picture_can_be_turned_off() {
        for off in ["off", "OFF", "none", "no"] {
            assert_eq!(Route::parse(Some(off)), Route::Off, "{off}");
        }
    }
}
