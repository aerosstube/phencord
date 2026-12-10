//! GPUI HSLA constants, layout enum constants, and unaligned `StyleRefinement` field writers.

use crate::theme_hook::Hsla;

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum BtnVariant {
    Primary = 0,
    Secondary = 1,
    CriticalPrimary = 2,
    Active = 4,
    IconOnly = 8,
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum BtnSize {
    #[allow(dead_code)]
    Xs = 0,
    Sm = 1,
    Md = 2,
}

// ---------------------------------------------------------------------------
// GPUI HSLA Palette (live Discord ManaTheme + accent constants)
// ---------------------------------------------------------------------------

pub(super) const AMBER_BTN_BG: Hsla = [0.108, 0.88, 0.69, 1.0];
pub(super) const AMBER_BTN_TEXT: Hsla = [0.0, 0.0, 0.08, 1.0];
pub(super) const FOCUS_RING_BLUE: Hsla = [0.653, 0.86, 0.65, 1.0];
pub(super) const SELECT_HIGHLIGHT_BG: Hsla = [0.653, 0.86, 0.58, 0.28];

pub(super) const NOTICE_BG: Hsla = [0.653, 0.86, 0.58, 0.12];
pub(super) const NOTICE_BORDER: Hsla = [0.653, 0.86, 0.65, 0.45];
pub(super) const TAB_ACTIVE_LINE: Hsla = [0.653, 0.86, 0.65, 1.0];

pub(super) const ALIGN_CENTER: u8 = 4;
pub(super) const JUSTIFY_END: u8 = 3;
pub(super) const JUSTIFY_CENTER: u8 = 4;
pub(super) const JUSTIFY_SPACE_BETWEEN: u8 = 6;
pub(super) const ICON_SIZE_CUSTOM_TAG: u32 = 6;
pub(super) const CARD_ICON_PX: f32 = 27.0;
pub(super) const FLEX_WRAP: u8 = 1;
pub(super) const POSITION_RELATIVE: u8 = 0;
pub(super) const POSITION_ABSOLUTE: u8 = 1;
pub(super) const OVERFLOW_HIDDEN: u8 = 2;
pub(super) const OVERFLOW_SCROLL: u8 = 3;
pub(super) const CURSOR_IBEAM: u8 = 1;
pub(super) const CURSOR_POINTER: u8 = 5;

// Packed 0xRRGGBBAA `(rest, hover)` foreground color pairs for native `Mana::IconButton`.
// Verified in `Button::render`: `+0x38` sets rest/hover/active fg, `+0x40` overrides hover fg.
pub(super) const FG_FAV_INACTIVE: (u32, u32) = (0xDCDDDEFF, 0xFEE75CFF);
pub(super) const FG_FAV_ACTIVE: (u32, u32) = (0xF0B232FF, 0xFEE75CFF);
pub(super) const FG_MODAL_PILL: (u32, u32) = (0xE3E5E8FF, 0xFFFFFFFF);
pub(super) const FG_ICON_MUTED: (u32, u32) = (0x949BA4FF, 0xFFFFFFFF);
pub(super) const BG_PILL_NEUTRAL: [u32; 3] = [0x09090BFF, 0x1E1F24FF, 0x2B2D34FF];
pub(super) const BG_PILL_FAV: [u32; 3] = [0x09090BFF, 0x242014FF, 0x332B16FF];
pub(super) const BG_QUICK_ACTION: [u32; 3] = [0x1A1B1EFF, 0x24262BFF, 0x2D2F36FF];

#[inline]
pub(super) const fn gpui_px(px: f32) -> u64 {
    (px.to_bits() as u64) << 32
}

#[inline]
pub(super) const fn gpui_frac(frac: f32) -> u64 {
    ((frac.to_bits() as u64) << 32) | 2
}

// Low-level `StyleRefinement` field writers (all offsets decoded from binary).

#[inline]
pub(super) unsafe fn write_opt_f32(base: *mut u8, off: usize, val: f32) {
    unsafe {
        base.add(off).cast::<u32>().write_unaligned(1);
        base.add(off + 4).cast::<f32>().write_unaligned(val);
    }
}

#[inline]
pub(super) unsafe fn write_opt_hsla(base: *mut u8, off: usize, hsla: Hsla) {
    unsafe {
        base.add(off).cast::<u32>().write_unaligned(1);
        base.add(off + 4).cast::<Hsla>().write_unaligned(hsla);
    }
}

#[inline]
pub(super) unsafe fn write_bg_solid(base: *mut u8, off: usize, hsla: Hsla) {
    unsafe {
        let dst = base.add(off);
        // `Option<Fill>` (`0x48` bytes): `[+0] = 0 (Solid)`, `[+4] = 0 (Some)`, `[+8..+24] = Hsla`, rest 0.
        std::ptr::write_bytes(dst, 0, 0x48);
        dst.add(8).cast::<Hsla>().write_unaligned(hsla);
    }
}

#[inline]
pub(super) unsafe fn write_edges_px(
    base: *mut u8,
    off: usize,
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
) {
    unsafe {
        let p = base.add(off).cast::<u64>();
        p.add(0).write_unaligned(gpui_px(top));
        p.add(1).write_unaligned(gpui_px(right));
        p.add(2).write_unaligned(gpui_px(bottom));
        p.add(3).write_unaligned(gpui_px(left));
    }
}

#[inline]
pub(super) unsafe fn write_gap(base: *mut u8, off: usize, x_px: f32, y_px: f32) {
    unsafe {
        let p = base.add(off).cast::<u64>();
        p.add(0).write_unaligned(gpui_px(x_px));
        p.add(1).write_unaligned(gpui_px(y_px));
    }
}

#[inline]
pub(super) unsafe fn write_width(base: *mut u8, off: usize, len: u64) {
    unsafe {
        base.add(off).cast::<u64>().write_unaligned(len);
    }
}

#[inline]
pub(super) unsafe fn write_height(base: *mut u8, off: usize, len: u64) {
    unsafe {
        base.add(off + 8).cast::<u64>().write_unaligned(len);
    }
}

#[inline]
pub(super) unsafe fn write_size(base: *mut u8, off: usize, w: u64, h: u64) {
    unsafe {
        let p = base.add(off).cast::<u64>();
        p.add(0).write_unaligned(w);
        p.add(1).write_unaligned(h);
    }
}
