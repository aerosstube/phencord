//! Unit tests for ABI v2 types, `GrantV2`, `ImplementedHooks`, `CxV2`, and `PluginV2`.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use crate::plugin::{HostApi, Plugin};
use crate::plugin_v2::{CachedPluginV2, HostApiV2, PluginV2};
use crate::settings::{NoSettings, SettingReader};
use crate::types::{
    Grant, HostError, LogLevel, NarratorUtterance, PluginManifest, ThemeToken, UiBadge, UiMenuItem,
    UiPanelItem, ABI_VERSION,
};
use crate::types_v2::{
    GrantV2, ImplementedHooks, PluginManifestV2, ToastKind, ABI_VERSION_V2, ALLOWED_GATEWAY_EVENTS,
    MAX_GATEWAY_EVENTS,
};
use crate::types_v2_ui::{UiAncestorInfo, UiLeafTarget, UiNodeSnapshot};

struct MinimalV2Host {
    offset: Option<i32>,
    toasts: Vec<(String, ToastKind)>,
}

impl SettingReader for MinimalV2Host {
    fn get_bool(&self, _key: &str) -> Option<bool> {
        None
    }
    fn get_string(&self, _key: &str) -> Option<String> {
        None
    }
    fn get_number(&self, _key: &str) -> Option<f64> {
        None
    }
}

impl HostApi for MinimalV2Host {
    fn log(&mut self, _level: LogLevel, _message: &str) {}
    fn now_ms(&mut self) -> Result<u64, HostError> {
        Ok(0)
    }
    fn unix_ms(&mut self) -> Result<u64, HostError> {
        Ok(0)
    }
    fn store_get(&mut self, _key: &str) -> Result<Option<String>, HostError> {
        Ok(None)
    }
    fn store_set(&mut self, _key: &str, _value: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn store_remove(&mut self, _key: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn store_clear(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn current_user_id(&mut self) -> Result<Option<String>, HostError> {
        Ok(None)
    }
    fn is_own_account(&mut self, _user_id: &str) -> Result<bool, HostError> {
        Ok(false)
    }
    fn is_foreign_user(&mut self, _user_id: &str) -> Result<bool, HostError> {
        Ok(false)
    }
    fn active_channel_id(&mut self) -> Result<Option<String>, HostError> {
        Ok(None)
    }
    fn active_guild_id(&mut self) -> Result<Option<String>, HostError> {
        Ok(None)
    }
    fn emit_local_notice(&mut self, _channel_id: &str, _body: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn set_call_idle_policy(&mut self, _: bool, _: bool) -> Result<(), HostError> {
        Ok(())
    }
    fn set_notification_volume_scale(&mut self, _: Option<f32>) -> Result<(), HostError> {
        Ok(())
    }
    fn set_volume_boost(&mut self, _: Option<f64>) -> Result<(), HostError> {
        Ok(())
    }
    fn os_double_click_ms(&mut self) -> Result<Option<u64>, HostError> {
        Ok(None)
    }
    fn request_streamer_mode(&mut self, _: bool) -> Result<(), HostError> {
        Ok(())
    }
    fn narrator_speak(&mut self, _: &NarratorUtterance) -> Result<(), HostError> {
        Ok(())
    }
    fn narrator_stop(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn show_toast(&mut self, _: &str, _: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn upsert_badge(&mut self, _: &UiBadge) -> Result<(), HostError> {
        Ok(())
    }
    fn remove_badge(&mut self, _: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn upsert_panel_item(&mut self, _: &UiPanelItem) -> Result<(), HostError> {
        Ok(())
    }
    fn remove_panel_item(&mut self, _: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn register_menu_item(&mut self, _: &UiMenuItem) -> Result<(), HostError> {
        Ok(())
    }
    fn unregister_menu_item(&mut self, _: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn set_css(&mut self, _: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn clear_css(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn set_semantic_tokens(&mut self, _: &[ThemeToken]) -> Result<(), HostError> {
        Ok(())
    }
    fn clear_semantic_tokens(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn request_refresh(&mut self) -> Result<(), HostError> {
        Ok(())
    }
}

impl HostApiV2 for MinimalV2Host {
    fn local_utc_offset_at(&mut self, unix_secs: i64) -> Result<Option<i32>, HostError> {
        Ok(if unix_secs == 0 { Some(0) } else { self.offset })
    }

    fn show_typed_toast(&mut self, body: &str, kind: ToastKind) -> Result<(), HostError> {
        self.toasts.push((body.to_owned(), kind));
        Ok(())
    }
}

#[derive(Default)]
struct DemoV2Plugin {
    seen_offset: Option<i32>,
}

impl Plugin for DemoV2Plugin {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        PluginManifest {
            abi_version: ABI_VERSION_V2,
            id: "demoV2".to_owned(),
            name: "Demo V2".to_owned(),
            version: "0.2.0".to_owned(),
            description: "Test".to_owned(),
            authors: vec![],
            tags: vec!["Utility".to_owned()],
            default_enabled: false,
            requires_restart: false,
            dependencies: vec![],
            needs: vec![Grant::Notifications],
            settings: vec![],
        }
    }

    fn enable(&mut self, _cx: &mut crate::Cx<'_, Self::Settings>) -> Result<(), crate::PluginError> {
        Ok(())
    }
}

impl PluginV2 for DemoV2Plugin {
    fn manifest_v2() -> PluginManifestV2 {
        PluginManifestV2 {
            base: Self::manifest(),
            needs_v2: vec![GrantV2::LocalTimezone],
            gateway_events: vec!["GUILD_MEMBER_LIST_UPDATE".to_owned()],
            hooks: ImplementedHooks::TIMER_CALLBACK,
        }
    }

    fn on_timer(&mut self, cx: &mut crate::CxV2<'_, Self::Settings>, _timer_id: u64, _now_ms: u64) {
        self.seen_offset = cx.system().local_utc_offset_at(1_700_000_000).unwrap();
        let _ = cx.system().show_typed_toast("tick", ToastKind::Info);
    }
}

#[test]
fn grant_v2_covers_29_unique_bits_16_through_44() {
    assert_eq!(GrantV2::ALL.len(), 29);
    assert_eq!(ABI_VERSION, 1);
    assert_eq!(ABI_VERSION_V2, 2);
    assert!(ALLOWED_GATEWAY_EVENTS.len() <= MAX_GATEWAY_EVENTS);

    let mut bits = BTreeSet::new();
    for &grant in GrantV2::ALL {
        let bit = grant.bit_index();
        assert!((16..=44).contains(&bit), "unexpected bit index {bit} for {grant:?}");
        assert!(bits.insert(bit), "duplicate bit index {bit}");
        assert_eq!(GrantV2::parse_name(grant.as_str()), Some(grant));
        let json = serde_json::to_string(&grant).unwrap();
        let parsed: GrantV2 = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, grant);
    }
}

#[test]
fn implemented_hooks_and_manifest_v2_serde_roundtrip() {
    let mut hooks = ImplementedHooks::EMPTY;
    hooks.insert(ImplementedHooks::UI_LAYOUT);
    hooks.insert(ImplementedHooks::MENU_CONTRIBUTOR);
    assert!(hooks.contains(ImplementedHooks::UI_LAYOUT));
    assert!(hooks.contains(ImplementedHooks::MENU_CONTRIBUTOR));
    assert!(!hooks.contains(ImplementedHooks::TIMER_CALLBACK));
    assert!(!hooks.has_unknown_bits());
    assert!(ImplementedHooks::from_bits(1 << 20).has_unknown_bits());

    let manifest = DemoV2Plugin::manifest_v2();
    let json = serde_json::to_string(&manifest).unwrap();
    let decoded: PluginManifestV2 = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, manifest);
}

#[test]
fn cached_plugin_v2_and_step5_ui_types_work() {
    let mut host = MinimalV2Host {
        offset: Some(-18_000),
        toasts: Vec::new(),
    };
    let mut cached = CachedPluginV2::enable(DemoV2Plugin::default(), &mut host).unwrap();
    cached.with_cx(&mut host, |p, cx| {
        assert_eq!(cx.urls().set_url_intercept_enabled(true), Err(HostError::Unavailable));
        p.on_timer(cx, 1, 1000);
        assert_eq!(p.seen_offset, Some(-18_000));
    });
    assert_eq!(host.toasts, vec![("tick".to_owned(), ToastKind::Info)]);
    cached.disable(&mut host);

    let targets = [
        UiLeafTarget::AutomationPrefix("message-row-".to_owned()),
        UiLeafTarget::IdOrAutomation("account-row".to_owned()),
        UiLeafTarget::IdOrAutomationPrefix("member-row-".to_owned()),
    ];
    let snap = UiNodeSnapshot {
        node_handle: 0,
        matched_target_idx: 0,
        id_name: None,
        id_number: None,
        automation_id: Some("message-row-123".to_owned()),
        label: None,
        child_count: 1,
        background_rgba: None,
        view_id: None,
        nearest_id: None,
        ancestors: vec![UiAncestorInfo {
            id_name: None,
            id_number: None,
            automation_id: Some("message-row-123".to_owned()),
            label: None,
        }],
    };
    assert_eq!(targets.len(), 3);
    assert_eq!(snap.ancestors[0].automation_id.as_deref(), Some("message-row-123"));
}
