//! Lightweight per-function instruction decoder for AArch64 and x86-64.
//!
//! Used by Settings and GPUI locators to inspect individual functions once anchor
//! references have narrowed the search space down to a handful of functions.

use std::collections::HashSet;

use crate::image::{Arch, BinaryFormat, BinaryImage};

/// Returns `true` if `reg` is a stack/frame pointer (`sp/x29` on arm64, `rsp/rbp` on x64)
/// so struct-field offset scanners never mistake stack locals or MSVC SEH drop flags for fields.
#[inline]
pub(crate) fn is_stack_reg(arch: Arch, reg: u8) -> bool {
    match arch {
        Arch::Arm64 => reg == 31 || reg == 29,
        Arch::X64 => reg == 4 || reg == 5,
    }
}

/// First integer/pointer argument register id (`x0` on arm64, `rcx` on Win64 PE, `rdi` on SysV x64).
#[inline]
pub(crate) fn arg0_reg(img: &BinaryImage<'_>) -> u8 {
    match (img.arch, img.format) {
        (Arch::Arm64, _) => 0,
        (Arch::X64, BinaryFormat::Pe) => 1,
        (Arch::X64, _) => 7,
    }
}

/// Second integer/pointer argument register id (`x1` on arm64, `rdx` on Win64 PE, `rsi` on SysV x64).
#[inline]
pub(crate) fn arg1_reg(img: &BinaryImage<'_>) -> u8 {
    match (img.arch, img.format) {
        (Arch::Arm64, _) => 1,
        (Arch::X64, BinaryFormat::Pe) => 2,
        (Arch::X64, _) => 6,
    }
}

/// Indirect-return (`sret`) register id (`x8` on arm64, `rcx` on Win64 PE, `rdi` on SysV x64).
#[inline]
pub(crate) fn sret_reg(img: &BinaryImage<'_>) -> u8 {
    match (img.arch, img.format) {
        (Arch::Arm64, _) => 8,
        (Arch::X64, BinaryFormat::Pe) => 1,
        (Arch::X64, _) => 7,
    }
}

#[inline]
fn sign_extend(val: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((val << shift) as i64) >> shift
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOp {
    Call { target: u64 },
    Jump { target: u64 },
    CondBranch,
    Addr { reg: u8, target: u64 },
    AddImm { rd: u8, rn: u8, imm: i64 },
    MovReg { rd: u8, rm: u8 },
    Load { reg: u8, base: u8, offset: i64, size: u8 },
    PreIdxLoad { base: u8, offset: i64 },
    Store {
        reg: Option<u8>,
        base: u8,
        offset: i64,
        size: u8,
        imm: Option<u64>,
    },
    MovImm { reg: u8, value: u64 },
    Ret,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub va: u64,
    pub len: u8,
    pub op: StepOp,
}

/// Decodes all instructions inside `[start, end)` into normalized [`Step`]s.
pub fn decode_func(img: &BinaryImage<'_>, start: u64, end: u64) -> Vec<Step> {
    let Some(bytes) = img.text.slice_at(start, end.saturating_sub(start) as usize) else {
        return Vec::new();
    };
    match img.arch {
        Arch::Arm64 => decode_arm64(start, bytes),
        Arch::X64 => decode_x64(start, bytes),
    }
}

/// Decodes a function given its start VA (looking up its end in `function_starts`).
/// Always starts decoding at `start` (never backtracks into a preceding function if `start`
/// is an unrecorded leaf function inside a `.pdata` gap).
pub fn decode_func_at(img: &BinaryImage<'_>, start: u64) -> Vec<Step> {
    let Some(range) = img.find_function(start) else {
        return Vec::new();
    };
    let effective_start = start.max(range.start);
    decode_func(img, effective_start, range.end)
}

/// Resolves tiny LLVM outlined stubs (up to 6 instructions with no calls/ret ending in a tail `Jump`)
/// to their real destination function VA.
pub fn through_outlined(img: &BinaryImage<'_>, mut target: u64) -> u64 {
    for _ in 0..3 {
        let Some(range) = img.find_function(target) else {
            break;
        };
        let size = range.end.saturating_sub(range.start);
        if size == 0 || size > 32 {
            break;
        }
        let steps = decode_func(img, target, range.end);
        // Stop at the first terminal instruction (Jump or Ret).
        let mut tail = None;
        for (i, s) in steps.iter().enumerate() {
            if i > 6 {
                break;
            }
            match s.op {
                StepOp::Jump { target: dst } => {
                    tail = Some(dst);
                    break;
                }
                StepOp::Call { .. } | StepOp::Ret | StepOp::CondBranch => {
                    tail = None;
                    break;
                }
                _ => {}
            }
        }
        match tail {
            Some(dst) if dst != target => target = dst,
            _ => break,
        }
    }
    target
}

/// Returns `(site_va, resolved_target_va)` for every call in `[start, end)`.
pub fn func_calls(img: &BinaryImage<'_>, start: u64, end: u64) -> Vec<(u64, u64)> {
    decode_func(img, start, end)
        .into_iter()
        .filter_map(|s| match s.op {
            StepOp::Call { target } => Some((s.va, through_outlined(img, target))),
            _ => None,
        })
        .collect()
}

/// Scans the entire `.text` section for direct calls/tail-jumps targeting any VA in `targets`.
pub fn find_callers(img: &BinaryImage<'_>, targets: &HashSet<u64>) -> Vec<(u64, u64)> {
    if targets.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let base_va = img.text.va;
    let bytes = img.text.bytes;
    match img.arch {
        Arch::Arm64 => {
            for (idx, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
                let word = u32::from_le_bytes(*chunk);
                if (word & 0x7c00_0000) == 0x1400_0000 {
                    let imm26 = sign_extend((word & 0x03ff_ffff) as u64, 26) << 2;
                    let pc = base_va + (idx as u64) * 4;
                    let dst = (pc as i64).wrapping_add(imm26) as u64;
                    if targets.contains(&dst) {
                        hits.push((pc, dst));
                    }
                }
            }
        }
        Arch::X64 => {
            if bytes.len() >= 5 {
                for i in 0..bytes.len() - 4 {
                    let op = bytes[i];
                    if op == 0xe8 || op == 0xe9 {
                        let rel = i32::from_le_bytes(bytes[i + 1..i + 5].try_into().unwrap()) as i64;
                        let next_rip = base_va + (i + 5) as u64;
                        let dst = (next_rip as i64).wrapping_add(rel) as u64;
                        if targets.contains(&dst) {
                            hits.push((base_va + i as u64, dst));
                        }
                    }
                }
            }
        }
    }
    hits
}

fn decode_arm64(start: u64, bytes: &[u8]) -> Vec<Step> {
    let mut out = Vec::with_capacity(bytes.len() / 4);
    let mut adrp_page = [0u64; 32];
    let mut adrp_valid = [false; 32];

    for (idx, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let word = u32::from_le_bytes(*chunk);
        let pc = start + (idx as u64) * 4;

        // ADRP / ADR
        if (word & 0x1f00_0000) == 0x1000_0000 {
            let rd = (word & 0x1f) as usize;
            let immlo = ((word >> 29) & 0x3) as u64;
            let immhi = ((word >> 5) & 0x7ffff) as u64;
            let imm = sign_extend((immhi << 2) | immlo, 21);
            if (word >> 31) != 0 {
                let page = ((pc & !0xfff) as i64).wrapping_add(imm << 12) as u64;
                adrp_page[rd] = page;
                adrp_valid[rd] = true;
                out.push(Step {
                    va: pc,
                    len: 4,
                    op: StepOp::Other,
                });
            } else {
                let target = (pc as i64).wrapping_add(imm) as u64;
                adrp_valid[rd] = false;
                out.push(Step {
                    va: pc,
                    len: 4,
                    op: StepOp::Addr {
                        reg: rd as u8,
                        target,
                    },
                });
            }
            continue;
        }

        // ADD immediate (64-bit)
        if (word & 0xff80_0000) == 0x9100_0000 {
            let shift = ((word >> 22) & 1) * 12;
            let imm12 = ((word >> 10) & 0xfff) as u64;
            let rn = ((word >> 5) & 0x1f) as usize;
            let rd = (word & 0x1f) as usize;
            let imm = imm12 << shift;
            if adrp_valid[rn] {
                let target = adrp_page[rn].wrapping_add(imm);
                if rd != rn {
                    adrp_valid[rd] = false;
                }
                out.push(Step {
                    va: pc,
                    len: 4,
                    op: StepOp::Addr {
                        reg: rd as u8,
                        target,
                    },
                });
            } else {
                adrp_valid[rd] = false;
                out.push(Step {
                    va: pc,
                    len: 4,
                    op: StepOp::AddImm {
                        rd: rd as u8,
                        rn: rn as u8,
                        imm: imm as i64,
                    },
                });
            }
            continue;
        }

        // MOV Xd, Xm (`ORR Xd, XZR, Xm`): 0xaa00_03e0
        if (word & 0xffe0_ffe0) == 0xaa00_03e0 {
            let rd = (word & 0x1f) as u8;
            let rm = ((word >> 16) & 0x1f) as u8;
            adrp_valid[rd as usize] = false;
            out.push(Step {
                va: pc,
                len: 4,
                op: StepOp::MovReg { rd, rm },
            });
            continue;
        }

        // B / BL
        if (word & 0x7c00_0000) == 0x1400_0000 {
            let imm26 = sign_extend((word & 0x03ff_ffff) as u64, 26) << 2;
            let target = (pc as i64).wrapping_add(imm26) as u64;
            adrp_valid = [false; 32];
            let op = if (word >> 31) != 0 {
                StepOp::Call { target }
            } else {
                StepOp::Jump { target }
            };
            out.push(Step { va: pc, len: 4, op });
            continue;
        }

        // Conditional branches (B.cond, CBZ/CBNZ, TBZ/TBNZ)
        if (word & 0xff00_0010) == 0x5400_0000
            || (word & 0x7e00_0000) == 0x3400_0000
            || (word & 0x7e00_0000) == 0x3600_0000
        {
            out.push(Step {
                va: pc,
                len: 4,
                op: StepOp::CondBranch,
            });
            continue;
        }

        // RET
        if word == 0xd65f_03c0 {
            adrp_valid = [false; 32];
            out.push(Step {
                va: pc,
                len: 4,
                op: StepOp::Ret,
            });
            continue;
        }

        // MOVZ (32-bit or 64-bit): bits[30:23] == 0b10100101
        if (word & 0x7f80_0000) == 0x5280_0000 {
            let hw = ((word >> 21) & 3) * 16;
            let imm16 = ((word >> 5) & 0xffff) as u64;
            let rd = (word & 0x1f) as u8;
            adrp_valid[rd as usize] = false;
            out.push(Step {
                va: pc,
                len: 4,
                op: StepOp::MovImm {
                    reg: rd,
                    value: imm16 << hw,
                },
            });
            continue;
        }

        // MOVN (32-bit or 64-bit): bits[30:23] == 0b00100101 (e.g. `mov w9, #-1`)
        if (word & 0x7f80_0000) == 0x1280_0000 {
            let is64 = (word >> 31) != 0;
            let hw = ((word >> 21) & 3) * 16;
            let imm16 = ((word >> 5) & 0xffff) as u64;
            let rd = (word & 0x1f) as u8;
            let val = if is64 {
                !(imm16 << hw)
            } else {
                (!(imm16 << hw) as u32) as u64
            };
            adrp_valid[rd as usize] = false;
            out.push(Step {
                va: pc,
                len: 4,
                op: StepOp::MovImm { reg: rd, value: val },
            });
            continue;
        }

        // LDR / STR unsigned immediate (1, 2, 4, 8 bytes): bits[29:24] == 0b111001
        if (word & 0x3f00_0000) == 0x3900_0000 {
            let size_code = (word >> 30) & 3;
            let opc = (word >> 22) & 3;
            let imm12 = ((word >> 10) & 0xfff) as i64;
            let rn = ((word >> 5) & 0x1f) as u8;
            let rt = (word & 0x1f) as u8;
            let byte_size = 1u8 << size_code;
            let offset = imm12 * (byte_size as i64);
            if opc == 1 {
                adrp_valid[rt as usize] = false;
                out.push(Step {
                    va: pc,
                    len: 4,
                    op: StepOp::Load {
                        reg: rt,
                        base: rn,
                        offset,
                        size: byte_size,
                    },
                });
                continue;
            } else if opc == 0 {
                out.push(Step {
                    va: pc,
                    len: 4,
                    op: StepOp::Store {
                        reg: Some(rt),
                        base: rn,
                        offset,
                        size: byte_size,
                        imm: if rt == 31 { Some(0) } else { None },
                    },
                });
                continue;
            }
        }

        // Any pre-indexed load/store (`ldr/ldrb/ldr q [xn, #imm9]!`): (word & 0x3b20_0c00) == 0x3800_0c00
        if (word & 0x3b20_0c00) == 0x3800_0c00 {
            let imm9 = sign_extend(((word >> 12) & 0x1ff) as u64, 9);
            let rn = ((word >> 5) & 0x1f) as u8;
            let rt = (word & 0x1f) as u8;
            adrp_valid[rt as usize] = false;
            // For LDRB pre-indexed specifically, Switch::label/desc also matches `StepOp::Load { size: 1 }`.
            let op = if (word & 0xffe0_0c00) == 0x3840_0c00
                && (0x20..=0x180).contains(&imm9)
                && rn != 3
            {
                StepOp::Load {
                    reg: rt,
                    base: rn,
                    offset: imm9,
                    size: 1,
                }
            } else {
                StepOp::PreIdxLoad {
                    base: rn,
                    offset: imm9,
                }
            };
            out.push(Step { va: pc, len: 4, op });
            continue;
        }

        // STP 64-bit signed offset (`stp xt1, xt2, [xn, #imm7*8]`): bits[31:22] == 0b1010100100 (0xa900_0000)
        if (word & 0xffc0_0000) == 0xa900_0000 {
            let imm7 = sign_extend(((word >> 15) & 0x7f) as u64, 7) * 8;
            let rn = ((word >> 5) & 0x1f) as u8;
            let rt1 = (word & 0x1f) as u8;
            out.push(Step {
                va: pc,
                len: 4,
                op: StepOp::Store {
                    reg: Some(rt1),
                    base: rn,
                    offset: imm7,
                    size: 8,
                    imm: None,
                },
            });
            continue;
        }

        out.push(Step {
            va: pc,
            len: 4,
            op: StepOp::Other,
        });
    }

    out
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
fn decode_x64(start: u64, bytes: &[u8]) -> Vec<Step> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

    fn reg_id(r: Register) -> u8 {
        match r {
            Register::RAX | Register::EAX | Register::AX | Register::AL => 0,
            Register::RCX | Register::ECX | Register::CX | Register::CL => 1,
            Register::RDX | Register::EDX | Register::DX | Register::DL => 2,
            Register::RBX | Register::EBX | Register::BX | Register::BL => 3,
            Register::RSP | Register::ESP | Register::SP | Register::SPL => 4,
            Register::RBP | Register::EBP | Register::BP | Register::BPL => 5,
            Register::RSI | Register::ESI | Register::SI | Register::SIL => 6,
            Register::RDI | Register::EDI | Register::DI | Register::DIL => 7,
            Register::R8 | Register::R8D | Register::R8W | Register::R8L => 8,
            Register::R9 | Register::R9D | Register::R9W | Register::R9L => 9,
            Register::R10 | Register::R10D | Register::R10W | Register::R10L => 10,
            Register::R11 | Register::R11D | Register::R11W | Register::R11L => 11,
            Register::R12 | Register::R12D | Register::R12W | Register::R12L => 12,
            Register::R13 | Register::R13D | Register::R13W | Register::R13L => 13,
            Register::R14 | Register::R14D | Register::R14W | Register::R14L => 14,
            Register::R15 | Register::R15D | Register::R15W | Register::R15L => 15,
            _ => 255,
        }
    }

    fn mem_bytes(sz: iced_x86::MemorySize) -> u8 {
        use iced_x86::MemorySize;
        match sz {
            MemorySize::UInt8 | MemorySize::Int8 => 1,
            MemorySize::UInt16 | MemorySize::Int16 => 2,
            MemorySize::UInt32 | MemorySize::Int32 | MemorySize::Float32 => 4,
            _ => 8,
        }
    }

    fn imm_signed(insn: &iced_x86::Instruction, op: u32) -> Option<i64> {
        match insn.op_kind(op) {
            OpKind::Immediate8 => Some(insn.immediate8() as i8 as i64),
            OpKind::Immediate8to16 => Some(insn.immediate8to16() as i64),
            OpKind::Immediate8to32 => Some(insn.immediate8to32() as i64),
            OpKind::Immediate8to64 => Some(insn.immediate8to64()),
            OpKind::Immediate16 => Some(insn.immediate16() as i16 as i64),
            OpKind::Immediate32 => Some(insn.immediate32() as i32 as i64),
            OpKind::Immediate32to64 => Some(insn.immediate32to64()),
            OpKind::Immediate64 => Some(insn.immediate64() as i64),
            _ => None,
        }
    }

    fn imm_unsigned(insn: &iced_x86::Instruction, op: u32) -> Option<u64> {
        match insn.op_kind(op) {
            OpKind::Immediate8
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate32to64
            | OpKind::Immediate64 => Some(insn.immediate(op)),
            _ => None,
        }
    }

    let mut dec = Decoder::with_ip(64, bytes, start, DecoderOptions::NONE);
    let mut out = Vec::new();
    let mut pending_push_imm: Option<u64> = None;
    while dec.can_decode() {
        let insn = dec.decode();
        let va = insn.ip();
        let len = insn.len() as u8;
        let mn = insn.mnemonic();

        if mn == Mnemonic::Push {
            if let Some(v) = imm_unsigned(&insn, 0) {
                pending_push_imm = Some(v);
                out.push(Step {
                    va,
                    len,
                    op: StepOp::Other,
                });
                continue;
            }
        }
        let pushed_imm = pending_push_imm.take();

        let op = match mn {
            Mnemonic::Pop if insn.op0_kind() == OpKind::Register && pushed_imm.is_some() => {
                StepOp::MovImm {
                    reg: reg_id(insn.op0_register()),
                    value: pushed_imm.unwrap(),
                }
            }
            Mnemonic::Call if insn.op0_kind() == OpKind::NearBranch64 => StepOp::Call {
                target: insn.near_branch64(),
            },
            Mnemonic::Jmp if insn.op0_kind() == OpKind::NearBranch64 => StepOp::Jump {
                target: insn.near_branch64(),
            },
            Mnemonic::Je
            | Mnemonic::Jne
            | Mnemonic::Ja
            | Mnemonic::Jae
            | Mnemonic::Jb
            | Mnemonic::Jbe
            | Mnemonic::Jg
            | Mnemonic::Jge
            | Mnemonic::Jl
            | Mnemonic::Jle => StepOp::CondBranch,
            Mnemonic::Ret => StepOp::Ret,
            Mnemonic::Lea
                if insn.op0_kind() == OpKind::Register
                    && insn.op1_kind() == OpKind::Memory
                    && insn.memory_base() == Register::RIP =>
            {
                StepOp::Addr {
                    reg: reg_id(insn.op0_register()),
                    target: insn.memory_displacement64(),
                }
            }
            Mnemonic::Lea
                if insn.op0_kind() == OpKind::Register
                    && insn.op1_kind() == OpKind::Memory
                    && insn.memory_base() != Register::RIP
                    && insn.memory_base() != Register::None
                    && insn.memory_index() == Register::None =>
            {
                StepOp::AddImm {
                    rd: reg_id(insn.op0_register()),
                    rn: reg_id(insn.memory_base()),
                    imm: insn.memory_displacement64() as i64,
                }
            }
            Mnemonic::Add if insn.op0_kind() == OpKind::Register => {
                if let Some(imm) = imm_signed(&insn, 1) {
                    let r = reg_id(insn.op0_register());
                    StepOp::AddImm { rd: r, rn: r, imm }
                } else {
                    StepOp::Other
                }
            }
            Mnemonic::Sub if insn.op0_kind() == OpKind::Register => {
                if let Some(imm) = imm_signed(&insn, 1) {
                    let r = reg_id(insn.op0_register());
                    StepOp::AddImm {
                        rd: r,
                        rn: r,
                        imm: imm.wrapping_neg(),
                    }
                } else {
                    StepOp::Other
                }
            }
            Mnemonic::Xor
                if insn.op0_kind() == OpKind::Register
                    && insn.op1_kind() == OpKind::Register
                    && reg_id(insn.op0_register()) == reg_id(insn.op1_register()) =>
            {
                StepOp::MovImm {
                    reg: reg_id(insn.op0_register()),
                    value: 0,
                }
            }
            Mnemonic::Mov
                if insn.op0_kind() == OpKind::Register
                    && insn.op1_kind() == OpKind::Register =>
            {
                StepOp::MovReg {
                    rd: reg_id(insn.op0_register()),
                    rm: reg_id(insn.op1_register()),
                }
            }
            Mnemonic::Mov | Mnemonic::Movzx
                if insn.op0_kind() == OpKind::Register
                    && insn.op1_kind() == OpKind::Memory
                    && insn.memory_base() != Register::RIP
                    && insn.memory_base() != Register::None =>
            {
                let sz = mem_bytes(insn.memory_size());
                StepOp::Load {
                    reg: reg_id(insn.op0_register()),
                    base: reg_id(insn.memory_base()),
                    offset: insn.memory_displacement64() as i64,
                    size: sz,
                }
            }
            Mnemonic::Cmp | Mnemonic::Test
                if insn.op0_kind() == OpKind::Memory
                    && insn.memory_base() != Register::RIP
                    && insn.memory_base() != Register::None =>
            {
                let sz = mem_bytes(insn.memory_size());
                StepOp::Load {
                    reg: 255,
                    base: reg_id(insn.memory_base()),
                    offset: insn.memory_displacement64() as i64,
                    size: sz,
                }
            }
            Mnemonic::Mov
                if insn.op0_kind() == OpKind::Memory
                    && insn.memory_base() != Register::RIP
                    && insn.memory_base() != Register::None =>
            {
                let sz = mem_bytes(insn.memory_size());
                let (reg, imm) = match insn.op1_kind() {
                    OpKind::Register => (Some(reg_id(insn.op1_register())), None),
                    _ => (None, imm_unsigned(&insn, 1)),
                };
                StepOp::Store {
                    reg,
                    base: reg_id(insn.memory_base()),
                    offset: insn.memory_displacement64() as i64,
                    size: sz,
                    imm,
                }
            }
            Mnemonic::And
                if insn.op0_kind() == OpKind::Memory
                    && insn.memory_base() != Register::RIP
                    && insn.memory_base() != Register::None
                    && imm_unsigned(&insn, 1) == Some(0) =>
            {
                let sz = mem_bytes(insn.memory_size());
                StepOp::Store {
                    reg: None,
                    base: reg_id(insn.memory_base()),
                    offset: insn.memory_displacement64() as i64,
                    size: sz,
                    imm: Some(0),
                }
            }
            Mnemonic::Or
                if insn.op0_kind() == OpKind::Memory
                    && insn.memory_base() != Register::RIP
                    && insn.memory_base() != Register::None
                    && imm_signed(&insn, 1) == Some(-1) =>
            {
                let sz = mem_bytes(insn.memory_size());
                let all_ones = match sz {
                    1 => 0xff,
                    2 => 0xffff,
                    4 => 0xffff_ffff,
                    _ => u64::MAX,
                };
                StepOp::Store {
                    reg: None,
                    base: reg_id(insn.memory_base()),
                    offset: insn.memory_displacement64() as i64,
                    size: sz,
                    imm: Some(all_ones),
                }
            }
            Mnemonic::Mov if insn.op0_kind() == OpKind::Register => {
                if let Some(value) = imm_unsigned(&insn, 1) {
                    StepOp::MovImm {
                        reg: reg_id(insn.op0_register()),
                        value,
                    }
                } else {
                    StepOp::Other
                }
            }
            _ => StepOp::Other,
        };
        out.push(Step { va, len, op });
    }
    out
}

#[cfg(not(any(target_arch = "x86_64", feature = "all-targets")))]
fn decode_x64(_start: u64, _bytes: &[u8]) -> Vec<Step> {
    Vec::new()
}

#[cfg(all(test, any(target_arch = "x86_64", feature = "all-targets")))]
mod tests {
    use super::*;

    #[test]
    fn decode_x64_emits_add_mov_zero_push_pop_cmp_and_or_ops() {
        let code: &[u8] = &[
            0x48, 0x8d, 0x81, 0x80, 0x01, 0x00, 0x00, // lea rax, [rcx + 0x180]
            0x48, 0x81, 0xc0, 0x80, 0xfe, 0xff, 0xff, // add rax, -0x180
            0x48, 0x83, 0xec, 0x28, // sub rsp, 0x28
            0x31, 0xc0, // xor eax, eax
            0x48, 0x89, 0xca, // mov rdx, rcx
            0x6a, 0x07, // push 7
            0x58, // pop rax
            0x80, 0xb9, 0x5c, 0x06, 0x00, 0x00, 0x07, // cmp byte ptr [rcx + 0x65c], 7
            0x48, 0x83, 0x61, 0x10, 0x00, // and qword ptr [rcx + 0x10], 0
            0x83, 0x49, 0x20, 0xff, // or dword ptr [rcx + 0x20], -1
        ];
        let steps = decode_x64(0x1000, code);
        let ops: Vec<StepOp> = steps.into_iter().map(|s| s.op).collect();
        assert_eq!(
            ops,
            vec![
                StepOp::AddImm {
                    rd: 0,
                    rn: 1,
                    imm: 0x180
                },
                StepOp::AddImm {
                    rd: 0,
                    rn: 0,
                    imm: -0x180
                },
                StepOp::AddImm {
                    rd: 4,
                    rn: 4,
                    imm: -0x28
                },
                StepOp::MovImm { reg: 0, value: 0 },
                StepOp::MovReg { rd: 2, rm: 1 },
                StepOp::Other, // push 7
                StepOp::MovImm { reg: 0, value: 7 },
                StepOp::Load {
                    reg: 255,
                    base: 1,
                    offset: 0x65c,
                    size: 1
                },
                StepOp::Store {
                    reg: None,
                    base: 1,
                    offset: 0x10,
                    size: 8,
                    imm: Some(0)
                },
                StepOp::Store {
                    reg: None,
                    base: 1,
                    offset: 0x20,
                    size: 4,
                    imm: Some(0xffff_ffff)
                },
            ]
        );
    }
}
