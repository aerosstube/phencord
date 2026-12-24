//! What decides whether Discord joins a voice channel, among the functions of
//! small programs shaped like Discord's.

use std::collections::BTreeSet;

use super::{
   audio_voice::locate_voice_join_guard,
   test_image::{
      Op::{
         self,
         Arm,
         Call,
         Pad,
         X64,
      },
      targets,
      with_image,
   },
};

// Leaves early when the last call answered nothing.
const BRANCH: [Op; 2] = [Arm(&[0x3400_0040]), X64(&[0x84, 0xC0, 0x74, 0x01, 0x90])];

/// What each system's search takes for the guard. `reads_global` are the calls
/// of what belongs to the whole program, in every function that joins.
fn found(guard: &[Op], reads_global: &[Op]) -> Vec<Option<&'static str>> {
   let global = [&[Call("answer")], &BRANCH[..], &[Call("answer"), Pad(0x30)]].concat();
   let joins = |first: &[Op]| [&[Pad(8)], first, reads_global, &[Pad(0x140)]].concat();
   let program = vec![
      ("answer", vec![Pad(16)]),
      ("global", global),
      ("guard", guard.to_vec()),
      ("join 1", joins(&[Call("guard")])),
      ("join 2", joins(&[Call("guard")])),
      ("join 3", joins(&[])),
      ("join 4", joins(&[])),
   ];
   let found_on = |target| {
      let at = with_image(target, &program, |_| ()).1;
      let (rva, at) = with_image(target, &program, |img| {
         let functions = program[3..].iter().map(|(name, _)| {
            let function = img.find_function(at.at(name).unwrap()).unwrap();
            (function.start, function.end)
         });
         let rva = locate_voice_join_guard(img, &functions.collect::<BTreeSet<_>>());
         rva.map(|rva| img.base_va + rva)
      });
      let names = program.iter().map(|&(name, _)| name);
      names
         .into_iter()
         .find(|name| rva.is_some() && at.at(name) == rva)
   };
   targets().into_iter().map(found_on).collect()
}

fn all(found: &[Option<&str>], name: Option<&str>) -> bool {
   !found.is_empty() && found.iter().all(|&found| found == name)
}

#[test]
fn the_guard_is_found_with_the_calls_it_got_later() {
   let answers = |count: usize| vec![Call("answer"); count];
   let before = [answers(1), BRANCH.to_vec(), answers(1), vec![Pad(0x40)]].concat();
   let before = found(&before, &[]);
   assert!(all(&before, Some("guard")), "{before:?}");
   let since_102043 = [
      vec![Call("global"), Call("answer")],
      BRANCH.to_vec(),
      vec![Call("global")],
      answers(3),
      vec![Pad(0x20)],
   ];
   let since_102043 = found(&since_102043.concat(), &[Call("global")]);
   assert!(all(&since_102043, Some("guard")), "{since_102043:?}");
}
