//! Live `ManaTheme` detour (`mana_gpui::theme::active_theme` & `App::global::<ManaTheme>`).
//!
//! Publishes immutable heap-allocated theme snapshots through a single release/acquire
//! `AtomicPtr<FastEntry>` fast path so live `&ManaTheme` references held by Discord/GPUI
//! are never overwritten in place across reloads or threads.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use phencord_hook::InlineHook;
use phencord_sigscan::ManaThemeSigs;
use phencord_themes::ThemeEngine;

const MAX_SEM_BYTES: usize = 0x4000;
const MAX_THEME_BYTES: usize = 0x400;
const MAX_CACHE_ENTRIES: usize = 64;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Align16([u8; 16]);

struct FastEntry {
    orig_theme: usize,
    orig_sem: usize,
    gen: u64,
    theme_ptr: *const u8,
}

// `FastEntry` is immutable once published via `Box::leak` and points only to
// immutable process-lifetime buffers (or Discord's original static/managed theme).
unsafe impl Send for FastEntry {}
unsafe impl Sync for FastEntry {}

type ThemeAccessorFn = unsafe extern "C" fn(*const c_void) -> *const u8;

static ORIG_ACTIVE_THEME: AtomicUsize = AtomicUsize::new(0);
static ORIG_GLOBAL_THEME: AtomicUsize = AtomicUsize::new(0);

static SEM_BYTES: AtomicUsize = AtomicUsize::new(0xbb4);
static THEME_BYTES: AtomicUsize = AtomicUsize::new(0x180);

/// `0` means passthrough (default unmodified Discord theme). Non-zero increments on every reload.
static GEN_SEQ: AtomicU64 = AtomicU64::new(1);
static WANT_GEN: AtomicU64 = AtomicU64::new(0);
static BACKDROP_OPACITY_BITS: AtomicU32 = AtomicU32::new(0);

// Single atomic pointer fast path: published with `Release`, read with `Acquire` -> no torn reads.
static FAST_ENTRY: AtomicPtr<FastEntry> = AtomicPtr::new(ptr::null_mut());

type SnapshotMap = HashMap<(usize, usize, u64), &'static FastEntry>;

// Immutable snapshot cache keyed by `(orig_theme, orig_sem, want_gen)`.
static SNAPSHOT_CACHE: LazyLock<Mutex<SnapshotMap>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

// ---------------------------------------------------------------------------
// Live Discord `ManaTheme` palette snapshot for native GPUI widgets & modals
// ---------------------------------------------------------------------------

pub type Hsla = [f32; 4];

/// Resolved GPUI HSLA colors matching Discord's currently active theme
/// (Onyx, Dark, Ash, Light, Nitro Client Themes, or custom `.theme.css`).
#[derive(Clone, Copy, Debug)]
pub struct LivePalette {
    pub text_primary: Hsla,
    pub text_strong: Hsla,
    pub text_muted: Hsla,
    pub text_link: Hsla,
    pub text_error: Hsla,
    pub card_bg: Hsla,
    pub card_bg_subtle: Hsla,
    pub input_bg: Hsla,
    pub modal_bg: Hsla,
    pub modal_footer_bg: Hsla,
    pub scrim_bg: Hsla,
    pub card_border: Hsla,
    pub modal_border: Hsla,
    pub divider: Hsla,
    pub warn_bg: Hsla,
    pub warn_border: Hsla,
}

impl Default for LivePalette {
    fn default() -> Self {
        // Neutral dark Onyx fallback used only before the first `active_theme` observation.
        Self {
            text_primary: [0.0, 0.0, 0.94, 1.0],
            text_strong: [0.0, 0.0, 0.98, 1.0],
            text_muted: [0.0, 0.0, 0.65, 1.0],
            text_link: [0.585, 0.88, 0.64, 1.0],
            text_error: [0.0, 0.82, 0.66, 1.0],
            card_bg: [0.0, 0.0, 0.07, 1.0],
            card_bg_subtle: [0.0, 0.0, 0.04, 1.0],
            input_bg: [0.0, 0.0, 0.03, 1.0],
            modal_bg: [0.0, 0.0, 0.08, 1.0],
            modal_footer_bg: [0.0, 0.0, 0.05, 1.0],
            scrim_bg: [0.0, 0.0, 0.0, 0.72],
            card_border: [0.0, 0.0, 1.0, 0.10],
            modal_border: [0.0, 0.0, 1.0, 0.14],
            divider: [0.0, 0.0, 1.0, 0.09],
            warn_bg: [0.105, 0.85, 0.50, 0.08],
            warn_border: [0.105, 0.82, 0.48, 0.52],
        }
    }
}

const PAL_SLOTS: usize = 16;
const PAL_TEXT_PRIMARY: usize = 0;
const PAL_TEXT_STRONG: usize = 1;
const PAL_TEXT_MUTED: usize = 2;
const PAL_TEXT_LINK: usize = 3;
const PAL_TEXT_ERROR: usize = 4;
const PAL_CARD_BG: usize = 5;
const PAL_CARD_SUBTLE: usize = 6;
const PAL_INPUT_BG: usize = 7;
const PAL_MODAL_BG: usize = 8;
const PAL_MODAL_FOOTER_BG: usize = 9;
const PAL_SCRIM_BG: usize = 10;
const PAL_CARD_BORDER: usize = 11;
const PAL_MODAL_BORDER: usize = 12;
const PAL_DIVIDER: usize = 13;
const PAL_WARN_BG: usize = 14;
const PAL_WARN_BORDER: usize = 15;

const PAL_CANDIDATES: [&[&str]; PAL_SLOTS] = [
    &["text-default", "text-strong"],
    &["text-strong", "text-default"],
    &["text-muted", "text-subtle"],
    &["text-link"],
    &["text-feedback-critical"],
    &[
        "card-background-default",
        "background-surface-high",
        "background-base-lower",
        "background-secondary",
    ],
    &[
        "background-mod-subtle",
        "background-base-lowest",
        "background-tertiary",
    ],
    &[
        "input-background",
        "background-base-lowest",
        "background-base-lower",
        "background-tertiary",
    ],
    &[
        "modal-background",
        "background-surface-high",
        "background-base-low",
        "background-primary",
    ],
    &[
        "modal-footer-background",
        "background-surface-higher",
        "background-base-lower",
        "background-secondary",
    ],
    &["background-scrim", "backdrop-lightbox"],
    &["border-subtle", "border-muted", "border-normal"],
    &["border-normal", "border-strong", "border-subtle"],
    &["border-subtle", "border-muted", "border-normal"],
    &["background-feedback-mod-warning", "background-feedback-warning"],
    &["inlinenotice-border-warning", "border-feedback-warning"],
];

static PALETTE_OFFSETS: OnceLock<[Option<usize>; PAL_SLOTS]> = OnceLock::new();
static PALETTE_RGBA: [AtomicU32; PAL_SLOTS] = [const { AtomicU32::new(0) }; PAL_SLOTS];
static LAST_PALETTE_SEM: AtomicUsize = AtomicUsize::new(0);
static LAST_PALETTE_GEN: AtomicU64 = AtomicU64::new(u64::MAX);

fn init_palette_offsets(sem_bytes: usize) {
    let eng = ThemeEngine::global();
    let mut offsets = [None; PAL_SLOTS];
    let mut resolved = 0usize;
    for (slot, names) in PAL_CANDIDATES.iter().enumerate() {
        for &name in *names {
            if let Some(off) = eng.token_offset(name) {
                if off + 4 <= sem_bytes {
                    offsets[slot] = Some(off);
                    resolved += 1;
                    break;
                }
            }
        }
    }
    let _ = PALETTE_OFFSETS.set(offsets);
    log::info!("mana_theme: resolved {resolved}/{PAL_SLOTS} live UI palette token offsets");
}

#[inline]
unsafe fn maybe_capture_live_palette(sem_ptr: *const u8, want_gen: u64) {
    let addr = sem_ptr as usize;
    if addr < 0x10000 {
        return;
    }
    if LAST_PALETTE_SEM.load(Ordering::Relaxed) == addr
        && LAST_PALETTE_GEN.load(Ordering::Relaxed) == want_gen
    {
        return;
    }
    let Some(offsets) = PALETTE_OFFSETS.get() else {
        return;
    };
    let sem_bytes = SEM_BYTES.load(Ordering::Acquire).min(MAX_SEM_BYTES);
    for (slot, &opt_off) in offsets.iter().enumerate() {
        if let Some(off) = opt_off {
            if off + 4 <= sem_bytes {
                let val = unsafe { sem_ptr.add(off).cast::<u32>().read_unaligned() };
                PALETTE_RGBA[slot].store(val, Ordering::Relaxed);
            }
        }
    }
    LAST_PALETTE_SEM.store(addr, Ordering::Relaxed);
    LAST_PALETTE_GEN.store(want_gen, Ordering::Release);
    log::debug!(
        "mana_theme: captured live UI palette (modal={:#010x}, card={:#010x}, text={:#010x}, border={:#010x})",
        PALETTE_RGBA[PAL_MODAL_BG].load(Ordering::Relaxed),
        PALETTE_RGBA[PAL_CARD_BG].load(Ordering::Relaxed),
        PALETTE_RGBA[PAL_TEXT_PRIMARY].load(Ordering::Relaxed),
        PALETTE_RGBA[PAL_MODAL_BORDER].load(Ordering::Relaxed),
    );
}

/// Converts Discord Phoenix's packed `0xRRGGBBAA` color into GPUI `Hsla` (`[h, s, l, a]` in `0.0..=1.0`).
pub fn rgba_u32_to_hsla(rgba: u32) -> Hsla {
    let r = ((rgba >> 24) & 0xff) as f32 / 255.0;
    let g = ((rgba >> 16) & 0xff) as f32 / 255.0;
    let b = ((rgba >> 8) & 0xff) as f32 / 255.0;
    let a = (rgba & 0xff) as f32 / 255.0;

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;

    if d <= 1e-6 {
        return [0.0, 0.0, l, a];
    }

    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let h_raw = if (max - r).abs() <= 1e-6 {
        ((g - b) / d) + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= 1e-6 {
        ((b - r) / d) + 2.0
    } else {
        ((r - g) / d) + 4.0
    };
    let h = (h_raw / 6.0).rem_euclid(1.0);
    [h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0), a]
}

fn slot_hsla(slot: usize, fallback: Hsla) -> Hsla {
    let raw = PALETTE_RGBA[slot].load(Ordering::Relaxed);
    if raw == 0 || (raw & 0xff) == 0 {
        fallback
    } else {
        rgba_u32_to_hsla(raw)
    }
}

/// Returns the live GPUI palette matching Discord's currently active theme.
pub fn live_palette() -> LivePalette {
    let def = LivePalette::default();
    let mut modal_bg = slot_hsla(PAL_MODAL_BG, def.modal_bg);
    // Keep floating modal legible over dimmed Settings even if a surface token is semi-transparent.
    if modal_bg[3] < 0.94 {
        modal_bg[3] = 0.98;
    }
    let mut modal_footer_bg = slot_hsla(PAL_MODAL_FOOTER_BG, modal_bg);
    if modal_footer_bg[3] < 0.94 {
        modal_footer_bg[3] = 0.98;
    }
    let scrim_raw = PALETTE_RGBA[PAL_SCRIM_BG].load(Ordering::Relaxed);
    let scrim_bg = if scrim_raw != 0 {
        let mut s = rgba_u32_to_hsla(scrim_raw);
        if s[3] < 0.45 || s[3] > 0.90 {
            s[3] = 0.72;
        }
        s
    } else {
        def.scrim_bg
    };

    let mut card_bg = slot_hsla(PAL_CARD_BG, def.card_bg);
    // On pitch-black Onyx (`#0a0a0c`), match Vencord's charcoal card elevation (`#111214`)
    // without touching Light or Ash themes.
    if card_bg[2] < 0.068 {
        card_bg[2] = 0.068;
    }

    let mut card_border = slot_hsla(PAL_CARD_BORDER, def.card_border);
    if card_bg[2] < 0.25 && card_border[3] > 0.11 {
        card_border[3] = 0.095;
    }

    let mut text_muted = slot_hsla(PAL_TEXT_MUTED, def.text_muted);
    if card_bg[2] < 0.25 && text_muted[2] < 0.68 {
        text_muted[2] = 0.69;
    }

    // Match Vencord's warm copper-amber Warning card hue & translucent wash across themes.
    let mut warn_bg = slot_hsla(PAL_WARN_BG, def.warn_bg);
    warn_bg[0] = 0.082;
    warn_bg[1] = warn_bg[1].clamp(0.65, 0.80);
    warn_bg[2] = 0.48;
    warn_bg[3] = 0.085;

    let mut warn_border = slot_hsla(PAL_WARN_BORDER, def.warn_border);
    warn_border[0] = 0.082;
    warn_border[1] = warn_border[1].clamp(0.62, 0.78);
    warn_border[2] = 0.48;
    warn_border[3] = 0.54;

    LivePalette {
        text_primary: slot_hsla(PAL_TEXT_PRIMARY, def.text_primary),
        text_strong: slot_hsla(PAL_TEXT_STRONG, def.text_strong),
        text_muted,
        text_link: slot_hsla(PAL_TEXT_LINK, def.text_link),
        text_error: slot_hsla(PAL_TEXT_ERROR, def.text_error),
        card_bg,
        card_bg_subtle: slot_hsla(PAL_CARD_SUBTLE, def.card_bg_subtle),
        input_bg: slot_hsla(PAL_INPUT_BG, def.input_bg),
        modal_bg,
        modal_footer_bg,
        scrim_bg,
        card_border,
        modal_border: slot_hsla(PAL_MODAL_BORDER, def.modal_border),
        divider: slot_hsla(PAL_DIVIDER, def.divider),
        warn_bg,
        warn_border,
    }
}

/// Installs live `ManaTheme` detours synchronously at startup (before Discord UI threads start).
pub unsafe fn install(base_live: usize, sigs: &ManaThemeSigs) -> Result<String, String> {
    let ok = unsafe { ThemeEngine::global().bind_and_selftest(base_live, sigs) };
    if !ok {
        return Err("SemanticColors::get_mut self-test failed".to_owned());
    }

    let sem_bytes = sigs.semantic_table_bytes;
    let theme_bytes = sigs.mana_theme_bytes;
    if sem_bytes == 0 || sem_bytes > MAX_SEM_BYTES {
        return Err(format!("unexpected SemanticColors size {sem_bytes:#x}"));
    }
    if !(0x20..=MAX_THEME_BYTES).contains(&theme_bytes) {
        return Err(format!("unexpected ManaTheme size {theme_bytes:#x}"));
    }
    SEM_BYTES.store(sem_bytes, Ordering::Release);
    THEME_BYTES.store(theme_bytes, Ordering::Release);
    init_palette_offsets(sem_bytes);

    let mut hooked = 0usize;
    if let Some(rva) = sigs.active_theme_rva {
        let addr = base_live.wrapping_add(rva as usize);
        match unsafe {
            InlineHook::attach_into(
                addr,
                active_theme_detour as *const () as usize,
                &ORIG_ACTIVE_THEME,
            )
        } {
            Ok(h) => {
                let _ = h.leak();
                hooked += 1;
                log::info!(
                    "mana_theme: hooked active_theme @ {rva:#x} (theme={theme_bytes:#x}, table={sem_bytes:#x})"
                );
            }
            Err(e) => log::warn!("mana_theme: active_theme hook failed: {e}"),
        }
    }

    if let Some(rva) = sigs.global_theme_rva {
        if Some(rva) != sigs.active_theme_rva {
            let addr = base_live.wrapping_add(rva as usize);
            match unsafe {
                InlineHook::attach_into(
                    addr,
                    global_theme_detour as *const () as usize,
                    &ORIG_GLOBAL_THEME,
                )
            } {
                Ok(h) => {
                    let _ = h.leak();
                    hooked += 1;
                    log::info!("mana_theme: hooked App::global::<ManaTheme> @ {rva:#x}");
                }
                Err(e) => log::warn!("mana_theme: global_theme hook skipped: {e}"),
            }
        }
    }

    if hooked == 0 {
        return Err("no ManaTheme accessor RVA hooked".to_owned());
    }

    Ok(format!(
        "{hooked} live accessor(s) hooked (theme={theme_bytes:#x}, table={sem_bytes:#x})"
    ))
}

/// Signals the live `ManaTheme` detour to rebuild or pass through based on current theme & backdrop state.
pub fn notify_config_changed(backdrop_enabled: bool, surface_opacity: f32) {
    let drawn = ThemeEngine::global().is_backdrop_drawn();
    let use_backdrop_alpha = backdrop_enabled && drawn;
    if use_backdrop_alpha {
        BACKDROP_OPACITY_BITS.store(surface_opacity.to_bits(), Ordering::Release);
    } else {
        BACKDROP_OPACITY_BITS.store(0, Ordering::Release);
    }

    if ThemeEngine::global().has_active_tokens() || use_backdrop_alpha {
        let next = GEN_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let gen = if next == 0 { 1 } else { next };
        WANT_GEN.store(gen, Ordering::Release);
    } else {
        WANT_GEN.store(0, Ordering::Release);
    }
}

#[inline]
unsafe fn resolve_semantic_ptr(orig_theme: *const u8) -> Option<*const u8> {
    let tag = unsafe { orig_theme.add(0x10).cast::<usize>().read_unaligned() };
    let ptr = unsafe { orig_theme.add(0x18).cast::<usize>().read_unaligned() };
    if ptr < 0x10000 {
        return None;
    }
    let sem_addr = match tag {
        0 => ptr,
        1 => ptr.wrapping_add(0x40),
        2 => ptr.wrapping_add(0x10),
        _ => return None,
    };
    Some(sem_addr as *const u8)
}

#[inline]
unsafe fn intercept_theme(orig_theme: *const u8) -> *const u8 {
    if orig_theme.is_null() {
        return orig_theme;
    }

    let Some(orig_sem) = (unsafe { resolve_semantic_ptr(orig_theme) }) else {
        return orig_theme;
    };

    let want_gen = WANT_GEN.load(Ordering::Acquire);
    if want_gen == 0 {
        // Passthrough mode (native Onyx/Dark/Ash/Light/Nitro theme): lock-free snapshot on theme change.
        unsafe { maybe_capture_live_palette(orig_sem, 0) };
        return orig_theme;
    }

    // Lock-free hot path: single Acquire pointer load to an immutable `FastEntry`.
    let fast_ptr = FAST_ENTRY.load(Ordering::Acquire);
    if !fast_ptr.is_null() {
        let entry = unsafe { &*fast_ptr };
        if entry.gen == want_gen
            && entry.orig_theme == orig_theme as usize
            && entry.orig_sem == orig_sem as usize
        {
            return entry.theme_ptr;
        }
    }

    // Slow path: reuse cached immutable snapshot or allocate a brand-new immutable snapshot.
    let key = (orig_theme as usize, orig_sem as usize, want_gen);
    let mut cache = SNAPSHOT_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(&entry) = cache.get(&key) {
        FAST_ENTRY.store(ptr::from_ref(entry).cast_mut(), Ordering::Release);
        return entry.theme_ptr;
    }

    if cache.len() >= MAX_CACHE_ENTRIES {
        // Drop stale map keys only; previously leaked snapshots stay immutable & valid forever.
        cache.retain(|k, _| k.2 == want_gen);
    }

    let sem_bytes = SEM_BYTES.load(Ordering::Acquire).min(MAX_SEM_BYTES);
    let theme_bytes = THEME_BYTES.load(Ordering::Acquire).min(MAX_THEME_BYTES);

    let mut sem_buf = vec![Align16([0u8; 16]); sem_bytes.div_ceil(16)].into_boxed_slice();
    let sem_dst = sem_buf.as_mut_ptr().cast::<u8>();

    unsafe {
        ptr::copy_nonoverlapping(orig_sem, sem_dst, sem_bytes);
    }

    let op_bits = BACKDROP_OPACITY_BITS.load(Ordering::Acquire);
    let backdrop_op = if op_bits != 0 {
        Some(f32::from_bits(op_bits))
    } else {
        None
    };

    let applied = unsafe { ThemeEngine::global().apply_to_semantic_table(sem_dst, backdrop_op) };
    if applied == 0 {
        // `sem_buf` drops cleanly here; no allocation is leaked on passthrough.
        unsafe { maybe_capture_live_palette(orig_sem, 0) };
        let entry: &'static FastEntry = Box::leak(Box::new(FastEntry {
            orig_theme: orig_theme as usize,
            orig_sem: orig_sem as usize,
            gen: want_gen,
            theme_ptr: orig_theme,
        }));
        cache.insert(key, entry);
        FAST_ENTRY.store(ptr::from_ref(entry).cast_mut(), Ordering::Release);
        return orig_theme;
    }

    let sem_leaked: &'static mut [Align16] = Box::leak(sem_buf);
    let sem_ptr = sem_leaked.as_ptr().cast::<u8>();
    unsafe { maybe_capture_live_palette(sem_ptr, want_gen) };

    let mut theme_buf = vec![Align16([0u8; 16]); theme_bytes.div_ceil(16)].into_boxed_slice();
    let theme_dst = theme_buf.as_mut_ptr().cast::<u8>();
    unsafe {
        ptr::copy_nonoverlapping(orig_theme, theme_dst, theme_bytes);
        // Tag `0` = static `&'static SemanticColors` (never dropped by Discord).
        theme_dst.add(0x10).cast::<usize>().write_unaligned(0usize);
        theme_dst
            .add(0x18)
            .cast::<usize>()
            .write_unaligned(sem_ptr as usize);
    }
    let theme_leaked: &'static mut [Align16] = Box::leak(theme_buf);
    let theme_ptr = theme_leaked.as_ptr().cast::<u8>();

    let entry: &'static FastEntry = Box::leak(Box::new(FastEntry {
        orig_theme: orig_theme as usize,
        orig_sem: orig_sem as usize,
        gen: want_gen,
        theme_ptr,
    }));
    cache.insert(key, entry);
    FAST_ENTRY.store(ptr::from_ref(entry).cast_mut(), Ordering::Release);

    log::info!(
        "mana_theme: applied {applied} semantic color override(s) (gen={want_gen}, cached={}, backdrop_op={backdrop_op:?})",
        cache.len()
    );
    theme_ptr
}

unsafe extern "C" fn active_theme_detour(app: *const c_void) -> *const u8 {
    #[cfg(target_os = "windows")]
    if crate::native_input::needs_ui_attach() {
        crate::native_input::ensure_ui_thread_hook();
    }
    let tramp = ORIG_ACTIVE_THEME.load(Ordering::Acquire);
    if tramp == 0 {
        return ptr::null();
    }
    let orig = unsafe { std::mem::transmute::<usize, ThemeAccessorFn>(tramp) };
    let theme = unsafe { orig(app) };
    std::panic::catch_unwind(|| unsafe { intercept_theme(theme) }).unwrap_or(theme)
}

unsafe extern "C" fn global_theme_detour(app: *const c_void) -> *const u8 {
    #[cfg(target_os = "windows")]
    if crate::native_input::needs_ui_attach() {
        crate::native_input::ensure_ui_thread_hook();
    }
    let tramp = ORIG_GLOBAL_THEME.load(Ordering::Acquire);
    if tramp == 0 {
        return ptr::null();
    }
    let orig = unsafe { std::mem::transmute::<usize, ThemeAccessorFn>(tramp) };
    let theme = unsafe { orig(app) };
    std::panic::catch_unwind(|| unsafe { intercept_theme(theme) }).unwrap_or(theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn converts_rgba_u32_to_gpui_hsla() {
        // Pure black opaque (#000000ff)
        let blk = rgba_u32_to_hsla(0x0000_00ff);
        assert!(approx(blk[0], 0.0, 1e-4) && approx(blk[1], 0.0, 1e-4) && approx(blk[2], 0.0, 1e-4) && approx(blk[3], 1.0, 1e-4));

        // Pure white half-alpha (#ffffff80)
        let wht = rgba_u32_to_hsla(0xffff_ff80);
        assert!(approx(wht[1], 0.0, 1e-4) && approx(wht[2], 1.0, 1e-4) && approx(wht[3], 128.0 / 255.0, 1e-3));

        // Discord Blurple (#5865f2ff) -> H ≈ 235°/360° (0.653), S ≈ 0.856, L ≈ 0.647
        let blurple = rgba_u32_to_hsla(0x5865_f2ff);
        assert!(approx(blurple[0], 0.653, 0.01), "h={}", blurple[0]);
        assert!(approx(blurple[1], 0.856, 0.01), "s={}", blurple[1]);
        assert!(approx(blurple[2], 0.647, 0.01), "l={}", blurple[2]);
        assert!(approx(blurple[3], 1.0, 1e-4));

        // Onyx dark surface (#070709ff) -> ultra-low lightness (~0.031)
        let onyx = rgba_u32_to_hsla(0x0707_09ff);
        assert!(onyx[2] < 0.05, "onyx l={}", onyx[2]);
        assert!(approx(onyx[3], 1.0, 1e-4));
    }
}
