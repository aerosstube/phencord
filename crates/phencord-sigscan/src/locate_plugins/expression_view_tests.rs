//! Tests of the locators in `locate_plugins::expression_view`.

#![forbid(unsafe_code)]

use super::{
   expression_view::{
      ExpressionViewAnchors,
      populate_expression_view,
   },
   test_image::{
      Names,
      Op,
      Prog,
      refs_to,
      targets,
      with_image,
   },
   wave3::Wave3HookSigs,
};
use crate::image::{
   Arch,
   BinaryFormat,
};

const GIF: &str = "libdiscord/desktop/discord-desktop-expression-picker-view/src/gif.rs";
const GIF_WIN: &str = "libdiscord/desktop/discord-desktop-expression-picker-view/src\\gif.rs";
const EMOJI: &str = "libdiscord/desktop/discord-desktop-expression-picker-view/src/legacy_emoji.rs";
const EMOJI_WIN: &str =
   "libdiscord/desktop/discord-desktop-expression-picker-view/src\\legacy_emoji.rs";
const HINT: &str = "SEARCH_FOR_SUPER_REACTION";

/// `picker[0x47F..0x481] = [1, 0xFF]`, on Linux `[2, 0xFF]`.
const HOME_PAGE: [Op; 3] = [
   // add x8, x20, #0x47f; mov w9, #0xff01; strh w9, [x8]
   Op::Arm(&[0x9111_FE88, 0x529F_E029, 0x7900_0109]),
   // mov word ptr [rsi+47Fh], 0FF01h
   Op::Pe(&[0x66, 0xC7, 0x86, 0x7F, 0x04, 0x00, 0x00, 0x01, 0xFF]),
   // mov word ptr [rbx+47Fh], 0FF02h
   Op::Elf(&[0x66, 0xC7, 0x83, 0x7F, 0x04, 0x00, 0x00, 0x02, 0xFF]),
];
/// `memcpy(_, _, 0x488)`.
const COPY_GIF: [Op; 3] = [
   Op::Arm(&[0x5280_9102]),
   Op::Pe(&[0x41, 0xB8, 0x88, 0x04, 0x00, 0x00]),
   Op::Elf(&[0xBA, 0x88, 0x04, 0x00, 0x00]),
];
/// `memcpy(_, _, 0x15A8)`.
const COPY_EMOJI: [Op; 3] = [
   Op::Arm(&[0x5282_B502]),
   Op::Pe(&[0x41, 0xB8, 0xA8, 0x15, 0x00, 0x00]),
   Op::Elf(&[0xBA, 0xA8, 0x15, 0x00, 0x00]),
];
/// What the picker is for, then its switch.
const HINT_READS: [Op; 3] = [
   // ldrb w9, [x0, #0xd8]; mov w9, #0x15a2; ldrb w9, [x0, x9]
   Op::Arm(&[0x3943_6009, 0x5282_B449, 0x3869_6809]),
   // cmp byte ptr [rdx+0D8h], 0; cmp byte ptr [rdx+15A2h], 1
   Op::Pe(&[
      0x80, 0xBA, 0xD8, 0x00, 0x00, 0x00, 0x00, 0x80, 0xBA, 0xA2, 0x15, 0x00, 0x00, 0x01,
   ]),
   Op::Elf(&[
      0x80, 0xBE, 0xD8, 0x00, 0x00, 0x00, 0x00, 0x80, 0xBE, 0xA2, 0x15, 0x00, 0x00, 0x01,
   ]),
];

/// Reads the switch of its only argument.
const SWITCH_READ: [Op; 3] = [
   // mov w8, #0x15a2; ldrb w8, [x0, x8]
   Op::Arm(&[0x5282_B448, 0x3868_6808]),
   // cmp byte ptr [rcx+15A2h], 1
   Op::Pe(&[0x80, 0xB9, 0xA2, 0x15, 0x00, 0x00, 0x01]),
   Op::Elf(&[0x80, 0xBF, 0xA2, 0x15, 0x00, 0x00, 0x01]),
];

fn body(parts: &[&[Op]]) -> Vec<Op> {
   parts.iter().flat_map(|part| part.iter().copied()).collect()
}

/// The shape of `2.0.102043`, with functions of the same files that must not be
/// taken for the wanted ones.
fn pickers(gif: &'static str, emoji: &'static str) -> Prog {
   vec![
      (
         "gif_new",
         body(&[&[Op::Loc(gif), Op::Pad(0x200)], &HOME_PAGE, &COPY_GIF, &[
            Op::Call("gif_load"),
            Op::Call("gif_search"),
            Op::Call("copy"),
         ]]),
      ),
      ("gif_load", vec![
         Op::Loc(gif),
         Op::Loc2(gif),
         Op::Pad(0x100),
      ]),
      ("gif_search", vec![Op::Loc(gif), Op::Pad(0x100)]),
      // Not called by the constructor.
      ("gif_next_page", vec![
         Op::Loc(gif),
         Op::Loc2(gif),
         Op::Pad(0x100),
      ]),
      // Goes back to the home page, copies nothing.
      (
         "gif_show_home",
         body(&[&[Op::Loc(gif), Op::Pad(0x200)], &HOME_PAGE]),
      ),
      // Moves a finished picker.
      (
         "gif_move",
         body(&[&[Op::Loc(gif), Op::Pad(0x200)], &COPY_GIF, &[Op::Call(
            "copy",
         )]]),
      ),
      (
         "emoji_new",
         body(
            &[&[Op::Loc(emoji), Op::Pad(0x200)], &COPY_EMOJI, &[Op::Call(
               "copy",
            )]],
         ),
      ),
      (
         "emoji_draw",
         body(&[&[Op::Loc(emoji), Op::Pad(0x200)], &COPY_GIF]),
      ),
      (
         "emoji_hint",
         body(&[&HINT_READS, &[Op::Str(HINT), Op::Pad(0x80)]]),
      ),
      // The picker of older builds has the hint inside a longer function.
      (
         "old_emoji_hint",
         body(&[&HINT_READS, &[Op::Str(HINT), Op::Pad(0x300)]]),
      ),
      ("emoji_pick", vec![
         Op::Loc(emoji),
         Op::Call("sends_burst"),
         Op::Call("draws_switch"),
         Op::Call("copy"),
      ]),
      ("sends_burst", body(&[&SWITCH_READ, &[Op::Call("copy")]])),
      ("draws_switch", body(&[&SWITCH_READ, &[Op::Pad(0x100)]])),
      ("copy", vec![Op::Pad(0x20)]),
   ]
}

fn scan(target: (BinaryFormat, Arch), program: &Prog) -> (Wave3HookSigs, Names) {
   with_image(target, program, |img| {
      let anchors = ExpressionViewAnchors::collect(img);
      let refs = refs_to(img, |out| anchors.extend_targets(out));
      let mut sigs = Wave3HookSigs::default();
      populate_expression_view(img, &anchors, &refs, &mut sigs);
      sigs
   })
}

#[test]
fn finds_both_pickers_and_the_bytes_that_start_them() {
   for target in targets() {
      for (gif, emoji) in [(GIF, EMOJI), (GIF_WIN, EMOJI_WIN)] {
         let (sigs, names) = scan(target, &pickers(gif, emoji));
         assert_eq!(sigs.gif_view_new_rva, names.at("gif_new"), "{target:?}");
         assert_eq!(sigs.gif_view_load_rva, names.at("gif_load"), "{target:?}");
         assert_eq!(sigs.gif_view_struct_len, Some(0x488), "{target:?}");
         assert_eq!(sigs.gif_view_page_off, Some(0x480), "{target:?}");
         assert_eq!(sigs.emoji_view_new_rva, names.at("emoji_new"), "{target:?}");
         assert_eq!(sigs.emoji_view_struct_len, Some(0x15A8), "{target:?}");
         assert_eq!(sigs.emoji_view_intention_off, Some(0xD8), "{target:?}");
         assert_eq!(sigs.emoji_view_burst_off, Some(0x15A2), "{target:?}");
         assert_eq!(
            sigs.emoji_view_sends_burst_rva,
            names.at("sends_burst"),
            "{target:?}"
         );
         assert!(sigs.has_gif_view() && sigs.has_emoji_view());
         assert!(
            sigs.has_better_gif_picker(),
            "the new picker alone is enough"
         );
      }
   }
}

#[test]
fn a_second_match_finds_nothing() {
   for target in targets() {
      for (twin, of) in [("gif_new_2", "gif_new"), ("emoji_new_2", "emoji_new")] {
         let mut program = pickers(GIF, EMOJI);
         let ops = program.iter().find(|(n, _)| *n == of).unwrap().1.clone();
         program.push((twin, ops));
         let (sigs, _) = scan(target, &program);
         assert_eq!(sigs.has_gif_view(), of != "gif_new", "{target:?}/{of}");
         assert_eq!(sigs.has_emoji_view(), of != "emoji_new", "{target:?}/{of}");
      }
   }
}

#[test]
fn an_unclear_loader_is_no_gif_picker() {
   for target in targets() {
      let mut program = pickers(GIF, EMOJI);
      let search = program
         .iter_mut()
         .find(|(n, _)| *n == "gif_search")
         .unwrap();
      search.1.push(Op::Loc2(GIF));
      let (sigs, _) = scan(target, &program);
      assert_eq!(sigs.gif_view_load_rva, None, "{target:?}");
      assert!(!sigs.has_gif_view() && sigs.has_emoji_view(), "{target:?}");
   }
}

#[test]
fn a_missing_part_finds_nothing_of_that_picker() {
   for target in targets() {
      for (gone, gif, emoji) in [
         ("gif_new", false, true),
         ("emoji_new", true, false),
         ("emoji_hint", true, false),
         ("emoji_pick", true, false),
      ] {
         let mut program = pickers(GIF, EMOJI);
         program.retain(|(n, _)| *n != gone);
         let (sigs, _) = scan(target, &program);
         assert_eq!(sigs.has_gif_view(), gif, "{target:?}/{gone}");
         assert_eq!(sigs.has_emoji_view(), emoji, "{target:?}/{gone}");
      }
      // Other files of the same name do not count.
      let (sigs, _) = scan(
         target,
         &pickers(
            "discord-desktop-expressions/src/chat/gif.rs",
            "discord-desktop-expressions/src/chat/legacy_emoji.rs",
         ),
      );
      assert!(!sigs.has_gif_view() && !sigs.has_emoji_view(), "{target:?}");
   }
}
