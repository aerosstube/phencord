//! Targeted unit tests for Stage 0B hardening (BLOCKER-2..6, MAJOR-2/5/6, MINOR-2..5).

#![forbid(unsafe_code)]

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use phencord_sdk::types::Grant;
use phencord_sdk::types_v2::{
    GrantV2, ImplementedHooks, PluginManifestV2, UiColor, UrlConfirmPolicy, UrlConfirmPrompt,
    UrlVerdict, ABI_VERSION_V2,
};
use phencord_sdk::types_v2_rest::{
    FilenameAnonymiseMode, GetMessageRoute, RestInterceptClass, RestRoute, StoreQuery,
    UploadFilenamePolicy,
};
use phencord_sdk::types_v2_system::{
    ClientUiPolicyPatch, CustomRpcSnapshot, MessageAlertPolicy, MusicRpcSnapshot, NavRoute,
    PresenceFilterPolicy, RpcButton, ShowAllButtonsConfig, SuperReactionConfig,
};
use phencord_sdk::types_v2_ui::{
    DynamicMenuItem, UiBoxSpec, UiElement, UiLeafElement, UiLeafTarget, UiOp, UiTarget,
    UiTextOp, UiTextSpec,
};

use super::sample_manifest;
use crate::bindings::phencord::plugin::types as wt;
use crate::bindings_v2::phencord::plugin0_2_0::{
    host_composer, host_presence, host_rest, host_system, host_ui_tap,
};
use crate::limits::HOSTCALL_FUEL_BYTES;
use crate::manifest::{validate_manifest_v2, GrantSet, VALID_GRANT_MASK};
use crate::mock_backend::MockHostBackend;
use crate::security_v2::{
    validate_open_url, validate_url_confirm_policy, validate_url_verdict, BUDGET_GATEWAY_READY,
    BUDGET_V2_ASYNC, BUDGET_V2_REST,
};
use crate::security_v2_ops::{
    is_blacklisted_rest_path, sanitize_upload_filename, validate_and_bound_ui_ops,
    validate_and_bound_ui_text_ops, validate_upload_filename_policy,
};
use crate::security_v2_validate::{
    is_valid_dynamic_menu_item, validate_client_ui_policy_patch, validate_custom_rpc_snapshot,
    validate_message_alert_policy, validate_music_rpc_snapshot, validate_nav_route,
    validate_presence_filter_policy, validate_store_queries, validate_ui_targets,
};
use crate::store_state::PluginStoreState;

fn make_state(v1: &[Grant], v2: &[GrantV2]) -> (PluginStoreState, Arc<MockHostBackend>) {
    let backend = Arc::new(MockHostBackend::new());
    let state = PluginStoreState::new(
        "hardeningPlugin".to_owned(),
        GrantSet::from_all_grants(v1, v2),
        Arc::clone(&backend) as Arc<_>,
        Arc::new(AtomicU64::new(0)),
    );
    (state, backend)
}

#[test]
fn ssrf_ipv6_single_label_scheme_and_rest_percent_decoding_block_bypasses() {
    assert!(validate_open_url("com.epicgames.launcher://apps/fn").is_ok());
    assert!(validate_open_url("itmss://apps.apple.com/app/id1").is_ok());
    for bad in [
        "https://metadata/computeMetadata/v1/",
        "https://intranet/",
        "https://redis:6379/",
        "https://[::127.0.0.1]/",
        "https://[::169.254.169.254]/",
        "https://[64:ff9b::127.0.0.1]/",
        "https://[64:ff9b:1::1]/",
        "https://[::ffff:0:127.0.0.1]/",
        "https://[2002:7f00:0001::1]/",
        "https://[fec0::1]/",
        "https://198.18.0.1/",
        "https://192.0.2.1/",
        "https://198.51.100.1/",
        "https://203.0.113.1/",
        "https://192.0.0.1/",
        "spotify:",
        r"vscode:\..\..\evil.exe",
        r"spotify://open/..\..\evil",
        "spotify://user:pass@open",
    ] {
        assert!(validate_open_url(bad).is_err(), "expected block for {bad}");
    }

    assert!(validate_url_confirm_policy(&UrlConfirmPolicy {
        trusted_domains: vec!["example.com.".to_owned()],
        trust_all_public_https: false,
    })
    .is_err());
    assert!(validate_url_confirm_policy(&UrlConfirmPolicy {
        trusted_domains: vec!["1.1.1.1".to_owned()],
        trust_all_public_https: false,
    })
    .is_err());
    assert_eq!(
        validate_url_verdict(UrlVerdict::Confirm(UrlConfirmPrompt {
            title: "safe\u{202E}title".to_owned(),
            body: "body".to_owned(),
            proceed_url: "https://example.com/".to_owned(),
        })),
        UrlVerdict::Block
    );

    for blocked in [
        "/%61uth/login",
        "/api/v9/%61uth/sessions",
        "/%6dfa/finish",
        "/b%69lling/subscriptions",
        "/%75sers/@me/billing",
        "/%2561uth/login",
        "/channels/123/%ZZ/messages",
    ] {
        assert!(is_blacklisted_rest_path(blocked), "must block {blocked}");
    }
    assert!(!is_blacklisted_rest_path(
        "/channels/123456789012345678/messages/987654321098765432/reactions/%F0%9F%91%8D"
    ));
}

#[test]
fn rpc_upload_filename_ui_queries_and_policies_validate_strictly() {
    assert!(validate_custom_rpc_snapshot(&CustomRpcSnapshot {
        app_id: "123".to_owned(),
        app_name: "Game".to_owned(),
        activity_type: 0,
        details: None,
        state: None,
        large_image_key: None,
        large_image_text: None,
        small_image_key: None,
        small_image_text: None,
        start_timestamp_ms: None,
        end_timestamp_ms: None,
        buttons: vec![RpcButton {
            label: "Click".to_owned(),
            url: "javascript:alert(1)".to_owned(),
        }],
    })
    .is_err());

    assert!(validate_music_rpc_snapshot(&MusicRpcSnapshot {
        provider: "lb".to_owned(),
        username: "u".to_owned(),
        api_base: Some("http://169.254.169.254/latest/meta-data/".to_owned()),
        app_name: "Music".to_owned(),
        activity_type: 2,
        hide_when_paused: false,
        show_timestamps: true,
        use_listening_status: true,
    })
    .is_err());

    let norm_music = validate_music_rpc_snapshot(&MusicRpcSnapshot {
        provider: "lb".to_owned(),
        username: "u".to_owned(),
        api_base: Some("https://api.listenbrainz.org/".to_owned()),
        app_name: "Music".to_owned(),
        activity_type: 2,
        hide_when_paused: false,
        show_timestamps: true,
        use_listening_status: true,
    })
    .unwrap();
    assert_eq!(
        norm_music.api_base.as_deref(),
        Some("https://api.listenbrainz.org")
    );

    assert_eq!(sanitize_upload_filename("CON.txt"), None);
    assert_eq!(sanitize_upload_filename("lpt1"), None);
    assert_eq!(sanitize_upload_filename("a*?\"<>|b\u{0085}\u{200F}.png\u{00A0}"), Some("ab.png".to_owned()));
    assert!(validate_upload_filename_policy(&UploadFilenamePolicy {
        mode: FilenameAnonymiseMode::Consistent,
        name_length: 16,
        consistent_name: "../../evil\u{202E}gpj.exe".to_owned(),
        anonymise_by_default: true,
    })
    .is_err());

    let mut used = 0usize;
    assert!(validate_and_bound_ui_ops(
        vec![UiOp::PushElement(UiElement::Leaf(UiLeafElement::Text(UiTextSpec {
            text: "ok".to_owned(),
            color: Some(UiColor::SemanticToken("x".repeat(129))),
            font_size_px: None,
            bold: false,
            tooltip: None,
        })))],
        false,
        &mut used,
    )
    .is_err());
    assert!(validate_and_bound_ui_ops(
        vec![UiOp::PushElement(UiElement::Row(UiBoxSpec {
            gap_px: Some(f32::NAN),
            padding_px: None,
            children: vec![],
        }))],
        false,
        &mut used,
    )
    .is_err());
    assert!(validate_and_bound_ui_text_ops(vec![UiTextOp::SetColor(
        UiColor::SemanticToken("x".repeat(129))
    )])
    .is_err());
    assert!(!is_valid_dynamic_menu_item(&DynamicMenuItem {
        item_id: "id".to_owned(),
        label: "ok".to_owned(),
        sublabel: Some("s".repeat(257)),
        danger: false,
        disabled: false,
    }));

    assert!(validate_ui_targets(&[UiTarget::Leaf(UiLeafTarget::IdPrefix(String::new()))]).is_err());
    assert!(validate_store_queries(&[]).is_err());
    assert!(validate_store_queries(&[StoreQuery::User("bad".to_owned())]).is_err());
    assert!(validate_nav_route(&NavRoute::DmChannel("bad".to_owned())).is_err());
    assert!(validate_nav_route(&NavRoute::SettingsSection("ok\nline".to_owned())).is_err());
    assert!(validate_message_alert_policy(&MessageAlertPolicy {
        enabled: true,
        channel_to_affect: "bad".to_owned(),
        allow_mentions: true,
        allow_everyone: false,
    })
    .is_err());
    assert!(validate_presence_filter_policy(&PresenceFilterPolicy {
        ignored_names: vec!["x".to_owned(); 129],
        whitelist_mode: true,
        ..PresenceFilterPolicy::default()
    })
    .is_err());

    let clamped = validate_client_ui_policy_patch(ClientUiPolicyPatch::QuickReactionCount(Some(99)))
        .unwrap();
    assert_eq!(clamped, ClientUiPolicyPatch::QuickReactionCount(Some(42)));
    let zero_ok = validate_client_ui_policy_patch(ClientUiPolicyPatch::QuickReactionCount(Some(0)))
        .unwrap();
    assert_eq!(zero_ok, ClientUiPolicyPatch::QuickReactionCount(Some(0)));
    let super_clamped =
        validate_client_ui_policy_patch(ClientUiPolicyPatch::SuperReactionPolicy(Some(
            SuperReactionConfig {
                disable_super_reaction_by_default: true,
                unlimited_super_reaction_playing: false,
                super_reaction_playing_limit: 500,
            },
        )))
        .unwrap();
    let ClientUiPolicyPatch::SuperReactionPolicy(Some(cfg)) = super_clamped else {
        panic!("expected super reaction policy");
    };
    assert_eq!(cfg.super_reaction_playing_limit, 64);
    let _ = ShowAllButtonsConfig {
        no_delete_safety: true,
        hide_reactions: true,
    };
}

#[test]
fn rate_limiters_input_policy_dedup_grant_mask_and_budgets_hold() {
    // MINOR-2: reserved bits masked out.
    let masked = GrantSet::from_bits_u64(u64::MAX);
    assert_eq!(masked.bits_u64(), VALID_GRANT_MASK);

    // MAJOR-6: framing headroom + async/READY budgets.
    const { assert!(HOSTCALL_FUEL_BYTES >= 288 * 1024); }
    assert_eq!(BUDGET_V2_REST.fuel, 2_000_000);
    assert_eq!(BUDGET_V2_ASYNC.fuel, 1_000_000);
    assert_eq!(BUDGET_GATEWAY_READY.fuel, 20_000_000);

    // MAJOR-5: gateway_events requires Grant::Gateway.
    let mut base = sample_manifest("gwCheck");
    base.abi_version = ABI_VERSION_V2;
    base.needs.clear();
    let bad = PluginManifestV2 {
        base,
        needs_v2: vec![],
        gateway_events: vec!["SESSIONS_REPLACE".to_owned()],
        hooks: ImplementedHooks::GATEWAY_EVENT,
    };
    assert!(validate_manifest_v2(&bad).is_err());

    let (mut state, backend) = make_state(
        &[],
        &[
            GrantV2::DiscordRestRead,
            GrantV2::DiscordRestIntercept,
            GrantV2::Navigation,
            GrantV2::InputPolicy,
            GrantV2::ContextMenus,
        ],
    );
    // MAJOR-2: independent input policy tracking.
    host_system::Host::set_input_policy(&mut state, Some(true), None).unwrap();
    host_system::Host::set_input_policy(&mut state, None, Some(false)).unwrap();
    assert!(state.owned_v2.has_input_no_f1);
    assert!(!state.owned_v2.has_input_no_middle_click);

    // MINOR-5: cap and dedup subscribe_rest_responses & register_menu_contributor.
    assert_eq!(
        host_rest::Host::subscribe_rest_responses(
            &mut state,
            vec![host_rest::RestInterceptClass::ChannelMessages; 5]
        ),
        Err(wt::HostError::LimitExceeded)
    );
    host_rest::Host::subscribe_rest_responses(
        &mut state,
        vec![
            host_rest::RestInterceptClass::ChannelMessages,
            host_rest::RestInterceptClass::ChannelMessages,
        ],
    )
    .unwrap();
    host_ui_tap::Host::register_menu_contributor(
        &mut state,
        vec![host_ui_tap::MenuKind::Guild, host_ui_tap::MenuKind::Guild],
    )
    .unwrap();
    let snap = backend.snapshot();
    assert_eq!(
        snap.v2.rest_intercept_subs.get("hardeningPlugin"),
        Some(&vec![RestInterceptClass::ChannelMessages])
    );
    assert_eq!(
        snap.v2.menu_contributors.get("hardeningPlugin").map(Vec::len),
        Some(1)
    );

    // BLOCKER-2 & BLOCKER-6: visible channel capped at 2 in-flight.
    assert!(host_system::Host::request_visible_channel(&mut state).is_ok());
    assert!(host_system::Host::request_visible_channel(&mut state).is_ok());
    assert_eq!(
        host_system::Host::request_visible_channel(&mut state),
        Err(wt::HostError::LimitExceeded)
    );

    // BLOCKER-6: rest_send capped at 4 in-flight.
    let route = host_rest::RestRoute::GetMessage(host_rest::GetMessageRoute {
        channel_id: "123456789012345678".to_owned(),
        message_id: "987654321098765432".to_owned(),
    });
    for _ in 0..4 {
        assert!(host_rest::Host::rest_send(&mut state, route.clone()).is_ok());
    }
    assert_eq!(
        host_rest::Host::rest_send(&mut state, route),
        Err(wt::HostError::LimitExceeded)
    );
    let _ = (RestRoute::GetAuthSessions, GetMessageRoute {
        channel_id: String::new(),
        message_id: String::new(),
    });
    let _ = host_composer::Host::set_upload_filename_callback(&mut state, false);
    let _ = host_presence::Host::request_presence_publish(&mut state);
}
