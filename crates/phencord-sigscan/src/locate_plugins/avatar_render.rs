//! Line-free cross-OS (`aarch64` & `x86_64`, Mach-O / PE / ELF) locator of the
//! function that draws an avatar with its status dot, and of the fields it
//! reads (`colorSighted`).
//!
//! `avatar_status_geom_rva` is asked for a shape only while a dot changes from
//! one status to another, a dot that stands still is drawn by its caller, which
//! is the function wanted here.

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
   wave3::Wave3HookSigs,
   wave4_muted_badge::caller_funcs_through_thunks,
};
use crate::{
   func_decode::{
      Step,
      StepOp,
      arg0_reg,
      arg1_reg,
      decode_func,
      is_stack_reg,
   },
   image::{
      Arch,
      BinaryImage,
   },
};

/// `0x34B8..=0x4390` on `2.0.102043`.
const RENDER_SIZE_RANGE: RangeInclusive<u64> = 0x800..=0x8000;
/// Small avatars lose their dot in the first steps.
const HEAD_STEPS: usize = 60;
/// Steps between the "on a phone" field and the color, 28 at most on
/// `2.0.102043`.
const COLOR_STEPS: usize = 48;
const PROPS_MAX: i64 = 0x400;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Fields {
   status: usize,
   mobile: usize,
   color:  usize,
}

/// Needs `avatar_status_geom_rva` of `out`.
pub(crate) fn populate_avatar_render(img: &BinaryImage<'_>, out: &mut Wave3HookSigs) {
   let Some(geom) = out.avatar_status_geom_rva else {
      return;
   };
   let Some(geom_va) = img.base_va.checked_add(geom) else {
      return;
   };
   let Some(render) = unique(caller_funcs_through_thunks(img, geom_va)) else {
      return;
   };
   let Some(fields) = decode_fields(img, render) else {
      return;
   };
   out.avatar_render_rva = Some(img.va_to_rva(render.0));
   out.avatar_status_off = Some(fields.status);
   out.avatar_mobile_off = Some(fields.mobile);
   out.avatar_color_off = Some(fields.color);
}

fn decode_fields(img: &BinaryImage<'_>, render: Func) -> Option<Fields> {
   if !RENDER_SIZE_RANGE.contains(&size(render)) {
      return None;
   }
   let steps = decode_func(img, render.0, render.1);
   let (status, mobile) = decode_no_dot(img, &steps[..steps.len().min(HEAD_STEPS)])?;
   let color = decode_color(img, &steps, mobile)?;
   Some(Fields {
      status: usize::try_from(status).ok()?,
      mobile: usize::try_from(mobile).ok()?,
      color:  usize::try_from(color).ok()?,
   })
}

/// A small avatar gets no dot: the function looks at the size, writes "no
/// status" next to it and clears three flags, `[on a phone, typing, ..]`.
fn decode_no_dot(img: &BinaryImage<'_>, head: &[Step]) -> Option<(i64, i64)> {
   let props_arg = match img.arch {
      Arch::Arm64 => arg0_reg(img),
      Arch::X64 => arg1_reg(img),
   };
   let mut props_regs = HashSet::from([props_arg]);
   let mut bytes = BTreeSet::new();
   let mut zero_bytes = BTreeSet::new();
   let mut halves = BTreeSet::new();
   let mut sizes = BTreeSet::new();
   for step in head {
      match step.op {
         StepOp::Store {
            base,
            offset,
            size: 1,
            imm,
            ..
         } if props_regs.contains(&base) => {
            bytes.insert(offset);
            if imm == Some(0) {
               zero_bytes.insert(offset);
            }
         },
         StepOp::Store {
            base,
            offset,
            size: 2,
            imm: Some(0),
            ..
         } if props_regs.contains(&base) => {
            halves.insert(offset);
         },
         StepOp::Load {
            reg,
            base,
            offset,
            size: 1,
         } => {
            if props_regs.contains(&base) {
               sizes.insert(offset);
            }
            props_regs.remove(&reg);
         },
         StepOp::MovReg { rd, rm } => {
            if props_regs.contains(&rm) {
               props_regs.insert(rd);
            } else {
               props_regs.remove(&rd);
            }
         },
         StepOp::MovImm { reg, .. }
         | StepOp::Load { reg, .. }
         | StepOp::Addr { reg, .. }
         | StepOp::AddImm { rd: reg, .. } => {
            props_regs.remove(&reg);
         },
         _ => {},
      }
   }
   let mut found = BTreeSet::new();
   for &mobile in &halves {
      for &status in &bytes {
         if (0..PROPS_MAX).contains(&mobile)
            && status > mobile + 2
            && status - mobile <= 0x20
            && zero_bytes.contains(&(mobile + 2))
            && sizes.contains(&(status + 1))
         {
            found.insert((status, mobile));
         }
      }
   }
   (found.len() == 1)
      .then(|| found.into_iter().next())
      .flatten()
}

/// The color a dot may bring along is `Option<Rgba>`, two words read together
/// soon after the "on a phone" flag. On arm64 the first load also moves its
/// base there.
fn decode_color(img: &BinaryImage<'_>, steps: &[Step], mobile: i64) -> Option<i64> {
   let mut found = BTreeSet::new();
   for (idx, step) in steps.iter().enumerate() {
      let mobile_base = match step.op {
         StepOp::Load {
            base,
            offset,
            size: 1,
            ..
         } if offset == mobile => base,
         StepOp::AddImm { rn, imm, .. } if imm == mobile => rn,
         _ => continue,
      };
      if is_stack_reg(img.arch, mobile_base) {
         continue;
      }
      let mut aliases = HashSet::from([mobile_base]);
      let after = &steps[idx + 1..steps.len().min(idx + 1 + COLOR_STEPS)];
      for (k, next) in after.iter().enumerate() {
         match next.op {
            StepOp::PreIdxLoad { base, offset } => {
               if img.arch == Arch::Arm64
                  && aliases.contains(&base)
                  && (8..mobile).contains(&offset)
                  && is_arm64_preidx_ldr32(img, next.va)
               {
                  found.insert(offset);
               }
               aliases.remove(&base);
            },
            StepOp::Load {
               reg,
               base,
               offset,
               size: 4,
            } => {
               if aliases.contains(&base)
                  && (8..mobile).contains(&offset)
                  && matches!(
                     after.get(k + 1).map(|step| step.op),
                     Some(StepOp::Load { base: b, offset: o, size: 4, .. })
                        if b == base && o == offset + 4
                  )
               {
                  found.insert(offset);
               }
               aliases.remove(&reg);
            },
            StepOp::MovReg { rd, rm } => {
               if aliases.contains(&rm) {
                  aliases.insert(rd);
               } else {
                  aliases.remove(&rd);
               }
            },
            StepOp::MovImm { reg, .. }
            | StepOp::Load { reg, .. }
            | StepOp::Addr { reg, .. }
            | StepOp::AddImm { rd: reg, .. } => {
               aliases.remove(&reg);
            },
            _ => {},
         }
         if aliases.is_empty() {
            break;
         }
      }
   }
   (found.len() == 1)
      .then(|| found.into_iter().next())
      .flatten()
}

/// Checks whether `va` is a 32-bit ARM64 pre-indexed load `ldr wt, [xn,
/// #imm]!`.
fn is_arm64_preidx_ldr32(img: &BinaryImage<'_>, va: u64) -> bool {
   img.read_u32(va)
      .is_some_and(|w| (w & 0xFFE0_0C00) == 0xB840_0C00)
}
