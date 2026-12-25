//! Line-free cross-OS (`aarch64` & `x86_64`, Mach-O / PE / ELF) locator of the
//! function a picked sticker goes to (`stickerPaste`): `picked(pane, sticker,
//! flag, stage, a4, a5, cx)`. With `stage` Discord puts the sticker above the
//! message box as a picture, without it the sticker is sent at once.
//!
//! The way there starts at the task that sends the sticker, whose name is in
//! the binary: it is boxed by one function, spawned by a second, started by a
//! third, and only `picked` calls that one.

#![forbid(unsafe_code)]

use std::{
   collections::{
      BTreeSet,
      HashSet,
   },
   ops::RangeInclusive,
};

use super::{
   channel_list::unique,
   composer_decode::{
      Func,
      size,
   },
   wave4_muted_badge::caller_funcs_through_thunks,
};
use crate::{
   func_decode::{
      Step,
      StepOp,
      decode_func,
      is_stack_reg,
   },
   image::{
      Arch,
      BinaryFormat,
      BinaryImage,
   },
};

/// Functions between the boxed task and `picked`.
const STEPS_UP: usize = 3;
/// `0x137..=0x140` on `2.0.102043`.
const PICKED_SIZE_RANGE: RangeInclusive<u64> = 0xC0..=0x300;
/// The picker, the suggestions and the answer to a greeting.
const PICKED_CALLERS: RangeInclusive<usize> = 2..=5;
/// Maximum length of an ARM64 outlined leaf register-save stub.
const OUTLINED_LEAF_MAX_INSNS: u64 = 6;

pub(super) fn locate_sticker_picked(
   img: &BinaryImage<'_>,
   boxed_by: &BTreeSet<Func>,
) -> Option<Func> {
   let mut f = unique(boxed_by.clone())?;
   for _ in 0..STEPS_UP {
      f = unique(caller_funcs_through_thunks(img, f.0))?;
   }
   let callers = caller_funcs_through_thunks(img, f.0).len();
   (PICKED_SIZE_RANGE.contains(&size(f))
      && PICKED_CALLERS.contains(&callers)
      && looks_like_sticker_picked(img, f))
   .then_some(f)
}

/// Verifies the 7-argument `(pane, sticker, flag, stage, a4, a5, cx)` ABI and
/// conditional branching before attaching the `stage` override detour.
fn looks_like_sticker_picked(img: &BinaryImage<'_>, f: Func) -> bool {
   let steps = decode_func(img, f.0, f.1);
   if !steps
      .iter()
      .any(|step| matches!(step.op, StepOp::CondBranch { .. }))
   {
      return false;
   }
   keeps_seven_args(img, &steps)
}

fn keeps_seven_args(img: &BinaryImage<'_>, steps: &[Step]) -> bool {
   let reg_args: &[u8] = match (img.arch, img.format) {
      (Arch::Arm64, _) => &[0, 1, 2, 3, 4, 5, 6],
      (Arch::X64, BinaryFormat::Pe) => &[1, 2, 8, 9],
      (Arch::X64, _) => &[7, 6, 2, 1, 8, 9],
   };
   let mut saved = HashSet::new();
   let mut clobbered = HashSet::new();
   let mut written_stack = HashSet::new();
   let mut stack_loads = HashSet::new();

   let mut inspect = |step: &Step| {
      if let Some((rd, rm)) = reg_move(img, step) {
         if reg_args.contains(&rm) && !reg_args.contains(&rd) && !clobbered.contains(&rm) {
            saved.insert(rm);
         }
         if reg_args.contains(&rd) {
            clobbered.insert(rd);
         }
         return;
      }
      match step.op {
         StepOp::Store {
            reg, base, offset, ..
         } => {
            if is_stack_reg(img.arch, base) {
               written_stack.insert((base, offset));
               if let Some(r) = reg {
                  if reg_args.contains(&r) && !clobbered.contains(&r) {
                     saved.insert(r);
                  }
               }
            }
         },
         StepOp::Load {
            reg,
            base,
            offset,
            size,
         } => {
            if size == 8
               && offset > 0
               && is_stack_reg(img.arch, base)
               && !written_stack.contains(&(base, offset))
            {
               stack_loads.insert((base, offset));
            }
            if reg_args.contains(&reg) {
               clobbered.insert(reg);
            }
         },
         StepOp::MovImm { reg: rd, .. }
         | StepOp::Addr { reg: rd, .. }
         | StepOp::AddImm { rd, .. }
            if reg_args.contains(&rd) =>
         {
            clobbered.insert(rd);
         },
         _ => {},
      }
   };

   for step in steps {
      match step.op {
         StepOp::Call { target } => {
            if img.arch == Arch::Arm64 {
               if let Some(leaf) = outlined_leaf_steps(img, target) {
                  for inner in &leaf {
                     inspect(inner);
                  }
                  continue;
               }
            }
            break;
         },
         StepOp::IndirectBranch => break,
         _ => inspect(step),
      }
   }

   if !reg_args.iter().all(|arg| saved.contains(arg)) {
      return false;
   }
   match (img.arch, img.format) {
      (Arch::Arm64, _) => true,
      (Arch::X64, BinaryFormat::Pe) => {
         stack_loads.iter().any(|&(base, off)| {
            off.checked_add(8)
               .is_some_and(|second| stack_loads.contains(&(base, second)))
               && off
                  .checked_add(16)
                  .is_some_and(|third| stack_loads.contains(&(base, third)))
         })
      },
      (Arch::X64, _) => !stack_loads.is_empty(),
   }
}

/// Decodes a register-to-register move, including 32-bit ARM64 `mov wd, wm`
/// (`orr wd, wzr, wm`), which `func_decode::arm64` leaves as `StepOp::Other`.
fn reg_move(img: &BinaryImage<'_>, step: &Step) -> Option<(u8, u8)> {
   match step.op {
      StepOp::MovReg { rd, rm } => Some((rd, rm)),
      StepOp::Other if img.arch == Arch::Arm64 => {
         let w = img.read_u32(step.va)?;
         if (w & 0xFFE0_FFE0) != 0x2A00_03E0 {
            return None;
         }
         let rd = (w & 0x1F) as u8;
         let rm = ((w >> 16) & 0x1F) as u8;
         (rm != 31).then_some((rd, rm))
      },
      _ => None,
   }
}

/// Expands tiny ARM64 LLVM-outlined leaf prologue helpers (`stp`/`mov` + `ret`)
/// so argument saves moved into outlined stubs still count before the first
/// real call.
fn outlined_leaf_steps(img: &BinaryImage<'_>, target: u64) -> Option<Vec<Step>> {
   let text_end = img.text.va.checked_add(img.text.bytes.len() as u64)?;
   if !(img.text.va..text_end).contains(&target) {
      return None;
   }
   let end = target
      .saturating_add(OUTLINED_LEAF_MAX_INSNS * 4)
      .min(text_end);
   let steps = decode_func(img, target, end);
   let ret_pos = steps.iter().position(|s| matches!(s.op, StepOp::Ret))?;
   let body = &steps[..ret_pos];
   let pure_leaf = body.iter().all(|s| {
      !matches!(
         s.op,
         StepOp::Call { .. }
            | StepOp::Jump { .. }
            | StepOp::CondBranch { .. }
            | StepOp::IndirectBranch
      )
   });
   pure_leaf.then(|| body.to_vec())
}
