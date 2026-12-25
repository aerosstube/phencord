//! Instruction-level ABI and byte-read checks for
//! `locate_plugins::expression_view`.

#![forbid(unsafe_code)]

use std::collections::HashSet;

use super::composer_decode::Func;
use crate::{
   func_decode::{
      Change,
      Step,
      StepOp,
      arg0_reg,
      arg1_reg,
      arg2_reg,
      change_of,
      decode_func,
      is_stack_reg,
      sret_reg,
   },
   image::{
      Arch,
      BinaryFormat,
      BinaryImage,
   },
};

/// Offsets of the single bytes read off `base`, in the order of the code.
/// Tracks `base` across forward branches so sibling arms that overwrite `base`
/// before jumping away do not hide later reads at branch targets.
pub(super) fn byte_reads(img: &BinaryImage<'_>, steps: &[Step], base: u8) -> Vec<usize> {
   let mut reads = Vec::new();
   let mut index: Option<(u8, u64)> = None;
   let mut base_live = true;
   let mut live_at = HashSet::new();

   for step in steps {
      if live_at.contains(&step.va) {
         base_live = true;
         index = None;
      }
      if base_live {
         match step.op {
            StepOp::Load {
               base: from,
               offset,
               size: 1,
               ..
            } if from == base => {
               reads.extend(usize::try_from(offset).ok());
            },
            // `mov w9, #0x15a2; ldrb w9, [x0, x9]`, too far for an immediate.
            StepOp::Other if img.arch == Arch::Arm64 => {
               if let Some((reg, value)) = index {
                  if is_arm64_ldrb_from_base(img, step.va, base, reg) {
                     reads.extend(usize::try_from(value).ok());
                     index = None;
                  }
               }
            },
            StepOp::CondBranch { target } | StepOp::Jump { target } if target > step.va => {
               live_at.insert(target);
            },
            _ => {},
         }
      }
      match step.op {
         StepOp::MovImm { reg, value } if base_live => {
            index = Some((reg, value));
         },
         StepOp::Call { .. } | StepOp::IndirectBranch | StepOp::Jump { .. } | StepOp::Ret => {
            index = None;
            base_live = false;
            continue;
         },
         StepOp::Other if img.arch == Arch::Arm64 => {
            index = None;
         },
         _ => {
            if let Some((reg, _)) = index {
               if writes_reg(img, step, reg) {
                  index = None;
               }
            }
         },
      }
      if writes_reg(img, step, base) {
         base_live = false;
      }
   }
   reads
}

/// Checks whether `va` is `ldrb wD, [x<base>, x<index>]` (ARM64 register-offset
/// byte load from `base`).
fn is_arm64_ldrb_from_base(img: &BinaryImage<'_>, va: u64, base: u8, index: u8) -> bool {
   let Some(w) = img.read_u32(va) else {
      return false;
   };
   if (w & 0xFFE0_0C00) != 0x3860_0800 {
      return false;
   }
   let rm = ((w >> 16) & 0x1F) as u8;
   let rn = ((w >> 5) & 0x1F) as u8;
   rm == index && rn == base
}

pub(super) fn writes_reg(img: &BinaryImage<'_>, step: &Step, reg: u8) -> bool {
   match step.op {
      StepOp::MovReg { rd, .. }
      | StepOp::AddImm { rd, .. }
      | StepOp::MovImm { reg: rd, .. }
      | StepOp::Addr { reg: rd, .. }
      | StepOp::Load { reg: rd, .. } => rd == reg,
      StepOp::PreIdxLoad { base, .. } => base == reg,
      StepOp::Other if img.arch == Arch::Arm64 => {
         img.read_u32(step.va).is_some_and(|w| {
            let rd = (w & 0x1F) as u8;
            rd == reg
               && ((w & 0x9F00_0000) == 0x9000_0000
                  || (w & 0xFFE0_0C00) == 0x3860_0800
                  || (w & 0xFFE0_FFE0) == 0x2A00_03E0)
         })
      },
      StepOp::Other if img.arch == Arch::X64 => change_of(img, step, reg) != Change::No,
      _ => false,
   }
}

/// Verifies `sret_reg` is saved in the prologue before being overwritten or
/// clobbered by a non-`__chkstk` call.
pub(super) fn saves_sret(img: &BinaryImage<'_>, steps: &[Step]) -> bool {
   let sret = sret_reg(img);
   let mut frame_regs = initial_frame_regs(img.arch);
   for (idx, step) in steps.iter().enumerate() {
      match step.op {
         StepOp::MovReg { rd, rm } => {
            if rm == sret && rd != sret {
               return true;
            }
            update_frame_regs(&mut frame_regs, rd, Some(rm));
            if rd == sret {
               return false;
            }
         },
         StepOp::Store {
            reg: Some(r), base, ..
         } if r == sret && frame_regs.contains(&base) => {
            return true;
         },
         StepOp::AddImm { rd, rn, .. } => {
            update_frame_regs(&mut frame_regs, rd, Some(rn));
            if rd == sret {
               return false;
            }
         },
         StepOp::Call { .. } => {
            if is_pe_chkstk_call(img, steps, idx) {
               continue;
            }
            return false;
         },
         StepOp::IndirectBranch | StepOp::Ret => return false,
         _ => {
            if writes_reg(img, step, sret) {
               return false;
            }
         },
      }
   }
   false
}

fn is_pe_chkstk_call(img: &BinaryImage<'_>, steps: &[Step], idx: usize) -> bool {
   if img.format != BinaryFormat::Pe || idx == 0 {
      return false;
   }
   let probe_reg = match img.arch {
      Arch::Arm64 => 15,
      Arch::X64 => 0,
   };
   matches!(steps[idx - 1].op, StepOp::MovImm { reg, .. } if reg == probe_reg)
}

fn initial_frame_regs(arch: Arch) -> HashSet<u8> {
   match arch {
      Arch::Arm64 => HashSet::from([29, 31]),
      Arch::X64 => HashSet::from([4, 5]),
   }
}

fn update_frame_regs(frame_regs: &mut HashSet<u8>, rd: u8, from: Option<u8>) {
   if from.is_some_and(|src| frame_regs.contains(&src)) {
      frame_regs.insert(rd);
   } else {
      frame_regs.remove(&rd);
   }
}

/// Checks whether the call site in `GifView::new` stores
/// `Option::<Query>::None` (`-1`) into the `arg1` slot passed to `gif_load`.
pub(super) fn passes_none_query(img: &BinaryImage<'_>, preceding: &[Step]) -> bool {
   let window = &preceding[preceding.len().saturating_sub(10)..];
   match img.arch {
      Arch::X64 => {
         let query_reg = arg1_reg(img);
         let mut stored_none = false;
         for step in window {
            match step.op {
               StepOp::Store {
                  base,
                  offset: 0,
                  size: 8,
                  imm: Some(u64::MAX),
                  ..
               } if base == query_reg => stored_none = true,
               StepOp::Call { .. } | StepOp::IndirectBranch => stored_none = false,
               _ if writes_reg(img, step, query_reg) => stored_none = false,
               _ => {},
            }
         }
         stored_none
      },
      Arch::Arm64 => {
         let mut neg_one_regs = HashSet::new();
         let mut none_slots = HashSet::new();
         let mut arg1_is_none = false;
         for step in window {
            match step.op {
               StepOp::MovImm {
                  reg,
                  value: u64::MAX,
               } => {
                  neg_one_regs.insert(reg);
               },
               StepOp::Store {
                  reg: Some(r),
                  base,
                  offset,
                  size: 8,
                  ..
               } if neg_one_regs.contains(&r) => {
                  none_slots.insert((base, offset));
               },
               StepOp::AddImm { rd: 1, rn, imm } => {
                  arg1_is_none = none_slots.contains(&(rn, imm));
                  neg_one_regs.remove(&1);
               },
               StepOp::Call { .. } | StepOp::IndirectBranch => {
                  neg_one_regs.clear();
                  none_slots.clear();
                  arg1_is_none = false;
               },
               _ => {
                  neg_one_regs.retain(|&r| !writes_reg(img, step, r));
                  if writes_reg(img, step, 1) {
                     arg1_is_none = false;
                  }
               },
            }
         }
         arg1_is_none
      },
   }
}

/// Verifies `gif_load(&mut picker, Option<Query>, cx)` preserves all three
/// register arguments before its first call.
pub(super) fn keeps_three_args(img: &BinaryImage<'_>, f: Func) -> bool {
   let args = [arg0_reg(img), arg1_reg(img), arg2_reg(img)];
   let mut saved = HashSet::new();
   let mut clobbered = HashSet::new();
   let mut frame_regs = initial_frame_regs(img.arch);
   for step in decode_func(img, f.0, f.1) {
      match step.op {
         StepOp::MovReg { rd, rm } => {
            if args.contains(&rm) && !args.contains(&rd) && !clobbered.contains(&rm) {
               saved.insert(rm);
            }
            update_frame_regs(&mut frame_regs, rd, Some(rm));
            if args.contains(&rd) {
               clobbered.insert(rd);
            }
         },
         StepOp::Store {
            reg: Some(r), base, ..
         } if args.contains(&r) && !clobbered.contains(&r) && frame_regs.contains(&base) => {
            saved.insert(r);
         },
         StepOp::AddImm { rd, rn, .. } => {
            update_frame_regs(&mut frame_regs, rd, Some(rn));
            if args.contains(&rd) {
               clobbered.insert(rd);
            }
         },
         StepOp::Call { .. } | StepOp::IndirectBranch => break,
         _ => {
            for &arg in &args {
               if writes_reg(img, &step, arg) {
                  clobbered.insert(arg);
               }
            }
         },
      }
   }
   args.iter().all(|arg| saved.contains(arg))
}

/// Rejects mutators (`Store` to `arg0`) and multi-argument methods reading
/// incoming registers beyond `arg0` before the first call.
pub(super) fn reads_only_arg0(img: &BinaryImage<'_>, steps: &[Step]) -> bool {
   let arg0 = arg0_reg(img);
   let extra_args: &[u8] = match (img.arch, img.format) {
      (Arch::Arm64, _) => &[1, 2, 3, 8],
      (Arch::X64, BinaryFormat::Pe) => &[2, 8, 9],
      (Arch::X64, _) => &[6, 2, 1],
   };
   let mut arg0_live = true;
   let mut arg0_live_at = HashSet::new();
   let mut extra_written = HashSet::new();
   let mut before_first_call = true;
   for step in steps {
      if arg0_live_at.contains(&step.va) {
         arg0_live = true;
      }
      if before_first_call {
         if reads_unwritten_extra(img, step, extra_args, &extra_written) {
            return false;
         }
         for &r in extra_args {
            if writes_reg(img, step, r) {
               extra_written.insert(r);
            }
         }
      }
      if arg0_live {
         if matches!(
            step.op,
            StepOp::Store { base, .. } if base == arg0 && !is_stack_reg(img.arch, base)
         ) {
            return false;
         }
         if let StepOp::CondBranch { target } | StepOp::Jump { target } = step.op {
            if target > step.va {
               arg0_live_at.insert(target);
            }
         }
      }
      match step.op {
         StepOp::Call { .. } | StepOp::IndirectBranch => {
            before_first_call = false;
            arg0_live = false;
         },
         StepOp::Jump { .. } | StepOp::Ret => arg0_live = false,
         _ if writes_reg(img, step, arg0) => arg0_live = false,
         _ => {},
      }
   }
   true
}

fn reads_unwritten_extra(
   img: &BinaryImage<'_>,
   step: &Step,
   extra_args: &[u8],
   extra_written: &HashSet<u8>,
) -> bool {
   let is_unread_extra = |r: u8| extra_args.contains(&r) && !extra_written.contains(&r);
   match step.op {
      StepOp::MovReg { rm, .. } => is_unread_extra(rm),
      StepOp::AddImm { rn, .. } => is_unread_extra(rn),
      StepOp::Load { base, .. } | StepOp::PreIdxLoad { base, .. } => is_unread_extra(base),
      StepOp::Store { reg, base, .. } => is_unread_extra(base) || reg.is_some_and(is_unread_extra),
      StepOp::Other if img.arch == Arch::Arm64 => {
         img.read_u32(step.va).is_some_and(|w| {
            (w & 0xFFE0_FFE0) == 0x2A00_03E0 && is_unread_extra(((w >> 16) & 0x1F) as u8)
         })
      },
      _ => false,
   }
}
