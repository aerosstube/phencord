//! Pops the frame pushed for a `Div` once its layout returned (or unwound).

/// Pops the frame pushed for a `Div` when its layout ends and tells native
/// adoption when the `channel-header` `Div` finished laying out.
pub(super) struct PopGuard;

impl Drop for PopGuard {
   fn drop(&mut self) {
      let popped_header = super::STACK.with_borrow_mut(|s| s.pop().is_some_and(|f| f.is_header));
      if popped_header {
         super::super::adopt::end_header();
      }
   }
}
