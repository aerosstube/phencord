use std::sync::atomic::{AtomicUsize, Ordering};

use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};

use crate::memory::{self, TrampolinePage};
use crate::{HookError, InlineHook, Result};

/// 14-byte absolute jump: `jmp qword ptr [rip + 0]; .quad dest`
const DETOUR_BYTES: usize = 14;

fn emit_abs_jump(buf: &mut Vec<u8>, dest: u64) {
    buf.extend_from_slice(&[0xff, 0x25, 0x00, 0x00, 0x00, 0x00]);
    buf.extend_from_slice(&dest.to_le_bytes());
}

/// Installs an x86-64 inline detour at `target`, optionally publishing the trampoline into `slot`
/// with `Ordering::Release` before patching.
///
/// # Safety
/// `target` must be a valid function entry with matching ABI to `detour`.
pub unsafe fn attach_with_slot(
    target: usize,
    detour: usize,
    slot: Option<&AtomicUsize>,
) -> Result<InlineHook> {
    let mut probe = [0u8; 32];
    unsafe {
        std::ptr::copy_nonoverlapping(target as *const u8, probe.as_mut_ptr(), probe.len());
    }

    let mut decoder = Decoder::with_ip(64, &probe, target as u64, DecoderOptions::NONE);
    let mut stolen = 0usize;
    let mut insns = Vec::new();
    while stolen < DETOUR_BYTES {
        let insn = decoder.decode();
        if insn.is_invalid() || insn.len() == 0 {
            return Err(HookError::InvalidTarget { addr: target });
        }
        insns.push(insn);
        stolen += insn.len();
    }

    let original = probe[..stolen].to_vec();
    let mut tramp_code = Vec::with_capacity(stolen + 64);

    for insn in &insns {
        let offset = (insn.ip() - target as u64) as usize;
        let raw = &probe[offset..offset + insn.len()];
        if insn.is_ip_rel_memory_operand() {
            return Err(HookError::UnsupportedInstruction {
                addr: insn.ip() as usize,
                word: u32::from_le_bytes([
                    raw[0],
                    *raw.get(1).unwrap_or(&0),
                    *raw.get(2).unwrap_or(&0),
                    *raw.get(3).unwrap_or(&0),
                ]),
            });
        }
        if insn.op0_kind() == OpKind::NearBranch64 {
            let dest = insn.near_branch64();
            if dest >= target as u64 && dest < (target + stolen) as u64 {
                return Err(HookError::UnsupportedInstruction {
                    addr: insn.ip() as usize,
                    word: raw[0] as u32,
                });
            }
            match insn.mnemonic() {
                Mnemonic::Jmp => emit_abs_jump(&mut tramp_code, dest),
                Mnemonic::Call => {
                    // call qword ptr [rip + 2]; jmp short +8; .quad dest
                    tramp_code.extend_from_slice(&[0xff, 0x15, 0x02, 0x00, 0x00, 0x00, 0xeb, 0x08]);
                    tramp_code.extend_from_slice(&dest.to_le_bytes());
                }
                _ => {
                    return Err(HookError::UnsupportedInstruction {
                        addr: insn.ip() as usize,
                        word: raw[0] as u32,
                    });
                }
            }
        } else {
            tramp_code.extend_from_slice(raw);
        }
    }

    emit_abs_jump(&mut tramp_code, (target + stolen) as u64);
    let trampoline = TrampolinePage::from_code(&tramp_code)?;

    let mut patch = Vec::with_capacity(stolen);
    emit_abs_jump(&mut patch, detour as u64);
    patch.resize(stolen, 0x90);

    if let Some(s) = slot {
        s.store(trampoline.as_ptr() as usize, Ordering::Release);
    }

    if let Err(err) = unsafe { memory::write_code(target, &patch) } {
        if let Some(s) = slot {
            s.store(0, Ordering::Release);
        }
        return Err(err);
    }

    Ok(InlineHook {
        target,
        original,
        trampoline,
        _entry_thunk: None,
        detached: false,
    })
}
