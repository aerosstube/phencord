//! Tests of the locator in `locate_plugins::avatar_render`.

#![forbid(unsafe_code)]

use super::{
   avatar_render::populate_avatar_render,
   test_image::{
      Names,
      Op,
      Prog,
      targets,
      with_image,
   },
   wave3::Wave3HookSigs,
};
use crate::image::{
   Arch,
   BinaryFormat,
};

/// A small avatar: the size is read, "no status" is written, flags are cleared.
const NO_DOT: [Op; 3] = [
   // ldrb w8, [x0, #0x17b]; strb w8, [x0, #0x17a]; strb wzr, [x0, #0x16e];
   // strh wzr, [x0, #0x16c]
   Op::Arm(&[0x3945_EC08, 0x3905_E808, 0x3905_B81F, 0x7902_D81F]),
   // cmp byte ptr [rdx+17Bh], 0Dh; mov byte ptr [rdx+17Ah], 0FFh;
   // mov byte ptr [rdx+16Eh], 0; mov word ptr [rdx+16Ch], 0
   Op::Pe(&[
      0x80, 0xBA, 0x7B, 0x01, 0x00, 0x00, 0x0D, 0xC6, 0x82, 0x7A, 0x01, 0x00, 0x00, 0xFF, 0xC6,
      0x82, 0x6E, 0x01, 0x00, 0x00, 0x00, 0x66, 0xC7, 0x82, 0x6C, 0x01, 0x00, 0x00, 0x00, 0x00,
   ]),
   Op::Elf(&[
      0x80, 0xBE, 0x7B, 0x01, 0x00, 0x00, 0x0D, 0xC6, 0x86, 0x7A, 0x01, 0x00, 0x00, 0xFF, 0xC6,
      0x86, 0x6E, 0x01, 0x00, 0x00, 0x00, 0x66, 0xC7, 0x86, 0x6C, 0x01, 0x00, 0x00, 0x00, 0x00,
   ]),
];
/// The phone flag, then the color.
const COLOR: [Op; 2] = [
   // add x9, x21, #0x16c; mov x9, x21; ldr w21, [x9, #0x68]!
   Op::Arm(&[0x9105_B2A9, 0xAA15_03E9, 0xB846_8D35]),
   // movzx eax, byte ptr [r14+16Ch]; mov edi, [r14+68h]; mov esi, [r14+6Ch]
   Op::X64(&[
      0x41, 0x0F, 0xB6, 0x86, 0x6C, 0x01, 0x00, 0x00, 0x41, 0x8B, 0x7E, 0x68, 0x41, 0x8B, 0x76,
      0x6C,
   ]),
];

/// Stack accesses at the same offsets must not pass for `props`.
const NO_DOT_ON_STACK: [Op; 2] = [
   // ldrb w8, [sp, #0x17b]; strb w8, [sp, #0x17a]; strb wzr, [sp, #0x16e];
   // strh wzr, [sp, #0x16c]
   Op::Arm(&[0x3945_EFE8, 0x3905_EBE8, 0x3905_BBFF, 0x7902_DBFF]),
   // cmp byte ptr [rsp+17Bh], 0Dh; mov byte ptr [rsp+17Ah], 0FFh;
   // mov byte ptr [rsp+16Eh], 0; mov word ptr [rsp+16Ch], 0
   Op::X64(&[
      0x80, 0xBC, 0x24, 0x7B, 0x01, 0x00, 0x00, 0x0D, 0xC6, 0x84, 0x24, 0x7A, 0x01, 0x00, 0x00,
      0xFF, 0xC6, 0x84, 0x24, 0x6E, 0x01, 0x00, 0x00, 0x00, 0x66, 0xC7, 0x84, 0x24, 0x6C, 0x01,
      0x00, 0x00, 0x00, 0x00,
   ]),
];

/// Clearing flags with a non-zero value is not the small-avatar reset.
const NO_DOT_NONZERO: [Op; 3] = [
   // ldrb w8, [x0, #0x17b]; strb w8, [x0, #0x17a]; strb w8, [x0, #0x16e];
   // strh w8, [x0, #0x16c]
   Op::Arm(&[0x3945_EC08, 0x3905_E808, 0x3905_B808, 0x7902_D808]),
   Op::Pe(&[
      0x80, 0xBA, 0x7B, 0x01, 0x00, 0x00, 0x0D, 0xC6, 0x82, 0x7A, 0x01, 0x00, 0x00, 0xFF, 0xC6,
      0x82, 0x6E, 0x01, 0x00, 0x00, 0x01, 0x66, 0xC7, 0x82, 0x6C, 0x01, 0x00, 0x00, 0x00, 0x00,
   ]),
   Op::Elf(&[
      0x80, 0xBE, 0x7B, 0x01, 0x00, 0x00, 0x0D, 0xC6, 0x86, 0x7A, 0x01, 0x00, 0x00, 0xFF, 0xC6,
      0x86, 0x6E, 0x01, 0x00, 0x00, 0x01, 0x66, 0xC7, 0x86, 0x6C, 0x01, 0x00, 0x00, 0x00, 0x00,
   ]),
];

/// Color read from a different base register than the phone flag.
const COLOR_WRONG_BASE: [Op; 2] = [
   // add x9, x21, #0x16c; ldr w21, [x9, #0x68]! (no `mov x9, x21`)
   Op::Arm(&[0x9105_B2A9, 0xB846_8D35]),
   // movzx eax, byte ptr [r14+16Ch]; mov edi, [rsp+68h]; mov esi, [rsp+6Ch]
   Op::X64(&[
      0x41, 0x0F, 0xB6, 0x86, 0x6C, 0x01, 0x00, 0x00, 0x8B, 0x7C, 0x24, 0x68, 0x8B, 0x74, 0x24,
      0x6C,
   ]),
];

/// ARM64 pre-indexed store instead of a 32-bit load (on x64, stack base).
const COLOR_STORE_OR_STACK: [Op; 2] = [
   // add x9, x21, #0x16c; mov x9, x21; str w21, [x9, #0x68]!
   Op::Arm(&[0x9105_B2A9, 0xAA15_03E9, 0xB806_8D35]),
   // movzx eax, byte ptr [rsp+16Ch]; mov edi, [rsp+68h]; mov esi, [rsp+6Ch]
   Op::X64(&[
      0x0F, 0xB6, 0x84, 0x24, 0x6C, 0x01, 0x00, 0x00, 0x8B, 0x7C, 0x24, 0x68, 0x8B, 0x74, 0x24,
      0x6C,
   ]),
];

fn avatar(head: &[Op], color: &[Op]) -> Prog {
   let mut render = head.to_vec();
   render.push(Op::Pad(0x800));
   render.extend_from_slice(color);
   render.push(Op::Call("geom"));
   vec![
      ("geom", vec![Op::Pad(0x40)]),
      ("render", render),
      ("other", vec![Op::Pad(0x40)]),
   ]
}

fn scan(target: (BinaryFormat, Arch), program: &Prog) -> (Wave3HookSigs, Names) {
   let geom = with_image(target, program, |_| ()).1.at("geom");
   with_image(target, program, |img| {
      let mut sigs = Wave3HookSigs {
         avatar_status_geom_rva: geom,
         ..Wave3HookSigs::default()
      };
      populate_avatar_render(img, &mut sigs);
      sigs
   })
}

#[test]
fn finds_the_painter_and_its_fields() {
   for target in targets() {
      let (sigs, names) = scan(target, &avatar(&NO_DOT, &COLOR));
      assert_eq!(sigs.avatar_render_rva, names.at("render"), "{target:?}");
      assert_eq!(sigs.avatar_status_off, Some(0x17A), "{target:?}");
      assert_eq!(sigs.avatar_mobile_off, Some(0x16C), "{target:?}");
      assert_eq!(sigs.avatar_color_off, Some(0x68), "{target:?}");
      assert!(sigs.has_avatar_render());
   }
}

#[test]
fn an_unclear_painter_is_not_found() {
   for target in targets() {
      let mut two = avatar(&NO_DOT, &COLOR);
      let copy = two[1].1.clone();
      two.push(("render_2", copy));
      for (what, program) in [
         ("two callers", two),
         ("no fields", avatar(&[], &COLOR)),
         ("no color", avatar(&NO_DOT, &[])),
         ("head on stack", avatar(&NO_DOT_ON_STACK, &COLOR)),
         ("head non-zero flag clear", avatar(&NO_DOT_NONZERO, &COLOR)),
         ("color wrong base", avatar(&NO_DOT, &COLOR_WRONG_BASE)),
         (
            "color arm64 store or stack",
            avatar(&NO_DOT, &COLOR_STORE_OR_STACK),
         ),
      ] {
         let (sigs, _) = scan(target, &program);
         assert!(!sigs.has_avatar_render(), "{target:?}/{what}");
         assert_eq!(sigs.avatar_render_rva, None, "{target:?}/{what}");
      }
   }
}
