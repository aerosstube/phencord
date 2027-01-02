//! Moving a native `channel-header` button into a plugin's header row.
//!
//! A plugin asks through `set-header-row-native` for the native element with a
//! given automation id (for example `tb-members`) to sit in the plugin's own
//! `Row` at a child index. The native button keeps its own click handler and
//! popout; only the wrapper element that carries it changes parent. The move
//! happens before either parent lays out, so the element is laid out once, at
//! its new place:
//!
//! - every `Div` layout records its place in the layout tree in a raw frame, so
//!   native elements inside non-`Div` wrapper elements still have a stable
//!   ancestor key and child slot;
//! - the frame a native element is seen in learns the nearest ancestor `Div`
//!   whose child holds that native element's subtree: its key, the child slot,
//!   the child count, whether the slot holds the `Div` directly or through its
//!   wrapper, and the wrapper's type vtable;
//! - in a later frame that ancestor takes the slot out at its own layout hook
//!   (its children are not borrowed yet) after re-checking the vtable, and the
//!   plugin's row takes the handle in at its own layout hook before its
//!   children are laid out;
//! - the header's pop gives back any handle its row never saw so no arena
//!   reference leaks.

use std::{
   cell::RefCell,
   sync::{
      Mutex,
      PoisonError,
   },
   time::Instant,
};

use phencord_sdk::types::HostError;

use super::{
   hook::DRAWABLE_DIV_OFF,
   raw,
};
use crate::plugins::api::Ui;

const MAX_AUTOMATION_LEN: usize = 64;
const MAX_ROW_INDEX: u32 = 16;
const MAX_SCAN_CHILDREN: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Config {
   plugin:     String,
   automation: String,
   row_index:  u32,
}

#[derive(Debug)]
struct Learned {
   plugin:      String,
   automation:  String,
   parent_key:  u64,
   slot:        usize,
   child_count: usize,
   direct:      bool,
   vtable:      usize,
   logged:      bool,
}

struct RowWait {
   plugin: String,
   data:   usize,
   index:  u32,
}

struct Stolen {
   plugin: String,
   elem:   crate::gpui::RawAnyElement,
}

struct RawFrame {
   div:          *mut u8,
   key:          u64,
   next_ordinal: u64,
   is_header:    bool,
}

#[derive(Default)]
struct Runtime {
   learned:  Vec<Learned>,
   rows:     Vec<RowWait>,
   row_divs: Vec<usize>,
   stolen:   Vec<Stolen>,
}

static CONFIGS: Mutex<Vec<Config>> = Mutex::new(Vec::new());

thread_local! {
   static RUNTIME: RefCell<Runtime> = RefCell::new(Runtime::default());
   static RAW: RefCell<Vec<RawFrame>> = const { RefCell::new(Vec::new()) };
}

/// Pops the raw layout frame of a `Div` when its layout returns.
pub(super) struct LayoutGuard {
   depth: usize,
   key:   u64,
}

impl LayoutGuard {
   pub(super) fn key(&self) -> u64 {
      self.key
   }
}

impl Drop for LayoutGuard {
   fn drop(&mut self) {
      RAW.with_borrow_mut(|s| s.truncate(self.depth));
   }
}

fn mix_key(a: u64, b: u64) -> u64 {
   let mut x = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_add(0x9E37_79B9_7F4A_7C15);
   x ^= x >> 30;
   x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
   x ^= x >> 27;
   x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
   x ^ (x >> 31) | 1
}

/// Records `div` as the innermost `Div` being laid out, before its layout
/// runs.
///
/// # Safety
/// `div` must point at a live `Div` about to be laid out; the guard must be
/// dropped after that layout returned.
pub(super) unsafe fn enter_layout(window: usize, div: *mut u8) -> LayoutGuard {
   let guard = RAW.with_borrow_mut(|s| {
      let (parent_key, ordinal) = match s.last_mut() {
         Some(p) => {
            let ordinal = p.next_ordinal;
            p.next_ordinal += 1;
            (p.key, ordinal)
         },
         None => (window as u64, 0),
      };
      let key = mix_key(parent_key, ordinal);
      let depth = s.len();
      s.push(RawFrame {
         div,
         key,
         next_ordinal: 0,
         is_header: false,
      });
      LayoutGuard { depth, key }
   });
   // SAFETY: `div` is live and not laid out yet; `maybe_steal` only moves
   // native header elements for an active adoption config.
   unsafe { maybe_steal(div, guard.key()) };
   guard
}

fn configs() -> Vec<Config> {
   CONFIGS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
}

/// Sets or clears the native header element `plugin_id` wants in its own
/// header row at child `index`.
pub(crate) fn set_for_plugin(
   plugin_id: &str,
   automation: Option<&str>,
   index: u32,
) -> Result<(), HostError> {
   match automation {
      Some(name) => {
         let valid = !name.is_empty()
            && name.len() <= MAX_AUTOMATION_LEN
            && name
               .bytes()
               .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && index <= MAX_ROW_INDEX;
         if !valid {
            return Err(HostError::InvalidArgument);
         }
         {
            let mut list = CONFIGS.lock().unwrap_or_else(PoisonError::into_inner);
            list.retain(|c| c.plugin != plugin_id);
            list.push(Config {
               plugin:     plugin_id.to_owned(),
               automation: name.to_owned(),
               row_index:  index,
            });
         }
      },
      None => {
         let mut list = CONFIGS.lock().unwrap_or_else(PoisonError::into_inner);
         list.retain(|c| c.plugin != plugin_id);
      },
   }
   super::request_refresh();
   Ok(())
}

/// A fresh header layout starts: drop the previous rows and give back any
/// native handle a row never took.
pub(super) fn begin_header() {
   RAW.with_borrow_mut(|s| {
      if let Some(f) = s.last_mut() {
         f.is_header = true;
      }
   });
   clear_header();
}

/// The header finished laying out: nothing waiting is still wanted.
pub(super) fn end_header() {
   clear_header();
}

fn clear_header() {
   RUNTIME.with_borrow_mut(|rt| {
      rt.rows.clear();
      rt.row_divs.clear();
      for stolen in rt.stolen.drain(..) {
         // SAFETY: the handle came from `raw::take_child` this frame and its
         // row never took it in.
         unsafe { raw::release_any(stolen.elem) };
      }
   });
}

/// The row index for a `Row` pushed into `channel-header` by `plugin`, when it
/// has an active adoption config.
pub(super) fn row_insert_for(plugin: &str, node_id: Option<&str>, ui: &Ui) -> Option<u32> {
   if node_id != Some("channel-header") || !matches!(ui, Ui::Row { .. } | Ui::Column { .. }) {
      return None;
   }
   configs()
      .into_iter()
      .find(|c| c.plugin == plugin)
      .map(|c| c.row_index)
}

/// Remembers the frame-arena element `data` pointer of the plugin's header row.
pub(super) fn register_row(plugin: &str, data: usize, index: u32) {
   RUNTIME.with_borrow_mut(|rt| {
      rt.rows.retain(|r| r.plugin != plugin);
      rt.rows.push(RowWait {
         plugin: plugin.to_owned(),
         data,
         index,
      });
   });
}

/// Before a `Div` lays out: if it is a plugin's registered header row, move the
/// native element that its ancestor took out into it at the wanted index.
///
/// # Safety
/// `div` must be a live `Div` that is about to be laid out.
pub(super) unsafe fn fill_row(div: *mut u8) {
   let addr = div as usize;
   let picked = RUNTIME.with_borrow_mut(|rt| {
      if rt.rows.is_empty() {
         return None;
      }
      let pos = rt
         .rows
         .iter()
         .position(|r| r.data == addr || r.data.wrapping_add(DRAWABLE_DIV_OFF) == addr)?;
      let row = rt.rows.remove(pos);
      let spos = rt.stolen.iter().position(|s| s.plugin == row.plugin);
      Some((row, spos.map(|i| rt.stolen.remove(i).elem)))
   });
   let Some((row, Some(elem))) = picked else {
      return;
   };
   RUNTIME.with_borrow_mut(|rt| rt.row_divs.push(addr));
   // SAFETY: per the contract `div` is the row about to be laid out.
   unsafe {
      let _ = raw::insert_child(div, row.index as usize, elem);
   }
}

/// A native element with `automation` was just laid out: find the nearest raw
/// ancestor `Div` that holds its subtree in one of its child slots and
/// remember that slot so a later frame can take it out before layout at that
/// same spot.
///
/// # Safety
/// `div` must be the live `Div` laid out for `automation`.
pub(super) unsafe fn observe_native(automation: Option<&str>, _label: Option<&str>, _div: *mut u8) {
   let Some(automation) = automation else {
      return;
   };
   let Some(cfg) = configs().into_iter().find(|c| c.automation == automation) else {
      return;
   };
   let (frames, in_header): (Vec<(usize, u64, usize, *mut u8)>, bool) = RAW.with_borrow(|s| {
      let frames = s
         .iter()
         .map(|f| {
            (
               f.div as usize,
               f.key,
               // SAFETY: every raw frame points at a live `Div` this layout.
               unsafe { raw::children_len(f.div) },
               f.div,
            )
         })
         .collect();
      (frames, s.iter().any(|f| f.is_header))
   });
   if frames.len() < 2 || !in_header {
      return;
   }
   let in_row = RUNTIME.with_borrow(|rt| {
      frames
         .iter()
         .any(|&(_, _, _, d)| rt.row_divs.contains(&(d as usize)))
   });
   if in_row {
      return;
   }
   let mut target = None;
   for a in (0..frames.len() - 1).rev() {
      let (_, pkey, plen, pdiv) = frames[a];
      if plen == 0 || plen > MAX_SCAN_CHILDREN {
         continue;
      }
      let next = frames[a + 1].0;
      for i in 0..plen {
         // SAFETY: `i < plen` and `pdiv` is a live `Div`.
         let Some((data, vtable)) = (unsafe { raw::child_data_and_vtable(pdiv, i) }) else {
            continue;
         };
         if data == next {
            target = Some((pkey, i, plen, true, vtable));
            break;
         }
         if data.wrapping_add(DRAWABLE_DIV_OFF) == next {
            target = Some((pkey, i, plen, false, vtable));
            break;
         }
      }
      if target.is_some() {
         break;
      }
   }
   let Some((parent_key, slot, child_count, direct, vtable)) = target else {
      return;
   };
   let changed = RUNTIME.with_borrow_mut(|rt| {
      if let Some(l) = rt.learned.iter_mut().find(|l| l.plugin == cfg.plugin) {
         if l.automation == automation
            && l.parent_key == parent_key
            && l.slot == slot
            && l.child_count == child_count
            && l.direct == direct
            && l.vtable == vtable
         {
            return false;
         }
         l.automation = automation.to_owned();
         l.parent_key = parent_key;
         l.slot = slot;
         l.child_count = child_count;
         l.direct = direct;
         l.vtable = vtable;
         l.logged = false;
         return true;
      }
      rt.learned.push(Learned {
         plugin: cfg.plugin.clone(),
         automation: automation.to_owned(),
         parent_key,
         slot,
         child_count,
         direct,
         vtable,
         logged: false,
      });
      true
   });
   if changed {
      super::refresh::learned(Instant::now());
   }
}

/// Before `div` lays out: if it is the learned ancestor of a configured native
/// element subtree, confirm that slot is still that element and take it out, so
/// the plugin row can lay it out at its new place.
///
/// # Safety
/// `div` must be a live `Div` that is about to be laid out.
pub(super) unsafe fn maybe_steal(div: *mut u8, key: u64) {
   let configs = configs();
   if configs.is_empty() {
      return;
   }
   // SAFETY: `div` is live and not laid out yet.
   let len = unsafe { raw::children_len(div) };
   for cfg in &configs {
      let candidate = RUNTIME.with_borrow(|rt| {
         if rt.stolen.iter().any(|s| s.plugin == cfg.plugin)
            || !rt.rows.iter().any(|r| r.plugin == cfg.plugin)
         {
            return None;
         }
         let l = rt
            .learned
            .iter()
            .find(|l| l.plugin == cfg.plugin && l.automation == cfg.automation)?;
         (l.parent_key == key).then_some((l.slot, l.child_count, l.direct, l.vtable))
      });
      let Some((slot, child_count, direct, vtable)) = candidate else {
         continue;
      };
      if len != child_count || slot >= len {
         continue;
      }
      // SAFETY: `slot < len` and `div` is live.
      let Some((data, slot_vtable)) = (unsafe { raw::child_data_and_vtable(div, slot) }) else {
         continue;
      };
      if slot_vtable != vtable {
         continue;
      }
      let expected = if direct {
         data
      } else {
         data.wrapping_add(DRAWABLE_DIV_OFF)
      };
      if expected == 0 {
         continue;
      }
      // SAFETY: `div` is live, not laid out yet, and the caller owns its
      // children here.
      let Some(elem) = (unsafe { raw::take_child(div, slot) }) else {
         continue;
      };
      let first = RUNTIME.with_borrow_mut(|rt| {
         rt.stolen.push(Stolen {
            plugin: cfg.plugin.clone(),
            elem,
         });
         match rt.learned.iter_mut().find(|l| l.plugin == cfg.plugin) {
            Some(l) if !l.logged => {
               l.logged = true;
               true
            },
            _ => false,
         }
      });
      if first {
         log::info!(
            "ui_tap: moved native `{}` into the header row of `{}`",
            cfg.automation,
            cfg.plugin
         );
      }
   }
}
