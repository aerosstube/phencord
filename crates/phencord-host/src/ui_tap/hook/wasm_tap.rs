//! Bridge connecting `ui_tap` layout/text detours to `wasm_v2_io` with a
//! single relaxed atomic fast-path check (zero overhead when no WASM plugin
//! registers UI targets or text scopes).

use std::{
   cell::Cell,
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
};

use phencord_sdk::types_v2_ui::{
   TextContext as WitTextContext,
   TextRunSpan,
   UiAncestorInfo,
   UiNodeSnapshot,
   UiOp,
   UiTextOp,
   UiTextSnapshot,
};
use phencord_wasm_host::security_v2_ops::MAX_UI_ANCESTORS;

use super::super::{
   TapSyms,
   node::UiNode,
   raw::IdPath,
   text::{
      TextContext,
      UiText,
   },
};
use crate::{
   plugins::api::{
      MouseButton as HostMouseButton,
      UiColor as HostUiColor,
   },
   wasm_v2_io::{
      self,
      WASM_UI_PLUGIN_SLOT,
      ui_bridge::{
         MAX_SNAPSHOT_STR_BYTES,
         bind_action_slot,
         clamp_utf8,
         convert_mouse_binding,
         convert_ui_color,
         convert_ui_element,
      },
   },
};

const MAX_ID_PATH_LEN: usize = 32;
const MAX_TEXT_SNAPSHOT_BYTES: usize = 4 * 1024;
const MAX_TEXT_RUN_SNAPSHOTS: usize = 256;

thread_local! {
   static WASM_FRAME_OPS: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn reset_frame_ops_if_root(stack_len: usize) {
   if stack_len == 0 && wasm_v2_io::has_ui_targets() {
      WASM_FRAME_OPS.with(|c| c.set(0));
   }
}

fn infer_text_context(
   ctx: TextContext,
   ancestors: &[(Option<&str>, Option<&str>, Option<&str>)],
) -> WitTextContext {
   if ctx.is_reply_author {
      return WitTextContext::ReplyAuthor;
   }
   for &(id_name, auto, _) in ancestors {
      for s in [id_name, auto].into_iter().flatten() {
         if s == "author" || s.starts_with("message-author-") {
            return WitTextContext::MessageAuthor;
         }
         if s == "member" || s == "member-row" || s.starts_with("member-row-") {
            return WitTextContext::MemberList;
         }
         if s.contains("typing") {
            return WitTextContext::TypingBar;
         }
         if s.contains("role") {
            return WitTextContext::RolePill;
         }
         if s.contains("channel") {
            return WitTextContext::ChannelName;
         }
         if s.contains("profile") {
            return WitTextContext::ProfileHeader;
         }
      }
   }
   WitTextContext::Unknown
}

fn build_node_snapshot(node: &UiNode<'_>, matched_target_idx: u16) -> UiNodeSnapshot {
   let ancestors = node
      .ancestor_infos()
      .take(MAX_UI_ANCESTORS)
      .map(|a| {
         UiAncestorInfo {
            id_name:       a.id_name.map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
            id_number:     a.id_number,
            automation_id: a.automation_id.map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
            label:         a.label.map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
         }
      })
      .collect();
   UiNodeSnapshot {
      node_handle: 0,
      matched_target_idx,
      id_name: node.id_name().map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
      id_number: node.id_number(),
      automation_id: node
         .automation_id()
         .map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
      label: node.label().map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
      child_count: u32::try_from(node.len()).unwrap_or(u32::MAX),
      background_rgba: node.background().map(|rgb| (rgb << 8) | 0xFF),
      view_id: node.view_id(),
      nearest_id: node
         .nearest_id()
         .map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES)),
      ancestors,
   }
}

fn apply_ui_ops(plugin_id: &str, node: &mut UiNode<'_>, ops: Vec<UiOp>) {
   for op in ops {
      match op {
         UiOp::Hide => {
            let _ = node.hide();
         },
         UiOp::RemoveChild(idx) => {
            let _ = node.remove(idx as usize);
         },
         UiOp::PushElement(el) => {
            if let Some(ui) = convert_ui_element(plugin_id, &el) {
               let _ = node.push(&ui);
            }
         },
         UiOp::InsertElement(ins) => {
            if let Some(ui) = convert_ui_element(plugin_id, &ins.element) {
               let _ = node.insert(ins.index as usize, &ui);
            }
         },
         UiOp::AttachClick(b) => {
            let action = bind_action_slot(
               plugin_id,
               &b.action_id,
               b.target_id.as_deref(),
               b.payload_json.as_deref(),
               b.button,
               b.phase,
            );
            let host_btn = wasm_v2_io::ui_bridge::convert_mouse_button(b.button);
            if matches!(host_btn, HostMouseButton::Right) {
               let _ = node.on_right_click(action);
            } else {
               let _ = node.on_click(action);
            }
         },
         UiOp::AttachMouseDown(b) => {
            let mouse_action = convert_mouse_binding(plugin_id, &b);
            let _ = node.on_mouse_down(mouse_action);
         },
      }
   }
}

fn apply_text_ops(text: &mut UiText<'_>, ops: Vec<UiTextOp>) {
   for op in ops {
      match op {
         UiTextOp::SetColor(color) => {
            let host_color: HostUiColor = convert_ui_color(&color);
            let _ = text.set_color(host_color);
         },
         UiTextOp::SetRunColor(run) => {
            let host_color: HostUiColor = convert_ui_color(&run.color);
            let _ = text.set_run_color(run.run_index as usize, host_color);
         },
      }
   }
}

/// Invokes native UI plugins matched on a laid-out `Div`.
///
/// # Safety
/// `div`, `inter`, `ancestors`, `path`, and `stack_path` must stay live for the
/// duration of this call.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn call_native_ui_plugins(
   table: &super::super::table::Table,
   syms: &'static TapSyms,
   div: *mut u8,
   inter: *mut u8,
   path: Option<IdPath>,
   stack_path: Option<IdPath>,
   ancestors: &[*mut u8],
   outer: Option<IdPath>,
   hits: &[super::super::table::Hit],
) {
   let around = path.map(IdPath::without_last).or(stack_path).or(outer);
   for &hit in hits {
      let plugin = table.plugins[hit.slot];
      // SAFETY: `div` and `inter` stay live until `orig` lays `div` out.
      let mut node = unsafe {
         UiNode::new(
            div,
            inter,
            table.target(hit),
            plugin.index,
            syms,
            ancestors,
            path,
            around,
         )
      };
      let result = catch_unwind(AssertUnwindSafe(|| {
         crate::plugins::call_on_ui(plugin.index, &mut node, &table.config);
      }));
      if result.is_err() {
         log::warn!("ui_tap: plugin #{} panicked in on_ui", plugin.index);
      }
   }
}

/// Evaluates declarative WASM v0.2 `ui_targets` on a laid-out `Div`.
///
/// # Safety
/// Matches `ui_tap::hook::call_plugins`: `div`, `inter`, `ancestors`, `path`,
/// and `stack_path` must stay live for the duration of this call.
pub(super) unsafe fn call_wasm_ui_plugins(
   syms: &'static TapSyms,
   div: *mut u8,
   inter: *mut u8,
   path: Option<IdPath>,
   stack_path: Option<IdPath>,
   ancestors: &[*mut u8],
   outer: Option<IdPath>,
) {
   if !wasm_v2_io::has_ui_targets() {
      return;
   }
   let around = path.map(IdPath::without_last).or(stack_path).or(outer);
   // SAFETY: `div` and `inter` are live for this call.
   let probe = unsafe {
      UiNode::new(
         div,
         inter,
         crate::plugins::api::UiTarget::Id(""),
         WASM_UI_PLUGIN_SLOT,
         syms,
         ancestors,
         path,
         around,
      )
   };
   let ancestor_tuples: Vec<(Option<&str>, Option<&str>, Option<&str>)> = probe
      .ancestor_infos()
      .take(MAX_UI_ANCESTORS)
      .map(|a| (a.id_name, a.automation_id, a.label))
      .collect();
   let matches = wasm_v2_io::match_ui_targets(
      probe.id_name(),
      probe.automation_id(),
      probe.label(),
      &ancestor_tuples,
   );
   if matches.is_empty() {
      return;
   }
   for (plugin_id, target_idx) in matches {
      // SAFETY: `div`/`inter` stay live and unborrowed until `orig` runs.
      let mut node = unsafe {
         UiNode::new(
            div,
            inter,
            crate::plugins::api::UiTarget::Id(""),
            WASM_UI_PLUGIN_SLOT,
            syms,
            ancestors,
            path,
            around,
         )
      };
      let snap = build_node_snapshot(&node, target_idx);
      let mut frame_ops = WASM_FRAME_OPS.with(Cell::get);
      let res = catch_unwind(AssertUnwindSafe(|| {
         let ops = wasm_v2_io::dispatch_on_ui(&plugin_id, &snap, &mut frame_ops);
         WASM_FRAME_OPS.with(|c| c.set(frame_ops));
         if !ops.is_empty() {
            apply_ui_ops(&plugin_id, &mut node, ops);
         }
      }));
      if res.is_err() {
         log::warn!("ui_tap: WASM plugin `{plugin_id}` panicked in on_ui");
      }
   }
}

/// Runs native and WASM v0.2 `on_ui_text` callbacks for a just-built text
/// model.
///
/// # Safety
/// `model` and `ancestors` must be live for the duration of this call.
pub(super) unsafe fn dispatch_after_text(
   model: *mut u8,
   syms: &'static TapSyms,
   ancestors: &[*mut u8],
   path: Option<IdPath>,
   text_ctx: TextContext,
   mask: u64,
   table: Option<std::sync::Arc<super::super::table::Table>>,
) {
   if mask != 0 {
      if let Some(table) = table {
         for (slot, plugin) in table.plugins.iter().enumerate() {
            if slot >= u64::BITS as usize || mask & (1 << slot) == 0 {
               continue;
            }
            // SAFETY: `model` is the text model the original just built.
            let mut text = unsafe { UiText::new(model, syms, ancestors, path, text_ctx) };
            let result = catch_unwind(AssertUnwindSafe(|| {
               crate::plugins::call_on_ui_text(plugin.index, &mut text, &table.config);
            }));
            if result.is_err() {
               log::warn!("ui_tap: plugin #{} panicked in on_ui_text", plugin.index);
            }
         }
      }
   }
   // SAFETY: forwarded contract.
   unsafe { call_wasm_ui_text_plugins(model, syms, ancestors, path, text_ctx) };
}

/// Evaluates declarative WASM v0.2 `ui_text_scopes` on a just-built text model.
///
/// # Safety
/// Matches `ui_tap::hook::after_text`: `model` and `ancestors` must be live for
/// the duration of this call.
pub(super) unsafe fn call_wasm_ui_text_plugins(
   model: *mut u8,
   syms: &'static TapSyms,
   ancestors: &[*mut u8],
   path: Option<IdPath>,
   text_ctx: TextContext,
) {
   if !wasm_v2_io::has_ui_text_scopes() {
      return;
   }
   // SAFETY: `model` and `ancestors` are live for this call.
   let mut text = unsafe { UiText::new(model, syms, ancestors, path, text_ctx) };
   let ancestor_tuples: Vec<(Option<&str>, Option<&str>, Option<&str>)> = text
      .ancestor_infos()
      .take(MAX_UI_ANCESTORS)
      .map(|a| (a.id_name, a.automation_id, a.label))
      .collect();
   let matches = wasm_v2_io::match_ui_text_scopes(&ancestor_tuples);
   if matches.is_empty() {
      return;
   }
   let context = infer_text_context(text_ctx, &ancestor_tuples);
   let id_path: Vec<String> = text
      .id_path()
      .flatten()
      .take(MAX_ID_PATH_LEN)
      .map(|s| clamp_utf8(s, MAX_SNAPSHOT_STR_BYTES))
      .collect();
   let ancestor_divs = u32::try_from(ancestors.len()).unwrap_or(u32::MAX);
   let runs: Vec<TextRunSpan> = text
      .run_spans(MAX_TEXT_RUN_SNAPSHOTS)
      .into_iter()
      .map(|(run_index, start_byte, end_byte, color_rgba)| {
         TextRunSpan {
            run_index,
            start_byte,
            end_byte,
            color_rgba,
         }
      })
      .collect();
   let clamped_text = clamp_utf8(text.text(), MAX_TEXT_SNAPSHOT_BYTES);
   let has_plain_color = text.has_plain_color();

   for (plugin_id, matched_scope_idx) in matches {
      let snap = UiTextSnapshot {
         matched_scope_idx,
         text: clamped_text.clone(),
         context,
         has_plain_color,
         id_path: id_path.clone(),
         ancestor_divs,
         runs: runs.clone(),
      };
      let res = catch_unwind(AssertUnwindSafe(|| {
         let ops = wasm_v2_io::dispatch_on_ui_text(&plugin_id, &snap);
         if !ops.is_empty() {
            apply_text_ops(&mut text, ops);
         }
      }));
      if res.is_err() {
         log::warn!("ui_tap: WASM plugin `{plugin_id}` panicked in on_ui_text");
      }
   }
}

