//! Build-independent GPUI / Mana widget builder locators (`Div`, `TextBlock`, `Switch`,
//! `Button`, `ActionRow`) anchored on `"set-devmodeDeveloper Mode"` and `"phoenix-upload-logs"`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::func_decode::{self, Step, StepOp};
use crate::image::{Arch, BinaryFormat, BinaryImage, CodeRef};
use crate::locate_settings::resolve_real_call;

/// Decoded `gpui::StyleRefinement` field offsets (read by field name from its derived `Debug::fmt`).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct StyleOffsets {
    pub bytes: usize,
    pub font_weight: usize,
    pub font_size: usize,
    pub line_height: usize,
    pub text_color: usize,
    pub flex_grow: usize,
    pub flex_shrink: usize,
    pub opacity: usize,
    pub border_widths: usize,
    pub corner_radii: usize,
    pub background: usize,
    pub padding: usize,
    pub gap: usize,
    pub size: usize,
    pub min_size: usize,
    pub max_size: usize,
    pub margin: usize,
    pub inset: usize,
    pub border_color: usize,
    pub overflow: usize,
    pub position: usize,
    pub flex_wrap: usize,
    pub align_items: usize,
    pub justify_content: usize,
    pub mouse_cursor: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GpuiSigs {
    pub caller_loc_rva: u64,
    pub div_new_rva: u64,
    pub div_flex_rva: u64,
    pub div_flex_col_rva: u64,
    pub div_gap_rva: Option<u64>,
    pub div_style_mut_rva: Option<u64>,
    pub div_id_rva: Option<u64>,
    pub div_interactivity_rva: Option<u64>,
    pub div_child_div_rva: u64,
    pub div_child_button_rva: Option<u64>,
    pub div_child_str_rva: Option<u64>,
    #[serde(default)]
    pub img_from_url_rva: Option<u64>,
    #[serde(default)]
    pub img_into_element_rva: Option<u64>,
    #[serde(default)]
    pub div_child_img_rva: Option<u64>,
    pub div_into_any_rva: u64,
    pub stateful_into_any_rva: Option<u64>,
    pub div_push_any_rva: Option<u64>,
    pub interactivity_occlude_off: Option<usize>,
    pub mouse_down_vec_off: Option<usize>,
    pub raw_vec_grow_rva: Option<u64>,
    pub hitbox_is_hovered_rva: Option<u64>,
    pub text_block_rva: u64,
    pub switch_new_rva: u64,
    pub switch_into_div_rva: u64,
    pub switch_label_off: usize,
    pub switch_desc_off: usize,
    pub switch_on_change_off: usize,
    pub button_new_rva: u64,
    pub button_on_click_off: usize,
    pub button_variant_off: Option<usize>,
    pub button_scale_off: Option<usize>,
    #[serde(default)]
    pub button_icon_off: Option<usize>,
    #[serde(default)]
    pub button_icon_only_off: Option<usize>,
    #[serde(default)]
    pub button_icon_size_off: Option<usize>,
    #[serde(default)]
    pub button_label_off: Option<usize>,
    #[serde(default)]
    pub button_min_width_off: Option<usize>,
    #[serde(default)]
    pub button_bg_off: Option<usize>,
    #[serde(default)]
    pub button_border_off: Option<usize>,
    #[serde(default)]
    pub button_fg_off: Option<usize>,
    #[serde(default)]
    pub button_hover_fg_off: Option<usize>,
    #[serde(default)]
    pub button_height_off: Option<usize>,
    #[serde(default)]
    pub button_pad_x_off: Option<usize>,
    #[serde(default)]
    pub select_new_rva: Option<u64>,
    #[serde(default)]
    pub select_options_rva: Option<u64>,
    #[serde(default)]
    pub div_child_select_rva: Option<u64>,
    #[serde(default)]
    pub select_selected_off: Option<usize>,
    #[serde(default)]
    pub select_placeholder_off: Option<usize>,
    #[serde(default)]
    pub select_on_change_off: Option<usize>,
    pub action_row_rva: u64,
    pub style: Option<StyleOffsets>,
}

/// Checks if a function is a tiny block copy or glue thunk (`<= 32` bytes).
fn is_glue(img: &BinaryImage<'_>, va: u64) -> bool {
    img.find_function(va)
        .map(|r| r.end.saturating_sub(r.start) <= 32)
        .unwrap_or(true)
}

/// Extracts the `Option<SharedString>` field offset from `Switch::label` or `Switch::description`
/// (or its inner callee). Look for `ldrb w*, [x*, #off]` where `0x20 <= off <= 0x180`.
fn decode_switch_string_off(img: &BinaryImage<'_>, setter_va: u64) -> Option<usize> {
    let inspect = |fn_va: u64| -> Option<usize> {
        let steps = func_decode::decode_func_at(img, fn_va);
        steps.iter().take(32).find_map(|s| match s.op {
            StepOp::Load {
                base,
                offset,
                size: 1,
                ..
            } if !func_decode::is_stack_reg(img.arch, base)
                && (0x20..=0x180).contains(&offset) =>
            {
                Some(offset as usize)
            }
            _ => None,
        })
    };
    if let Some(off) = inspect(setter_va) {
        return Some(off);
    }
    // macOS arm64 wraps the setter in a small outer wrapper calling the real `Switch::label`/`description`.
    let outer_steps = func_decode::decode_func_at(img, setter_va);
    for s in outer_steps.iter().take(24) {
        if let StepOp::Call { target } = s.op {
            if let Some(real) = resolve_real_call(img, target) {
                if let Some(off) = inspect(real) {
                    return Some(off);
                }
            }
        }
    }
    None
}

/// Extracts `(rc_ptr, vtable_ptr)` field offset from `Switch::on_change`, `Button::on_click`, or `Select::on_change`.
/// Looks for `str x*, [x*, #off]` (`0x100..=0x480`, 8-byte aligned) followed shortly by an `Addr` (vtable).
fn decode_handler_offset(img: &BinaryImage<'_>, setter_va: u64) -> Option<usize> {
    let inspect = |fn_va: u64| -> Option<usize> {
        let steps = func_decode::decode_func_at(img, fn_va);
        for (i, s) in steps.iter().enumerate() {
            if let StepOp::Store {
                base,
                offset,
                size: 8,
                ..
            } = s.op
            {
                if !func_decode::is_stack_reg(img.arch, base)
                    && (0x100..=0x480).contains(&offset)
                    && offset % 8 == 0
                {
                    // Confirm a vtable `Addr` appears right after this store (within 4 steps).
                    let has_vtable = steps[i + 1..]
                        .iter()
                        .take(4)
                        .any(|n| matches!(n.op, StepOp::Addr { .. }));
                    if has_vtable {
                        return Some(offset as usize);
                    }
                }
            }
        }
        None
    };
    if let Some(off) = inspect(setter_va) {
        return Some(off);
    }
    let outer = func_decode::decode_func_at(img, setter_va);
    for s in outer.iter().take(24) {
        if let StepOp::Call { target } = s.op {
            if let Some(off) = inspect(target) {
                return Some(off);
            }
        }
    }
    None
}

/// Parses `<T as core::fmt::Debug>::fmt` calls to `DebugStruct::field(self, name, value)`
/// to extract `(field_name -> (offset_in_self, optional_sub_fmt_va))`.
fn parse_debug_struct_fields(
    img: &BinaryImage<'_>,
    fmt_va: u64,
) -> HashMap<String, (usize, Option<u64>)> {
    let mut out = HashMap::new();
    let steps = func_decode::decode_func_at(img, fmt_va);
    // Find `DebugStruct::field` callee (the most frequent call inside `fmt_va`).
    let mut call_counts: HashMap<u64, usize> = HashMap::new();
    for s in &steps {
        if let StepOp::Call { target } = s.op {
            *call_counts.entry(target).or_default() += 1;
        }
    }
    let Some((&field_fn, &cnt)) = call_counts.iter().max_by_key(|(_, &c)| c) else {
        return out;
    };
    if cnt < 4 {
        return out;
    }

    let (self_init_reg, name_reg, len_reg, val_reg, vtbl_reg, is_win64): (
        u8,
        u8,
        u8,
        u8,
        Option<u8>,
        bool,
    ) = match (img.arch, img.format) {
        (Arch::Arm64, _) => (0, 1, 2, 3, Some(4), false),
        (Arch::X64, BinaryFormat::Pe) => (1, 2, 8, 9, None, true),
        (Arch::X64, _) => (7, 6, 2, 1, Some(8), false),
    };

    let mut self_off: HashMap<u8, i64> = HashMap::new();
    self_off.insert(self_init_reg, 0);
    let mut self_base_reg: Option<u8> = None;
    let mut addrs: HashMap<u8, u64> = HashMap::new();
    let mut imms: HashMap<u8, u64> = HashMap::new();
    let mut stack_vtbl: Option<u64> = None;

    for s in &steps {
        match s.op {
            StepOp::Addr { reg, target } => {
                addrs.insert(reg, target);
                self_off.remove(&reg);
            }
            StepOp::AddImm { rd, rn, imm } => {
                if let Some(&base_off) = self_off.get(&rn) {
                    self_off.insert(rd, base_off + imm);
                    addrs.remove(&rd);
                } else {
                    self_off.remove(&rd);
                }
            }
            StepOp::MovReg { rd, rm } => {
                if let Some(&off) = self_off.get(&rm) {
                    if self_base_reg.is_none() && rm == self_init_reg && off == 0 {
                        self_base_reg = Some(rd);
                    }
                    self_off.insert(rd, off);
                } else {
                    self_off.remove(&rd);
                }
                if let Some(&a) = addrs.get(&rm) {
                    addrs.insert(rd, a);
                } else {
                    addrs.remove(&rd);
                }
            }
            StepOp::MovImm { reg, value } => {
                imms.insert(reg, value);
                self_off.remove(&reg);
            }
            StepOp::PreIdxLoad { base, offset } => {
                // Update scratch reg `x3` and paired edge-field cursor `x20` (never callee-saved `x19` = self).
                if base == 3 || base == 20 {
                    if let Some(&cur) = self_off.get(&base) {
                        self_off.insert(base, cur + offset);
                    }
                }
            }
            StepOp::Load { reg, .. } => {
                if reg != 255 {
                    self_off.remove(&reg);
                    addrs.remove(&reg);
                }
            }
            StepOp::Store {
                reg: Some(sr),
                base: 4,
                offset: 0x20,
                size: 8,
                ..
            } if is_win64 => {
                stack_vtbl = addrs.get(&sr).copied();
            }
            StepOp::Jump { .. } | StepOp::Ret if img.arch == Arch::X64 => {
                // Unconditional control-flow transfer ends the current basic block on x64; restore
                // the callee-saved `self` base register to offset 0 so cold-block `add reg, imm`
                // mutations (e.g. `add rsi, 0x240` before a tail jump) don't bleed into later blocks.
                if let Some(base_r) = self_base_reg {
                    self_off.clear();
                    self_off.insert(base_r, 0);
                }
                addrs.clear();
                imms.clear();
                stack_vtbl = None;
            }
            StepOp::Call { target } => {
                if target == field_fn {
                    if let (Some(&name_va), Some(&name_len), Some(&off)) = (
                        addrs.get(&name_reg),
                        imms.get(&len_reg),
                        self_off.get(&val_reg),
                    ) {
                        if off >= 0 && (1..=40).contains(&name_len) {
                            if let Some(bytes) = img.read_va(name_va, name_len as usize) {
                                if let Ok(name) = std::str::from_utf8(bytes) {
                                    let vt = match vtbl_reg {
                                        Some(vr) => addrs.get(&vr).copied(),
                                        None => stack_vtbl,
                                    };
                                    let sub_fmt = vt.and_then(|v| img.read_ptr(v + 24));
                                    out.entry(name.to_owned())
                                        .or_insert((off as usize, sub_fmt));
                                }
                            }
                        }
                    }
                }
                // Clobber ABI caller-saved registers.
                match (img.arch, img.format) {
                    (Arch::Arm64, _) => {
                        for r in 0..=18u8 {
                            self_off.remove(&r);
                            addrs.remove(&r);
                            imms.remove(&r);
                        }
                    }
                    (Arch::X64, BinaryFormat::Pe) => {
                        for r in [0u8, 1, 2, 8, 9, 10, 11] {
                            self_off.remove(&r);
                            addrs.remove(&r);
                            imms.remove(&r);
                        }
                        stack_vtbl = None;
                    }
                    (Arch::X64, _) => {
                        for r in [0u8, 1, 2, 6, 7, 8, 9, 10, 11] {
                            self_off.remove(&r);
                            addrs.remove(&r);
                            imms.remove(&r);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn locate_style_offsets(
    img: &BinaryImage<'_>,
    style_ref_vas: &HashSet<u64>,
    justify_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> Option<StyleOffsets> {
    let mut style_fns = HashSet::new();
    let mut justify_fns = HashSet::new();
    for r in refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if style_ref_vas.contains(&r.target_va) {
            style_fns.insert(range.start);
        }
        if justify_vas.contains(&r.target_va) {
            justify_fns.insert(range.start);
        }
    }
    let fmt_va = style_fns.intersection(&justify_fns).copied().next()?;
    let fields = parse_debug_struct_fields(img, fmt_va);
    let get = |k: &str| fields.get(k).map(|&(off, _)| off);

    let (text_base, text_sub_fmt) = *fields.get("text")?;
    let text_fields = text_sub_fmt
        .map(|va| parse_debug_struct_fields(img, va))
        .unwrap_or_default();
    let tget = |k: &str| text_fields.get(k).map(|&(off, _)| text_base + off);

    let mouse_cursor = get("mouse_cursor")?;
    let bytes = (mouse_cursor + 8).next_multiple_of(8);

    Some(StyleOffsets {
        bytes,
        font_weight: tget("font_weight").unwrap_or(0x30),
        font_size: tget("font_size")?,
        line_height: tget("line_height")?,
        text_color: tget("color")?,
        flex_grow: get("flex_grow")?,
        flex_shrink: get("flex_shrink")?,
        opacity: get("opacity")?,
        border_widths: get("border_widths")?,
        corner_radii: get("corner_radii")?,
        background: get("background")?,
        padding: get("padding")?,
        gap: get("gap")?,
        size: get("size")?,
        min_size: get("min_size")?,
        max_size: get("max_size")?,
        margin: get("margin")?,
        inset: get("inset")?,
        border_color: get("border_color")?,
        overflow: get("overflow")?,
        position: get("position")?,
        flex_wrap: get("flex_wrap")?,
        align_items: get("align_items")?,
        justify_content: get("justify_content")?,
        mouse_cursor,
    })
}

/// Decodes `Interactivity::hitbox_behavior` (`occlude_mouse`) offset from `Interactivity::default` (called by `div_new`).
///
/// `Interactivity::default` coalesces eight 1-byte fields into a single 8-byte store ending on
/// `hitbox_behavior: HitboxBehavior` (`+7`, immediately before `Option<CursorStyle>` at `+8`).
fn locate_interactivity_occlude_off(img: &BinaryImage<'_>, div_new_va: u64) -> Option<usize> {
    let steps = func_decode::decode_func_at(img, div_new_va);
    for s in steps {
        let StepOp::Call { target } = s.op else {
            continue;
        };
        let Some(callee) = resolve_real_call(img, target) else {
            continue;
        };
        let Some(range) = img.find_function(callee) else {
            continue;
        };
        if range.end.saturating_sub(range.start) < 0x100 {
            continue;
        }
        let csteps = func_decode::decode_func(img, range.start, range.end);
        for (i, cs) in csteps.iter().enumerate() {
            if let StepOp::Store {
                base,
                offset,
                size: 8,
                ..
            } = cs.op
            {
                if (0x380..=0x700).contains(&offset) {
                    let has_prev_zero = csteps[i + 1..].iter().take(3).any(|n| {
                        matches!(
                            n.op,
                            StepOp::Store {
                                base: b2,
                                offset: o2,
                                size: 4,
                                imm: Some(0),
                                ..
                            } if b2 == base && o2 == offset - 8
                        )
                    });
                    if has_prev_zero {
                        // The 8-byte store writes `[offset .. offset + 8]`; byte `+7` is `HitboxBehavior`
                        // (`0 = Normal`, `1 = BlockMouse`, `2 = BlockMouseExceptScroll`).
                        return Some((offset as usize) + 7);
                    }
                }
            }
        }
    }
    None
}

/// Decodes `(mouse_down_vec_off, raw_vec_grow_rva, hitbox_is_hovered_rva)` anchored on `"mana-tooltip-hover"`.
fn locate_mouse_down_helpers(
    img: &BinaryImage<'_>,
    tooltip_hover_vas: &HashSet<u64>,
    div_interactivity_va: u64,
    refs: &[CodeRef],
) -> (Option<usize>, Option<u64>, Option<u64>) {
    let arg0 = func_decode::arg0_reg(img);
    let mut best: Option<(usize, u64, u64)> = None;
    let mut seen_fns = HashSet::new();
    for r in refs {
        if !tooltip_hover_vas.contains(&r.target_va) {
            continue;
        }
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if !seen_fns.insert(range.start) {
            continue;
        }
        let steps = func_decode::decode_func(img, range.start, range.end);
        for (i, s) in steps.iter().enumerate() {
            let StepOp::Call { target } = s.op else {
                continue;
            };
            if resolve_real_call(img, target) != Some(div_interactivity_va) {
                continue;
            }
            let Some(push_md_va) = steps[i + 1..].iter().take(6).find_map(|n| match n.op {
                StepOp::Call { target } => resolve_real_call(img, target),
                _ => None,
            }) else {
                continue;
            };
            let psteps = func_decode::decode_func_at(img, push_md_va);
            // `mouse_down_listeners` is a `Vec` in `Interactivity` (`+0x198`, before `mouse_up` `+0x1b0`
            // and `key_down` `+0x270`). Require its vtable `call_mut` to call `Hitbox::is_hovered` early.
            let Some((add_idx, md_off)) = psteps.iter().enumerate().find_map(|(k, ps)| match ps.op {
                StepOp::AddImm { rd, rn, imm }
                    if rd == arg0
                        && !func_decode::is_stack_reg(img.arch, rn)
                        && (0x100..=0x260).contains(&imm) =>
                {
                    Some((k, imm as usize))
                }
                _ => None,
            }) else {
                continue;
            };
            let grow_va = psteps[add_idx + 1..]
                .iter()
                .take(4)
                .find_map(|ps| match ps.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                });
            let hovered_va = psteps[add_idx + 1..]
                .iter()
                .find_map(|ps| match ps.op {
                    StepOp::Addr { target, .. } => img.read_ptr(target + 32),
                    _ => None,
                })
                .and_then(|call_mut| {
                    func_decode::decode_func_at(img, call_mut)
                        .into_iter()
                        .take(16)
                        .find_map(|cs| match cs.op {
                            StepOp::Call { target } => resolve_real_call(img, target),
                            _ => None,
                        })
                });
            if let (Some(grow), Some(hov)) = (grow_va, hovered_va) {
                if best.is_none_or(|(prev_off, _, _)| md_off < prev_off) {
                    best = Some((md_off, img.va_to_rva(grow), img.va_to_rva(hov)));
                }
            }
        }
    }
    match best {
        Some((off, grow, hov)) => (Some(off), Some(grow), Some(hov)),
        None => (None, None, None),
    }
}

/// Decodes `(img_from_url_rva, img_into_element_rva, div_child_img_rva)` anchored on `"custom-themes-banner-art"`.
fn locate_img_helpers(
    img: &BinaryImage<'_>,
    banner_art_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> (Option<u64>, Option<u64>, Option<u64>) {
    for r in refs {
        if !banner_art_vas.contains(&r.target_va) {
            continue;
        }
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        let steps = func_decode::decode_func(img, range.start, range.end);
        let Some(id_idx) = steps.iter().position(|s| s.va == r.insn_va) else {
            continue;
        };
        // Walk backward for `"https://"` URL load -> first real call after it is `img_from_url`.
        let img_from_url = steps[..id_idx]
            .iter()
            .enumerate()
            .rev()
            .take(24)
            .find(|(_, s)| {
                matches!(s.op, StepOp::Addr { target, .. } if img.read_va(target, 8) == Some(b"https://"))
            })
            .and_then(|(u_idx, _)| {
                steps[u_idx + 1..id_idx].iter().find_map(|s| match s.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                })
            });
        // First non-glue call after `"custom-themes-banner-art"` is `img_into_element(sret, ptr, id_ptr, id_len)`.
        let img_into = steps[id_idx + 1..]
            .iter()
            .enumerate()
            .take(8)
            .find_map(|(rel, s)| {
                let StepOp::Call { target } = s.op else {
                    return None;
                };
                let real = resolve_real_call(img, target)?;
                let r = img.find_function(real)?;
                (r.end.saturating_sub(r.start) >= 0x40).then_some((id_idx + 1 + rel, real))
            });
        let Some((into_idx, img_into_va)) = img_into else {
            continue;
        };
        // Walk forward up to the next caller `Location` load; the last call right before it is `div_child_img`.
        let mut div_child_img = None;
        for s in steps[into_idx + 1..].iter().take(48) {
            if let StepOp::Addr { target, .. } = s.op {
                if img.is_location_at(target) {
                    break;
                }
            }
            if let StepOp::Call { target } = s.op {
                if let Some(real) = resolve_real_call(img, target) {
                    if let Some(cr) = img.find_function(real) {
                        let sz = cr.end.saturating_sub(cr.start);
                        if (0x28..=0x100).contains(&sz) {
                            let csteps = func_decode::decode_func(img, cr.start, cr.end);
                            let has_vt = csteps.iter().any(|cs| matches!(cs.op, StepOp::Addr { .. }));
                            let call_cnt = csteps
                                .iter()
                                .filter(|cs| matches!(cs.op, StepOp::Call { .. }))
                                .count();
                            if has_vt && call_cnt >= 2 {
                                div_child_img = Some(real);
                            }
                        }
                    }
                }
            }
        }
        if let (Some(u), Some(c)) = (img_from_url, div_child_img) {
            return (
                Some(img.va_to_rva(u)),
                Some(img.va_to_rva(img_into_va)),
                Some(img.va_to_rva(c)),
            );
        }
    }
    (None, None, None)
}

/// Decodes native `Mana::Select` helpers anchored on `"add-game-select"`.
/// Returns `(select_new, select_options, div_child_select, selected_off, placeholder_off, on_change_off)`.
#[allow(clippy::type_complexity)]
fn locate_select_helpers(
    img: &BinaryImage<'_>,
    add_game_select_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> (
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<usize>,
    Option<usize>,
    Option<usize>,
) {
    for r in refs {
        if !add_game_select_vas.contains(&r.target_va) {
            continue;
        }
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        let steps = func_decode::decode_func(img, range.start, range.end);
        let Some(id_idx) = steps.iter().position(|s| s.va == r.insn_va) else {
            continue;
        };

        // Collect all non-glue calls after `"add-game-select"` up to the next caller Location.
        let mut calls: Vec<u64> = Vec::new();
        for s in steps[id_idx + 1..].iter().take(96) {
            if let StepOp::Addr { target, .. } = s.op {
                if img.is_location_at(target) {
                    break;
                }
            }
            if let StepOp::Call { target } = s.op {
                if let Some(real) = resolve_real_call(img, target) {
                    if !is_glue(img, real) {
                        calls.push(real);
                    }
                }
            }
        }

        // First substantial call is `Select::new` (`>= 0x100` bytes).
        let Some(select_new_va) = calls.iter().copied().find(|&va| {
            img.find_function(va)
                .map(|fn_r| fn_r.end.saturating_sub(fn_r.start) >= 0x100)
                .unwrap_or(false)
        }) else {
            continue;
        };

        // Decode `placeholder_off` from `Select::placeholder` (reads `ldrb [x0, #off]` where `off` in `0x200..=0x380`).
        let mut placeholder_off = None;
        let mut selected_off = None;
        let mut selected_fn_va = None;
        let mut on_change_off = None;
        let mut on_change_pos = None;

        for (idx, &callee) in calls.iter().enumerate() {
            if callee == select_new_va {
                continue;
            }
            let csteps = func_decode::decode_func_at(img, callee);
            if placeholder_off.is_none() {
                if let Some(off) = csteps.iter().take(20).find_map(|s| match s.op {
                    StepOp::Load {
                        base,
                        offset,
                        size: 1,
                        ..
                    } if !func_decode::is_stack_reg(img.arch, base)
                        && (0x200..=0x380).contains(&offset) =>
                    {
                        Some(offset as usize)
                    }
                    _ => None,
                }) {
                    placeholder_off = Some(off);
                    continue;
                }
            }
            if selected_off.is_none() && callee.abs_diff(select_new_va) <= 0x400 {
                if let Some(off) = csteps.iter().find_map(|s| match s.op {
                    StepOp::Store {
                        base,
                        offset,
                        size: 1,
                        ..
                    } if !func_decode::is_stack_reg(img.arch, base)
                        && (0x200..=0x380).contains(&offset) =>
                    {
                        Some(offset as usize)
                    }
                    _ => None,
                }) {
                    selected_off = Some(off);
                    selected_fn_va = Some(callee);
                    continue;
                }
            }
            if on_change_off.is_none() {
                if let Some(off) = decode_handler_offset(img, callee) {
                    if off >= 0x300 {
                        on_change_off = Some(off);
                        on_change_pos = Some(idx);
                    }
                }
            }
        }

        // `div_child_select` is the very next non-glue call after `Select::on_change`.
        let div_child_select_va = on_change_pos.and_then(|p| calls.get(p + 1).copied());

        // `Select::options(&[SelectOption])` sits immediately after `Select::selected` (skipping any SEH funclets),
        // adding the options Vec offset (`0x1f8`, in `0x180..=0x260`) and calling the slice-clone helper (`0x138` stride).
        let arg0 = func_decode::arg0_reg(img);
        let search_anchor = selected_fn_va.unwrap_or(select_new_va);
        let select_options_va = img.find_function(search_anchor).and_then(|anchor_r| {
            let start_idx = img.function_starts.partition_point(|&va| va < anchor_r.end);
            for &cand in img.function_starts[start_idx..].iter().take(10) {
                let Some(cr) = img.find_function(cand) else {
                    continue;
                };
                let sz = cr.end.saturating_sub(cr.start);
                if !(0x20..=0x70).contains(&sz) {
                    continue;
                }
                let csteps = func_decode::decode_func(img, cr.start, cr.end);
                let has_vec_add = csteps.iter().any(|s| {
                    matches!(
                        s.op,
                        StepOp::AddImm { rd, rn, imm }
                            if rd == arg0
                                && !func_decode::is_stack_reg(img.arch, rn)
                                && (0x180..=0x260).contains(&imm)
                    )
                });
                let calls_clone = csteps.iter().any(|s| {
                    if let StepOp::Call { target } = s.op {
                        func_decode::decode_func_at(img, target).iter().take(32).any(|cs| {
                            matches!(cs.op, StepOp::MovImm { value: 0x138, .. })
                        })
                    } else {
                        false
                    }
                });
                if has_vec_add && calls_clone {
                    return Some(cand);
                }
            }
            None
        });

        if select_options_va.is_some() && div_child_select_va.is_some() {
            return (
                Some(img.va_to_rva(select_new_va)),
                select_options_va.map(|v| img.va_to_rva(v)),
                div_child_select_va.map(|v| img.va_to_rva(v)),
                selected_off,
                placeholder_off,
                on_change_off,
            );
        }
    }
    (None, None, None, None, None, None)
}

#[allow(clippy::too_many_arguments)]
pub fn locate_gpui_from_refs(
    img: &BinaryImage<'_>,
    devmode_vas: &HashSet<u64>,
    upload_logs_vas: &HashSet<u64>,
    style_ref_vas: &HashSet<u64>,
    justify_vas: &HashSet<u64>,
    sidebar_landmark_vas: &HashSet<u64>,
    tooltip_hover_vas: &HashSet<u64>,
    banner_art_vas: &HashSet<u64>,
    add_game_select_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> Result<GpuiSigs, String> {
    // 1. Anchor on `"set-devmodeDeveloper Mode"`.
    let dev_ref = refs
        .iter()
        .find(|r| devmode_vas.contains(&r.target_va))
        .ok_or_else(|| "set-devmode reference not found".to_owned())?;
    let dev_fn = img
        .find_function(dev_ref.insn_va)
        .ok_or_else(|| "set-devmode function bounds not found".to_owned())?;
    let dev_steps = func_decode::decode_func(img, dev_fn.start, dev_fn.end);
    let dev_idx = dev_steps
        .iter()
        .position(|s| s.va == dev_ref.insn_va)
        .ok_or_else(|| "set-devmode instruction not decoded".to_owned())?;

    // Walk backward from `set-devmode` to find the `Location` load before `div_new`.
    let (loc_idx, caller_loc_va) = dev_steps[..dev_idx]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, s)| match s.op {
            StepOp::Addr { target, .. } if img.is_location_at(target) => Some((i, target)),
            _ => None,
        })
        .ok_or_else(|| "div_new caller Location not found before set-devmode".to_owned())?;

    let mut pre_calls = dev_steps[loc_idx + 1..dev_idx]
        .iter()
        .filter_map(|s| match s.op {
            StepOp::Call { target } => resolve_real_call(img, target),
            _ => None,
        });
    let div_new_va = pre_calls
        .next()
        .ok_or_else(|| "div_new not found after Location".to_owned())?;
    let div_flex_va = pre_calls
        .next()
        .ok_or_else(|| "div_flex not found after div_new".to_owned())?;
    let div_flex_col_va = pre_calls
        .next()
        .ok_or_else(|| "div_flex_col not found after div_flex".to_owned())?;

    // Collect real calls after `set-devmode` load.
    let blob_start = dev_ref.target_va;
    let blob_end = blob_start + 0x400;
    let after_calls: Vec<(usize, u64)> = dev_steps[dev_idx + 1..]
        .iter()
        .enumerate()
        .filter_map(|(rel, s)| match s.op {
            StepOp::Call { target } => resolve_real_call(img, target).map(|c| (dev_idx + 1 + rel, c)),
            _ => None,
        })
        .collect();

    let &(sw_idx, switch_new_va) = after_calls
        .first()
        .ok_or_else(|| "Switch::new not found after set-devmode".to_owned())?;

    // Collect non-glue calls after `Switch::new` that don't load i18n literals from the same blob.
    // On Windows x64, `cx.entity()` may appear as a non-inlined helper call between `Switch::description`
    // and `Switch::on_change`, so classify each setter by its decoded body rather than rigid indices.
    let mut setters = Vec::new();
    let mut prev_call_idx = sw_idx;
    for &(c_idx, callee) in after_calls.iter().skip(1) {
        let gap_loads_blob = dev_steps[prev_call_idx + 1..c_idx].iter().any(|s| {
            matches!(s.op, StepOp::Addr { target, .. } if target >= blob_start && target < blob_end)
        });
        prev_call_idx = c_idx;
        if !gap_loads_blob && !is_glue(img, callee) {
            setters.push(callee);
            if setters.len() == 8 {
                break;
            }
        }
    }
    if setters.len() < 4 {
        return Err(format!(
            "expected at least 4 Switch setters after set-devmode, got {}",
            setters.len()
        ));
    }

    let (lbl_pos, switch_label_off) = setters
        .iter()
        .enumerate()
        .find_map(|(i, &va)| decode_switch_string_off(img, va).map(|o| (i, o)))
        .ok_or_else(|| "Switch::label offset not decoded".to_owned())?;
    let (desc_pos, switch_desc_off) = setters
        .iter()
        .enumerate()
        .skip(lbl_pos + 1)
        .find_map(|(i, &va)| {
            decode_switch_string_off(img, va)
                .filter(|&o| o != switch_label_off)
                .map(|o| (i, o))
        })
        .ok_or_else(|| "Switch::description offset not decoded".to_owned())?;
    let (chg_pos, switch_on_change_off) = setters
        .iter()
        .enumerate()
        .skip(desc_pos + 1)
        .find_map(|(i, &va)| decode_handler_offset(img, va).map(|o| (i, o)))
        .ok_or_else(|| "Switch::on_change offset not decoded".to_owned())?;
    let switch_into_div_va = *setters
        .get(chg_pos + 1)
        .ok_or_else(|| "Switch::into_div not found after Switch::on_change".to_owned())?;

    // 2. Anchor on `"phoenix-upload-logs"` for `Button::new`, `Button::on_click`, and `ActionRow`.
    let log_ref = refs
        .iter()
        .find(|r| upload_logs_vas.contains(&r.target_va))
        .ok_or_else(|| "phoenix-upload-logs reference not found".to_owned())?;
    let log_fn = img
        .find_function(log_ref.insn_va)
        .ok_or_else(|| "phoenix-upload-logs function bounds not found".to_owned())?;
    let log_steps = func_decode::decode_func(img, log_fn.start, log_fn.end);
    let log_idx = log_steps
        .iter()
        .position(|s| s.va == log_ref.insn_va)
        .ok_or_else(|| "phoenix-upload-logs instruction not decoded".to_owned())?;

    let btn_calls: Vec<(usize, u64)> = log_steps[log_idx + 1..]
        .iter()
        .enumerate()
        .filter_map(|(rel, s)| match s.op {
            StepOp::Call { target } => resolve_real_call(img, target).map(|c| (log_idx + 1 + rel, c)),
            _ => None,
        })
        .collect();

    let &(_, button_new_va) = btn_calls
        .first()
        .ok_or_else(|| "Button::new not found after phoenix-upload-logs".to_owned())?;

    // Find `ActionRow`: first call after `Button::new` whose own calls include `div_new` first and `div_flex` soon after.
    let (ar_pos, action_row_va) = btn_calls
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(pos, &(_, callee))| {
            let r = img.find_function(callee)?;
            let inner: Vec<u64> = func_decode::decode_func(img, r.start, r.end)
                .into_iter()
                .filter_map(|s| match s.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                })
                .take(8)
                .collect();
            let has_div_new = inner.iter().take(2).any(|&c| c == div_new_va);
            let has_div_flex = inner.iter().take(6).any(|&c| c == div_flex_va);
            (has_div_new && has_div_flex).then_some((pos, callee))
        })
        .ok_or_else(|| "ActionRow not found after phoenix-upload-logs".to_owned())?;

    // Find `Button::on_click` between `Button::new` and `ActionRow`.
    let button_on_click_off = btn_calls[1..ar_pos]
        .iter()
        .find_map(|&(_, callee)| decode_handler_offset(img, callee))
        .ok_or_else(|| "Button::on_click offset not decoded".to_owned())?;

    // Decode `Button::variant`, `Button::scale`, `Button::icon`, and style override offsets from `Button::new`.
    let (
        button_variant_off,
        button_scale_off,
        button_icon_off,
        button_icon_size_off,
        button_label_off,
        button_min_width_off,
        button_bg_off,
        button_border_off,
        button_height_off,
        button_pad_x_off,
    ) = {
        let bsteps = func_decode::decode_func_at(img, button_new_va);
        // Track registers aliasing `sret` (`x8` on arm64, `rcx` -> `rax` on Win64, `rdi` -> `rax` on SysV)
        // and registers currently holding `0` (`xor r, r` / `mov r, 0`).
        let mut sret_regs = HashSet::new();
        sret_regs.insert(func_decode::sret_reg(img));
        let mut zero_regs = HashSet::new();
        let mut from_ctor = None;
        let mut scale_off = None;
        let mut ffff_reg: Option<u8> = None;
        let mut icon_off: Option<usize> = None;
        let mut zero_u32_offs: Vec<usize> = Vec::new();
        let mut button_label_off: Option<usize> = None;
        let mut neg1_reg: Option<u8> = None;
        let mut button_icon_size_off: Option<usize> = None;

        let from_caller = log_steps[log_idx + 1..btn_calls[ar_pos].0]
            .iter()
            .take(16)
            .find_map(|s| match s.op {
                StepOp::Store {
                    base,
                    offset,
                    size: 1,
                    ..
                } if !func_decode::is_stack_reg(img.arch, base)
                    && (0x200..0x1000).contains(&offset) =>
                {
                    Some(offset as usize)
                }
                _ => None,
            });

        for (idx, s) in bsteps.iter().enumerate() {
            match s.op {
                StepOp::MovReg { rd, rm } => {
                    if sret_regs.contains(&rm) {
                        sret_regs.insert(rd);
                    } else {
                        sret_regs.remove(&rd);
                    }
                    if zero_regs.contains(&rm) {
                        zero_regs.insert(rd);
                    } else {
                        zero_regs.remove(&rd);
                    }
                }
                StepOp::MovImm { reg, value } => {
                    sret_regs.remove(&reg);
                    if value == 0 {
                        zero_regs.insert(reg);
                    } else {
                        zero_regs.remove(&reg);
                    }
                    if value == 0xffff {
                        ffff_reg = Some(reg);
                    }
                    if value == 0xffff_ffff || value == u64::MAX {
                        neg1_reg = Some(reg);
                    } else if Some(reg) == neg1_reg {
                        neg1_reg = None;
                    }
                }
                StepOp::Load { reg, .. } if reg != 255 => {
                    sret_regs.remove(&reg);
                    zero_regs.remove(&reg);
                }
                StepOp::Store {
                    reg,
                    base,
                    offset,
                    size,
                    imm,
                } if sret_regs.contains(&base) => {
                    let is_zero =
                        imm == Some(0) || reg.is_some_and(|r| zero_regs.contains(&r));
                    if idx < 10 && button_label_off.is_none() && size == 8 && !is_zero
                        && (0x100..=0x260).contains(&offset)
                    {
                        button_label_off = Some((offset as usize) - 0x10);
                    }
                    if idx < 40 && size == 1 {
                        if from_ctor.is_none() && is_zero && (0x320..=0x340).contains(&offset) {
                            from_ctor = Some(offset as usize);
                        } else if scale_off.is_none()
                            && !is_zero
                            && (0x320..=0x330).contains(&offset)
                            && Some(offset as usize) != from_ctor
                        {
                            scale_off = Some(offset as usize);
                        }
                    }
                    if idx < 40
                        && icon_off.is_none()
                        && size == 2
                        && (0x200..0x400).contains(&offset)
                        && (imm == Some(0xffff) || (ffff_reg.is_some() && reg == ffff_reg))
                    {
                        icon_off = Some(offset as usize);
                    }
                    if size == 4 && is_zero && (0x10..=0x100).contains(&offset) {
                        zero_u32_offs.push(offset as usize);
                    }
                    let max_icon_sz_off = button_label_off.unwrap_or(0x200) as i64;
                    if button_icon_size_off.is_none()
                        && size == 4
                        && (0x100..max_icon_sz_off).contains(&offset)
                        && (imm == Some(0xffff_ffff)
                            || imm == Some(u64::MAX)
                            || (neg1_reg.is_some() && reg == neg1_reg))
                    {
                        button_icon_size_off = Some(offset as usize);
                    }
                }
                _ => {}
            }
        }

        zero_u32_offs.sort_unstable();
        zero_u32_offs.dedup();

        let (
            button_min_width_off,
            button_bg_off,
            button_border_off,
            button_height_off,
            button_pad_x_off,
        ) = zero_u32_offs
            .iter()
            .copied()
            .find(|&a| {
                a >= 0x20
                    && zero_u32_offs.contains(&(a - 0x20))
                    && zero_u32_offs.contains(&(a - 0x10))
                    && zero_u32_offs.contains(&(a - 0x08))
                    && zero_u32_offs.contains(&(a + 0x10))
                    && zero_u32_offs.contains(&(a + 0x20))
                    && zero_u32_offs.contains(&(a + 0x30))
                    && zero_u32_offs.contains(&(a + 0x38))
            })
            .map(|bg| {
                (
                    Some(bg - 0x20),
                    Some(bg),
                    Some(bg + 0x10),
                    Some(bg + 0x30),
                    Some(bg + 0x38),
                )
            })
            .unwrap_or((None, None, None, None, None));

        (
            from_ctor.or_else(|| from_caller.filter(|&o| o < 0x400)),
            scale_off,
            icon_off,
            button_icon_size_off,
            button_label_off,
            button_min_width_off,
            button_bg_off,
            button_border_off,
            button_height_off,
            button_pad_x_off,
        )
    };

    // 3. Decode `ActionRow` to extract `div_gap`, `div_style_mut`, `text_block`, `div_child_div`, `div_child_button`, `div_into_any`, `div_push_any`.
    let ar_calls: Vec<u64> = func_decode::decode_func_at(img, action_row_va)
        .into_iter()
        .filter_map(|s| match s.op {
            StepOp::Call { target } => resolve_real_call(img, target),
            _ => None,
        })
        .collect();

    let first_div = ar_calls
        .iter()
        .position(|&c| c == div_new_va)
        .ok_or_else(|| "ActionRow missing first div_new".to_owned())?;
    let second_div = ar_calls[first_div + 1..]
        .iter()
        .position(|&c| c == div_new_va)
        .map(|rel| first_div + 1 + rel)
        .ok_or_else(|| "ActionRow missing second div_new".to_owned())?;

    if second_div < 4 {
        return Err("ActionRow layout unexpected before second div_new".to_owned());
    }
    let div_child_div_va = ar_calls[second_div - 1];
    let text_block_va = ar_calls[second_div - 4];
    let div_child_button_va = ar_calls
        .iter()
        .rposition(|&c| c == div_child_div_va)
        .filter(|&pos| pos > second_div + 1)
        .map(|pos| ar_calls[pos - 1]);

    // Look for `div_gap` / `div_py` between `first_div` and `div_flex`: its body calls `div_style_mut` first.
    let mut div_gap_va = None;
    let mut div_style_mut_va = None;
    for &callee in &ar_calls[first_div + 1..second_div] {
        if callee == div_flex_va {
            break;
        }
        let csteps = func_decode::decode_func_at(img, callee);
        let first_call = csteps.iter().take(12).find_map(|s| match s.op {
            StepOp::Call { target } => resolve_real_call(img, target),
            _ => None,
        });
        let stores_two_qwords_to_x0 = csteps
            .iter()
            .take(16)
            .filter(|s| matches!(s.op, StepOp::Store { base: 0, size: 8, offset, .. } if (0x100..=0x300).contains(&offset)))
            .count()
            >= 2;
        if let (Some(sm), true) = (first_call, stores_two_qwords_to_x0) {
            div_gap_va = Some(callee);
            div_style_mut_va = Some(sm);
            break;
        }
    }

    // Inside `div_child_div`: 1st real call = `div_into_any`, 2nd real call = `div_push_any`.
    let child_calls: Vec<u64> = func_decode::decode_func_at(img, div_child_div_va)
        .into_iter()
        .filter_map(|s| match s.op {
            StepOp::Call { target } => resolve_real_call(img, target),
            _ => None,
        })
        .collect();
    let div_into_any_va = *child_calls
        .first()
        .ok_or_else(|| "div_into_any not found inside div_child_div".to_owned())?;
    let div_push_any_va = child_calls.get(1).copied();

    // `div_child_str` sits right next to `div_child_div` (same shape before `ret`: calls `<SharedString as IntoElement>::into_any_element`
    // then `div_push_any`, optionally followed by a `memcpy` on Windows MSVC).
    let div_child_str_va = div_push_any_va.and_then(|push_va| {
        let idx = img.function_starts.binary_search(&div_child_div_va).ok()?;
        let start = idx.saturating_sub(3);
        let end = (idx + 8).min(img.function_starts.len());
        for &cand in &img.function_starts[start..end] {
            if cand == div_child_div_va {
                continue;
            }
            let ccalls: Vec<u64> = func_decode::decode_func_at(img, cand)
                .into_iter()
                .take_while(|s| !matches!(s.op, StepOp::Ret))
                .filter_map(|s| match s.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                })
                .collect();
            if (ccalls.len() == 2 || ccalls.len() == 3)
                && ccalls[1] == push_va
                && ccalls[0] != div_into_any_va
            {
                return Some(cand);
            }
        }
        None
    });

    // 4. `div_id`, `div_interactivity`, `stateful_into_any` anchored on `"user-settings-sidebar-landmark"`.
    let mut div_id_va = None;
    let mut stateful_into_any_va = None;
    if let Some(lm_ref) = refs
        .iter()
        .find(|r| sidebar_landmark_vas.contains(&r.target_va))
    {
        if let Some(lm_fn) = img.find_function(lm_ref.insn_va) {
            let lm_steps = func_decode::decode_func(img, lm_fn.start, lm_fn.end);
            if let Some(lm_idx) = lm_steps.iter().position(|s| s.va == lm_ref.insn_va) {
                div_id_va = lm_steps[lm_idx + 1..]
                    .iter()
                    .take(12)
                    .find_map(|s| match s.op {
                        StepOp::Call { target } => resolve_real_call(img, target),
                        _ => None,
                    });
            }
            // `Stateful<Div>::into_any` lives right next to `Div::into_any` (macOS) or is the first call
            // inside `Div::child(Stateful<Div>)` called in `lm_fn` (Windows, next to `div_flex_col`).
            stateful_into_any_va = lm_steps.iter().rev().find_map(|s| {
                let StepOp::Call { target } = s.op else {
                    return None;
                };
                let mut real = resolve_real_call(img, target)?;
                if let Some(Step {
                    op: StepOp::Jump { target: dst },
                    ..
                }) = func_decode::decode_func(img, real, real + 8).first().copied()
                {
                    real = dst;
                }
                if real != div_into_any_va && real.abs_diff(div_into_any_va) <= 0x2000 {
                    let r = img.find_function(real)?;
                    if r.end.saturating_sub(r.start) >= 0x100 {
                        return Some(real);
                    }
                }
                None
            }).or_else(|| {
                lm_steps.iter().rev().find_map(|s| {
                    let StepOp::Call { target } = s.op else {
                        return None;
                    };
                    let wrapper = resolve_real_call(img, target)?;
                    let wr = img.find_function(wrapper)?;
                    let wsz = wr.end.saturating_sub(wr.start);
                    if !(0x40..=0x100).contains(&wsz) {
                        return None;
                    }
                    let first_inner = func_decode::decode_func(img, wr.start, wr.end)
                        .into_iter()
                        .take(24)
                        .find_map(|cs| match cs.op {
                            StepOp::Call { target } => resolve_real_call(img, target),
                            _ => None,
                        })?;
                    if first_inner == div_into_any_va || first_inner == div_flex_va || first_inner == div_flex_col_va {
                        return None;
                    }
                    if first_inner.abs_diff(div_flex_col_va) <= 0x2000
                        || first_inner.abs_diff(div_into_any_va) <= 0x2000
                    {
                        let r = img.find_function(first_inner)?;
                        if r.end.saturating_sub(r.start) >= 0x100 {
                            return Some(first_inner);
                        }
                    }
                    None
                })
            });
        }
    }

    let div_interactivity_va = div_id_va.and_then(|id_va| {
        func_decode::decode_func_at(img, id_va)
            .into_iter()
            .take(24)
            .find_map(|s| match s.op {
                StepOp::Call { target } => resolve_real_call(img, target),
                _ => None,
            })
    });

    let interactivity_occlude_off = locate_interactivity_occlude_off(img, div_new_va);
    let (mouse_down_vec_off, raw_vec_grow_rva, hitbox_is_hovered_rva) = match div_interactivity_va {
        Some(inter_va) => locate_mouse_down_helpers(img, tooltip_hover_vas, inter_va, refs),
        None => (None, None, None),
    };
    let (img_from_url_rva, img_into_element_rva, div_child_img_rva) =
        locate_img_helpers(img, banner_art_vas, refs);
    let (
        select_new_rva,
        select_options_rva,
        div_child_select_rva,
        select_selected_off,
        select_placeholder_off,
        select_on_change_off,
    ) = locate_select_helpers(img, add_game_select_vas, refs);

    let button_icon_only_off = button_icon_off.map(|o| o + 2);
    // Verified in `Button::render`: `bg - 0x10` (`+0x38`) is `Option<Rgba>` foreground icon/text color
    // (`rest/hover/active`), and `bg - 0x08` (`+0x40`) is `Option<Rgba>` hover foreground override.
    let button_fg_off = button_bg_off.and_then(|bg| bg.checked_sub(0x10));
    let button_hover_fg_off = button_bg_off.and_then(|bg| bg.checked_sub(0x08));

    let style = locate_style_offsets(img, style_ref_vas, justify_vas, refs);

    Ok(GpuiSigs {
        caller_loc_rva: img.va_to_rva(caller_loc_va),
        div_new_rva: img.va_to_rva(div_new_va),
        div_flex_rva: img.va_to_rva(div_flex_va),
        div_flex_col_rva: img.va_to_rva(div_flex_col_va),
        div_gap_rva: div_gap_va.map(|v| img.va_to_rva(v)),
        div_style_mut_rva: div_style_mut_va.map(|v| img.va_to_rva(v)),
        div_id_rva: div_id_va.map(|v| img.va_to_rva(v)),
        div_interactivity_rva: div_interactivity_va.map(|v| img.va_to_rva(v)),
        div_child_div_rva: img.va_to_rva(div_child_div_va),
        div_child_button_rva: div_child_button_va.map(|v| img.va_to_rva(v)),
        div_child_str_rva: div_child_str_va.map(|v| img.va_to_rva(v)),
        img_from_url_rva,
        img_into_element_rva,
        div_child_img_rva,
        div_into_any_rva: img.va_to_rva(div_into_any_va),
        stateful_into_any_rva: stateful_into_any_va.map(|v| img.va_to_rva(v)),
        div_push_any_rva: div_push_any_va.map(|v| img.va_to_rva(v)),
        interactivity_occlude_off,
        mouse_down_vec_off,
        raw_vec_grow_rva,
        hitbox_is_hovered_rva,
        text_block_rva: img.va_to_rva(text_block_va),
        switch_new_rva: img.va_to_rva(switch_new_va),
        switch_into_div_rva: img.va_to_rva(switch_into_div_va),
        switch_label_off,
        switch_desc_off,
        switch_on_change_off,
        button_new_rva: img.va_to_rva(button_new_va),
        button_on_click_off,
        button_variant_off,
        button_scale_off,
        button_icon_off,
        button_icon_only_off,
        button_icon_size_off,
        button_label_off,
        button_min_width_off,
        button_bg_off,
        button_border_off,
        button_fg_off,
        button_hover_fg_off,
        button_height_off,
        button_pad_x_off,
        select_new_rva,
        select_options_rva,
        div_child_select_rva,
        select_selected_off,
        select_placeholder_off,
        select_on_change_off,
        action_row_rva: img.va_to_rva(action_row_va),
        style,
    })
}
