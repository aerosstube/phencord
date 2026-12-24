//! WASM `@0.2.0` port of `ReplyTimestamp` (`replyTimestamp`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod cache;
pub mod snowflake;

use std::collections::VecDeque;

use cache::{
   FormatCache,
   MessagePayload,
   ReplyTimestampCache,
   parse_rest_messages,
};
use phencord_sdk::{
   Cx,
   CxV2,
   GatewayEvent,
   NoSettings,
   ParentTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   RestInterceptClass,
   RestInterceptEvent,
   UiAncestorInfo,
   UiBadge,
   UiColor,
   UiElement,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiSurfaceKind,
   UiTarget,
   UiTextSpec,
   Verdict,
};
pub use snowflake::{
   Clock,
   DISCORD_EPOCH_MS,
   civil_from_days,
   decode_snowflake_ms,
   decode_snowflake_u64_ms,
   format_reply_timestamp,
   parse_snowflake_u64,
};

const MAX_BADGES: usize = 128;
const DYNAMIC_CSS: &str = "\
.phencord-reply-timestamp {\n\
    opacity: 0.7;\n\
    font-size: 0.75rem;\n\
    margin-left: 6px;\n\
    font-variant-numeric: tabular-nums;\n\
}\n";

/// The line above a reply that quotes the original, by the bent line at its
/// start.
pub fn reply_targets() -> Vec<UiTarget> {
   vec![UiTarget::ParentOf(ParentTarget {
      child: UiLeafTarget::IdOrAutomation("reply-glyph".to_owned()),
      depth: 1,
   })]
}

/// The row of the message `node` belongs to. Its number is the id of the
/// message, its label ends with the time.
fn row_around(node: &UiNodeSnapshot) -> Option<&UiAncestorInfo> {
   node
      .ancestors
      .iter()
      .find(|a| a.id_name.as_deref() == Some("msg"))
}

#[phencord_sdk::plugin_v2(
    id = "replyTimestamp",
    name = "ReplyTimestamp",
    description = "Shows a timestamp on replied-message previews",
    authors = ["aerosstube"],
    tags = ["Chat", "Appearance"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway, Time, DynamicTheme, UiSurface],
    needs_v2 = [UiTapLayout, DiscordRestIntercept, LocalTimezone],
    gateway_events = ["MESSAGE_CREATE", "MESSAGE_UPDATE", "MESSAGE_DELETE"],
    hooks = [GatewayEvent, UiLayout, AsyncCallbacks],
)]
#[derive(Debug, Default)]
pub struct ReplyTimestamp {
   enabled:      bool,
   clock:        Clock,
   cache:        ReplyTimestampCache,
   format_cache: FormatCache,
   badge_ids:    VecDeque<String>,
}

impl ReplyTimestamp {
   pub fn reply_ref_count(&self) -> usize {
      self.cache.reply_ref_count()
   }

   pub fn timestamp_count(&self) -> usize {
      self.cache.timestamp_count()
   }

   pub fn apply_enable(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui().set_css(DYNAMIC_CSS)?;
      cx.rest()
         .subscribe_rest_responses(&[RestInterceptClass::ChannelMessages])?;
      cx.ui_tap().set_ui_targets(&reply_targets())?;
      Ok(())
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, NoSettings>) {
      self.enabled = false;
      self.cache.clear();
      self.format_cache.clear();
      while let Some(badge_id) = self.badge_ids.pop_front() {
         let _ = cx.ui().remove_badge(&badge_id);
      }
      let _ = cx.rest().subscribe_rest_responses(&[]);
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.ui().clear_css();
   }

   fn format_for_cx(&mut self, cx: &mut CxV2<'_, NoSettings>, target_ms: u64) -> (String, String) {
      let clock = self.clock;
      let Ok(now_ms) = cx.time().unix_ms() else {
         return format_reply_timestamp(target_ms, target_ms, clock, |unix_secs| {
            cx.system().local_utc_offset_at(unix_secs).ok().flatten()
         });
      };
      let target_secs = target_ms / 1_000;
      let now_secs = (now_ms / 1_000).min(i64::MAX as u64) as i64;
      let now_minute = now_ms / 60_000;
      if let Some(hit) = self.format_cache.get(target_secs, now_minute) {
         return hit;
      }
      let cached_now = self.format_cache.cached_now_offset(now_minute);
      let mut fetched_now: Option<Option<i32>> = None;
      let (short, tooltip) = format_reply_timestamp(target_ms, now_ms, clock, |unix_secs| {
         if unix_secs == now_secs {
            if let Some(off) = cached_now {
               return off;
            }
            let off = cx.system().local_utc_offset_at(unix_secs).ok().flatten();
            fetched_now = Some(off);
            return off;
         }
         cx.system().local_utc_offset_at(unix_secs).ok().flatten()
      });
      if let Some(off) = fetched_now {
         self.format_cache.set_now_offset(now_minute, off);
      }
      self
         .format_cache
         .insert(target_secs, now_minute, short.clone(), tooltip.clone());
      (short, tooltip)
   }

   fn push_badge(&mut self, cx: &mut CxV2<'_, NoSettings>, msg_id: u64, ref_ts_ms: u64) {
      let badge_id = format!("rt-{msg_id}");
      if !self.badge_ids.iter().any(|existing| existing == &badge_id) {
         while self.badge_ids.len() >= MAX_BADGES {
            let Some(old) = self.badge_ids.pop_front() else {
               break;
            };
            let _ = cx.ui().remove_badge(&old);
         }
         self.badge_ids.push_back(badge_id.clone());
      }
      let (short, tooltip) = self.format_for_cx(cx, ref_ts_ms);
      let _ = cx.ui().upsert_badge(&UiBadge {
         id:        badge_id,
         target_id: msg_id.to_string(),
         surface:   UiSurfaceKind::MessageHeader,
         text:      short,
         tooltip:   Some(tooltip),
         color_hex: None,
      });
   }

   fn remove_badge_for(&mut self, cx: &mut CxV2<'_, NoSettings>, msg_id: u64) {
      let badge_id = format!("rt-{msg_id}");
      if let Some(pos) = self.badge_ids.iter().position(|id| id == &badge_id) {
         self.badge_ids.remove(pos);
         let _ = cx.ui().remove_badge(&badge_id);
      }
   }
}

impl Plugin for ReplyTimestamp {
   type Settings = NoSettings;

   fn manifest() -> PluginManifest {
      ReplyTimestamp::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for ReplyTimestamp {
   fn manifest_v2() -> PluginManifestV2 {
      ReplyTimestamp::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.apply_enable(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.apply_disable(cx);
   }

   fn on_gateway_event_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      match event.name.as_str() {
         "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
            let Ok(msg) = serde_json::from_str::<MessagePayload>(&event.payload_json) else {
               return;
            };
            if let Some((msg_id, _ref_id, ref_ts_ms)) = self.cache.ingest_message(&msg) {
               self.push_badge(cx, msg_id, ref_ts_ms);
            }
         },
         "MESSAGE_DELETE" => {
            let Ok(msg) = serde_json::from_str::<MessagePayload>(&event.payload_json) else {
               return;
            };
            if let Some(msg_id) = msg.id.as_deref().and_then(parse_snowflake_u64) {
               self.cache.remove_message(msg_id);
               self.remove_badge_for(cx, msg_id);
            }
         },
         _ => {},
      }
   }

   fn on_rest_intercept(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      ev: &RestInterceptEvent,
   ) -> Verdict {
      if !self.enabled
         || ev.class != RestInterceptClass::ChannelMessages
         || !(200..300).contains(&ev.status_code)
      {
         return Verdict::Pass;
      }
      for msg in parse_rest_messages(&ev.body_json) {
         let _ = self.cache.ingest_message(&msg);
      }
      Verdict::Pass
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let Some(row) = row_around(node) else {
         return Vec::new();
      };
      let Some((_, target_ms)) = row
         .id_number
         .and_then(|id| self.cache.resolve_reply_timestamp(id))
      else {
         return Vec::new();
      };
      if let Some(clock) = row.label.as_deref().and_then(Clock::at_end_of) {
         if self.clock != clock {
            self.clock = clock;
            self.format_cache.clear();
         }
      }
      let (short, tooltip) = self.format_for_cx(cx, target_ms);
      vec![UiOp::PushElement(UiElement::Leaf(UiLeafElement::Text(
         UiTextSpec {
            text:         format!(" {short}"),
            color:        Some(UiColor::SemanticToken("muted".to_owned())),
            font_size_px: Some(11.0),
            bold:         false,
            tooltip:      Some(tooltip),
         },
      )))]
   }
}

#[cfg(test)] mod tests;
