//! Cross-OS read-only REST transport interception (`RequestFuture::poll` +
//! `RequestFuture::drop`).
//!
//! Strictly lazy: [`init`] only stores validated live addresses from
//! [`RestActionSigs`] and attaches zero inline hooks. Hooks attach only when
//! [`sync_active`] is called with `wanted == true` (when a subscriber needs
//! `HookCaps::REST_INTERCEPT`). Independent of `STORE_ADDRS` so Linux ELF works
//! out of the box alongside macOS and Windows.

mod filter;
mod hook;
#[cfg(test)] mod hook_tests;
mod state;
#[cfg(test)] mod tests;

use std::sync::{
   LazyLock,
   Mutex,
   PoisonError,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

#[allow(unused_imports)]
pub(crate) use filter::{
   ALL_CLASSES_MASK,
   ClassifiedRequest,
   MAX_INTERCEPT_BODY_BYTES,
   ObservedRestEvent,
   RestInterceptClass,
};
pub(crate) use hook::suppress_rest_observe;
use phencord_common::health::{
   self,
   HookState,
};
use phencord_hook::HookError;
use phencord_sigscan::RestActionSigs;
#[cfg_attr(not(test), allow(unused_imports))]
pub(crate) use state::drain_observed_events;

#[derive(Clone, Copy, Debug)]
struct InterceptTargets {
   poll_addr: usize,
   drop_addr: usize,
   state_off: usize,
}

static TARGETS: LazyLock<Mutex<Option<InterceptTargets>>> = LazyLock::new(|| Mutex::new(None));
static ATTACH_LOCK: Mutex<()> = Mutex::new(());
static ATTACHED: AtomicBool = AtomicBool::new(false);
static DROP_HOOK_ATTACHED: AtomicBool = AtomicBool::new(false);

/// Records validated live `RequestFuture` addresses without attaching any hooks
/// (strictly lazy). Independent of `STORE_ADDRS` and `ACTIONS_ENABLED_ON_MACOS`
/// so all 6 targets (including Linux ELF) are supported.
#[forbid(unsafe_code)]
pub(crate) fn init(base_live: usize, rest: &RestActionSigs) {
   if !rest.has_rest_intercept() {
      *TARGETS.lock().unwrap_or_else(PoisonError::into_inner) = None;
      return;
   }
   let (Some(poll_rva), Some(drop_rva), Some(state_off)) = (
      rest.request_future_poll_rva,
      rest.request_future_drop_rva,
      rest.request_future_state_off,
   ) else {
      return;
   };
   let Ok(state_off) = usize::try_from(state_off) else {
      return;
   };
   let targets = InterceptTargets {
      poll_addr: base_live.wrapping_add(poll_rva as usize),
      drop_addr: base_live.wrapping_add(drop_rva as usize),
      state_off,
   };
   *TARGETS.lock().unwrap_or_else(PoisonError::into_inner) = Some(targets);
   health::set_subsystem(
      "rest_intercept",
      HookState::Skipped,
      "ready (lazy, 0 hooks)",
   );
   log::info!(
      "rest_intercept: initialized targets (poll={poll_rva:#x}, drop={drop_rva:#x}, state_off={state_off:#x}; 0 hooks attached)"
   );
}

/// Returns `true` when validated `RequestFuture` targets were initialized.
#[cfg_attr(not(test), allow(dead_code))]
#[forbid(unsafe_code)]
pub(crate) fn is_available() -> bool {
   TARGETS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .is_some()
}

/// Returns `true` once the `request_future_poll` detour is attached.
#[cfg_attr(not(test), allow(dead_code))]
#[forbid(unsafe_code)]
pub(crate) fn is_attached() -> bool {
   ATTACHED.load(Ordering::Acquire)
}

/// Updates the active `RestInterceptClass` subscriber bitmask (bits outside
/// [`ALL_CLASSES_MASK`] are ignored) and drops `IN_FLIGHT` entries that are no
/// longer subscribed.
#[cfg_attr(not(test), allow(dead_code))]
#[forbid(unsafe_code)]
pub(crate) fn set_subscribed_classes(mask: u32) {
   state::set_subscribed_classes(mask);
}

/// Lazily attaches `request_future_poll` and `request_future_drop` when
/// `wanted == true`. Returns `(busy, failed)` matching `plugin_bus` retry
/// handling. Attaches zero hooks when `wanted == false`.
#[forbid(unsafe_code)]
pub(crate) fn sync_active(wanted: bool, is_final_retry: bool) -> (bool, bool) {
   if !wanted {
      return (false, false);
   }
   let _guard = ATTACH_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
   if ATTACHED.load(Ordering::Acquire) && DROP_HOOK_ATTACHED.load(Ordering::Acquire) {
      return (false, false);
   }
   if state::POISONED.load(Ordering::Acquire) {
      return (false, true);
   }
   let Some(targets) = *TARGETS.lock().unwrap_or_else(PoisonError::into_inner) else {
      return (false, false);
   };
   match hook::attach_hooks(targets.poll_addr, targets.drop_addr, targets.state_off) {
      Ok(drop_attached) => {
         ATTACHED.store(true, Ordering::Release);
         DROP_HOOK_ATTACHED.store(drop_attached, Ordering::Release);
         let detail = if drop_attached {
            "poll + drop hooks active"
         } else {
            "poll hook active (drop fallback: ABA + TTL)"
         };
         health::set_subsystem("rest_intercept", HookState::Active, detail);
         log::info!("rest_intercept: lazily attached ({detail})");
         (false, false)
      },
      Err(HookError::Busy { .. }) => {
         if is_final_retry {
            health::set_subsystem(
               "rest_intercept",
               HookState::Failed,
               "busy hook retries exhausted",
            );
            log::warn!("rest_intercept: busy hook retries exhausted");
            (true, true)
         } else {
            health::set_subsystem(
               "rest_intercept",
               HookState::Pending,
               "retrying busy request_future hook",
            );
            log::warn!("rest_intercept: hook busy, will retry");
            (true, false)
         }
      },
      Err(e) => {
         let detail = format!("hook attach failed: {e}");
         health::set_subsystem("rest_intercept", HookState::Failed, detail.clone());
         log::warn!("rest_intercept: {detail}");
         (false, true)
      },
   }
}

#[cfg(test)]
pub(super) fn reset_targets_for_tests() {
   *TARGETS.lock().unwrap_or_else(PoisonError::into_inner) = None;
   ATTACHED.store(false, Ordering::Release);
   DROP_HOOK_ATTACHED.store(false, Ordering::Release);
}
