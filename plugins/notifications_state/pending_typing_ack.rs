//! NoPendingCount, NoTypingAnimation, ReadAllNotificationsButton, and
//! SortFriendRequests plugins.

use std::{
   collections::BTreeMap,
   sync::atomic::{
      AtomicBool,
      Ordering,
   },
};

use serde_json::{
   Value,
   json,
};

use crate::plugins::api::{
   HookCaps,
   NativePlugin,
   PluginContext,
   PluginSpec,
   SettingDef,
   SettingKind,
};

// ---------------------------------------------------------------------------
// 9. NoPendingCount
// ---------------------------------------------------------------------------

static NO_PENDING_COUNT_SETTINGS: &[SettingDef] = &[
   SettingDef {
      key:              "hideFriendRequestsCount",
      label:            "Hide Friend Requests Count",
      description:      "Hide incoming friend requests count",
      kind:             SettingKind::Bool { default: true },
      requires_restart: true,
   },
   SettingDef {
      key:              "hideMessageRequestsCount",
      label:            "Hide Message Requests Count",
      description:      "Hide message requests count",
      kind:             SettingKind::Bool { default: true },
      requires_restart: true,
   },
   SettingDef {
      key:              "hidePremiumOffersCount",
      label:            "Hide Premium Offers Count",
      description:      "Hide nitro offers count",
      kind:             SettingKind::Bool { default: true },
      requires_restart: true,
   },
];

pub static NO_PENDING_COUNT_SPEC: PluginSpec = PluginSpec {
   id:               "noPendingCount",
   name:             "NoPendingCount",
   description:      "Removes the ping count of incoming friend requests, message requests, and nitro offers.",
   authors:          &["aerosstube"],
   tags:             &["Notifications", "Appearance"],
   required:         false,
   hidden:           false,
   requires_restart: true,
   default_enabled:  false,
   dependencies:     &[],
   capabilities:     HookCaps::DYNAMIC_THEME,
   settings:         NO_PENDING_COUNT_SETTINGS,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PendingCounts {
   pub friend_requests:  u32,
   pub message_requests: u32,
   pub premium_offers:   u32,
}

impl PendingCounts {
   pub fn total(&self) -> u32 {
      self
         .friend_requests
         .saturating_add(self.message_requests)
         .saturating_add(self.premium_offers)
   }
}

/// Applies `NoPendingCount` settings to raw pending badge counters.
pub fn no_pending_count_filter(counts: PendingCounts, ctx: &PluginContext<'_>) -> PendingCounts {
   PendingCounts {
      friend_requests:  if ctx.bool("hideFriendRequestsCount") {
         0
      } else {
         counts.friend_requests
      },
      message_requests: if ctx.bool("hideMessageRequestsCount") {
         0
      } else {
         counts.message_requests
      },
      premium_offers:   if ctx.bool("hidePremiumOffersCount") {
         0
      } else {
         counts.premium_offers
      },
   }
}

pub(super) struct NoPendingCountPlugin;

impl NativePlugin for NoPendingCountPlugin {
   fn spec(&self) -> &'static PluginSpec {
      &NO_PENDING_COUNT_SPEC
   }

   fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
      let mut selectors = Vec::new();
      if ctx.bool("hideFriendRequestsCount") {
         selectors.push("[data-list-item-id*=\"friends\"] [class*=\"numberBadge\"]");
         selectors.push("[aria-label*=\"Friends\"] [class*=\"numberBadge\"]");
      }
      if ctx.bool("hideMessageRequestsCount") {
         selectors.push("[data-list-item-id*=\"message-requests\"] [class*=\"numberBadge\"]");
         selectors.push("[aria-label*=\"Message Requests\"] [class*=\"numberBadge\"]");
      }
      if ctx.bool("hidePremiumOffersCount") {
         selectors.push("[data-list-item-id*=\"nitro\"] [class*=\"numberBadge\"]");
         selectors.push("[data-list-item-id*=\"shop\"] [class*=\"numberBadge\"]");
      }
      if selectors.is_empty() {
         return None;
      }
      Some(format!(
         "/* Phencord: NoPendingCount */\n{} {{ display: none !important; }}\n",
         selectors.join(",\n")
      ))
   }
}

// ---------------------------------------------------------------------------
// 11. NoTypingAnimation
// ---------------------------------------------------------------------------

pub static NO_TYPING_ANIMATION_SPEC: PluginSpec = PluginSpec {
   id:               "noTypingAnimation",
   name:             "NoTypingAnimation",
   description:      "Disables the CPU-intensive typing dots animation",
   authors:          &["aerosstube"],
   tags:             &["Appearance"],
   required:         false,
   hidden:           false,
   requires_restart: false,
   default_enabled:  false,
   dependencies:     &[],
   capabilities:     HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::TYPING_ANIMATION.0),
   settings:         &[],
};

static NO_TYPING_ANIMATION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns whether typing dots bounce animations are currently disabled.
pub fn is_typing_animation_disabled() -> bool {
   NO_TYPING_ANIMATION_ACTIVE.load(Ordering::Acquire)
}

pub(super) struct NoTypingAnimationPlugin;

impl NativePlugin for NoTypingAnimationPlugin {
   fn spec(&self) -> &'static PluginSpec {
      &NO_TYPING_ANIMATION_SPEC
   }

   fn on_enable(&self, ctx: &PluginContext<'_>) {
      NO_TYPING_ANIMATION_ACTIVE.store(true, Ordering::Release);
      self.sync_theme(ctx);
   }

   fn on_disable(&self, ctx: &PluginContext<'_>) {
      NO_TYPING_ANIMATION_ACTIVE.store(false, Ordering::Release);
      ctx.clear_css();
      ctx.clear_semantic_tokens();
   }

   fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
      Some(
         "/* Phencord: NoTypingAnimation */\n\
             [class*=\"typingDots\"] *,\n\
             [class*=\"pulsingEllipsis\"] *,\n\
             [class*=\"ellipsis_\"] *,\n\
             [class*=\"dots_\"] circle,\n\
             [class*=\"spinnerItem\"] {\n\
               animation: none !important;\n\
               transition: none !important;\n\
               transform: none !important;\n\
             }\n"
            .to_owned(),
      )
   }
}

// ---------------------------------------------------------------------------
// 13. ReadAllNotificationsButton
// ---------------------------------------------------------------------------

pub static READ_ALL_NOTIFICATIONS_BUTTON_SPEC: PluginSpec = PluginSpec {
   id:               "readAllNotificationsButton",
   name:             "ReadAllNotificationsButton",
   description:      "Read all server notifications with a single button click!",
   authors:          &["aerosstube"],
   tags:             &["Notifications", "Shortcuts"],
   required:         false,
   hidden:           false,
   requires_restart: false,
   default_enabled:  false,
   dependencies:     &["_api/serverList"],
   capabilities:     HookCaps::DYNAMIC_THEME,
   settings:         &[],
};

/// Builds a deduplicated Discord `BULK_ACK` payload for marking all unread
/// channels as read.
pub fn build_bulk_ack_payload(unread_channels: &[(String, String)]) -> Value {
   let mut dedup: BTreeMap<&str, &str> = BTreeMap::new();
   for (channel_id, message_id) in unread_channels {
      let cid = channel_id.trim();
      let mid = message_id.trim();
      if !cid.is_empty() && !mid.is_empty() {
         dedup.insert(cid, mid);
      }
   }
   let channels: Vec<Value> = dedup
      .into_iter()
      .map(|(channel_id, message_id)| {
         json!({
             "channel_id": channel_id,
             "message_id": message_id,
             "read_state_type": 0,
         })
      })
      .collect();
   json!({
       "type": "BULK_ACK",
       "channels": channels,
   })
}

pub(super) struct ReadAllNotificationsButtonPlugin;

impl NativePlugin for ReadAllNotificationsButtonPlugin {
   fn spec(&self) -> &'static PluginSpec {
      &READ_ALL_NOTIFICATIONS_BUTTON_SPEC
   }

   fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
      Some(
         "/* Phencord: ReadAllNotificationsButton */\n\
             .vc-ranb-button {\n\
               font-size: 11px;\n\
               line-height: 1.2;\n\
               padding: 4px 6px;\n\
               min-height: 24px;\n\
               width: 48px;\n\
               border-radius: 8px;\n\
               margin: 4px auto;\n\
             }\n"
            .to_owned(),
      )
   }
}

// ---------------------------------------------------------------------------
// 16. SortFriendRequests
// ---------------------------------------------------------------------------

static SORT_FRIEND_REQUESTS_SETTINGS: &[SettingDef] = &[SettingDef {
   key:              "showDates",
   label:            "Show Dates",
   description:      "Show dates on friend requests",
   kind:             SettingKind::Bool { default: false },
   requires_restart: true,
}];

pub static SORT_FRIEND_REQUESTS_SPEC: PluginSpec = PluginSpec {
   id:               "sortFriendRequests",
   name:             "SortFriendRequests",
   description:      "Sorts friend requests by date of receipt",
   authors:          &["aerosstube"],
   tags:             &["Friends", "Organisation"],
   required:         false,
   hidden:           false,
   requires_restart: true,
   default_enabled:  false,
   dependencies:     &[],
   capabilities:     HookCaps::DYNAMIC_THEME,
   settings:         SORT_FRIEND_REQUESTS_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendRequestEntry {
   pub user_id:  String,
   pub username: String,
   pub since_ms: Option<u64>,
}

/// Converts a UTC Unix timestamp in milliseconds to `(year, month, day)`.
fn epoch_ms_to_ymd(ms: u64) -> (i64, u32, u32) {
   let days = (ms / 86_400_000) as i64;
   let z = days + 719_468;
   let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
   let doe = (z - era * 146_097) as u64;
   let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
   let y = (yoe as i64) + era * 400;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let d = doy - (153 * mp + 2) / 5 + 1;
   let m = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = if m <= 2 { y + 1 } else { y };
   (year, m as u32, d as u32)
}

/// Sorts friend requests newest-first by receipt timestamp (`since_ms`),
/// putting missing dates last.
pub fn sort_friend_requests(entries: &mut [FriendRequestEntry]) {
   entries.sort_by(|a, b| {
      match (a.since_ms, b.since_ms) {
         (Some(ta), Some(tb)) => tb.cmp(&ta).then_with(|| a.user_id.cmp(&b.user_id)),
         (Some(_), None) => std::cmp::Ordering::Less,
         (None, Some(_)) => std::cmp::Ordering::Greater,
         (None, None) => a.user_id.cmp(&b.user_id),
      }
   });
}

/// Formats a friend request subtitle honoring `showDates`.
pub fn format_friend_request_label(entry: &FriendRequestEntry, ctx: &PluginContext<'_>) -> String {
   if ctx.bool("showDates") {
      if let Some(ms) = entry.since_ms {
         let (year, month, day) = epoch_ms_to_ymd(ms);
         return format!("{} - {year:04}-{month:02}-{day:02}", entry.username);
      }
   }
   entry.username.clone()
}

pub(super) struct SortFriendRequestsPlugin;

impl NativePlugin for SortFriendRequestsPlugin {
   fn spec(&self) -> &'static PluginSpec {
      &SORT_FRIEND_REQUESTS_SPEC
   }

   fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
      if !ctx.bool("showDates") {
         return None;
      }
      Some(
         "/* Phencord: SortFriendRequests */\n\
             .vc-sort-friend-requests-date {\n\
               display: inline-flex;\n\
               align-items: center;\n\
               gap: 4px;\n\
               font-size: 12px;\n\
               opacity: 0.78;\n\
             }\n"
            .to_owned(),
      )
   }
}
