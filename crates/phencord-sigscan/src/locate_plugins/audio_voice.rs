//! Audio, voice volume, call idle, voice join guard, and wildcard Gateway dispatch locators.

use std::collections::{BTreeSet, HashSet};

use crate::func_decode::{self, StepOp};
use crate::image::{Arch, BinaryImage};

use super::CodePatch;

/// Locates the shared non-generic `voice_join_guard(window, channel_id, flag, app) -> bool`
/// tail-called from the tiny wrapper invoked at the entry of `select_voice_channel`.
pub(super) fn locate_voice_join_guard(
    img: &BinaryImage<'_>,
    voice_join_funcs: &BTreeSet<(u64, u64)>,
) -> Option<u64> {
    for &(start, end) in voice_join_funcs {
        let size = end.saturating_sub(start);
        if !(0x120..=0x450).contains(&size) {
            continue;
        }
        let steps = func_decode::decode_func(img, start, end);
        for s in steps.iter().take(48) {
            let StepOp::Call { target } = s.op else {
                continue;
            };
            let Some(wrapper) = img.find_function(target) else {
                continue;
            };
            let wsize = wrapper.end.saturating_sub(wrapper.start);
            if !(8..=0x20).contains(&wsize) {
                continue;
            }
            let wsteps = func_decode::decode_func(img, wrapper.start, wrapper.end);
            // Tiny tail-jump thunk (`mov` + zero flag + `jmp/b` -> real guard `0x30..=0x120` bytes).
            let has_calls = wsteps.iter().any(|ws| matches!(ws.op, StepOp::Call { .. }));
            let tail_target = wsteps.iter().rev().find_map(|ws| match ws.op {
                StepOp::Jump { target: t } => Some(t),
                _ => None,
            });
            if !has_calls && wsteps.len() <= 6 {
                if let Some(inner_va) = tail_target {
                    if let Some(inner) = img.find_function(inner_va) {
                        let isize = inner.end.saturating_sub(inner.start);
                        if (0x30..=0x120).contains(&isize) {
                            return Some(img.va_to_rva(inner.start));
                        }
                    }
                }
            }
        }
    }
    None
}

pub(super) fn locate_sound_cmd_send(
    img: &BinaryImage<'_>,
    ringtone_funcs: &BTreeSet<(u64, u64)>,
) -> Option<u64> {
    for &(start, end) in ringtone_funcs {
        let steps = func_decode::decode_func(img, start, end);
        let mut seen = HashSet::new();
        for s in &steps {
            let StepOp::Call { target } = s.op else {
                continue;
            };
            if !seen.insert(target) {
                continue;
            }
            let Some(fr) = img.find_function(target) else {
                continue;
            };
            let size = fr.end.saturating_sub(fr.start);
            if !(0x60..=0x260).contains(&size) {
                continue;
            }
            if is_sound_cmd_send_fn(img, fr.start, fr.end) {
                return Some(img.va_to_rva(fr.start));
            }
        }
    }
    None
}

fn is_sound_cmd_send_fn(img: &BinaryImage<'_>, start: u64, end: u64) -> bool {
    let steps = func_decode::decode_func(img, start, end);
    let mut cond_branches = 0usize;
    let mut has_cmd_size_imm = false;
    let mut call_count = 0usize;

    for s in &steps {
        match s.op {
            StepOp::CondBranch => cond_branches += 1,
            StepOp::MovImm { value, .. } if (0x60..=0x100).contains(&value) && value % 8 == 0 => {
                has_cmd_size_imm = true;
            }
            StepOp::Call { .. } => call_count += 1,
            _ => {}
        }
    }
    cond_branches >= 2 && has_cmd_size_imm && call_count >= 3
}

pub(super) fn locate_set_user_volume(
    img: &BinaryImage<'_>,
    user_vol_funcs: &BTreeSet<(u64, u64)>,
) -> (Option<u64>, Option<CodePatch>) {
    // Prefer the compact async poll wrapper (`size <= 0x120`) which directly calls `set_user_volume`.
    let mut ordered: Vec<(u64, u64)> = user_vol_funcs.iter().copied().collect();
    ordered.sort_by_key(|(s, e)| e.saturating_sub(*s));

    for (start, end) in ordered {
        if end.saturating_sub(start) > 0x160 {
            continue;
        }
        let steps = func_decode::decode_func(img, start, end);
        for s in &steps {
            let StepOp::Call { target } = s.op else {
                continue;
            };
            let Some(fr) = img.find_function(target) else {
                continue;
            };
            let size = fr.end.saturating_sub(fr.start);
            if !(0x300..=0x2000).contains(&size) {
                continue;
            }
            if let Some(patch) = find_volume_200_clamp_patch(img, fr.start, fr.end) {
                return (Some(img.va_to_rva(fr.start)), Some(patch));
            }
        }
    }
    (None, None)
}

fn find_volume_200_clamp_patch(
    img: &BinaryImage<'_>,
    start: u64,
    end: u64,
) -> Option<CodePatch> {
    match img.arch {
        Arch::Arm64 => find_volume_200_clamp_arm64(img, start, end),
        Arch::X64 => find_volume_200_clamp_x64(img, start, end),
    }
}

/// On AArch64, `set_user_volume` loads `200.0f32` (`0x4348_0000`) via `MOVZ wRd, #0x4348, LSL #16`
/// (`0x52a8_6900 | rd`). Patching the immediate to `0x447a` (`1000.0f32`) safely raises the
/// internal ceiling to `1000%` while preserving NaN/negative clamping.
fn find_volume_200_clamp_arm64(
    img: &BinaryImage<'_>,
    start: u64,
    end: u64,
) -> Option<CodePatch> {
    const MOVZ_200_MASK: u32 = 0xffff_ffe0;
    const MOVZ_200_BITS: u32 = 0x52a8_6900; // movz wRd, #0x4348, lsl #16 (200.0f32)
    const IMM16_1000_F32: u32 = 0x447a; // 0x447a_0000 = 1000.0f32

    let len = end.saturating_sub(start).min(0x2000) as usize;
    let bytes = img.text.slice_at(start, len)?;
    let (chunks, _) = bytes.as_chunks::<4>();

    for (idx, chunk) in chunks.iter().enumerate() {
        let word = u32::from_le_bytes(*chunk);
        if (word & MOVZ_200_MASK) == MOVZ_200_BITS {
            // Confirm an `fcsel ..., gt` follows within 4 instructions (the upper-bound clamp).
            let has_fcsel_gt = chunks
                .get(idx + 1..idx.saturating_add(6).min(chunks.len()))
                .is_some_and(|window| {
                    window
                        .iter()
                        .any(|w| (u32::from_le_bytes(*w) & 0xffe0_fc00) == 0x1e20_cc00)
                });
            if has_fcsel_gt {
                let patched = (word & !0x001f_ffe0) | (IMM16_1000_F32 << 5);
                return Some(CodePatch {
                    rva: img.va_to_rva(start + (idx * 4) as u64),
                    orig_bytes: word.to_le_bytes().to_vec(),
                    patch_bytes: patched.to_le_bytes().to_vec(),
                });
            }
        }
    }
    None
}

/// On x86_64, `set_user_volume` loads `200.0f32` (`0x4348_0000`) via `movss xmmR, [rip+disp]`
/// followed by `minss` clamping against `xmmR`:
/// - `minss xmmR, xmmSrc` (`dst == xmmR`): rewrite opcode `0x5d` (`MINSS`) to `0x10` (`MOVSS`)
///   so `xmmR = xmmSrc` (preserving `max(0.0, v)` while removing the 200% ceiling).
/// - `minss xmmDst, xmmR` (`src == xmmR`): replace with NOPs (`0x90`) so `xmmDst` stays intact.
#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
pub(super) fn find_volume_200_clamp_x64(
    img: &BinaryImage<'_>,
    start: u64,
    end: u64,
) -> Option<CodePatch> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

    let len = end.saturating_sub(start).min(0x2000) as usize;
    let bytes = img.text.slice_at(start, len)?;
    let mut dec = Decoder::with_ip(64, bytes, start, DecoderOptions::NONE);
    let mut reg_200: Option<(Register, u8)> = None;

    while dec.can_decode() {
        let insn = dec.decode();
        if insn.mnemonic() == Mnemonic::Movss
            && insn.op0_kind() == OpKind::Register
            && insn.is_ip_rel_memory_operand()
        {
            let tgt = insn.ip_rel_memory_address();
            if let Some(raw) = img.read_va(tgt, 4) {
                if raw == 200.0f32.to_le_bytes() {
                    reg_200 = Some((insn.op0_register(), 3));
                    continue;
                }
            }
        }
        if let Some((xmm_200, rem)) = reg_200 {
            reg_200 = if rem > 1 {
                Some((xmm_200, rem - 1))
            } else {
                None
            };
            if insn.mnemonic() == Mnemonic::Minss
                && insn.op0_kind() == OpKind::Register
                && insn.op1_kind() == OpKind::Register
            {
                let dst = insn.op0_register();
                let src = insn.op1_register();
                let off = (insn.ip() - start) as usize;
                let ilen = insn.len();
                let raw = bytes.get(off..off + ilen)?;
                // Expect `F3 [REX] 0F 5D ModRM` (register-register `minss xmm, xmm`).
                if raw.len() >= 4
                    && raw[0] == 0xf3
                    && raw[raw.len() - 3] == 0x0f
                    && raw[raw.len() - 2] == 0x5d
                    && (raw[raw.len() - 1] & 0xc0) == 0xc0
                {
                    if dst == xmm_200 && src != xmm_200 {
                        let mut patched = raw.to_vec();
                        let op_idx = patched.len() - 2;
                        patched[op_idx] = 0x10; // MOVSS xmm_200, xmm_vol
                        return Some(CodePatch {
                            rva: img.va_to_rva(insn.ip()),
                            orig_bytes: raw.to_vec(),
                            patch_bytes: patched,
                        });
                    } else if src == xmm_200 && dst != xmm_200 {
                        return Some(CodePatch {
                            rva: img.va_to_rva(insn.ip()),
                            orig_bytes: raw.to_vec(),
                            patch_bytes: vec![0x90; raw.len()],
                        });
                    }
                }
            }
            if insn.op0_kind() == OpKind::Register && insn.op0_register() == xmm_200 {
                reg_200 = None;
            }
        }
    }
    None
}

#[cfg(not(any(target_arch = "x86_64", feature = "all-targets")))]
fn find_volume_200_clamp_x64(
    _img: &BinaryImage<'_>,
    _start: u64,
    _end: u64,
) -> Option<CodePatch> {
    None
}

pub(super) fn locate_call_idle_poll(
    img: &BinaryImage<'_>,
    call_idle_funcs: &BTreeSet<(u64, u64)>,
) -> Option<u64> {
    for &(start, end) in call_idle_funcs {
        let size = end.saturating_sub(start);
        if (0x300..=0x2000).contains(&size) {
            return Some(img.va_to_rva(start));
        }
    }
    None
}

pub(super) fn locate_gateway_dispatch(
    img: &BinaryImage<'_>,
    dispatch_observer_rvas: &[u64],
) -> Option<u64> {
    for &rva in dispatch_observer_rvas {
        let va = img.base_va + rva;
        let Some(fr) = img.find_function(va) else {
            continue;
        };
        if has_wildcard_star_constant(img, fr.start, fr.end) {
            return Some(img.va_to_rva(fr.start));
        }
    }
    None
}

fn has_wildcard_star_constant(img: &BinaryImage<'_>, start: u64, end: u64) -> bool {
    match img.arch {
        Arch::Arm64 => {
            let Some(bytes) = img
                .text
                .slice_at(start, end.saturating_sub(start).min(0x1000) as usize)
            else {
                return false;
            };
            let (chunks, _) = bytes.as_chunks::<4>();
            // `movz wRd, #0x2a` ('*' wildcard observer pattern check)
            chunks
                .iter()
                .any(|c| (u32::from_le_bytes(*c) & 0xffff_ffe0) == 0x5280_0540)
        }
        Arch::X64 => has_wildcard_star_x64(img, start, end),
    }
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
fn has_wildcard_star_x64(img: &BinaryImage<'_>, start: u64, end: u64) -> bool {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};

    let Some(bytes) = img
        .text
        .slice_at(start, end.saturating_sub(start).min(0x1000) as usize)
    else {
        return false;
    };
    let mut dec = Decoder::with_ip(64, bytes, start, DecoderOptions::NONE);
    while dec.can_decode() {
        let insn = dec.decode();
        if insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Memory
            && matches!(
                insn.op1_kind(),
                OpKind::Immediate32 | OpKind::Immediate32to64 | OpKind::Immediate8
            )
            && insn.immediate(1) == 0x2a
        {
            return true;
        }
    }
    false
}

#[cfg(not(any(target_arch = "x86_64", feature = "all-targets")))]
fn has_wildcard_star_x64(_img: &BinaryImage<'_>, _start: u64, _end: u64) -> bool {
    false
}
