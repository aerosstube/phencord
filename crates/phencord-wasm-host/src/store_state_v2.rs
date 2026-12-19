//! ABI v2 owned-resource tracking and deterministic cleanup on disable or trap.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use phencord_sdk::types_v2_system::{ClientUiPolicyPatch, UserStatus};

use crate::backend::HostBackend;

/// Tracks every ABI v2 host resource and policy registered by a single plugin instance.
#[derive(Debug, Default)]
pub(crate) struct OwnedResourcesV2 {
    pub has_url_intercept: bool,
    pub has_url_confirm_policy: bool,
    pub has_ui_targets: bool,
    pub has_ui_text_scopes: bool,
    pub has_menu_contributors: bool,
    pub panels: BTreeSet<String>,
    pub has_picker_policy: bool,
    pub has_upload_policy: bool,
    pub has_upload_callback: bool,
    pub has_rest_intercept_sub: bool,
    pub in_flight_requests: BTreeSet<u64>,
    pub has_typing_policy: bool,
    pub has_message_alert_policy: bool,
    pub has_custom_idle_policy: bool,
    pub has_presence_filter: bool,
    pub has_auto_dnd_policy: bool,
    pub restore_status: Option<UserStatus>,
    pub client_ui_policy_keys: BTreeSet<&'static str>,
    pub has_experiments: bool,
    pub has_input_policy: bool,
    pub has_system_badge: bool,
    pub active_timers: BTreeSet<u64>,
    pub has_custom_rpc: bool,
    pub has_music_rpc: bool,
}

impl OwnedResourcesV2 {
    pub fn has_any(&self) -> bool {
        self.has_url_intercept
            || self.has_url_confirm_policy
            || self.has_ui_targets
            || self.has_ui_text_scopes
            || self.has_menu_contributors
            || !self.panels.is_empty()
            || self.has_picker_policy
            || self.has_upload_policy
            || self.has_upload_callback
            || self.has_rest_intercept_sub
            || !self.in_flight_requests.is_empty()
            || self.has_typing_policy
            || self.has_message_alert_policy
            || self.has_custom_idle_policy
            || self.has_presence_filter
            || self.has_auto_dnd_policy
            || self.restore_status.is_some()
            || !self.client_ui_policy_keys.is_empty()
            || self.has_experiments
            || self.has_input_policy
            || self.has_system_badge
            || !self.active_timers.is_empty()
            || self.has_custom_rpc
            || self.has_music_rpc
    }

    pub fn cleanup(&mut self, plugin_id: &str, backend: &dyn HostBackend) {
        if std::mem::take(&mut self.has_url_intercept) {
            let _ = backend.set_url_intercept_enabled(plugin_id, false);
        }
        if std::mem::take(&mut self.has_url_confirm_policy) {
            let _ = backend.set_url_confirm_policy(plugin_id, None);
        }
        if std::mem::take(&mut self.has_ui_targets) {
            let _ = backend.set_ui_targets(plugin_id, &[]);
        }
        if std::mem::take(&mut self.has_ui_text_scopes) {
            let _ = backend.set_ui_text_scopes(plugin_id, &[]);
        }
        if std::mem::take(&mut self.has_menu_contributors) {
            let _ = backend.unregister_menu_contributors(plugin_id);
        }
        for panel in std::mem::take(&mut self.panels) {
            let _ = backend.clear_panel_snapshot(plugin_id, &panel);
        }
        if std::mem::take(&mut self.has_picker_policy) {
            let _ = backend.set_picker_send_policy(plugin_id, false, false);
        }
        if std::mem::take(&mut self.has_upload_policy) {
            let _ = backend.set_upload_filename_policy(plugin_id, None);
        }
        if std::mem::take(&mut self.has_upload_callback) {
            let _ = backend.set_upload_filename_callback(plugin_id, false);
        }
        if std::mem::take(&mut self.has_rest_intercept_sub) {
            let _ = backend.subscribe_rest_responses(plugin_id, &[]);
        }
        for req_id in std::mem::take(&mut self.in_flight_requests) {
            let _ = backend.cancel_request(plugin_id, req_id);
        }
        if std::mem::take(&mut self.has_typing_policy) {
            let _ = backend.set_typing_suppression(plugin_id, false, &[]);
        }
        if std::mem::take(&mut self.has_message_alert_policy) {
            let _ = backend.set_message_alert_mute(plugin_id, None);
        }
        if std::mem::take(&mut self.has_custom_idle_policy) {
            let _ = backend.set_custom_idle_policy(plugin_id, None);
        }
        if std::mem::take(&mut self.has_presence_filter) {
            let _ = backend.set_presence_filter(plugin_id, None);
        }
        if std::mem::take(&mut self.has_auto_dnd_policy) {
            let _ = backend.set_auto_dnd_policy(plugin_id, None);
        }
        if let Some(status) = self.restore_status.take() {
            let _ = backend.set_status(plugin_id, status, None);
            let _ = backend.restore_status_on_disable(plugin_id, None);
        }
        for key in std::mem::take(&mut self.client_ui_policy_keys) {
            let _ = backend.set_client_ui_policy(plugin_id, &reset_patch_for(key));
        }
        if std::mem::take(&mut self.has_experiments) {
            let _ = backend.set_experiments_enabled(plugin_id, false);
        }
        if std::mem::take(&mut self.has_input_policy) {
            let _ = backend.set_input_policy(plugin_id, Some(false), Some(false));
        }
        if std::mem::take(&mut self.has_system_badge) {
            let _ = backend.set_system_badge_suppressed(plugin_id, false);
        }
        for timer_id in std::mem::take(&mut self.active_timers) {
            let _ = backend.cancel_timer(plugin_id, timer_id);
        }
        if std::mem::take(&mut self.has_custom_rpc) {
            let _ = backend.update_custom_rpc(plugin_id, None);
        }
        if std::mem::take(&mut self.has_music_rpc) {
            let _ = backend.update_music_rpc(plugin_id, None);
        }
    }
}

fn reset_patch_for(key: &'static str) -> ClientUiPolicyPatch {
    match key {
        "no-mosaic" => ClientUiPolicyPatch::NoMosaic(false),
        "show-all-message-buttons" => ClientUiPolicyPatch::ShowAllMessageButtons(None),
        "loading-quote" => ClientUiPolicyPatch::LoadingQuote(None),
        "motion-fade-disabled" => ClientUiPolicyPatch::MotionFadeDisabled(false),
        "search-query-policy" => ClientUiPolicyPatch::SearchQueryPolicy(None),
        "no-unblock-to-jump" => ClientUiPolicyPatch::NoUnblockToJump(false),
        "no-masked-url-paste" => ClientUiPolicyPatch::NoMaskedUrlPaste(false),
        "quick-reaction-count" => ClientUiPolicyPatch::QuickReactionCount(None),
        "super-reaction-policy" => ClientUiPolicyPatch::SuperReactionPolicy(None),
        "typing-animation-disabled" => ClientUiPolicyPatch::TypingAnimationDisabled(false),
        _ => ClientUiPolicyPatch::AlwaysExpandRoles(false),
    }
}
