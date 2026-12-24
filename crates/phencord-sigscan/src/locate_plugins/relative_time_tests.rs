//! Tests of the locators in `locate_plugins::relative_time`.

#![forbid(unsafe_code)]

use super::{
   relative_time::{
      RelativeTimeAnchors,
      populate_relative_time,
   },
   test_image::{
      Names,
      Op,
      Prog,
      refs_to,
      targets,
      with_tables,
   },
   wave3::Wave3HookSigs,
};
use crate::image::{
   Arch,
   BinaryFormat,
};

const FILE: &str = "libdiscord/crates/intl/src/relative.rs";
const FILE_WIN: &str = "libdiscord/crates/intl/src\\relative.rs";
const UNITS: [f64; 6] = [1.0, 60.0, 3_600.0, 86_400.0, 2_629_746.0, 31_556_952.0];

/// The shape of `2.0.102043`: the rounding helper is called from everywhere,
/// the wanted function only from this file.
fn program(file: &'static str) -> Prog {
   vec![
      ("round", vec![Op::Pad(0x140)]),
      ("time", vec![Op::Call("round"), Op::Pad(0x180)]),
      ("next", vec![
         Op::Call("time"),
         Op::Table("units"),
         Op::Call("round"),
         Op::Loc(file),
         Op::Pad(0x80),
      ]),
      ("text", vec![
         Op::Loc(file),
         Op::Call("time"),
         Op::Call("round"),
         Op::Pad(0x200),
      ]),
      ("other_text", vec![Op::Loc(file), Op::Pad(0x400)]),
      ("elsewhere", vec![Op::Call("round"), Op::Pad(0x100)]),
   ]
}

fn scan(target: (BinaryFormat, Arch), program: &Prog, units: [f64; 6]) -> (Wave3HookSigs, Names) {
   let tables = vec![("units", units.iter().map(|unit| unit.to_bits()).collect())];
   with_tables(target, program, &tables, |img| {
      let anchors = RelativeTimeAnchors::collect(img);
      let refs = refs_to(img, |out| anchors.extend_targets(out));
      let mut sigs = Wave3HookSigs::default();
      populate_relative_time(img, &anchors, &refs, &mut sigs);
      sigs
   })
}

#[test]
fn finds_the_count_and_its_next_change() {
   for target in targets() {
      for file in [FILE, FILE_WIN] {
         let (sigs, names) = scan(target, &program(file), UNITS);
         assert_eq!(sigs.relative_time_rva, names.at("time"), "{target:?}");
         assert_eq!(sigs.relative_time_next_rva, names.at("next"), "{target:?}");
      }
   }
}

#[test]
fn finds_neither_when_one_is_unclear() {
   for target in targets() {
      let mut third_caller = program(FILE);
      third_caller.push(("stranger", vec![Op::Call("time")]));
      let mut two_next = program(FILE);
      two_next.push(("next_2", vec![
         Op::Table("units"),
         Op::Loc(FILE),
         Op::Pad(0x80),
      ]));
      let mut no_text = program(FILE);
      no_text.retain(|(name, _)| *name != "text");
      // With other units the detours would count wrong.
      let mut short_months = UNITS;
      short_months[4] = 2_592_000.0;
      for (what, program, units) in [
         ("a caller from another file", third_caller, UNITS),
         ("two that read the units", two_next, UNITS),
         ("nobody writes the text", no_text, UNITS),
         ("months of 30 days", program(FILE), short_months),
      ] {
         let (sigs, _) = scan(target, &program, units);
         assert_eq!(sigs.relative_time_rva, None, "{target:?}: {what}");
         assert_eq!(sigs.relative_time_next_rva, None, "{target:?}: {what}");
      }
   }
}
