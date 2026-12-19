//! `#[forbid(unsafe_code)]` backend methods matching `HostBackend` v0.2
//! signatures 1-to-1 for UI tap, context menus, composer, picker/upload
//! policies, REST execution, REST response subscription, attachment fetch,
//! request cancellation, and declarative store reads.

#![forbid(unsafe_code)]
// Glue entrypoints consumed by `wasm_bridge` after Stage 0C-1 merges.
#![cfg_attr(not(test), allow(dead_code))]

use std::sync::atomic::Ordering;

use phencord_sdk::{
   types::HostError,
   types_v2_rest::{
      PickerSendEvent,
      PickerVerdict,
      RestInterceptClass,
      RestResponse,
      RestRoute,
      StoreQuery,
      UploadFilenamePolicy,
   },
   types_v2_ui::{
      DynamicMenuItem,
      MenuKind,
      ParentTarget,
      UiMouseEvent,
      UiNodeSnapshot,
      UiOp,
      UiTarget,
      UiTextOp,
      UiTextSnapshot,
   },
};
use phencord_wasm_host::{
   security_v2::{
      MAX_COMPOSER_INSERT_BYTES,
      MAX_STORE_READ_BATCH,
   },
   security_v2_ops::{
      MAX_MENU_KINDS,
      MAX_REST_INTERCEPT_CLASSES,
      MAX_UI_PARENT_DEPTH,
      MAX_UI_TARGETS,
      MAX_UI_TEXT_SCOPES,
      is_valid_snowflake,
      validate_and_bound_ui_ops,
      validate_and_bound_ui_text_ops,
      validate_rest_route,
      validate_upload_filename_policy,
   },
   security_v2_validate::{
      is_valid_dynamic_menu_item,
      validate_store_queries,
      validate_ui_targets,
   },
};

use super::{
   attachment_fetch,
   rest_store_bridge,
   state::{
      self,
      RequestKind,
   },
   ui_bridge,
};
use crate::plugins::api::{
   MOD_ALT,
   MOD_CTRL,
   MOD_PLATFORM,
   MOD_SHIFT,
   UiAction,
   menus::{
      MenuItemSpec,
      MenuTarget as HostMenuTarget,
   },
};

const MAX_REST_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DYNAMIC_MENU_ITEMS_PER_PLUGIN: usize = 16;

fn normalize_ui_targets(targets: &[UiTarget]) -> Vec<UiTarget> {
   targets
      .iter()
      .map(|t| {
         match t {
            UiTarget::ParentOf(p) => {
               UiTarget::ParentOf(ParentTarget {
                  child: p.child.clone(),
                  depth: p.depth.clamp(1, MAX_UI_PARENT_DEPTH),
               })
            },
            other => other.clone(),
         }
      })
      .collect()
}

/// Replaces declarative UI layout targets owned by `plugin_id`.
pub(crate) fn set_ui_targets(plugin_id: &str, targets: &[UiTarget]) -> Result<(), HostError> {
   if targets.len() > MAX_UI_TARGETS {
      return Err(HostError::LimitExceeded);
   }
   validate_ui_targets(targets)?;
   let normalized = normalize_ui_targets(targets);
   let any_ui = {
      let mut st = state::lock_state();
      if normalized.is_empty() {
         st.ui_targets.remove(plugin_id);
      } else {
         st.ui_targets.insert(plugin_id.to_owned(), normalized);
      }
      state::publish_flags(&st);
      !st.ui_targets.is_empty() || !st.ui_text_scopes.is_empty()
   };
   #[cfg(not(test))]
   {
      crate::ui_tap::sync(
         any_ui
            || crate::plugins::has_active_cap(crate::plugins::api::HookCaps::UI),
      );
      if any_ui {
         crate::ui_tap::request_refresh();
      }
   }
   #[cfg(test)]
   let _ = any_ui;
   Ok(())
}

/// Replaces declarative UI text scopes owned by `plugin_id`.
pub(crate) fn set_ui_text_scopes(plugin_id: &str, scopes: &[UiTarget]) -> Result<(), HostError> {
   if scopes.len() > MAX_UI_TEXT_SCOPES {
      return Err(HostError::LimitExceeded);
   }
   validate_ui_targets(scopes)?;
   let normalized = normalize_ui_targets(scopes);
   let any_ui = {
      let mut st = state::lock_state();
      if normalized.is_empty() {
         st.ui_text_scopes.remove(plugin_id);
      } else {
         st.ui_text_scopes.insert(plugin_id.to_owned(), normalized);
      }
      state::publish_flags(&st);
      !st.ui_targets.is_empty() || !st.ui_text_scopes.is_empty()
   };
   #[cfg(not(test))]
   {
      crate::ui_tap::sync(
         any_ui
            || crate::plugins::has_active_cap(crate::plugins::api::HookCaps::UI),
      );
      if any_ui {
         crate::ui_tap::request_refresh();
      }
   }
   #[cfg(test)]
   let _ = any_ui;
   Ok(())
}

/// Registers (or replaces) context-menu contributor kinds owned by `plugin_id`.
pub(crate) fn register_menu_contributor(
   plugin_id: &str,
   kinds: &[MenuKind],
) -> Result<(), HostError> {
   if kinds.len() > MAX_MENU_KINDS {
      return Err(HostError::LimitExceeded);
   }
   let mut dedup = Vec::with_capacity(kinds.len());
   for &kind in kinds {
      if !dedup.contains(&kind) {
         dedup.push(kind);
      }
   }
   let (needs_p1, needs_p2) = {
      let mut st = state::lock_state();
      if dedup.is_empty() {
         st.menu_contributors.remove(plugin_id);
      } else {
         st.menu_contributors.insert(plugin_id.to_owned(), dedup.clone());
      }
      state::publish_flags(&st);
      (
         dedup.iter().any(|&k| state::menu_kind_is_pipeline1(k)),
         dedup.iter().any(|&k| state::menu_kind_is_pipeline2(k)),
      )
   };
   #[cfg(not(test))]
   if needs_p1 || needs_p2 {
      crate::menus::ensure_wasm_hooks(needs_p1, needs_p2);
   }
   #[cfg(test)]
   let _ = (needs_p1, needs_p2);
   Ok(())
}

/// Removes context-menu contributor registrations owned by `plugin_id`.
pub(crate) fn unregister_menu_contributors(plugin_id: &str) -> Result<(), HostError> {
   let mut st = state::lock_state();
   st.menu_contributors.remove(plugin_id);
   state::publish_flags(&st);
   Ok(())
}

/// Requests the current composer text asynchronously; completion arrives via
/// `on_composer_text`.
#[allow(dead_code)]
pub(crate) fn request_composer_text(plugin_id: &str) -> Result<u64, HostError> {
   let (req_id, _cancelled) = state::alloc_request(plugin_id, RequestKind::ComposerText)?;
   let pid = plugin_id.to_owned();
   let queued = crate::actions::composer_text(move |text| {
      if state::finish_request(req_id, &pid) {
         state::dispatch_composer_text(&pid, req_id, text);
      }
   });
   if !queued {
      state::abort_request(req_id);
      return Err(HostError::Unavailable);
   }
   Ok(req_id)
}

/// Requests the visible channel ID asynchronously; completion arrives via
/// `on_visible_channel`.
#[allow(dead_code)]
pub(crate) fn request_visible_channel(plugin_id: &str) -> Result<u64, HostError> {
   let (req_id, _cancelled) = state::alloc_request(plugin_id, RequestKind::VisibleChannel)?;
   let pid = plugin_id.to_owned();
   let queued = crate::actions::visible_channel(move |ch| {
      if state::finish_request(req_id, &pid) {
         state::dispatch_visible_channel(&pid, req_id, ch.map(|id| id.to_string()));
      }
   });
   if !queued {
      state::abort_request(req_id);
      return Err(HostError::Unavailable);
   }
   Ok(req_id)
}

/// Inserts bounded UTF-8 text into Discord's visible composer.
pub(crate) fn composer_insert(_plugin_id: &str, text: &str, focus: bool) -> Result<(), HostError> {
   if text.len() > MAX_COMPOSER_INSERT_BYTES {
      return Err(HostError::LimitExceeded);
   }
   if crate::actions::composer_insert(text, focus) {
      Ok(())
   } else {
      Err(HostError::Unavailable)
   }
}

/// Inserts a validated `<@user_id>` mention into Discord's visible composer.
pub(crate) fn composer_mention(
   _plugin_id: &str,
   channel_id: &str,
   user_id: &str,
) -> Result<(), HostError> {
   if !is_valid_snowflake(channel_id) || !is_valid_snowflake(user_id) {
      return Err(HostError::InvalidArgument);
   }
   let ch = channel_id.parse::<u64>().map_err(|_| HostError::InvalidArgument)?;
   let uid = user_id.parse::<u64>().map_err(|_| HostError::InvalidArgument)?;
   if crate::actions::composer_mention(ch, uid) {
      Ok(())
   } else {
      Err(HostError::Unavailable)
   }
}

/// Sets or clears GIF/sticker picker send interception flags for `plugin_id`.
pub(crate) fn set_picker_send_policy(
   plugin_id: &str,
   intercept_gif: bool,
   intercept_sticker: bool,
) -> Result<(), HostError> {
   let (newly_enabled, _) = {
      let mut st = state::lock_state();
      let was = state::has_picker_intercept();
      if !intercept_gif && !intercept_sticker {
         st.picker_policies.remove(plugin_id);
      } else {
         st.picker_policies
            .insert(plugin_id.to_owned(), (intercept_gif, intercept_sticker));
      }
      state::publish_flags(&st);
      (!was && state::has_picker_intercept(), ())
   };
   #[cfg(not(test))]
   if newly_enabled {
      crate::plugin_bus::ensure_caps(crate::plugins::active_caps());
   }
   #[cfg(test)]
   let _ = newly_enabled;
   Ok(())
}

/// Sets or clears a push-based upload filename policy for `plugin_id`.
pub(crate) fn set_upload_filename_policy(
   plugin_id: &str,
   policy: Option<&UploadFilenamePolicy>,
) -> Result<(), HostError> {
   let validated = match policy {
      Some(p) => Some(validate_upload_filename_policy(p)?),
      None => None,
   };
   let newly_enabled = {
      let mut st = state::lock_state();
      let was = state::has_upload_filename_hook();
      match validated {
         Some(p) => {
            st.upload_policies.insert(plugin_id.to_owned(), p);
         },
         None => {
            st.upload_policies.remove(plugin_id);
         },
      }
      state::publish_flags(&st);
      !was && state::has_upload_filename_hook()
   };
   #[cfg(not(test))]
   if newly_enabled {
      crate::plugin_bus::ensure_caps(crate::plugins::active_caps());
   }
   #[cfg(test)]
   let _ = newly_enabled;
   Ok(())
}

/// Enables or disables the guest upload filename rewrite callback for
/// `plugin_id`.
pub(crate) fn set_upload_filename_callback(
   plugin_id: &str,
   enabled: bool,
) -> Result<(), HostError> {
   let newly_enabled = {
      let mut st = state::lock_state();
      let was = state::has_upload_filename_hook();
      if enabled {
         st.upload_callbacks.insert(plugin_id.to_owned());
      } else {
         st.upload_callbacks.remove(plugin_id);
      }
      state::publish_flags(&st);
      !was && state::has_upload_filename_hook()
   };
   #[cfg(not(test))]
   if newly_enabled {
      crate::plugin_bus::ensure_caps(crate::plugins::active_caps());
   }
   #[cfg(test)]
   let _ = newly_enabled;
   Ok(())
}

/// Executes a typed allowlisted Discord REST request via `actions::rest` (which
/// runs with `SUPPRESS_REST_OBSERVE`), returning `Unavailable` when the native
/// REST client is unavailable (e.g. Linux).
pub(crate) fn rest_send(plugin_id: &str, route: &RestRoute) -> Result<u64, HostError> {
   let normalized = validate_rest_route(route)?;
   let (method, path, body) = rest_store_bridge::build_rest_request(&normalized)?;
   let (req_id, cancelled) = state::alloc_request(plugin_id, RequestKind::Rest)?;
   let pid = plugin_id.to_owned();

   let queued = crate::actions::rest(method, &path, body, move |res| {
      if cancelled.load(Ordering::Acquire) || !state::finish_request(req_id, &pid) {
         return;
      }
      let mapped = match res {
         Ok(resp) if resp.body.len() > MAX_REST_RESPONSE_BYTES => Err(HostError::LimitExceeded),
         Ok(resp) => {
            String::from_utf8(resp.body)
               .map(|body_json| {
                  RestResponse {
                     status_code: resp.status,
                     body_json,
                  }
               })
               .map_err(|_| HostError::Internal)
         },
         Err(_) => Err(HostError::Internal),
      };
      state::dispatch_rest_response(&pid, req_id, mapped);
   });
   if !queued {
      state::abort_request(req_id);
      return Err(HostError::Unavailable);
   }
   Ok(req_id)
}

/// Cancels an in-flight request owned by `plugin_id`.
pub(crate) fn cancel_request(plugin_id: &str, req_id: u64) -> Result<(), HostError> {
   state::cancel_request(plugin_id, req_id)
}

/// Updates `plugin_id`'s REST response observation bitmask, syncs the combined
/// union mask into `rest_intercept`, and starts/stops the lazy cross-OS drainer.
pub(crate) fn subscribe_rest_responses(
   plugin_id: &str,
   classes: &[RestInterceptClass],
) -> Result<(), HostError> {
   if classes.len() > MAX_REST_INTERCEPT_CLASSES {
      return Err(HostError::LimitExceeded);
   }
   let mask = classes
      .iter()
      .fold(0u32, |acc, &c| acc | rest_store_bridge::rest_intercept_class_bit(c));
   let combined = {
      let mut st = state::lock_state();
      if mask == 0 {
         st.rest_subscriptions.remove(plugin_id);
      } else {
         st.rest_subscriptions.insert(plugin_id.to_owned(), mask);
      }
      state::publish_flags(&st)
   };
   state::sync_rest_mask(combined);
   Ok(())
}

/// Validates a Discord CDN attachment URL.
pub(crate) fn is_valid_attachment_url(url: &str) -> bool {
   attachment_fetch::is_valid_attachment_url(url)
}

/// Fetches a Discord CDN attachment URL (bounded `<= 512 KiB`, SSRF-safe).
pub(crate) fn fetch_attachment(plugin_id: &str, url: &str) -> Result<u64, HostError> {
   attachment_fetch::fetch_attachment(plugin_id, url)
}

/// Schedules declarative read-locked Discord store snapshot queries via
/// `actions::read`.
pub(crate) fn store_read(plugin_id: &str, queries: &[StoreQuery]) -> Result<u64, HostError> {
   if queries.len() > MAX_STORE_READ_BATCH {
      return Err(HostError::LimitExceeded);
   }
   validate_store_queries(queries)?;
   let (req_id, cancelled) = state::alloc_request(plugin_id, RequestKind::StoreRead)?;
   let pid = plugin_id.to_owned();
   let owned_queries = queries.to_vec();

   let queued = crate::actions::read(
      move |view| rest_store_bridge::execute_store_queries(view, &owned_queries),
      move |res| {
         if cancelled.load(Ordering::Acquire) || !state::finish_request(req_id, &pid) {
            return;
         }
         let mapped = res.ok_or(HostError::Unavailable);
         state::dispatch_store_response(&pid, req_id, mapped);
      },
   );
   if !queued {
      state::abort_request(req_id);
      return Err(HostError::Unavailable);
   }
   Ok(req_id)
}

// ---- Host-side dispatch entry points (fast-path gated in callers) ----

/// Returns matching `(plugin_id, target_index)` pairs for a laid-out `Div`.
pub(crate) fn match_ui_targets(
   id_name: Option<&str>,
   automation: Option<&str>,
   label: Option<&str>,
   ancestors: &[(Option<&str>, Option<&str>, Option<&str>)],
) -> Vec<(String, u16)> {
   let mut matches = Vec::new();
   let st = state::lock_state();
   for (plugin_id, targets) in &st.ui_targets {
      for (idx, target) in targets.iter().enumerate() {
         if ui_bridge::matches_ui_target(target, id_name, automation, label, ancestors) {
            matches.push((plugin_id.clone(), u16::try_from(idx).unwrap_or(u16::MAX)));
         }
      }
   }
   matches
}

/// Returns matching `(plugin_id, scope_index)` pairs for a laid-out text node.
pub(crate) fn match_ui_text_scopes(
   ancestors: &[(Option<&str>, Option<&str>, Option<&str>)],
) -> Vec<(String, u16)> {
   let mut matches = Vec::new();
   let st = state::lock_state();
   for (plugin_id, scopes) in &st.ui_text_scopes {
      'scope_loop: for (idx, scope) in scopes.iter().enumerate() {
         for &(id_name, automation, label) in ancestors {
            if ui_bridge::matches_ui_target(scope, id_name, automation, label, ancestors) {
               matches.push((plugin_id.clone(), u16::try_from(idx).unwrap_or(u16::MAX)));
               break 'scope_loop;
            }
         }
      }
   }
   matches
}

/// Invokes the registered `on_ui` callback and validates/bounds returned ops.
pub(crate) fn dispatch_on_ui(
   plugin_id: &str,
   snap: &UiNodeSnapshot,
   frame_ops_used: &mut usize,
) -> Vec<UiOp> {
   let Some(cb) = state::callbacks().on_ui else {
      return Vec::new();
   };
   let ops = cb(plugin_id, snap);
   validate_and_bound_ui_ops(ops, true, frame_ops_used).unwrap_or_default()
}

/// Invokes the registered `on_ui_text` callback and validates/bounds returned
/// text ops.
pub(crate) fn dispatch_on_ui_text(plugin_id: &str, snap: &UiTextSnapshot) -> Vec<UiTextOp> {
   let Some(cb) = state::callbacks().on_ui_text else {
      return Vec::new();
   };
   let ops = cb(plugin_id, snap);
   validate_and_bound_ui_text_ops(ops).unwrap_or_default()
}

/// Dispatches a click or mouse listener attached by a WASM plugin.
pub(crate) fn dispatch_ui_action(action: UiAction) {
   let Some(slot) = state::lookup_mouse_action(action.arg) else {
      return;
   };
   let Some(cb) = state::callbacks().on_ui_mouse_action else {
      return;
   };
   let ev = UiMouseEvent {
      action_id:    slot.action_id,
      target_id:    slot.target_id,
      button:       slot.button,
      phase:        slot.phase,
      shift:        (action.modifiers & MOD_SHIFT) != 0,
      ctrl:         (action.modifiers & MOD_CTRL) != 0,
      alt:          (action.modifiers & MOD_ALT) != 0,
      meta:         (action.modifiers & MOD_PLATFORM) != 0,
      payload_json: slot.payload_json,
   };
   let _ = cb(&slot.plugin_id, &ev);
}

/// Collects validated `MenuItemSpec` entries contributed by active WASM plugins
/// for `host_target`.
pub(crate) fn collect_menu_items(host_target: &HostMenuTarget) -> Vec<MenuItemSpec> {
   let Some(wit_target) = ui_bridge::host_menu_target_to_wit(host_target) else {
      return Vec::new();
   };
   let Some(build_cb) = state::callbacks().build_menu_items else {
      return Vec::new();
   };
   let plugin_ids: Vec<String> = {
      let st = state::lock_state();
      st.menu_contributors
         .iter()
         .filter(|(_, kinds)| kinds.contains(&wit_target.kind))
         .map(|(id, _)| id.clone())
         .collect()
   };
   let mut out = Vec::new();
   for pid in plugin_ids {
      let items: Vec<DynamicMenuItem> = build_cb(&pid, &wit_target);
      for item in items.into_iter().take(MAX_DYNAMIC_MENU_ITEMS_PER_PLUGIN) {
         if !is_valid_dynamic_menu_item(&item) || item.disabled {
            continue;
         }
         let click_pid = pid.clone();
         let click_item_id = item.item_id.clone();
         let click_kind = wit_target.kind;
         let mut spec = MenuItemSpec::new(item.item_id, item.label, None, move |target| {
            if !state::is_menu_contributor_active(&click_pid, click_kind) {
               return;
            }
            if let (Some(click_cb), Some(wt)) = (
               state::callbacks().on_menu_click,
               ui_bridge::host_menu_target_to_wit(&target),
            ) {
               click_cb(&click_pid, &click_item_id, &wt);
            }
         });
         if item.danger {
            spec = spec.danger();
         }
         out.push(spec);
      }
   }
   out
}

/// Evaluates picker send interception across registered WASM plugins.
pub(crate) fn eval_picker_send(ev: &PickerSendEvent) -> PickerVerdict {
   let want_gif = matches!(ev, PickerSendEvent::GifUrl(_));
   let plugin_ids: Vec<String> = {
      let st = state::lock_state();
      st.picker_policies
         .iter()
         .filter(|&(_, &(g, s))| if want_gif { g } else { s })
         .map(|(id, _)| id.clone())
         .collect()
   };
   if plugin_ids.is_empty() {
      return PickerVerdict::Pass;
   }
   let Some(cb) = state::callbacks().on_picker_send else {
      return PickerVerdict::Pass;
   };
   for pid in plugin_ids {
      match cb(&pid, ev) {
         PickerVerdict::Pass => {},
         PickerVerdict::InsertIntoComposer(text) if text.len() <= MAX_COMPOSER_INSERT_BYTES => {
            return PickerVerdict::InsertIntoComposer(text);
         },
         PickerVerdict::InsertIntoComposer(_) | PickerVerdict::Block => {
            return PickerVerdict::Block;
         },
      }
   }
   PickerVerdict::Pass
}

/// Rewrites an upload filename using enabled WASM guest callback or push
/// policy, always sanitizing output through `sanitize_upload_filename`.
pub(crate) fn rewrite_upload_filename(original: &str) -> Option<String> {
   let (callback_ids, push_policy) = {
      let st = state::lock_state();
      let cbs: Vec<String> = st.upload_callbacks.iter().cloned().collect();
      let policy = st
         .upload_policies
         .values()
         .find(|p| p.anonymise_by_default)
         .cloned();
      (cbs, policy)
   };
   if !callback_ids.is_empty() {
      if let Some(cb) = state::callbacks().rewrite_upload_name {
         for pid in callback_ids {
            if let Some(next) = cb(&pid, original) {
               if let Some(sanitized) = ui_bridge::sanitize_upload_filename_strict(&next) {
                  return Some(sanitized);
               }
            }
         }
      }
   }
   push_policy.and_then(|p| ui_bridge::apply_upload_filename_policy(&p, original))
}
