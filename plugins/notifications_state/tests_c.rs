//! Unit tests for `notifications_state` (part C: remaining state hygiene plugins, dependencies, bounded caches).

use std::sync::PoisonError;

use phencord_common::PhencordConfig;
use serde_json::json;

use crate::plugins::api::PluginContext;

use super::helpers::MAX_CACHE_ENTRIES;
use super::tests_a::{find_plugin, GLOBAL_TEST_LOCK};
use super::*;

#[test]
fn remaining_state_hygiene_and_utility_plugins_behave_correctly() {
    let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _guard = GLOBAL_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);

    // CrashHandler recovery & crash-loop protection
    let mut cfg = PhencordConfig::default();
    cfg.set_plugin_setting("crashHandler", "attemptToNavigateToHome", json!(true));
    let ch_plugin = find_plugin("crashHandler");
    let ch_ctx = PluginContext::new(ch_plugin.spec(), &cfg);
    ch_plugin.on_enable(&ch_ctx);
    assert_eq!(
        crash_handler_handle_crash("TypeError: boom", 1_000, &ch_ctx),
        CrashRecoveryAction::Recover {
            clear_modals: true,
            navigate_home: true,
        }
    );
    assert_eq!(
        crash_handler_handle_crash("TypeError: boom 2", 2_000, &ch_ctx),
        CrashRecoveryAction::Recover {
            clear_modals: true,
            navigate_home: true,
        }
    );
    assert_eq!(
        crash_handler_handle_crash("TypeError: boom 3", 3_000, &ch_ctx),
        CrashRecoveryAction::AbortCrashLoop { recent_crashes: 3 }
    );
    assert!(crash_handler_last_incident().is_some());
    assert!(crash_handler_total_recovered() >= 2);
    ch_plugin.on_disable(&ch_ctx);

    // BetterSessions custom names & new-session detection
    let bs_plugin = find_plugin("betterSessions");
    cfg.set_plugin_setting("betterSessions", "backgroundCheck", json!(true));
    cfg.set_plugin_setting("betterSessions", "checkInterval", json!(15));
    let bs_ctx = PluginContext::new(bs_plugin.spec(), &cfg);
    bs_plugin.on_enable(&bs_ctx);
    assert_eq!(better_sessions_policy().check_interval_ms(), 15 * 60_000);
    better_sessions_set_name("hash-1", "Work MacBook", Some(&bs_ctx));
    assert_eq!(
        better_sessions_display_name("hash-1", "macOS"),
        "Work MacBook"
    );
    let s1 = SessionSnapshot {
        id_hash: "hash-1".into(),
        os: "macOS".into(),
        platform: "Discord Client".into(),
        location: "Berlin".into(),
        last_active_ms: 100,
    };
    let s2 = SessionSnapshot {
        id_hash: "hash-2".into(),
        os: "iOS".into(),
        platform: "Discord Mobile".into(),
        location: "Munich".into(),
        last_active_ms: 200,
    };
    assert!(better_sessions_reconcile(std::slice::from_ref(&s1), &bs_ctx).is_empty());
    let newly_detected = better_sessions_reconcile(&[s1, s2.clone()], &bs_ctx);
    assert_eq!(newly_detected, vec![s2]);
    bs_plugin.on_disable(&bs_ctx);

    // KeepCurrentChannel record & restore
    keep_current_channel_record(Some("acct-1"), Some("g-10"), "ch-42", 5_000, None);
    let restored = keep_current_channel_restore(Some("acct-1")).expect("saved channel");
    assert_eq!(restored.guild_id.as_deref(), Some("g-10"));
    assert_eq!(restored.channel_id, "ch-42");

    // ImplicitRelationships filtering & affinity sorting
    let ir_plugin = find_plugin("implicitRelationships");
    let ir_ctx = PluginContext::new(ir_plugin.spec(), &cfg);
    ir_plugin.on_enable(&ir_ctx);
    assert!(implicit_relationships_sort_by_affinity());
    let ir_entries = vec![
        ImplicitRelationshipEntry {
            user_id: "1".into(),
            username: "Zed".into(),
            affinity: 0.9,
            mutual_guilds: 2,
            is_explicit_friend: false,
        },
        ImplicitRelationshipEntry {
            user_id: "2".into(),
            username: "Amy".into(),
            affinity: 0.2,
            mutual_guilds: 1,
            is_explicit_friend: false,
        },
        ImplicitRelationshipEntry {
            user_id: "3".into(),
            username: "Bestie".into(),
            affinity: 1.0,
            mutual_guilds: 5,
            is_explicit_friend: true,
        },
    ];
    let sorted_ir = implicit_relationships_filter_and_sort(&ir_entries, &ir_ctx);
    assert_eq!(sorted_ir.len(), 2);
    assert_eq!(sorted_ir[0].username, "Zed");

    // NewGuildSettings lifecycle
    let ngs_plugin = find_plugin("newGuildSettings");
    let ngs_ctx = PluginContext::new(ngs_plugin.spec(), &cfg);
    ngs_plugin.on_enable(&ngs_ctx);
    assert!(new_guild_settings_active());
    ngs_plugin.on_disable(&ngs_ctx);
    assert!(!new_guild_settings_active());

    // MutedServersActivityBadge, NoDevtoolsWarning, NoSystemBadge
    let ms_plugin = find_plugin("mutedServersActivityBadge");
    let ms_ctx = PluginContext::new(ms_plugin.spec(), &cfg);
    assert!(!should_show_guild_activity_badge(true, true));
    ms_plugin.on_enable(&ms_ctx);
    assert!(should_show_guild_activity_badge(true, true));
    ms_plugin.on_disable(&ms_ctx);

    let nd_plugin = find_plugin("noDevtoolsWarning");
    let nd_ctx = PluginContext::new(nd_plugin.spec(), &cfg);
    nd_plugin.on_enable(&nd_ctx);
    assert!(should_suppress_devtools_banner("Hold Up! If someone told you to copy/paste something here"));
    assert!(should_preserve_auth_token_on_devtools());
    nd_plugin.on_disable(&nd_ctx);
    assert!(!no_devtools_warning_active());

    let sb_plugin = find_plugin("noSystemBadge.discordDesktop");
    let sb_ctx = PluginContext::new(sb_plugin.spec(), &cfg);
    assert_eq!(effective_system_badge_count(7), 7);
    sb_plugin.on_enable(&sb_ctx);
    assert_eq!(effective_system_badge_count(7), 0);
    sb_plugin.on_disable(&sb_ctx);

    // ReadAllNotificationsButton BULK_ACK payload
    let bulk = build_bulk_ack_payload(&[
        ("c1".into(), "m1".into()),
        ("c1".into(), "m2".into()),
        ("c2".into(), "m9".into()),
    ]);
    assert_eq!(bulk["type"], json!("BULK_ACK"));
    assert_eq!(bulk["channels"].as_array().map(Vec::len), Some(2));

    // SortFriendRequests ordering & UTC date formatting
    cfg.set_plugin_setting("sortFriendRequests", "showDates", json!(true));
    let sfr_ctx = PluginContext::new(&SORT_FRIEND_REQUESTS_SPEC, &cfg);
    let mut reqs = vec![
        FriendRequestEntry {
            user_id: "1".into(),
            username: "Older".into(),
            since_ms: Some(1_709_164_800_000), // 2024-02-29
        },
        FriendRequestEntry {
            user_id: "2".into(),
            username: "Newer".into(),
            since_ms: Some(1_710_460_800_000), // 2024-03-15
        },
        FriendRequestEntry {
            user_id: "3".into(),
            username: "NoDate".into(),
            since_ms: None,
        },
    ];
    sort_friend_requests(&mut reqs);
    assert_eq!(reqs[0].username, "Newer");
    assert_eq!(reqs[1].username, "Older");
    assert_eq!(reqs[2].username, "NoDate");
    assert_eq!(
        format_friend_request_label(&reqs[0], &sfr_ctx),
        "Newer - 2024-03-15"
    );
    assert_eq!(
        format_friend_request_label(&reqs[1], &sfr_ctx),
        "Older - 2024-02-29"
    );
}

#[test]
fn read_all_dependency_and_bounded_caches_clear_on_disable() {
    let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _guard = GLOBAL_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);

    assert_eq!(
        READ_ALL_NOTIFICATIONS_BUTTON_SPEC.dependencies,
        &["_api/serverList"]
    );

    let cfg = PhencordConfig::default();
    let ctx = PluginContext::new(&ONE_PING_PER_DM_SPEC, &cfg);
    let mut tracker = OnePingTracker::new();
    for i in 0..(MAX_CACHE_ENTRIES + 32) {
        let cid = format!("dm_{i:05}");
        assert!(tracker.should_play_ping(
            &cid,
            DmChannelKind::UserDm,
            false,
            false,
            None,
            &ctx,
        ));
    }
    assert!(tracker.channels.len() <= MAX_CACHE_ENTRIES);
    assert_eq!(tracker.channels.len(), tracker.order.len());
    // Oldest channel was evicted once capacity exceeded MAX_CACHE_ENTRIES.
    assert!(tracker.channel_state("dm_00000").is_none());
    assert!(tracker
        .channel_state(&format!("dm_{:05}", MAX_CACHE_ENTRIES + 31))
        .is_some());

    // KeepCurrentChannel clears global cache on disable.
    keep_current_channel_record(Some("acct_cap"), Some("g1"), "ch1", 100, None);
    assert!(keep_current_channel_restore(Some("acct_cap")).is_some());
    let kcc = find_plugin("keepCurrentChannel");
    kcc.on_disable(&PluginContext::new(kcc.spec(), &cfg));
    assert!(keep_current_channel_restore(Some("acct_cap")).is_none());
}
