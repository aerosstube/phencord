//! Unit tests for cross-OS `RequestFuture` REST interception locators and
//! Linux ELF REST enablement.

#![forbid(unsafe_code)]

use std::collections::HashSet;

use super::{
   ActionAnchors,
   RestActionSigs,
   rest_intercept::locate_rest_intercept,
   test_fixture::{
      SyntheticArm64,
      arm64_add64,
      arm64_bl,
      arm64_movz,
      push_words,
   },
   tests_store::{
      add_fn_sized,
      arm64_mov_reg,
      emit_adrp_add_ref,
      finish_fn_sized,
   },
};
#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
use crate::image::{
   Arch,
   BinaryFormat,
   BinaryImage,
   CodeRef,
   PointerMode,
   RelativeReloc,
   Section,
};

const REQ_SIZE: u64 = 0x1EF8;
const REQ_ALIGN: u64 = 8;
const REQ_STATE_OFF: u64 = 0x1EF0;
const METHOD_TABLE: &[u8] = b"OPTIONSPUTDELETETRACECONNECTPATCHQUERY";

fn arm64_ldrb(rt: u32, rn: u32, off: u32) -> u32 {
   0x3940_0000 | ((off & 0xFFF) << 10) | (rn << 5) | rt
}

fn arm64_add_lsl12(rd: u32, rn: u32, page_imm: u32) -> u32 {
   0x9140_0000 | (((page_imm >> 12) & 0xFFF) << 10) | (rn << 5) | rd
}

fn arm64_cmn64(rn: u32, imm: u32) -> u32 {
   0xB100_001F | ((imm & 0xFFF) << 10) | (rn << 5)
}

#[derive(Clone, Copy)]
struct Arm64InterceptOpts {
   inlined_route:     bool,
   split_state_off:   bool,
   clobber_split_reg: bool,
   drop_has_state:    bool,
   poll_has_state:    bool,
   poll_has_pending:  bool,
   poll_has_err:      bool,
   poll_size:         usize,
   poll_eq_drop:      bool,
   vt_size:           u64,
   vt_align:          u64,
   add_decoy_vt:      bool,
   add_second_valid:  bool,
   packed_method_tbl: bool,
   split_options_str: bool,
   ambiguous_inner:   bool,
}

impl Default for Arm64InterceptOpts {
   fn default() -> Self {
      Self {
         inlined_route:     true,
         split_state_off:   false,
         clobber_split_reg: false,
         drop_has_state:    true,
         poll_has_state:    true,
         poll_has_pending:  true,
         poll_has_err:      true,
         poll_size:         0x420,
         poll_eq_drop:      false,
         vt_size:           REQ_SIZE,
         vt_align:          REQ_ALIGN,
         add_decoy_vt:      false,
         add_second_valid:  false,
         packed_method_tbl: true,
         split_options_str: false,
         ambiguous_inner:   false,
      }
   }
}

struct Arm64InterceptFixture {
   b:           SyntheticArm64,
   alloc_rva:   u64,
   dealloc_rva: u64,
   box_va:      u64,
   vt_va:       u64,
   drop_va:     u64,
   poll_va:     u64,
   inner_va:    u64,
   request_va:  Option<u64>,
}

fn emit_state_read(b: &mut SyntheticArm64, opts: Arm64InterceptOpts) {
   if opts.split_state_off {
      push_words(&mut b.text, &[arm64_add_lsl12(9, 0, 0x1000)]);
      if opts.clobber_split_reg {
         push_words(&mut b.text, &[arm64_mov_reg(9, 0)]);
      }
      push_words(&mut b.text, &[arm64_ldrb(8, 9, 0x0EF0)]);
   } else {
      push_words(&mut b.text, &[arm64_movz(8, REQ_STATE_OFF as u32)]);
   }
}

fn build_arm64_fixture(opts: Arm64InterceptOpts) -> Arm64InterceptFixture {
   let mut b = SyntheticArm64::new();
   let s_users = b.add_rodata(b"/users/@me/meaningfully-online");
   let s_debug = b.add_rodata(b"/auth/sessions/debug/notifications");
   let s_methods = b.add_rodata(METHOD_TABLE);
   let s_options = b.add_rodata(b"OPTIONS\0");

   let alloc_va = add_fn_sized(&mut b, &[], 0x20);
   let dealloc_va = add_fn_sized(&mut b, &[], 0x20);

   let inner_va = b.begin_fn();
   if opts.packed_method_tbl {
      emit_adrp_add_ref(&mut b, 8, s_methods);
   } else if opts.split_options_str {
      emit_adrp_add_ref(&mut b, 8, s_options);
   }
   finish_fn_sized(&mut b, inner_va, 0x820);

   let inner_b_va = if opts.ambiguous_inner {
      let va = b.begin_fn();
      emit_adrp_add_ref(&mut b, 8, s_methods);
      finish_fn_sized(&mut b, va, 0x820);
      Some(va)
   } else {
      None
   };

   let drop_va = b.begin_fn();
   if opts.drop_has_state {
      emit_state_read(&mut b, opts);
   }
   finish_fn_sized(&mut b, drop_va, 0x60);

   let poll_va = b.begin_fn();
   if opts.poll_has_state {
      emit_state_read(&mut b, opts);
   }
   if opts.poll_has_pending {
      push_words(&mut b.text, &[arm64_cmn64(8, 2)]);
   }
   if opts.poll_has_err {
      push_words(&mut b.text, &[arm64_cmn64(8, 1)]);
   }
   for _ in 0..3 {
      let pc = b.text_va + b.text.len() as u64;
      push_words(&mut b.text, &[arm64_bl(pc, inner_va)]);
   }
   if let Some(va) = inner_b_va {
      for _ in 0..3 {
         let pc = b.text_va + b.text.len() as u64;
         push_words(&mut b.text, &[arm64_bl(pc, va)]);
      }
   }
   finish_fn_sized(&mut b, poll_va, opts.poll_size);

   let vt_poll = if opts.poll_eq_drop { drop_va } else { poll_va };
   let vt_va = b.add_data_u64s(&[drop_va, opts.vt_size, opts.vt_align, vt_poll]);
   let decoy_size_vt = b.add_data_u64s(&[drop_va, REQ_SIZE + 8, 8, poll_va]);
   let decoy_align_vt = b.add_data_u64s(&[drop_va, REQ_SIZE, 16, poll_va]);
   let second_valid_vt = b.add_data_u64s(&[drop_va, REQ_SIZE, 8, poll_va]);

   let box_va = b.begin_fn();
   push_words(&mut b.text, &[arm64_movz(0, REQ_SIZE as u32)]);
   let apc = b.text_va + b.text.len() as u64;
   push_words(&mut b.text, &[arm64_bl(apc, alloc_va)]);
   if opts.add_decoy_vt {
      emit_adrp_add_ref(&mut b, 9, decoy_size_vt);
      emit_adrp_add_ref(&mut b, 10, decoy_align_vt);
   }
   if opts.add_second_valid {
      emit_adrp_add_ref(&mut b, 11, second_valid_vt);
   }
   emit_adrp_add_ref(&mut b, 1, vt_va);
   finish_fn_sized(&mut b, box_va, 0x74);

   let boxed_drop_va = b.begin_fn();
   let dpc = b.text_va + b.text.len() as u64;
   push_words(&mut b.text, &[arm64_bl(dpc, dealloc_va)]);
   finish_fn_sized(&mut b, boxed_drop_va, 0x50);
   let resp_drop_va = add_fn_sized(&mut b, &[], 0x40);
   let opts_drop_va = add_fn_sized(&mut b, &[], 0x1A0);
   let extra_shared_va = add_fn_sized(&mut b, &[], 0x40);
   let debug_only_va = add_fn_sized(&mut b, &[], 0x40);

   let (opts_default_va, request_va) = if opts.inlined_route {
      (None, None)
   } else {
      let od = add_fn_sized(&mut b, &[], 0x30);
      let req = b.begin_fn();
      let bpc = b.text_va + b.text.len() as u64;
      push_words(&mut b.text, &[arm64_bl(bpc, box_va)]);
      finish_fn_sized(&mut b, req, 0x5C);
      (Some(od), Some(req))
   };

   let users_route = b.begin_fn();
   if let (Some(od), Some(req)) = (opts_default_va, request_va) {
      for dst in [od, req, boxed_drop_va, resp_drop_va, opts_drop_va] {
         let pc = b.text_va + b.text.len() as u64;
         push_words(&mut b.text, &[arm64_bl(pc, dst)]);
      }
   } else {
      for dst in [
         box_va,
         boxed_drop_va,
         resp_drop_va,
         opts_drop_va,
         extra_shared_va,
      ] {
         let pc = b.text_va + b.text.len() as u64;
         push_words(&mut b.text, &[arm64_bl(pc, dst)]);
      }
   }
   finish_fn_sized(&mut b, users_route, 0x80);
   b.add_ref(users_route, s_users);

   let debug_route = b.begin_fn();
   if let (Some(od), Some(req)) = (opts_default_va, request_va) {
      for dst in [od, req, boxed_drop_va, debug_only_va, opts_drop_va] {
         let pc = b.text_va + b.text.len() as u64;
         push_words(&mut b.text, &[arm64_bl(pc, dst)]);
      }
   } else {
      for dst in [
         box_va,
         boxed_drop_va,
         debug_only_va,
         opts_drop_va,
         extra_shared_va,
      ] {
         let pc = b.text_va + b.text.len() as u64;
         push_words(&mut b.text, &[arm64_bl(pc, dst)]);
      }
   }
   finish_fn_sized(&mut b, debug_route, 0x80);
   b.add_ref(debug_route, s_debug);

   let alloc_rva = alloc_va - b.base;
   let dealloc_rva = dealloc_va - b.base;
   Arm64InterceptFixture {
      b,
      alloc_rva,
      dealloc_rva,
      box_va,
      vt_va,
      drop_va,
      poll_va,
      inner_va,
      request_va,
   }
}

fn scan_rest(fx: &Arm64InterceptFixture) -> RestActionSigs {
   let img = fx.b.image();
   ActionAnchors::collect(&img)
      .locate_all_actions(
         &img,
         &fx.b.refs,
         None,
         None,
         Some(fx.alloc_rva),
         Some(fx.dealloc_rva),
         None,
         None,
      )
      .expect("scan succeeds")
      .rest
}

fn assert_all_intercept_none(r: &RestActionSigs) {
   assert!(!r.has_rest_intercept());
   assert_eq!(r.box_request_future_rva, None);
   assert_eq!(r.request_future_vtable_rva, None);
   assert_eq!(r.request_future_drop_rva, None);
   assert_eq!(r.request_future_poll_rva, None);
   assert_eq!(r.inner_attempt_poll_rva, None);
   assert_eq!(r.request_future_size, None);
   assert_eq!(r.request_future_align, None);
   assert_eq!(r.request_future_state_off, None);
}

#[test]
fn macho_arm64_inlined_route_locates_all_8_fields_and_ignores_decoy_vtables() {
   let fx = build_arm64_fixture(Arm64InterceptOpts {
      add_decoy_vt: true,
      ..Default::default()
   });
   let img = fx.b.image();
   let r = scan_rest(&fx);
   assert!(r.has_rest_intercept());
   assert_eq!(r.box_request_future_rva, Some(img.va_to_rva(fx.box_va)));
   assert_eq!(r.request_future_vtable_rva, Some(img.va_to_rva(fx.vt_va)));
   assert_eq!(r.request_future_drop_rva, Some(img.va_to_rva(fx.drop_va)));
   assert_eq!(r.request_future_poll_rva, Some(img.va_to_rva(fx.poll_va)));
   assert_eq!(r.inner_attempt_poll_rva, Some(img.va_to_rva(fx.inner_va)));
   assert_eq!(r.request_future_size, Some(REQ_SIZE));
   assert_eq!(r.request_future_align, Some(REQ_ALIGN));
   assert_eq!(r.request_future_state_off, Some(REQ_STATE_OFF));
   assert!(r.boxed_future_drop_rva.is_some());
   assert!(r.response_drop_rva.is_some());
   assert!(r.options_drop_rva.is_some());
   assert_eq!(r.resolved_count(), 11);
}

#[test]
fn arm64_accepts_split_addimm_ldrb_and_rejects_clobbered_split_reg() {
   let ok_fx = build_arm64_fixture(Arm64InterceptOpts {
      split_state_off: true,
      ..Default::default()
   });
   assert!(scan_rest(&ok_fx).has_rest_intercept());

   let clobbered_fx = build_arm64_fixture(Arm64InterceptOpts {
      split_state_off: true,
      clobber_split_reg: true,
      ..Default::default()
   });
   assert_all_intercept_none(&scan_rest(&clobbered_fx));
}

#[test]
fn arm64_non_inlined_2_0_101081_route_fallback_locates_all_8_fields() {
   let fx = build_arm64_fixture(Arm64InterceptOpts {
      inlined_route: false,
      ..Default::default()
   });
   let img = fx.b.image();
   let r = scan_rest(&fx);
   assert_eq!(r.request_rva, fx.request_va.map(|va| img.va_to_rva(va)));
   assert!(r.has_rest_intercept());
   assert_eq!(r.box_request_future_rva, Some(img.va_to_rva(fx.box_va)));
   assert_eq!(r.inner_attempt_poll_rva, Some(img.va_to_rva(fx.inner_va)));
}

#[test]
fn arm64_inner_attempt_poll_fallback_and_ambiguity() {
   let split_fx = build_arm64_fixture(Arm64InterceptOpts {
      packed_method_tbl: false,
      split_options_str: true,
      ..Default::default()
   });
   let split_img = split_fx.b.image();
   let split_r = scan_rest(&split_fx);
   assert!(split_r.has_rest_intercept());
   assert_eq!(
      split_r.inner_attempt_poll_rva,
      Some(split_img.va_to_rva(split_fx.inner_va))
   );

   let amb_fx = build_arm64_fixture(Arm64InterceptOpts {
      ambiguous_inner: true,
      ..Default::default()
   });
   let amb_r = scan_rest(&amb_fx);
   assert!(amb_r.has_rest_intercept());
   assert_eq!(amb_r.inner_attempt_poll_rva, None);
}

#[test]
fn fails_closed_on_layout_vtable_and_poll_tag_mismatches() {
   let cases = [
      ("wrong_vtable_size", Arm64InterceptOpts {
         vt_size: REQ_SIZE + 8,
         ..Default::default()
      }),
      ("wrong_vtable_align", Arm64InterceptOpts {
         vt_align: 16,
         ..Default::default()
      }),
      ("ambiguous_valid_vtables", Arm64InterceptOpts {
         add_second_valid: true,
         ..Default::default()
      }),
      ("drop_misses_state_off", Arm64InterceptOpts {
         drop_has_state: false,
         ..Default::default()
      }),
      ("poll_misses_state_off", Arm64InterceptOpts {
         poll_has_state: false,
         ..Default::default()
      }),
      ("poll_misses_pending_tag", Arm64InterceptOpts {
         poll_has_pending: false,
         ..Default::default()
      }),
      ("poll_misses_err_tag", Arm64InterceptOpts {
         poll_has_err: false,
         ..Default::default()
      }),
      ("poll_too_small", Arm64InterceptOpts {
         poll_size: 0x3F0,
         ..Default::default()
      }),
      ("poll_eq_drop", Arm64InterceptOpts {
         poll_eq_drop: true,
         ..Default::default()
      }),
   ];
   for (name, opts) in cases {
      let fx = build_arm64_fixture(opts);
      let r = scan_rest(&fx);
      assert_all_intercept_none(&r);
      assert!(
         r.boxed_future_drop_rva.is_some(),
         "{name}: existing outbound REST sigs must remain intact"
      );
   }
}

#[test]
fn has_rest_intercept_validates_invariants() {
   let valid = RestActionSigs {
      box_request_future_rva: Some(0x100),
      request_future_vtable_rva: Some(0x200),
      request_future_drop_rva: Some(0x300),
      request_future_poll_rva: Some(0x400),
      request_future_size: Some(REQ_SIZE),
      request_future_align: Some(8),
      request_future_state_off: Some(REQ_STATE_OFF),
      ..RestActionSigs::default()
   };
   assert!(valid.has_rest_intercept());
   assert!(
      !RestActionSigs {
         request_future_align: Some(16),
         ..valid.clone()
      }
      .has_rest_intercept()
   );
   assert!(
      !RestActionSigs {
         request_future_state_off: Some(REQ_STATE_OFF - 8),
         ..valid.clone()
      }
      .has_rest_intercept()
   );
   assert!(
      !RestActionSigs {
         request_future_size: Some(0x800),
         request_future_state_off: Some(0x7F8),
         ..valid
      }
      .has_rest_intercept()
   );
}

#[test]
fn locate_rest_intercept_direct_requires_unique_box_size() {
   let mut b = SyntheticArm64::new();
   let alloc_va = add_fn_sized(&mut b, &[], 0x20);
   let drop_va = add_fn_sized(&mut b, &[arm64_movz(8, REQ_STATE_OFF as u32)], 0x40);
   let poll_va = add_fn_sized(
      &mut b,
      &[
         arm64_movz(8, REQ_STATE_OFF as u32),
         arm64_cmn64(8, 2),
         arm64_cmn64(8, 1),
      ],
      0x420,
   );
   let vt_va = b.add_data_u64s(&[drop_va, REQ_SIZE, REQ_ALIGN, poll_va]);
   let box_va = b.begin_fn();
   push_words(&mut b.text, &[
      arm64_movz(0, REQ_SIZE as u32),
      arm64_movz(1, 0x2000),
   ]);
   let apc = b.text_va + b.text.len() as u64;
   push_words(&mut b.text, &[arm64_bl(apc, alloc_va)]);
   emit_adrp_add_ref(&mut b, 1, vt_va);
   push_words(&mut b.text, &[arm64_add64(0, 0, 0)]);
   finish_fn_sized(&mut b, box_va, 0x60);

   let img = b.image();
   let got = locate_rest_intercept(
      &img,
      Some(box_va),
      None,
      Some(img.va_to_rva(alloc_va)),
      &HashSet::new().into_iter().collect(),
   );
   assert_eq!(got.box_request_future_rva, None);
   assert_eq!(got.request_future_vtable_rva, None);
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
struct X64InterceptFixture {
   base_va:    u64,
   text_va:    u64,
   rodata_va:  u64,
   data_va:    u64,
   text:       Vec<u8>,
   rodata:     Vec<u8>,
   data:       Vec<u8>,
   starts:     Vec<u64>,
   relocs:     Vec<RelativeReloc>,
   refs:       Vec<CodeRef>,
   alloc_va:   u64,
   dealloc_va: u64,
   box_va:     u64,
   vt_va:      u64,
   drop_va:    u64,
   poll_va:    u64,
   inner_va:   u64,
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
fn build_x64_fixture(format: BinaryFormat, use_relocs: bool) -> X64InterceptFixture {
   let (base_va, text_va, rodata_va, data_va) = match format {
      BinaryFormat::Pe => {
         (
            0x1_4000_0000u64,
            0x1_4000_1000u64,
            0x1_4010_0000u64,
            0x1_4020_0000u64,
         )
      },
      _ => (0x0u64, 0x1000u64, 0x10_0000u64, 0x20_0000u64),
   };
   let mut rodata = Vec::new();
   let mut add_ro = |bytes: &[u8]| -> u64 {
      while !rodata.len().is_multiple_of(8) {
         rodata.push(0);
      }
      let va = rodata_va + rodata.len() as u64;
      rodata.extend_from_slice(bytes);
      va
   };
   let s_users = add_ro(b"/users/@me/meaningfully-online");
   let s_debug = add_ro(b"/auth/sessions/debug/notifications");
   let s_methods = add_ro(METHOD_TABLE);
   let _s_ignored = add_ro(b"OKCANCEL\0COPIED_TEXT\0DISCORD_DESKTOP_STRICT_SCOPES\0");

   let mut text = Vec::new();
   let mut starts = Vec::new();
   let mut refs = Vec::new();
   let push_rel = |buf: &mut Vec<u8>, op: u8, target: u64| {
      let next = text_va + buf.len() as u64 + 5;
      buf.push(op);
      buf.extend_from_slice(&((target as i64 - next as i64) as i32).to_le_bytes());
   };
   let push_lea_rip = |buf: &mut Vec<u8>, modrm: u8, target: u64| {
      let next = text_va + buf.len() as u64 + 7;
      buf.extend_from_slice(&[0x48, 0x8D, modrm]);
      buf.extend_from_slice(&((target as i64 - next as i64) as i32).to_le_bytes());
   };
   let begin = |buf: &Vec<u8>, st: &mut Vec<u64>| -> u64 {
      let va = text_va + buf.len() as u64;
      st.push(va);
      va
   };
   let finish = |buf: &mut Vec<u8>, va: u64, total: usize| {
      let want = (va - text_va) as usize + total.saturating_sub(1);
      while buf.len() < want {
         buf.push(0x90);
      }
      buf.push(0xC3);
   };

   let alloc_va = begin(&text, &mut starts);
   finish(&mut text, alloc_va, 0x20);
   let dealloc_va = begin(&text, &mut starts);
   finish(&mut text, dealloc_va, 0x20);

   let inner_va = begin(&text, &mut starts);
   let inner_ref_pc = text_va + text.len() as u64;
   push_lea_rip(&mut text, 0x05, s_methods);
   refs.push(CodeRef {
      insn_va:   inner_ref_pc,
      target_va: s_methods,
   });
   finish(&mut text, inner_va, 0x820);

   // drop: movzx eax, byte ptr [rcx + 0x1ef0]
   let drop_va = begin(&text, &mut starts);
   let base_modrm = if use_relocs { 0x87 } else { 0x81 }; // rdi (SysV) vs rcx (Win64)
   text.extend_from_slice(&[0x0F, 0xB6, base_modrm, 0xF0, 0x1E, 0x00, 0x00]);
   finish(&mut text, drop_va, 0x60);

   // poll: cmp byte ptr [rdi + 0x1ef0], 3; cmp qword ptr [rax], -2; cmp qword
   // ptr [rax], -1
   let poll_va = begin(&text, &mut starts);
   let cmp_modrm = if use_relocs { 0xBF } else { 0xB9 };
   text.extend_from_slice(&[0x80, cmp_modrm, 0xF0, 0x1E, 0x00, 0x00, 0x03]);
   text.extend_from_slice(&[0x48, 0x83, 0x38, 0xFE]);
   text.extend_from_slice(&[0x48, 0x83, 0x38, 0xFF]);
   for _ in 0..3 {
      push_rel(&mut text, 0xE8, inner_va);
   }
   finish(&mut text, poll_va, 0x420);

   let vt_va = data_va;
   let mut data = Vec::new();
   let mut relocs = Vec::new();
   if use_relocs {
      // Zero pointer slots so the test proves `read_ptr` resolves via
      // `img.relocs`.
      data.extend_from_slice(&0u64.to_le_bytes());
      data.extend_from_slice(&REQ_SIZE.to_le_bytes());
      data.extend_from_slice(&REQ_ALIGN.to_le_bytes());
      data.extend_from_slice(&0u64.to_le_bytes());
      relocs.push(RelativeReloc {
         va:        vt_va,
         target_va: drop_va,
      });
      relocs.push(RelativeReloc {
         va:        vt_va + 0x18,
         target_va: poll_va,
      });
   } else {
      for w in [drop_va, REQ_SIZE, REQ_ALIGN, poll_va] {
         data.extend_from_slice(&w.to_le_bytes());
      }
   }

   let box_va = begin(&text, &mut starts);
   text.extend_from_slice(&[0xB9, 0xF8, 0x1E, 0x00, 0x00]); // mov ecx, 0x1ef8
   push_rel(&mut text, 0xE8, alloc_va);
   push_lea_rip(&mut text, 0x15, vt_va); // lea rdx, [rip + vt_va]
   finish(&mut text, box_va, 0x60);

   let boxed_drop_va = begin(&text, &mut starts);
   push_rel(&mut text, 0xE8, dealloc_va);
   finish(&mut text, boxed_drop_va, 0x50);
   let resp_drop_va = begin(&text, &mut starts);
   finish(&mut text, resp_drop_va, 0x40);
   let opts_drop_va = begin(&text, &mut starts);
   finish(&mut text, opts_drop_va, 0x1A0);
   let extra_shared_va = begin(&text, &mut starts);
   finish(&mut text, extra_shared_va, 0x40);
   let debug_only_va = begin(&text, &mut starts);
   finish(&mut text, debug_only_va, 0x40);

   let users_route = begin(&text, &mut starts);
   for dst in [
      box_va,
      boxed_drop_va,
      resp_drop_va,
      opts_drop_va,
      extra_shared_va,
   ] {
      push_rel(&mut text, 0xE8, dst);
   }
   finish(&mut text, users_route, 0x60);
   refs.push(CodeRef {
      insn_va:   users_route,
      target_va: s_users,
   });

   let debug_route = begin(&text, &mut starts);
   for dst in [
      box_va,
      boxed_drop_va,
      debug_only_va,
      opts_drop_va,
      extra_shared_va,
   ] {
      push_rel(&mut text, 0xE8, dst);
   }
   finish(&mut text, debug_route, 0x60);
   refs.push(CodeRef {
      insn_va:   debug_route,
      target_va: s_debug,
   });

   X64InterceptFixture {
      base_va,
      text_va,
      rodata_va,
      data_va,
      text,
      rodata,
      data,
      starts,
      relocs,
      refs,
      alloc_va,
      dealloc_va,
      box_va,
      vt_va,
      drop_va,
      poll_va,
      inner_va,
   }
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
#[test]
fn pe_x64_and_elf_x64_data_rel_ro_resolve_all_8_rest_intercept_fields() {
   for (format, use_relocs, data_name) in [
      (BinaryFormat::Pe, false, ".rdata"),
      (BinaryFormat::Elf, true, ".data.rel.ro"),
   ] {
      let fx = build_x64_fixture(format, use_relocs);
      let img = BinaryImage {
         format,
         arch: Arch::X64,
         base_va: fx.base_va,
         slide: 0,
         text: Section {
            name:       ".text".to_owned(),
            va:         fx.text_va,
            bytes:      &fx.text,
            executable: true,
         },
         rodata: vec![Section {
            name:       ".rodata".to_owned(),
            va:         fx.rodata_va,
            bytes:      &fx.rodata,
            executable: false,
         }],
         data: vec![Section {
            name:       data_name.to_owned(),
            va:         fx.data_va,
            bytes:      &fx.data,
            executable: false,
         }],
         function_starts: fx.starts.clone(),
         pointer_mode: PointerMode::Direct,
         relocs: fx.relocs.clone(),
      };

      let anchors = ActionAnchors::collect(&img);
      let mut targets = HashSet::new();
      anchors.extend_targets(&mut targets);
      if format == BinaryFormat::Elf {
         let okcancel_va = img.find_bytes_in_rodata(b"OKCANCEL")[0];
         let copied_va = img.find_bytes_in_rodata(b"COPIED_TEXT")[0];
         let strict_va = img.find_bytes_in_rodata(b"DISCORD_DESKTOP_STRICT_SCOPES")[0];
         assert!(!targets.contains(&okcancel_va));
         assert!(!targets.contains(&copied_va));
         assert!(!targets.contains(&strict_va));
         assert!(targets.contains(&img.find_bytes_in_rodata(b"/users/@me/meaningfully-online")[0]));
         assert!(targets.contains(&img.find_bytes_in_rodata(METHOD_TABLE)[0]));
      }

      let sigs = anchors
         .locate_all_actions(
            &img,
            &fx.refs,
            None,
            None,
            Some(img.va_to_rva(fx.alloc_va)),
            Some(img.va_to_rva(fx.dealloc_va)),
            None,
            None,
         )
         .expect("x64 scan succeeds");

      if format == BinaryFormat::Elf {
         assert_eq!(sigs.store.resolved_count(), 0);
         assert_eq!(sigs.ops.resolved_count(), 0);
         assert_eq!(sigs.core_and_layout_resolved_count(), 2);
      }
      let r = &sigs.rest;
      assert!(r.has_rest_intercept());
      assert_eq!(r.box_request_future_rva, Some(img.va_to_rva(fx.box_va)));
      assert_eq!(r.request_future_vtable_rva, Some(img.va_to_rva(fx.vt_va)));
      assert_eq!(r.request_future_drop_rva, Some(img.va_to_rva(fx.drop_va)));
      assert_eq!(r.request_future_poll_rva, Some(img.va_to_rva(fx.poll_va)));
      assert_eq!(r.inner_attempt_poll_rva, Some(img.va_to_rva(fx.inner_va)));
      assert_eq!(r.request_future_size, Some(REQ_SIZE));
      assert_eq!(r.request_future_align, Some(REQ_ALIGN));
      assert_eq!(r.request_future_state_off, Some(REQ_STATE_OFF));
   }
}
