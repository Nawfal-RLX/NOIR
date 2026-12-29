//! libmpv's render API: mpv draws frames into a surface that the application owns.
//!
//! This is how video gets into NOIR's window without a second window and without the
//! `<video>` element: the desktop shell owns a GL area behind the transparent web view and asks
//! mpv to paint into it ([`RenderContext::render_gl`]). The software variant
//! ([`RenderContext::render_software`]) paints into memory; it backs the headless pixel test and
//! is the way out on a machine whose OpenGL does not work.
//!
//! # Threads and timing
//!
//! The render calls run on the thread that owns the surface, which in the desktop shell is the
//! window toolkit's main thread: the same thread that paints the web view, handles the pointer and
//! runs every timer. By default libmpv makes `mpv_render_context_render` *wait for the frame's
//! display time* (up to `video-timing-offset`, 50 ms, which is more than a whole frame of a 24 fps
//! film). On that thread this means the window sleeps inside the render call for most of every
//! frame, so anything else that needs the thread (the controls above the picture repainting, say)
//! waits for it, and a frame that is late because of that is a visible stutter.
//! [`RenderContext`] therefore never lets the render call wait: the shell sets libmpv's
//! `video-timing-offset` to 0, so the update callback fires at the frame's display time, and the
//! render call is made with `BLOCK_FOR_TARGET_TIME` off, so it returns as soon as the frame is
//! drawn. Display-synchronised video modes (`video-sync=display-*`) would additionally need
//! `mpv_render_context_report_swap` with real swap times, which the toolkit does not provide; NOIR
//! does not use them.

use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use super::diagnostics::DisplayStats;
use super::ffi::{
    Api, GetProcAddress, OpenglFbo, OpenglInitParams, RenderParam, UpdateCallback, RENDER_API_TYPE,
    RENDER_BLOCK_FOR_TARGET_TIME, RENDER_FLIP_Y, RENDER_OPENGL_FBO, RENDER_OPENGL_INIT_PARAMS,
    RENDER_SW_FORMAT, RENDER_SW_POINTER, RENDER_SW_SIZE, RENDER_SW_STRIDE, RENDER_WL_DISPLAY,
    RENDER_X11_DISPLAY, UPDATE_FRAME,
};
use super::mpv::Mpv;

type UpdateFn = Box<dyn Fn() + Send + Sync>;

/// Pixel layout of [`RenderContext::render_software`] output: bytes are blue, green, red and an
/// unused fourth byte (what Cairo calls `RGB24` on little-endian machines).
pub const SOFTWARE_FORMAT: &str = "bgr0";

/// The other layout: red, green, blue and an unused fourth byte. It is what a web page's WebGL
/// texture and canvas `ImageData` read, so the frames of the page-drawn picture (see `stream`) need
/// no reordering on either side.
pub const SOFTWARE_FORMAT_RGB: &str = "rgb0";

/// The window system's connection, which libmpv wants for hardware decoding on some systems
/// (VA-API and VDPAU on X11 need the X display to share frames with OpenGL; Wayland needs its
/// display for the same reason). The pointer must stay valid for as long as the context lives.
#[derive(Clone, Copy, Debug, Default)]
pub enum NativeDisplay {
    #[default]
    Unknown,
    X11(*mut c_void),
    Wayland(*mut c_void),
}

/// A render context bound to one [`Mpv`] core. It lives on the thread that owns the surface.
///
/// For OpenGL contexts every method, including `drop`, must run with the GL context that was
/// current at creation made current again.
pub struct RenderContext {
    api: Arc<Api>,
    ctx: *mut c_void,
    alive: Arc<AtomicBool>,
    callback: Option<Box<UpdateFn>>,
    software: bool,
    stats: Option<Arc<DisplayStats>>,
}

impl RenderContext {
    /// An OpenGL render context. `get_proc_address` resolves GL functions for the current context.
    pub fn opengl(
        mpv: &Mpv,
        get_proc_address: GetProcAddress,
        user: *mut c_void,
        display: NativeDisplay,
    ) -> Result<Self, String> {
        let kind = CString::new("opengl").expect("no NUL");
        let mut init = OpenglInitParams {
            get_proc_address: Some(get_proc_address),
            get_proc_address_ctx: user,
        };
        let mut params = vec![
            RenderParam {
                kind: RENDER_API_TYPE,
                data: kind.as_ptr() as *mut c_void,
            },
            RenderParam {
                kind: RENDER_OPENGL_INIT_PARAMS,
                data: ptr::addr_of_mut!(init).cast(),
            },
        ];
        match display {
            NativeDisplay::X11(d) if !d.is_null() => params.push(RenderParam {
                kind: RENDER_X11_DISPLAY,
                data: d,
            }),
            NativeDisplay::Wayland(d) if !d.is_null() => params.push(RenderParam {
                kind: RENDER_WL_DISPLAY,
                data: d,
            }),
            _ => {}
        }
        params.push(RenderParam {
            kind: 0,
            data: ptr::null_mut(),
        });
        Self::create(mpv, &mut params, false)
    }

    /// A software render context (frames are drawn into memory).
    pub fn software(mpv: &Mpv) -> Result<Self, String> {
        let kind = CString::new("sw").expect("no NUL");
        let mut params = [
            RenderParam {
                kind: RENDER_API_TYPE,
                data: kind.as_ptr() as *mut c_void,
            },
            RenderParam {
                kind: 0,
                data: ptr::null_mut(),
            },
        ];
        Self::create(mpv, &mut params, true)
    }

    fn create(mpv: &Mpv, params: &mut [RenderParam], software: bool) -> Result<Self, String> {
        let api = mpv.api().clone();
        let render = api
            .render
            .as_ref()
            .ok_or("this libmpv build has no render API (libmpv is older than 0.29)")?;
        let mut ctx: *mut c_void = ptr::null_mut();
        // SAFETY: `params` ends with the required terminating entry and everything it points at
        // outlives the call; the handle is live because `mpv` is borrowed.
        let rc = unsafe { (render.create)(&mut ctx, mpv.raw(), params.as_mut_ptr()) };
        if rc < 0 || ctx.is_null() {
            return Err(format!(
                "libmpv could not create a render context: {}",
                api.error_text(rc)
            ));
        }
        let alive = mpv.render_flag();
        alive.store(true, Ordering::Release);
        Ok(Self {
            api,
            ctx,
            alive,
            callback: None,
            software,
            stats: None,
        })
    }

    pub fn is_software(&self) -> bool {
        self.software
    }

    /// Lets the context report how long libmpv takes to draw a frame (while the statistics are on).
    pub fn set_stats(&mut self, stats: Arc<DisplayStats>) {
        self.stats = Some(stats);
    }

    /// `on_frame` runs on an mpv thread whenever a new frame can be drawn. It must only schedule
    /// the drawing (queue a redraw) and never call back into mpv.
    pub fn on_update(&mut self, on_frame: impl Fn() + Send + Sync + 'static) {
        unsafe extern "C" fn trampoline(ctx: *mut c_void) {
            // SAFETY: `ctx` is the boxed closure registered below, alive until the context is freed.
            let f = unsafe { &*(ctx as *const UpdateFn) };
            f();
        }
        let boxed: Box<UpdateFn> = Box::new(Box::new(on_frame));
        let data: *mut c_void = ptr::addr_of!(*boxed).cast_mut().cast();
        if let Some(render) = self.api.render.as_ref() {
            let cb: UpdateCallback = trampoline;
            // SAFETY: the context is live; `boxed` is stored in `self` and freed after the context.
            unsafe { (render.set_update_callback)(self.ctx, Some(cb), data) };
        }
        self.callback = Some(boxed);
    }

    /// True when a new frame is ready to be drawn.
    pub fn frame_ready(&self) -> bool {
        match self.api.render.as_ref() {
            Some(render) => {
                // SAFETY: the context is live.
                let flags = unsafe { (render.update)(self.ctx) };
                flags & UPDATE_FRAME != 0
            }
            None => false,
        }
    }

    /// Draws the current frame into framebuffer `fbo` of `width` x `height` pixels.
    pub fn render_gl(&self, fbo: i32, width: i32, height: i32, flip_y: bool) -> Result<(), String> {
        let mut target = OpenglFbo {
            fbo,
            w: width,
            h: height,
            internal_format: 0,
        };
        let mut flip: c_int = c_int::from(flip_y);
        let mut block: c_int = 0;
        let mut params = [
            RenderParam {
                kind: RENDER_OPENGL_FBO,
                data: ptr::addr_of_mut!(target).cast(),
            },
            RenderParam {
                kind: RENDER_FLIP_Y,
                data: ptr::addr_of_mut!(flip).cast(),
            },
            // never wait for the frame's display time on the window's thread (see the module docs)
            RenderParam {
                kind: RENDER_BLOCK_FOR_TARGET_TIME,
                data: ptr::addr_of_mut!(block).cast(),
            },
            RenderParam {
                kind: 0,
                data: ptr::null_mut(),
            },
        ];
        self.render(&mut params)
    }

    /// Draws the current frame into `pixels` ([`SOFTWARE_FORMAT`], `stride` bytes per row).
    pub fn render_software(
        &self,
        width: usize,
        height: usize,
        stride: usize,
        pixels: &mut [u8],
    ) -> Result<(), String> {
        self.render_software_as(SOFTWARE_FORMAT, width, height, stride, pixels)
    }

    /// Draws the current frame into `pixels` in the layout `format` names (`bgr0` or `rgb0`: four
    /// bytes per pixel, the last one unused), `stride` bytes per row.
    pub fn render_software_as(
        &self,
        format: &str,
        width: usize,
        height: usize,
        stride: usize,
        pixels: &mut [u8],
    ) -> Result<(), String> {
        if width == 0 || height == 0 || stride < width * 4 || pixels.len() < stride * height {
            return Err("the picture buffer is too small for the requested size".into());
        }
        let mut size: [c_int; 2] = [width as c_int, height as c_int];
        let format = CString::new(format).map_err(|_| "the pixel format has a NUL byte")?;
        let mut stride_param: usize = stride;
        let mut block: c_int = 0;
        let mut params = [
            RenderParam {
                kind: RENDER_SW_SIZE,
                data: size.as_mut_ptr().cast(),
            },
            RenderParam {
                kind: RENDER_SW_FORMAT,
                data: format.as_ptr() as *mut c_char as *mut c_void,
            },
            RenderParam {
                kind: RENDER_SW_STRIDE,
                data: ptr::addr_of_mut!(stride_param).cast(),
            },
            RenderParam {
                kind: RENDER_SW_POINTER,
                data: pixels.as_mut_ptr().cast(),
            },
            RenderParam {
                kind: RENDER_BLOCK_FOR_TARGET_TIME,
                data: ptr::addr_of_mut!(block).cast(),
            },
            RenderParam {
                kind: 0,
                data: ptr::null_mut(),
            },
        ];
        self.render(&mut params)
    }

    fn render(&self, params: &mut [RenderParam]) -> Result<(), String> {
        let render = self.api.render.as_ref().ok_or("no render API")?;
        let started = self
            .stats
            .as_ref()
            .filter(|s| s.is_on())
            .map(|_| Instant::now());
        // SAFETY: the context is live; `params` is terminated and its targets outlive the call.
        let rc = unsafe { (render.render)(self.ctx, params.as_mut_ptr()) };
        if let (Some(stats), Some(started)) = (&self.stats, started) {
            stats.render.record(started.elapsed());
        }
        if rc < 0 {
            Err(format!(
                "mpv could not draw the frame: {}",
                self.api.error_text(rc)
            ))
        } else {
            Ok(())
        }
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        if let Some(render) = self.api.render.as_ref() {
            // SAFETY: the context is live until `free`; clearing the callback first guarantees
            // mpv no longer touches the closure that is dropped with `self.callback`.
            unsafe {
                (render.set_update_callback)(self.ctx, None, ptr::null_mut());
                (render.free)(self.ctx);
            }
        }
        self.alive.store(false, Ordering::Release);
    }
}
