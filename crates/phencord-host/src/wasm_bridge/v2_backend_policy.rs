//! ABI v2 policy, presence, URL, system, timer, media, RPC, and loopback
//! notifier implementations backing `LoaderHostBackend`.

#![forbid(unsafe_code)]

use std::sync::{
   OnceLock,
   atomic::{
      AtomicU64,
      Ordering,
   },
};

use phencord_common::local_time::LocalZone;
use phencord_sdk::{
   types::HostError,
   types_v2::{
      ToastKind,
      UrlConfirmPolicy,
   },
   types_v2_system::{
      AutoDndPolicy,
      ClientUiPolicyPatch,
      CustomIdlePolicy,
      CustomRpcSnapshot,
      LocalOverlayRequest,
      MediaCommand,
      MediaTrackSnapshot,
      MessageAlertPolicy,
      MusicRpcSnapshot,
      NavRoute,
      NavigateStatus,
      PresenceFilterPolicy,
      UserStatus,
   },
};
use phencord_wasm_host::{
   security_v2::{
      MAX_CLIPBOARD_BYTES,
      validate_listenbrainz_base as validate_lb,
      validate_url_confirm_policy,
   },
   security_v2_validate::{
      validate_client_ui_policy_patch,
      validate_custom_rpc_snapshot,
      validate_message_alert_policy,
      validate_music_rpc_snapshot,
      validate_nav_route,
      validate_presence_filter_policy,
   },
};
use serde_json::{
   Map,
   Value,
   json,
};

use super::{
   v2_overlay,
   v2_policy_state,
   v2_timers,
};
use crate::plugins::api::actions::{
   NavigateStatus as HostNavStatus,
   Status as HostStatus,
   ToastKind as HostToastKind,
};

static LOCAL_ZONE: OnceLock<Option<LocalZone>> = OnceLock::new();
static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
static TEST_RESTORED_STATUSES: std::sync::Mutex<Vec<(String, UserStatus)>> =
   std::sync::Mutex::new(Vec::new());

fn map_user_status(status: UserStatus) -> HostStatus {
   match status {
      UserStatus::Online => HostStatus::Online,
      UserStatus::Idle => HostStatus::Idle,
      UserStatus::Dnd => HostStatus::Dnd,
      UserStatus::Invisible => HostStatus::Invisible,
   }
}

fn map_toast_kind(kind: ToastKind) -> HostToastKind {
   match kind {
      ToastKind::Info | ToastKind::Warning => HostToastKind::Plain,
      ToastKind::Success => HostToastKind::Success,
      ToastKind::Failure => HostToastKind::Error,
   }
}

fn to_ipc_custom_rpc(snap: &CustomRpcSnapshot) -> crate::rpc_ipc::CustomRpcSnapshot {
   let mut activity = Map::new();
   activity.insert("application_id".to_owned(), Value::String(snap.app_id.clone()));
   if !snap.app_name.is_empty() {
      activity.insert("name".to_owned(), Value::String(snap.app_name.clone()));
   }
   activity.insert("type".to_owned(), Value::from(snap.activity_type));
   if let Some(ref d) = snap.details {
      activity.insert("details".to_owned(), Value::String(d.clone()));
   }
   if let Some(ref s) = snap.state {
      activity.insert("state".to_owned(), Value::String(s.clone()));
   }
   let mut ts = Map::new();
   if let Some(start) = snap.start_timestamp_ms {
      ts.insert("start".to_owned(), Value::from(start));
   }
   if let Some(end) = snap.end_timestamp_ms {
      ts.insert("end".to_owned(), Value::from(end));
   }
   if !ts.is_empty() {
      activity.insert("timestamps".to_owned(), Value::Object(ts));
   }
   let mut assets = Map::new();
   if let Some(ref k) = snap.large_image_key {
      assets.insert("large_image".to_owned(), Value::String(k.clone()));
   }
   if let Some(ref t) = snap.large_image_text {
      assets.insert("large_text".to_owned(), Value::String(t.clone()));
   }
   if let Some(ref k) = snap.small_image_key {
      assets.insert("small_image".to_owned(), Value::String(k.clone()));
   }
   if let Some(ref t) = snap.small_image_text {
      assets.insert("small_text".to_owned(), Value::String(t.clone()));
   }
   if !assets.is_empty() {
      activity.insert("assets".to_owned(), Value::Object(assets));
   }
   if !snap.buttons.is_empty() {
      let labels: Vec<Value> = snap
         .buttons
         .iter()
         .map(|b| Value::String(b.label.clone()))
         .collect();
      let urls: Vec<Value> = snap
         .buttons
         .iter()
         .map(|b| Value::String(b.url.clone()))
         .collect();
      activity.insert("buttons".to_owned(), Value::Array(labels));
      activity.insert("metadata".to_owned(), json!({ "button_urls": urls }));
   }
   crate::rpc_ipc::CustomRpcSnapshot {
      active:   true,
      app_id:   snap.app_id.clone(),
      activity: Some(Value::Object(activity)),
   }
}

fn to_ipc_music_rpc(
   snap: &MusicRpcSnapshot,
) -> (crate::rpc_ipc::MusicRpcSnapshot, crate::rpc_ipc::MusicTypedConfig) {
   let ipc = crate::rpc_ipc::MusicRpcSnapshot {
      active:           !snap.username.trim().is_empty(),
      backend:          snap.provider.clone(),
      username:         snap.username.clone(),
      api_key:          snap.api_key.clone().unwrap_or_default(),
      custom_endpoint:  snap.api_base.clone().unwrap_or_default(),
      app_id:           "1108588077900898414".to_owned(),
      hide_when_paused: snap.hide_when_paused,
      settings:         None,
   };
   let typed = crate::rpc_ipc::MusicTypedConfig {
      provider:             snap.provider.clone(),
      username:             snap.username.clone(),
      api_base:             snap.api_base.clone(),
      share_username:       snap.share_username,
      clickable_links:      snap.clickable_links,
      status_display_type:  snap.status_display_type,
      name_format:          snap.name_format,
      missing_art:          snap.missing_art,
      show_logo:            snap.show_logo,
      show_album_cover:     snap.show_album_cover,
      app_name:             snap.app_name.clone(),
      activity_type:        snap.activity_type,
      hide_when_paused:     snap.hide_when_paused,
      show_timestamps:      snap.show_timestamps,
      use_listening_status: snap.use_listening_status,
   };
   (ipc, typed)
}

fn push_custom_rpc(next: Option<&CustomRpcSnapshot>) {
   #[cfg(not(test))]
   crate::rpc_ipc::update_custom_rpc(
      next.map_or_else(crate::rpc_ipc::CustomRpcSnapshot::default, to_ipc_custom_rpc),
   );
   #[cfg(test)]
   let _ = next.map(to_ipc_custom_rpc);
}

fn push_music_rpc(next: Option<&MusicRpcSnapshot>) {
   #[cfg(not(test))]
   match next {
      Some(s) => {
         let (ipc, typed) = to_ipc_music_rpc(s);
         crate::rpc_ipc::update_music_rpc_typed(ipc, typed);
      },
      None => crate::rpc_ipc::update_music_rpc(crate::rpc_ipc::MusicRpcSnapshot::default()),
   }
   #[cfg(test)]
   let _ = next.map(to_ipc_music_rpc);
}

pub(super) fn refresh_bus_caps_if_live() {
   #[cfg(not(test))]
   {
      let caps = crate::plugins::active_caps();
      crate::plugin_bus::ensure_caps(caps);
   }
}

pub(super) fn set_url_intercept_enabled(plugin_id: &str, enabled: bool) -> Result<(), HostError> {
   v2_policy_state::set_url_intercept_enabled(plugin_id, enabled);
   refresh_bus_caps_if_live();
   Ok(())
}

pub(super) fn set_url_confirm_policy(
   plugin_id: &str,
   policy: Option<&UrlConfirmPolicy>,
) -> Result<(), HostError> {
   if let Some(p) = policy {
      validate_url_confirm_policy(p)?;
   }
   v2_policy_state::set_url_confirm_policy(plugin_id, policy);
   Ok(())
}

pub(super) fn publish_panel_snapshot(
   plugin_id: &str,
   panel_id: &str,
   snapshot_json: &str,
) -> Result<(), HostError> {
   v2_policy_state::publish_panel_snapshot(plugin_id, panel_id, snapshot_json)
}

pub(super) fn clear_panel_snapshot(plugin_id: &str, panel_id: &str) -> Result<(), HostError> {
   v2_policy_state::clear_panel_snapshot(plugin_id, panel_id);
   Ok(())
}

pub(super) fn set_typing_suppression(
   plugin_id: &str,
   enabled: bool,
   excluded: &[String],
) -> Result<(), HostError> {
   v2_policy_state::set_typing_suppression(plugin_id, enabled, excluded);
   refresh_bus_caps_if_live();
   Ok(())
}

pub(super) fn set_message_alert_mute(
   plugin_id: &str,
   policy: Option<&MessageAlertPolicy>,
) -> Result<(), HostError> {
   if let Some(p) = policy {
      validate_message_alert_policy(p)?;
   }
   if v2_policy_state::set_message_alert_mute(plugin_id, policy) {
      #[cfg(not(test))]
      crate::plugin_bus::sync_mac_notifications();
      refresh_bus_caps_if_live();
   }
   Ok(())
}

pub(super) fn set_custom_idle_policy(
   plugin_id: &str,
   policy: Option<&CustomIdlePolicy>,
) -> Result<(), HostError> {
   v2_policy_state::set_custom_idle_policy(plugin_id, policy);
   refresh_bus_caps_if_live();
   Ok(())
}

pub(super) fn set_presence_filter(
   plugin_id: &str,
   policy: Option<&PresenceFilterPolicy>,
) -> Result<(), HostError> {
   if let Some(p) = policy {
      validate_presence_filter_policy(p)?;
   }
   v2_policy_state::set_presence_filter(plugin_id, policy);
   refresh_bus_caps_if_live();
   Ok(())
}

pub(super) fn set_auto_dnd_policy(
   plugin_id: &str,
   policy: Option<&AutoDndPolicy>,
) -> Result<(), HostError> {
   v2_policy_state::set_auto_dnd_policy(plugin_id, policy);
   refresh_bus_caps_if_live();
   Ok(())
}

pub(super) fn set_status(
   _plugin_id: &str,
   status: UserStatus,
   _duration_ms: Option<u64>,
) -> Result<(), HostError> {
   #[cfg(not(test))]
   let _ = crate::actions::set_status(map_user_status(status), None);
   #[cfg(test)]
   let _ = map_user_status(status);
   Ok(())
}

pub(super) fn restore_status_on_disable(
   plugin_id: &str,
   status: Option<UserStatus>,
) -> Result<(), HostError> {
   v2_policy_state::set_restore_status_on_disable(plugin_id, status);
   Ok(())
}

pub(super) fn request_presence_publish(_plugin_id: &str) -> Result<(), HostError> {
   #[cfg(not(test))]
   crate::plugin_bus::request_presence_publish();
   Ok(())
}

pub(super) fn own_rpc_app_ids(_plugin_id: &str) -> Result<Vec<String>, HostError> {
   let (custom, music) = crate::rpc_ipc::own_rpc_app_ids();
   let mut out = Vec::with_capacity(2);
   if let Some(id) = custom {
      out.push(id.to_string());
   }
   if let Some(id) = music {
      out.push(id.to_string());
   }
   Ok(out)
}

pub(super) fn set_client_ui_policy(
   plugin_id: &str,
   patch: &ClientUiPolicyPatch,
) -> Result<(), HostError> {
   let normalized = validate_client_ui_policy_patch(patch.clone())?;
   if v2_policy_state::set_client_ui_policy(plugin_id, &normalized) {
      refresh_bus_caps_if_live();
   }
   Ok(())
}

pub(super) fn set_experiments_enabled(plugin_id: &str, enabled: bool) -> Result<(), HostError> {
   v2_policy_state::set_experiments_enabled(plugin_id, enabled);
   refresh_bus_caps_if_live();
   Ok(())
}

pub(super) fn set_input_policy(
   plugin_id: &str,
   no_f1: Option<bool>,
   no_middle_click_paste: Option<bool>,
) -> Result<(), HostError> {
   v2_policy_state::set_input_policy(plugin_id, no_f1, no_middle_click_paste);
   #[cfg(not(test))]
   crate::native_input::sync_no_f1();
   Ok(())
}

pub(super) fn set_system_badge_suppressed(
   plugin_id: &str,
   suppressed: bool,
) -> Result<(), HostError> {
   if v2_policy_state::set_system_badge_suppressed(plugin_id, suppressed) {
      #[cfg(not(test))]
      let _ = crate::system_badge::sync_active(v2_policy_state::should_suppress_system_badge(), false);
      refresh_bus_caps_if_live();
   }
   Ok(())
}

pub(super) fn show_typed_toast(
   _plugin_id: &str,
   body: &str,
   kind: ToastKind,
) -> Result<(), HostError> {
   #[cfg(not(test))]
   let _ = crate::actions::toast(body, map_toast_kind(kind));
   #[cfg(test)]
   let _ = (body, map_toast_kind(kind));
   Ok(())
}

pub(super) fn copy_text(_plugin_id: &str, text: &str) -> Result<bool, HostError> {
   if text.len() > MAX_CLIPBOARD_BYTES {
      return Err(HostError::LimitExceeded);
   }
   #[cfg(test)]
   {
      Ok(true)
   }
   #[cfg(not(test))]
   {
      if crate::actions::copy_text(text) {
         return Ok(true);
      }
      Ok(crate::native_input::copy_text(text))
   }
}

pub(super) fn navigate(_plugin_id: &str, route: &NavRoute) -> Result<NavigateStatus, HostError> {
   validate_nav_route(route)?;
   let path = match route {
      NavRoute::GuildChannel(g, c) => format!("/channels/{g}/{c}"),
      NavRoute::DmChannel(c) => format!("/channels/@me/{c}"),
      NavRoute::GuildMessage(_, _, _) | NavRoute::DmMessage(_, _) | NavRoute::SettingsSection(_) => {
         return Ok(NavigateStatus::Unavailable);
      },
   };
   #[cfg(test)]
   {
      let _ = path;
      let _ = HostNavStatus::Queued;
      Ok(NavigateStatus::Navigated)
   }
   #[cfg(not(test))]
   {
      match crate::actions::navigate(&path, |_, _| true) {
         HostNavStatus::Queued => Ok(NavigateStatus::Navigated),
         HostNavStatus::Refused | HostNavStatus::QueueFull | HostNavStatus::Unavailable => {
            Ok(NavigateStatus::Unavailable)
         },
      }
   }
}

pub(super) fn request_visible_channel(plugin_id: &str) -> Result<u64, HostError> {
   let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
   let pid = plugin_id.to_owned();
   #[cfg(not(test))]
   {
      if !crate::actions::visible_channel(move |ch| {
         let s = ch.map(|id| id.to_string());
         super::dispatch_visible_channel(&pid, req_id, s.as_deref());
      }) {
         return Err(HostError::Unavailable);
      }
   }
   #[cfg(test)]
   let _ = pid;
   Ok(req_id)
}

pub(super) fn local_utc_offset_at(unix_secs: i64) -> Result<Option<i32>, HostError> {
   let zone = LOCAL_ZONE.get_or_init(LocalZone::load);
   let Some(z) = zone.as_ref() else {
      return Ok(None);
   };
   Ok(i32::try_from(z.utc_offset_at(unix_secs)).ok())
}

pub(super) fn set_timer(
   plugin_id: &str,
   interval_ms: u64,
   repeating: bool,
) -> Result<u64, HostError> {
   v2_timers::set_timer(plugin_id, interval_ms, repeating)
}

pub(super) fn cancel_timer(plugin_id: &str, timer_id: u64) -> Result<(), HostError> {
   v2_timers::cancel_timer(plugin_id, timer_id)
}

pub(super) fn get_media_snapshot(_plugin_id: &str) -> Result<Option<MediaTrackSnapshot>, HostError> {
   let Some(st) = crate::plugins::permissions_rpc_dev::get_spotify_track_state() else {
      return Ok(None);
   };
   let track_url = (!st.track_id.is_empty() && st.track_id.len() == 22)
      .then(|| format!("https://open.spotify.com/track/{}", st.track_id));
   Ok(Some(MediaTrackSnapshot {
      is_playing:  st.is_playing,
      title:       st.title,
      artist:      st.artist,
      album:       None,
      duration_ms: (st.duration_ms > 0).then_some(st.duration_ms),
      position_ms: (st.position_ms > 0).then_some(st.position_ms),
      track_url,
   }))
}

pub(super) fn request_media_refresh(_plugin_id: &str) -> Result<(), HostError> {
   crate::spotify::refresh_async_if_stale();
   Ok(())
}

pub(super) fn send_media_command(_plugin_id: &str, cmd: MediaCommand) -> Result<(), HostError> {
   let host_cmd = match cmd {
      MediaCommand::Previous => crate::spotify::SpotifyCommand::Previous,
      MediaCommand::PlayPause => crate::spotify::SpotifyCommand::PlayPause,
      MediaCommand::Next => crate::spotify::SpotifyCommand::Next,
   };
   crate::spotify::send_command(host_cmd);
   Ok(())
}

pub(super) fn update_custom_rpc(
   plugin_id: &str,
   snapshot: Option<&CustomRpcSnapshot>,
) -> Result<(), HostError> {
   if let Some(s) = snapshot {
      validate_custom_rpc_snapshot(s)?;
   }
   let next = v2_policy_state::set_custom_rpc_snapshot(plugin_id, snapshot);
   push_custom_rpc(next.as_ref());
   Ok(())
}

pub(super) fn update_music_rpc(
   plugin_id: &str,
   snapshot: Option<&MusicRpcSnapshot>,
) -> Result<(), HostError> {
   let normalized = match snapshot {
      Some(s) => Some(validate_music_rpc_snapshot(s)?),
      None => None,
   };
   let next = v2_policy_state::set_music_rpc_snapshot(plugin_id, normalized.as_ref());
   push_music_rpc(next.as_ref());
   Ok(())
}

pub(super) fn validate_listenbrainz_base(url: &str) -> Result<Option<String>, HostError> {
   validate_lb(url)
}

pub(super) fn send_local_overlay_notification(
   _plugin_id: &str,
   req: &LocalOverlayRequest,
) -> Result<(), HostError> {
   v2_overlay::enqueue(req)
}

pub(super) fn revoke_plugin_v2_resources(plugin_id: &str) {
   v2_timers::cancel_all_for_plugin(plugin_id);
   let effects = v2_policy_state::revoke_plugin(plugin_id);
   if let Some(status) = effects.restore_status {
      #[cfg(test)]
      TEST_RESTORED_STATUSES
         .lock()
         .unwrap_or_else(std::sync::PoisonError::into_inner)
         .push((plugin_id.to_owned(), status));
      #[cfg(not(test))]
      let _ = crate::actions::restore_status_on_disable(map_user_status(status));
   }
   if let Some(next) = effects.next_custom_rpc {
      push_custom_rpc(next.as_ref());
   }
   if let Some(next) = effects.next_music_rpc {
      push_music_rpc(next.as_ref());
   }
   if effects.badge_changed {
      #[cfg(not(test))]
      let _ = crate::system_badge::sync_active(v2_policy_state::should_suppress_system_badge(), false);
   }
   if effects.input_changed {
      #[cfg(not(test))]
      crate::native_input::sync_no_f1();
   }
   if effects.notif_changed {
      #[cfg(not(test))]
      crate::plugin_bus::sync_mac_notifications();
   }
   if effects.policy_caps_changed {
      refresh_bus_caps_if_live();
   }
}

#[cfg(test)]
pub(super) fn take_restored_statuses_for_tests() -> Vec<(String, UserStatus)> {
   std::mem::take(
      &mut *TEST_RESTORED_STATUSES
         .lock()
         .unwrap_or_else(std::sync::PoisonError::into_inner),
   )
}
