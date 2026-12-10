//! Event-driven AppKit + Metal backdrop backend for macOS (`arm64` and Intel `x86_64`).
//!
//! Installs a dedicated `NSView` + `CAMetalLayer` below GPUI's `CAMetalLayer` (`NSWindowBelow`),
//! sets GPUI's layer to non-opaque once our backdrop has rendered, and only redraws on
//! wallpaper change or window resize (zero 120 FPS spin loop, ~0% idle CPU/GPU).

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::Result;
use phencord_common::{BackdropConfig, BackdropFit};

use crate::picture::DecodedImage;

const MSL_SOURCE: &str = r#"
#include <metal_stdlib>
using namespace metal;

struct Uniforms {
    float2 viewSize;
    float2 texSize;
    float dim;
    float blur;
    uint fitMode;
    uint _pad;
};

struct VSOut {
    float4 pos [[position]];
    float2 uv;
};

vertex VSOut phencord_vs(uint vid [[vertex_id]]) {
    float2 pos[3] = { float2(-1.0, -1.0), float2(3.0, -1.0), float2(-1.0, 3.0) };
    VSOut o;
    o.pos = float4(pos[vid], 0.0, 1.0);
    o.uv = float2((pos[vid].x + 1.0) * 0.5, 1.0 - (pos[vid].y + 1.0) * 0.5);
    return o;
}

float2 map_uv(float2 uv, float2 viewSize, float2 texSize, uint fitMode) {
    if (fitMode == 2u) return uv;
    float viewAspect = viewSize.x / max(viewSize.y, 1.0);
    float texAspect = texSize.x / max(texSize.y, 1.0);
    float2 scale = float2(1.0, 1.0);
    if (fitMode == 0u) {
        if (viewAspect > texAspect) {
            scale.y = texAspect / viewAspect;
        } else {
            scale.x = viewAspect / texAspect;
        }
    } else {
        if (viewAspect > texAspect) {
            scale.x = viewAspect / texAspect;
        } else {
            scale.y = texAspect / viewAspect;
        }
    }
    return (uv - 0.5) * scale + 0.5;
}

fragment float4 phencord_fs(
    VSOut in [[stage_in]],
    texture2d<float> img [[texture(0)]],
    constant Uniforms& u [[buffer(0)]]
) {
    constexpr sampler s(address::clamp_to_edge, filter::linear);
    float2 uv = map_uv(in.uv, u.viewSize, u.texSize, u.fitMode);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return float4(0.05, 0.05, 0.08, 1.0);
    }

    float4 col;
    if (u.blur <= 0.5) {
        col = img.sample(s, uv);
    } else {
        float2 px = (u.blur / max(u.viewSize, float2(1.0)));
        col = img.sample(s, uv) * 0.25;
        col += img.sample(s, uv + float2( px.x,  0.0)) * 0.125;
        col += img.sample(s, uv + float2(-px.x,  0.0)) * 0.125;
        col += img.sample(s, uv + float2( 0.0,  px.y)) * 0.125;
        col += img.sample(s, uv + float2( 0.0, -px.y)) * 0.125;
        col += img.sample(s, uv + float2( px.x,  px.y) * 0.7) * 0.0625;
        col += img.sample(s, uv + float2(-px.x,  px.y) * 0.7) * 0.0625;
        col += img.sample(s, uv + float2( px.x, -px.y) * 0.7) * 0.0625;
        col += img.sample(s, uv + float2(-px.x, -px.y) * 0.7) * 0.0625;
    }

    float keep = clamp(1.0 - u.dim, 0.0, 1.0);
    return float4(col.rgb * keep, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct Uniforms {
    view_size: [f32; 2],
    tex_size: [f32; 2],
    dim: f32,
    blur: f32,
    fit_mode: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MTLOrigin {
    x: usize,
    y: usize,
    z: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MTLSize {
    width: usize,
    height: usize,
    depth: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MTLRegion {
    origin: MTLOrigin,
    size: MTLSize,
}

type Id = *mut c_void;
type Sel = *mut c_void;

extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    fn MTLCreateSystemDefaultDevice() -> Id;
    static _dispatch_main_q: c_void;
    fn dispatch_sync_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

#[inline]
unsafe fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

#[inline]
unsafe fn cls(name: &CStr) -> Id {
    unsafe { objc_getClass(name.as_ptr()) }
}

#[inline]
unsafe fn msg_send_rect(obj: Id, selector: Sel) -> CGRect {
    #[cfg(target_arch = "aarch64")]
    {
        let f: unsafe extern "C" fn(Id, Sel) -> CGRect =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, selector)
    }
    #[cfg(target_arch = "x86_64")]
    {
        let mut out = CGRect::default();
        let f: unsafe extern "C" fn(*mut CGRect, Id, Sel) =
            std::mem::transmute(objc_msgSend_stret as *const ());
        f(&mut out, obj, selector);
        out
    }
}

macro_rules! msg_send {
    ($obj:expr, $sel:expr => $ret:ty) => {{
        let f: unsafe extern "C" fn(Id, Sel) -> $ret =
            std::mem::transmute(objc_msgSend as *const ());
        f($obj, $sel)
    }};
    ($obj:expr, $sel:expr; $(($arg:expr, $ty:ty)),+ => $ret:ty) => {{
        let f: unsafe extern "C" fn(Id, Sel, $($ty),+) -> $ret =
            std::mem::transmute(objc_msgSend as *const ());
        f($obj, $sel, $($arg),+)
    }};
}

struct AutoreleasePool(*mut c_void);

impl AutoreleasePool {
    #[inline]
    unsafe fn new() -> Self {
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

/// Owns a +1 Objective-C object reference (`alloc`/`new`/`retain`/`Create`) and releases it on drop.
struct OwnedId(Id);

impl OwnedId {
    #[inline]
    fn get(&self) -> Id {
        self.0
    }

    #[inline]
    fn is_null(&self) -> bool {
        self.0.is_null()
    }

    #[inline]
    fn into_raw(mut self) -> Id {
        let ptr = self.0;
        self.0 = ptr::null_mut();
        ptr
    }
}

impl Drop for OwnedId {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { msg_send!(self.0, sel(c"release") => ()) };
            self.0 = ptr::null_mut();
        }
    }
}

fn build_uniforms(w: u32, h: u32, tex_size: (u32, u32), cfg: &BackdropConfig) -> Option<Uniforms> {
    if !cfg.dim.is_finite() || !cfg.blur.is_finite() || !cfg.surface_opacity.is_finite() {
        return None;
    }
    let fit_mode = match cfg.fit {
        BackdropFit::Cover => 0,
        BackdropFit::Contain => 1,
        BackdropFit::Stretch => 2,
    };
    Some(Uniforms {
        view_size: [w as f32, h as f32],
        tex_size: [tex_size.0 as f32, tex_size.1 as f32],
        dim: cfg.dim.clamp(0.0, 1.0),
        blur: cfg.blur.clamp(0.0, 64.0),
        fit_mode,
        _pad: 0,
    })
}

struct SharedJob {
    image: Option<Arc<DecodedImage>>,
    config: BackdropConfig,
    generation: u64,
    enabled: bool,
}

struct WorkerState {
    mu: Mutex<SharedJob>,
    cv: Condvar,
}

static WORKER: OnceLock<Arc<WorkerState>> = OnceLock::new();

fn worker_state() -> Arc<WorkerState> {
    WORKER
        .get_or_init(|| {
            let state = Arc::new(WorkerState {
                mu: Mutex::new(SharedJob {
                    image: None,
                    config: BackdropConfig::default(),
                    generation: 0,
                    enabled: false,
                }),
                cv: Condvar::new(),
            });
            let clone = Arc::clone(&state);
            let _ = std::thread::Builder::new()
                .name("phencord-backdrop-metal".to_owned())
                .spawn(move || render_worker(clone));
            state
        })
        .clone()
}

pub fn update(image: DecodedImage, config: BackdropConfig) -> Result<()> {
    if !config.dim.is_finite() || !config.blur.is_finite() || !config.surface_opacity.is_finite() {
        anyhow::bail!("backdrop config contains non-finite float value");
    }
    let st = worker_state();
    let mut g = st.mu.lock().unwrap_or_else(PoisonError::into_inner);
    g.image = Some(Arc::new(image));
    g.config = config;
    g.enabled = true;
    g.generation = g.generation.wrapping_add(1);
    st.cv.notify_all();
    Ok(())
}

pub fn disable() {
    if let Some(st) = WORKER.get() {
        let mut g = st.mu.lock().unwrap_or_else(PoisonError::into_inner);
        g.enabled = false;
        g.image = None;
        g.generation = g.generation.wrapping_add(1);
        st.cv.notify_all();
    }
    crate::set_drawn(false);
}

struct MetalContext {
    device: Id,
    queue: Id,
    pipeline: Id,
    texture: Id,
    tex_size: (u32, u32),
    uploaded_gen: u64,
}

impl Drop for MetalContext {
    fn drop(&mut self) {
        unsafe {
            let _pool = AutoreleasePool::new();
            for obj in [self.texture, self.pipeline, self.queue, self.device] {
                if !obj.is_null() {
                    msg_send!(obj, sel(c"release") => ());
                }
            }
        }
        self.texture = ptr::null_mut();
        self.pipeline = ptr::null_mut();
        self.queue = ptr::null_mut();
        self.device = ptr::null_mut();
    }
}

unsafe fn init_metal() -> Option<MetalContext> {
    let _pool = unsafe { AutoreleasePool::new() };

    let device = OwnedId(unsafe { MTLCreateSystemDefaultDevice() });
    if device.is_null() {
        log::warn!("backdrop: MTLCreateSystemDefaultDevice returned null");
        return None;
    }

    let queue = OwnedId(unsafe { msg_send!(device.get(), sel(c"newCommandQueue") => Id) });
    if queue.is_null() {
        return None;
    }

    let ns_string_cls = unsafe { cls(c"NSString") };
    let c_src = CString::new(MSL_SOURCE).ok()?;
    let src_ns: Id = unsafe {
        msg_send!(ns_string_cls, sel(c"stringWithUTF8String:"); (c_src.as_ptr(), *const c_char) => Id)
    };
    if src_ns.is_null() {
        return None;
    }

    let mut err: Id = ptr::null_mut();
    let library = OwnedId(unsafe {
        msg_send!(
            device.get(),
            sel(c"newLibraryWithSource:options:error:");
            (src_ns, Id),
            (ptr::null_mut(), Id),
            (&mut err as *mut Id, *mut Id)
            => Id
        )
    });
    if library.is_null() {
        log::error!("backdrop: failed to compile embedded MSL shader");
        return None;
    }

    let vs_name = unsafe {
        msg_send!(ns_string_cls, sel(c"stringWithUTF8String:"); (c"phencord_vs".as_ptr(), *const c_char) => Id)
    };
    let fs_name = unsafe {
        msg_send!(ns_string_cls, sel(c"stringWithUTF8String:"); (c"phencord_fs".as_ptr(), *const c_char) => Id)
    };
    let vs_fn = OwnedId(unsafe { msg_send!(library.get(), sel(c"newFunctionWithName:"); (vs_name, Id) => Id) });
    let fs_fn = OwnedId(unsafe { msg_send!(library.get(), sel(c"newFunctionWithName:"); (fs_name, Id) => Id) });
    if vs_fn.is_null() || fs_fn.is_null() {
        return None;
    }

    let desc_cls = unsafe { cls(c"MTLRenderPipelineDescriptor") };
    let desc = OwnedId(unsafe { msg_send!(desc_cls, sel(c"new") => Id) });
    if desc.is_null() {
        return None;
    }
    unsafe {
        msg_send!(desc.get(), sel(c"setVertexFunction:"); (vs_fn.get(), Id) => ());
        msg_send!(desc.get(), sel(c"setFragmentFunction:"); (fs_fn.get(), Id) => ());
        let attachments: Id = msg_send!(desc.get(), sel(c"colorAttachments") => Id);
        if attachments.is_null() {
            return None;
        }
        let att0: Id = msg_send!(attachments, sel(c"objectAtIndexedSubscript:"); (0usize, usize) => Id);
        if att0.is_null() {
            return None;
        }
        msg_send!(att0, sel(c"setPixelFormat:"); (80usize, usize) => ());
    }

    let mut pipe_err: Id = ptr::null_mut();
    let pipeline = OwnedId(unsafe {
        msg_send!(
            device.get(),
            sel(c"newRenderPipelineStateWithDescriptor:error:");
            (desc.get(), Id),
            (&mut pipe_err as *mut Id, *mut Id)
            => Id
        )
    });
    if pipeline.is_null() {
        log::error!("backdrop: failed to create MTLRenderPipelineState");
        return None;
    }

    // `desc`, `fs_fn`, `vs_fn`, and `library` are released automatically on scope exit.
    Some(MetalContext {
        device: device.into_raw(),
        queue: queue.into_raw(),
        pipeline: pipeline.into_raw(),
        texture: ptr::null_mut(),
        tex_size: (0, 0),
        uploaded_gen: 0,
    })
}

unsafe fn upload_texture(ctx: &mut MetalContext, img: &DecodedImage) -> bool {
    let expected_bytes = (img.width as usize)
        .checked_mul(img.height as usize)
        .and_then(|px| px.checked_mul(4));
    let Some(min_bytes) = expected_bytes else {
        return false;
    };
    if img.width == 0 || img.height == 0 || img.rgba.len() < min_bytes {
        log::warn!(
            "backdrop: rejecting invalid decoded image {}x{} ({} bytes)",
            img.width,
            img.height,
            img.rgba.len()
        );
        return false;
    }
    let Some(bytes_per_row) = (img.width as usize).checked_mul(4) else {
        return false;
    };

    if !ctx.texture.is_null() {
        unsafe { msg_send!(ctx.texture, sel(c"release") => ()) };
        ctx.texture = ptr::null_mut();
    }
    let desc_cls = unsafe { cls(c"MTLTextureDescriptor") };
    let desc: Id = unsafe {
        msg_send!(
            desc_cls,
            sel(c"texture2DDescriptorWithPixelFormat:width:height:mipmapped:");
            (70usize, usize),
            (img.width as usize, usize),
            (img.height as usize, usize),
            (0i8, i8)
            => Id
        )
    };
    if desc.is_null() {
        return false;
    }
    let tex: Id = unsafe { msg_send!(ctx.device, sel(c"newTextureWithDescriptor:"); (desc, Id) => Id) };
    if tex.is_null() {
        return false;
    }

    let region = MTLRegion {
        origin: MTLOrigin { x: 0, y: 0, z: 0 },
        size: MTLSize {
            width: img.width as usize,
            height: img.height as usize,
            depth: 1,
        },
    };
    unsafe {
        msg_send!(
            tex,
            sel(c"replaceRegion:mipmapLevel:withBytes:bytesPerRow:");
            (region, MTLRegion),
            (0usize, usize),
            (img.rgba.as_ptr().cast::<c_void>(), *const c_void),
            (bytes_per_row, usize)
            => ()
        );
    }

    ctx.texture = tex;
    ctx.tex_size = (img.width, img.height);
    true
}

struct WindowProbe {
    device: Id,
    enable: bool,
    /// Retained (+1) `CAMetalLayer` handed back to `render_worker`; caller MUST release.
    layer: Id,
    width_px: u32,
    height_px: u32,
}

extern "C" fn sync_backdrop_view_on_main(raw: *mut c_void) {
    let probe = unsafe { &mut *(raw as *mut WindowProbe) };
    unsafe {
        let _pool = AutoreleasePool::new();
        let ns_app_cls = cls(c"NSApplication");
        let app: Id = msg_send!(ns_app_cls, sel(c"sharedApplication") => Id);
        if app.is_null() {
            return;
        }
        let windows: Id = msg_send!(app, sel(c"windows") => Id);
        if windows.is_null() {
            return;
        }
        let count: usize = msg_send!(windows, sel(c"count") => usize);
        let ns_view_cls = cls(c"NSView");
        let ns_string_cls = cls(c"NSString");
        let metal_layer_cls = cls(c"CAMetalLayer");
        let marker_id: Id = msg_send!(
            ns_string_cls,
            sel(c"stringWithUTF8String:");
            (c"dev.phencord.backdrop".as_ptr(), *const c_char)
            => Id
        );

        for i in 0..count {
            let win: Id = msg_send!(windows, sel(c"objectAtIndex:"); (i, usize) => Id);
            if win.is_null() {
                continue;
            }
            let visible: i8 = msg_send!(win, sel(c"isVisible") => i8);
            if visible == 0 {
                continue;
            }
            let style: usize = msg_send!(win, sel(c"styleMask") => usize);
            if (style & 1) == 0 {
                continue;
            }
            let content: Id = msg_send!(win, sel(c"contentView") => Id);
            if content.is_null() {
                continue;
            }
            let bounds = msg_send_rect(content, sel(c"bounds"));
            let scale: f64 = msg_send!(win, sel(c"backingScaleFactor") => f64);
            let scale = if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            };

            let subviews: Id = msg_send!(content, sel(c"subviews") => Id);
            let sub_cnt: usize = if subviews.is_null() {
                0
            } else {
                msg_send!(subviews, sel(c"count") => usize)
            };

            let mut host_view: Id = ptr::null_mut();
            let mut gpui_layer: Id = ptr::null_mut();
            for j in 0..sub_cnt {
                let sv: Id = msg_send!(subviews, sel(c"objectAtIndex:"); (j, usize) => Id);
                let sv_id: Id = msg_send!(sv, sel(c"identifier") => Id);
                let is_ours: i8 = if !sv_id.is_null() {
                    msg_send!(sv_id, sel(c"isEqualToString:"); (marker_id, Id) => i8)
                } else {
                    0
                };
                if is_ours != 0 {
                    host_view = sv;
                    continue;
                }
                let layer: Id = msg_send!(sv, sel(c"layer") => Id);
                if !layer.is_null() && gpui_layer.is_null() {
                    let is_metal: i8 =
                        msg_send!(layer, sel(c"isKindOfClass:"); (metal_layer_cls, Id) => i8);
                    if is_metal != 0 {
                        gpui_layer = layer;
                    }
                }
            }
            if gpui_layer.is_null() {
                let root_layer: Id = msg_send!(content, sel(c"layer") => Id);
                if !root_layer.is_null() {
                    gpui_layer = root_layer;
                }
            }

            if !probe.enable {
                if !host_view.is_null() {
                    msg_send!(host_view, sel(c"removeFromSuperview") => ());
                }
                if !gpui_layer.is_null() {
                    msg_send!(gpui_layer, sel(c"setOpaque:"); (1i8, i8) => ());
                }
                return;
            }

            if host_view.is_null() {
                let alloc: Id = msg_send!(ns_view_cls, sel(c"alloc") => Id);
                let view = OwnedId(msg_send!(alloc, sel(c"initWithFrame:"); (bounds, CGRect) => Id));
                if view.is_null() {
                    return;
                }
                msg_send!(view.get(), sel(c"setIdentifier:"); (marker_id, Id) => ());
                msg_send!(view.get(), sel(c"setAutoresizingMask:"); (18usize, usize) => ());
                let layer: Id = msg_send!(metal_layer_cls, sel(c"layer") => Id);
                if layer.is_null() {
                    return;
                }
                msg_send!(layer, sel(c"setDevice:"); (probe.device, Id) => ());
                msg_send!(layer, sel(c"setPixelFormat:"); (80usize, usize) => ());
                msg_send!(layer, sel(c"setOpaque:"); (1i8, i8) => ());
                msg_send!(view.get(), sel(c"setLayer:"); (layer, Id) => ());
                msg_send!(view.get(), sel(c"setWantsLayer:"); (1i8, i8) => ());
                msg_send!(
                    content,
                    sel(c"addSubview:positioned:relativeTo:");
                    (view.get(), Id),
                    (-1isize, isize),
                    (ptr::null_mut(), Id)
                    => ()
                );
                host_view = view.get();
                // `content` now retains `view`; drop releases our +1 `alloc`/`init` ownership.
            } else {
                msg_send!(host_view, sel(c"setFrame:"); (bounds, CGRect) => ());
            }

            let layer: Id = msg_send!(host_view, sel(c"layer") => Id);
            if !layer.is_null() {
                let w_px = (bounds.size.width * scale).round().max(1.0) as u32;
                let h_px = (bounds.size.height * scale).round().max(1.0) as u32;
                let drawable_size = CGSize {
                    width: w_px as f64,
                    height: h_px as f64,
                };
                msg_send!(layer, sel(c"setDrawableSize:"); (drawable_size, CGSize) => ());
                msg_send!(layer, sel(c"setContentsScale:"); (scale, f64) => ());
                if !gpui_layer.is_null() {
                    msg_send!(gpui_layer, sel(c"setOpaque:"); (0i8, i8) => ());
                }
                // Retain the layer on the main thread so it stays alive even if Discord closes the window.
                probe.layer = msg_send!(layer, sel(c"retain") => Id);
                probe.width_px = w_px;
                probe.height_px = h_px;
            }
            return;
        }
    }
}

unsafe fn draw_once(ctx: &MetalContext, layer: Id, w: u32, h: u32, cfg: &BackdropConfig) -> bool {
    if layer.is_null() || ctx.texture.is_null() || w == 0 || h == 0 {
        return false;
    }
    let Some(uniforms) = build_uniforms(w, h, ctx.tex_size, cfg) else {
        log::warn!("backdrop: rejecting non-finite uniform values");
        return false;
    };
    let drawable: Id = unsafe { msg_send!(layer, sel(c"nextDrawable") => Id) };
    if drawable.is_null() {
        return false;
    }
    let target_tex: Id = unsafe { msg_send!(drawable, sel(c"texture") => Id) };
    if target_tex.is_null() {
        return false;
    }
    let pass_cls = unsafe { cls(c"MTLRenderPassDescriptor") };
    let pass: Id = unsafe { msg_send!(pass_cls, sel(c"renderPassDescriptor") => Id) };
    if pass.is_null() {
        return false;
    }
    let attachments: Id = unsafe { msg_send!(pass, sel(c"colorAttachments") => Id) };
    if attachments.is_null() {
        return false;
    }
    let att0: Id = unsafe { msg_send!(attachments, sel(c"objectAtIndexedSubscript:"); (0usize, usize) => Id) };
    if att0.is_null() {
        return false;
    }
    unsafe {
        msg_send!(att0, sel(c"setTexture:"); (target_tex, Id) => ());
        msg_send!(att0, sel(c"setLoadAction:"); (0usize, usize) => ());
        msg_send!(att0, sel(c"setStoreAction:"); (1usize, usize) => ());
    }

    let cmd_buf: Id = unsafe { msg_send!(ctx.queue, sel(c"commandBuffer") => Id) };
    if cmd_buf.is_null() {
        return false;
    }
    let enc: Id = unsafe {
        msg_send!(cmd_buf, sel(c"renderCommandEncoderWithDescriptor:"); (pass, Id) => Id)
    };
    if enc.is_null() {
        return false;
    }

    unsafe {
        msg_send!(enc, sel(c"setRenderPipelineState:"); (ctx.pipeline, Id) => ());
        msg_send!(enc, sel(c"setFragmentTexture:atIndex:"); (ctx.texture, Id), (0usize, usize) => ());
        msg_send!(
            enc,
            sel(c"setFragmentBytes:length:atIndex:");
            ((&uniforms as *const Uniforms).cast::<c_void>(), *const c_void),
            (std::mem::size_of::<Uniforms>(), usize),
            (0usize, usize)
            => ()
        );
        msg_send!(
            enc,
            sel(c"drawPrimitives:vertexStart:vertexCount:");
            (3usize, usize),
            (0usize, usize),
            (3usize, usize)
            => ()
        );
        msg_send!(enc, sel(c"endEncoding") => ());
        msg_send!(cmd_buf, sel(c"presentDrawable:"); (drawable, Id) => ());
        msg_send!(cmd_buf, sel(c"commit") => ());
    }
    true
}

fn render_worker(state: Arc<WorkerState>) {
    let Some(mut metal) = (unsafe { init_metal() }) else {
        crate::set_drawn(false);
        return;
    };

    let mut last_size = (0u32, 0u32);
    let mut last_drawn_gen = 0u64;

    loop {
        let _pool = unsafe { AutoreleasePool::new() };

        let (enabled, image, cfg, gen) = {
            let guard = state.mu.lock().unwrap_or_else(PoisonError::into_inner);
            let guard = if guard.generation == last_drawn_gen {
                let wait_dur = if guard.enabled {
                    Duration::from_millis(500)
                } else {
                    Duration::from_secs(60)
                };
                state
                    .cv
                    .wait_timeout(guard, wait_dur)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            } else {
                guard
            };
            (
                guard.enabled,
                guard.image.clone(),
                guard.config.clone(),
                guard.generation,
            )
        };

        let mut probe = WindowProbe {
            device: metal.device,
            enable: enabled,
            layer: ptr::null_mut(),
            width_px: 0,
            height_px: 0,
        };
        unsafe {
            dispatch_sync_f(
                &_dispatch_main_q as *const c_void,
                (&mut probe as *mut WindowProbe).cast(),
                sync_backdrop_view_on_main,
            );
        }
        // Take ownership of the retained CAMetalLayer so it is always released even on early paths.
        let layer_guard = OwnedId(probe.layer);

        if !enabled || image.is_none() {
            crate::set_drawn(false);
            last_drawn_gen = gen;
            last_size = (0, 0);
            drop(layer_guard);
            continue;
        }

        if let Some(ref img) = image {
            if metal.uploaded_gen != gen && unsafe { upload_texture(&mut metal, img) } {
                metal.uploaded_gen = gen;
            }
        }

        let size = (probe.width_px, probe.height_px);
        let needs_draw = !layer_guard.is_null() && (gen != last_drawn_gen || size != last_size);
        if needs_draw && unsafe { draw_once(&metal, layer_guard.get(), size.0, size.1, &cfg) } {
            crate::set_drawn(true);
            last_drawn_gen = gen;
            last_size = size;
        }
        drop(layer_guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metal_shader_compiles_and_uploads_texture_on_gpu() {
        let Some(mut ctx) = (unsafe { init_metal() }) else {
            if std::env::var_os("CI").is_some() {
                // Headless CI macOS VMs may not expose a Metal GPU device.
                return;
            }
            panic!("Metal device and shader pipeline should initialize");
        };
        let _pool = unsafe { AutoreleasePool::new() };
        let img = DecodedImage {
            width: 32,
            height: 32,
            rgba: vec![128u8; 32 * 32 * 4],
        };
        assert!(unsafe { upload_texture(&mut ctx, &img) });
        assert_eq!(ctx.tex_size, (32, 32));

        // Invalid dimensions and truncated buffers must be rejected cleanly.
        let zero = DecodedImage {
            width: 0,
            height: 32,
            rgba: vec![0u8; 128],
        };
        assert!(!unsafe { upload_texture(&mut ctx, &zero) });

        let truncated = DecodedImage {
            width: 32,
            height: 32,
            rgba: vec![0u8; 16],
        };
        assert!(!unsafe { upload_texture(&mut ctx, &truncated) });
    }

    #[test]
    fn uniforms_reject_non_finite_values() {
        let mut cfg = BackdropConfig::default();
        assert!(build_uniforms(100, 100, (32, 32), &cfg).is_some());

        cfg.blur = f32::NAN;
        assert!(build_uniforms(100, 100, (32, 32), &cfg).is_none());

        cfg.blur = 8.0;
        cfg.dim = f32::INFINITY;
        assert!(build_uniforms(100, 100, (32, 32), &cfg).is_none());

        cfg.dim = 0.5;
        cfg.surface_opacity = f32::NEG_INFINITY;
        assert!(build_uniforms(100, 100, (32, 32), &cfg).is_none());
    }
}
