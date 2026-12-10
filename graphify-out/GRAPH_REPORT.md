# Graph Report - phencord  (2026-12-10)

## Corpus Check
- cluster-only mode — file stats not available

## Summary
- 4382 nodes · 11060 edges · 167 communities (143 shown, 24 thin omitted)
- Extraction: 97% EXTRACTED · 3% INFERRED · 0% AMBIGUOUS · INFERRED: 344 edges (avg confidence: 0.85)
- Token cost: 0 input · 0 output

## Graph Freshness
- Built from commit: `23f8a7e5`
- Run `git rev-parse HEAD` and compare to check if the graph is stale.
- Run `graphify update .` after code changes (no API cost).

## Community Hubs (Navigation)
- Community 0
- Community 1
- Community 2
- Community 3
- Community 4
- Community 5
- Community 6
- Community 7
- Community 8
- Community 9
- Community 10
- Community 11
- Community 12
- Community 13
- Community 14
- Community 15
- Community 16
- Community 17
- Community 18
- Community 19
- Community 20
- Community 21
- Community 22
- Community 23
- Community 24
- Community 25
- Community 26
- Community 27
- Community 28
- Community 29
- Community 30
- Community 31
- Community 32
- Community 33
- Community 34
- Community 35
- Community 36
- Community 37
- Community 38
- Community 39
- Community 40
- Community 41
- Community 42
- Community 43
- Community 44
- Community 45
- Community 46
- Community 47
- Community 48
- Community 49
- Community 50
- Community 51
- Community 52
- Community 53
- Community 54
- Community 55
- Community 56
- Community 57
- Community 58
- Community 59
- Community 60
- Community 61
- Community 62
- Community 63
- Community 64
- Community 65
- Community 66
- Community 67
- Community 68
- Community 69
- Community 70
- Community 71
- Community 72
- Community 73
- Community 74
- Community 75
- Community 76
- Community 77
- Community 78
- Community 79
- Community 80
- Community 81
- Community 82
- Community 83
- Community 84
- Community 85
- Community 86
- Community 87
- Community 88
- Community 89
- Community 90
- Community 91
- Community 92
- Community 93
- Community 94
- Community 95
- Community 96
- Community 97
- Community 98
- Community 99
- Community 100
- Community 101
- Community 102
- Community 103
- Community 104
- Community 105
- Community 106
- Community 107
- Community 108
- Community 109
- Community 110
- Community 111
- Community 112
- Community 113
- Community 114
- Community 115
- Community 116
- Community 117
- Community 118
- Community 119
- Community 120
- Community 121
- Community 122
- Community 123
- Community 124
- Community 125
- Community 126
- Community 127
- Community 128
- Community 129
- Community 130
- Community 131
- Community 132
- Community 133
- Community 134
- Community 135
- Community 136
- Community 137
- Community 138
- Community 139
- Community 141
- Community 142
- Community 143
- Community 144
- Community 145
- Community 146
- Community 147
- Community 148
- Community 149
- Community 150
- Community 151
- Community 152
- Community 153
- Community 154
- Community 155
- Community 156
- Community 157
- Community 158
- Community 159
- Community 162
- Community 163
- Community 164

## God Nodes (most connected - your core abstractions)
1. `PluginContext` - 512 edges
2. `PluginSpec` - 380 edges
3. `NativePlugin` - 219 edges
4. `SettingDef` - 110 edges
5. `Action` - 95 edges
6. `Builder` - 79 edges
7. `write_lock()` - 75 edges
8. `RawDiv` - 70 edges
9. `BinaryImage` - 68 edges
10. `PhencordConfig` - 67 edges

## Surprising Connections (you probably didn't know these)
- `install()` --references--> `FakeNitroSigs`  [EXTRACTED]
  plugins/fakenitro/mod.rs → crates/phencord-sigscan/src/locate_fakenitro.rs
- `build_native_plugin_popup_card()` --references--> `PluginSpec`  [INFERRED]
  crates/phencord-loader/src/gpui.rs → plugins/api.rs
- `FAKENITRO_SPEC` --references--> `PluginSpec`  [EXTRACTED]
  crates/phencord-loader/src/plugins.rs → plugins/api.rs
- `PluginContext` --references--> `PhencordConfig`  [EXTRACTED]
  plugins/api.rs → crates/phencord-common/src/config.rs
- `collect_support_snapshot()` --references--> `PhencordConfig`  [EXTRACTED]
  plugins/core_api/mod.rs → crates/phencord-common/src/config.rs

## Import Cycles
- 1-file cycle: `crates/phencord-hook/src/memory.rs -> crates/phencord-hook/src/memory.rs`
- 1-file cycle: `crates/phencord-backdrop/src/toast.rs -> crates/phencord-backdrop/src/toast.rs`
- 2-file cycle: `crates/phencord-sigscan/src/elf.rs -> crates/phencord-sigscan/src/image.rs -> crates/phencord-sigscan/src/elf.rs`
- 2-file cycle: `crates/phencord-sigscan/src/image.rs -> crates/phencord-sigscan/src/macho.rs -> crates/phencord-sigscan/src/image.rs`
- 2-file cycle: `crates/phencord-sigscan/src/image.rs -> crates/phencord-sigscan/src/pe.rs -> crates/phencord-sigscan/src/image.rs`

## Communities (167 total, 24 thin omitted)

### Community 0 - "Community 0"
Cohesion: 0.03
Nodes (113): PhencordConfig, ACTION_MD_VTBL, action_mouse_down(), ActionRowFn, ALIGN_CENTER, AMBER_BTN_BG, AMBER_BTN_TEXT, apply_settings_json() (+105 more)

### Community 1 - "Community 1"
Cohesion: 0.02
Nodes (92): ADD_ATTACHMENTS_SPEC, ANON_RNG_SEQ, anonymise_file_names_all_three_methods_and_toggle(), ANONYMISE_FILE_NAMES_SETTINGS, ANONYMISE_FILE_NAMES_SPEC, AnonymiseFileNames, batch_count_unique_ids_and_metadata(), BETTER_UPLOAD_BUTTON_SPEC (+84 more)

### Community 2 - "Community 2"
Cohesion: 0.02
Nodes (29): PluginContext, AddAttachments, CommandsApiPlugin, FixDiscordCssPlugin, NoTrackPlugin, FixCodeblockGapPlugin, BetterSessionsPlugin, ImplicitRelationshipsPlugin (+21 more)

### Community 3 - "Community 3"
Cohesion: 0.02
Nodes (111): SelectChoice, SettingKind, Bool, Number, Select, String, ANON_METHOD_OPTIONS, GREET_MODE_OPTIONS (+103 more)

### Community 4 - "Community 4"
Cohesion: 0.03
Nodes (92): ACCOUNT_PANEL_SERVER_PROFILE_SPEC, always_animate_preserves_attachments_and_hmac_signed_urls(), ALWAYS_ANIMATE_SPEC, AlwaysAnimatePlugin, annotate_message_timestamps(), annotate_relative_tags_in_content(), apply_single_user_override(), apply_user_overrides_to_message() (+84 more)

### Community 5 - "Community 5"
Cohesion: 0.03
Nodes (102): PluginSpec, ALWAYS_EXPAND_ROLES_SPEC, APP_OPENED_EPOCH_MS, AUTO_DND_SPEC, AUTO_DND_STATE, AutoDndState, BETTER_ROLE_CONTEXT_SPEC, BETTER_ROLE_DOT_SPEC (+94 more)

### Community 6 - "Community 6"
Cohesion: 0.03
Nodes (99): SettingDef, NO_TRACK_SETTINGS, SETTINGS_DEFS, MESSAGE_CLICK_ACTIONS_SETTINGS, MESSAGE_LATENCY_SETTINGS, MESSAGE_LINK_EMBEDS_SETTINGS, MESSAGE_LOGGER_SETTINGS, NO_BLOCKED_MESSAGES_SETTINGS (+91 more)

### Community 7 - "Community 7"
Cohesion: 0.02
Nodes (31): NativePlugin, BetterUploadButton, FavoriteEmojiFirst, MoreQuickReactions, NoF1, NoMiddleClickPaste, IrcColorsPlugin, PlainFolderIconPlugin (+23 more)

### Community 8 - "Community 8"
Cohesion: 0.03
Nodes (76): batch_metadata_integrity(), civil_from_days(), ClickEventContext, days_from_civil(), days_in_month(), DISCORD_EPOCH_MS, format_iso8601_from_ms(), ILOVE_SPAM_SPEC (+68 more)

### Community 9 - "Community 9"
Cohesion: 0.05
Nodes (70): APP_NOTIFY, AppNotifyFn, DeferredIntoAnyFn, Group, has_overlay_hook(), Heading, heading_detour(), HeadingFn (+62 more)

### Community 10 - "Community 10"
Cohesion: 0.03
Nodes (76): Action, CheckUpdates, ChooseWallpaperImage, ClearWallpaperImage, ClosePluginModal, CloudDownload, CloudReauthorise, CloudReset (+68 more)

### Community 11 - "Community 11"
Cohesion: 0.05
Nodes (62): batch_has_exact_28_unique_plugins_with_valid_metadata(), better_role_dot_honors_both_styles_and_popout_copy(), build_custom_rpc_activity(), build_music_rich_presence(), build_pause_invites_payload(), cached_raw_message(), collect_ignored_entry(), current_epoch_secs() (+54 more)

### Community 12 - "Community 12"
Cohesion: 0.21
Nodes (26): append_fakenitro_settings_body(), build_fakenitro_popup_card(), build_native_plugin_popup_card(), build_plugin_info_popup_card(), build_theme_info_popup_card(), Builder, gpui_frac(), gpui_px() (+18 more)

### Community 13 - "Community 13"
Cohesion: 0.05
Nodes (62): active_vc_narrator_config(), B64_TABLE, BIGGER_STREAM_PREVIEW_ENABLED, BIGGER_STREAM_PREVIEW_SPEC, BoundedVoiceCache, cached_voice_downloads(), call_idle_policy(), CALL_TIMER_SPEC (+54 more)

### Community 14 - "Community 14"
Cohesion: 0.04
Nodes (64): better_sessions_display_name(), better_sessions_policy(), better_sessions_reconcile(), BETTER_SESSIONS_SPEC, BetterSessionsPolicy, CONSOLE_JANITOR_SPEC, CONSOLE_JANITOR_SUPPRESSED, crash_handler_last_incident() (+56 more)

### Community 15 - "Community 15"
Cohesion: 0.05
Nodes (59): ACCESS_GATE_ACTIVE, ACCESS_GATE_SPEC, add_message_click_listener(), add_message_pre_edit_listener(), add_message_pre_send_listener(), ANALYTICS_PAYLOAD_KEYS, BADGE_API_SPEC, BADGE_PROGRESS_EVENTS (+51 more)

### Community 16 - "Community 16"
Cohesion: 0.07
Nodes (45): download_official_phoenix(), cmd_download_phoenix(), backup_swap_rolls_back_on_rename_failure(), ClassifiedTarEntry, ExtractRel, SkipMetadata, classify_tar_path(), compress_brotli() (+37 more)

### Community 17 - "Community 17"
Cohesion: 0.07
Nodes (48): cmd_update(), build_http_agent(), channel_parsing_and_beta_selection_skip_drafts_and_nightly(), check_latest_release(), check_release(), compares_semver_and_parses_checksums(), expected_release_asset_pattern(), extract_nightly_commit() (+40 more)

### Community 18 - "Community 18"
Cohesion: 0.05
Nodes (47): active_theme_detour(), Align16, approx(), BACKDROP_OPACITY_BITS, converts_rgba_u32_to_gpui_hsla(), FAST_ENTRY, FastEntry, GEN_SEQ (+39 more)

### Community 19 - "Community 19"
Cohesion: 0.04
Nodes (22): BadgeApiPlugin, ChatInputButtonApiPlugin, ConcatenatedComponentExtractorPlugin, ContextMenuApiPlugin, DynamicImageModalApiPlugin, MemberListDecoratorsApiPlugin, MessageAccessoriesApiPlugin, MessagePopoverApiPlugin (+14 more)

### Community 20 - "Community 20"
Cohesion: 0.09
Nodes (16): filter_url_query_params(), mutate_json_content(), rewrite_urls_in_text(), THEME_TEST_LOCK, transform_outside_code(), BetterYouTubeEmbedsPlugin, extract_youtube_ref(), get_query_param() (+8 more)

### Community 21 - "Community 21"
Cohesion: 0.07
Nodes (27): BtnSize, Md, Sm, Xs, BtnVariant, Active, CriticalPrimary, IconOnly (+19 more)

### Community 22 - "Community 22"
Cohesion: 0.08
Nodes (38): alloc_and_write_trampoline(), flush_icache(), FlushInstructionCache(), free_trampoline(), GetCurrentProcess(), isolated_patcher(), mach_port_deallocate(), mach_task_self_ (+30 more)

### Community 23 - "Community 23"
Cohesion: 0.12
Nodes (23): parse_id_list(), build_direct_jump_url(), clear_u64_flag_field(), compute_message_latency(), discord_avatar_url(), extract_reactors_from_reaction(), extract_user_mention_ids(), format_latency_duration() (+15 more)

### Community 24 - "Community 24"
Cohesion: 0.08
Nodes (36): cstr_at(), EM_AARCH64, EM_X86_64, parse_eh_frame_hdr(), parse_live_main(), parse_offline(), R_AARCH64_RELATIVE, R_X86_64_RELATIVE (+28 more)

### Community 25 - "Community 25"
Cohesion: 0.09
Nodes (38): ALL_PLUGIN_TAGS, batch_contains_all_ten_unique_plugins_with_valid_metadata(), blur_nsfw_fix_codeblock_gap_and_role_color_everywhere_behave_accurately(), BLUR_NSFW_SETTINGS, BLUR_NSFW_SPEC, clean_codeblock_gaps(), client_theme_generates_full_harmonious_palette_for_default_and_custom_hex(), CLIENT_THEME_SETTINGS (+30 more)

### Community 26 - "Community 26"
Cohesion: 0.11
Nodes (37): bytes_sha256(), check_updates_summary(), collect_snapshot(), DetectedInstall, ensure_starter_home(), EnvSnapshot, extract_embedded_binary(), file_matches_sha256() (+29 more)

### Community 27 - "Community 27"
Cohesion: 0.12
Nodes (33): BLOCK_DESC, BLOCK_IS_GLOBAL, BlockDescriptor, dispatch_async_f(), _dispatch_main_q, GlobalBlock, HAS_FOCUS, INPUT_TEST_LOCK (+25 more)

### Community 28 - "Community 28"
Cohesion: 0.07
Nodes (32): add_context_menu_patch(), api_registries_stay_strictly_lazy_and_clean_up_on_disable(), context_menu_items(), ContextMenuItem, dismiss_notice(), DynamicImageModalSpec, emit_message_click(), execute_slash_command() (+24 more)

### Community 29 - "Community 29"
Cohesion: 0.08
Nodes (12): call_timer_formats_stopwatch_and_human_and_respects_track_self(), CallTimerConfig, CallTimerFormat, Human, Stopwatch, CallTimerPlugin, CallTimerTracker, format_call_duration() (+4 more)

### Community 30 - "Community 30"
Cohesion: 0.07
Nodes (21): ICON_128_PNG, in_flight_guard_serializes_concurrent_mutations(), InFlightGuard, INSTALLER_HTML, IpcCommand, CheckUpdate, DownloadPhoenix, Init (+13 more)

### Community 31 - "Community 31"
Cohesion: 0.21
Nodes (34): decode_arm64(), decode_func(), decode_func_at(), decode_x64(), find_callers(), func_calls(), sign_extend(), Step (+26 more)

### Community 32 - "Community 32"
Cohesion: 0.09
Nodes (14): AlwaysTrustPlugin, ClearUrlsPlugin, DirectFileDownloadPlugin, FixImagesQualityPlugin, host_matches(), ImageLinkPlugin, is_amazon_host(), is_discord_cdn_host() (+6 more)

### Community 33 - "Community 33"
Cohesion: 0.08
Nodes (35): on_native_input_changed(), active_plugin_setting(), apply_edit(), auto_blurs_when_settings_is_closed(), clear_field_if_focused(), collect_sanitized_capped(), display_plugin_setting(), display_value() (+27 more)

### Community 34 - "Community 34"
Cohesion: 0.11
Nodes (6): BoundedUserMap, decor_and_usrbg_use_bounded_ram_cache_without_corrupting_wire_json(), DecorPlugin, is_snowflake(), ReviewDbPlugin, UsrbgPlugin

### Community 35 - "Community 35"
Cohesion: 0.13
Nodes (19): add_numbers(), attach_into_publishes_trampoline_before_patch_and_drop_detaches(), attach_rejects_intra_prologue_branch_target(), BigOut, build_big(), detour_big(), InlineHook, live_inline_hook_and_trampoline_work() (+11 more)

### Community 36 - "Community 36"
Cohesion: 0.08
Nodes (30): append_capture(), chars_match(), class_item_matches(), ClassItem, Digit, NonDigit, NonSpace, NonWord (+22 more)

### Community 37 - "Community 37"
Cohesion: 0.09
Nodes (21): BOOT_HOOKED, CLIENT_THEMES, CURRENT_CHAT_HAS_EMBED_PERM, DISABLE_EMBED_CHECK, EMOJI_BYPASS, EMOJI_SIZE, install(), MASTER_ENABLED (+13 more)

### Community 38 - "Community 38"
Cohesion: 0.11
Nodes (23): AutoreleasePool, build_uniforms(), CGPoint, CGRect, CGSize, _dispatch_main_q, dispatch_sync_f(), msg_send_rect() (+15 more)

### Community 39 - "Community 39"
Cohesion: 0.10
Nodes (25): map_var_to_phoenix_tokens(), classify_selector(), css_billion_laughs_dag_is_fast_and_bounded(), MAX_RESOLVED_LEN, MAX_UNQUOTE_ITERS, MAX_VAR_DEPTH, parse_theme_css(), ParsedTheme (+17 more)

### Community 40 - "Community 40"
Cohesion: 0.11
Nodes (8): apply_to_semantic_table_checks_null_and_bounds(), ENGINE, MAX_CSS_BYTES, opaque_fallback_protects_surfaces_when_backdrop_not_drawn(), semantic_ptr_in_bounds(), SemanticGetMutFn, ThemeEngine, ThemeStateSnapshot

### Community 41 - "Community 41"
Cohesion: 0.09
Nodes (28): ACTIONS, ActionTable, CONFIG_LOCK, INTERNED, LAST_NOTICE, NoticeState, OPEN_PLUGIN_MODAL, OPEN_SELECT (+20 more)

### Community 42 - "Community 42"
Cohesion: 0.09
Nodes (6): QuickReplyHistory, QuickReplyPlugin, QuickReplyTarget, ValidReplyCache, ValidReplyPlugin, ValidUserPlugin

### Community 43 - "Community 43"
Cohesion: 0.12
Nodes (17): ACTIVE_HOST, ACTIVE_TOAST, CGPoint, CGRect, CGSize, cls(), DISMISS_TIMER, DismissTimerState (+9 more)

### Community 44 - "Community 44"
Cohesion: 0.13
Nodes (22): api_caps_dimension_clamping_key_pruning_and_path_redaction(), core_api_inventory_count_uniqueness_and_visibility(), find_plugin(), fix_discord_css_injects_and_cleans_up_polish_rules(), format_version_copy_info(), is_discord_app_url(), is_fix_discord_css_active(), message_update_revision() (+14 more)

### Community 45 - "Community 45"
Cohesion: 0.09
Nodes (24): BADGE_STATE, BadgeState, CONTEXT_MENU_STATE, ContextMenuState, DYNAMIC_IMAGE_MODAL_STATE, DynamicImageModalState, EXTRACTED_COMPONENTS, ExtractedComponentsState (+16 more)

### Community 46 - "Community 46"
Cohesion: 0.16
Nodes (24): load_or_scan_sigs(), BinaryFormat, Elf, MachO, Pe, ACCESS_EXPERIMENTS, AccessGateSigs, build_mana_theme_sigs() (+16 more)

### Community 47 - "Community 47"
Cohesion: 0.09
Nodes (12): invalidate_ui_caches(), apply_all_user_config(), bootstrap_entry(), CONSTRUCTOR, DllMain(), is_host_process(), is_self_config_write_suppressed(), SELF_CONFIG_WRITE_GEN (+4 more)

### Community 48 - "Community 48"
Cohesion: 0.13
Nodes (10): debug_enabled(), FileLogger, init_file_logger(), LOGGER_INIT, MAX_LOG_FILE_BYTES, open_log_file(), rotated_log_path(), rotating_writer_rotates_and_sets_permissions() (+2 more)

### Community 49 - "Community 49"
Cohesion: 0.09
Nodes (12): build_bulk_ack_payload(), current_unix_ms(), DmChannelKind, GroupDm, GuildChannel, UserDm, infer_dm_kind_from_message(), one_ping_should_play() (+4 more)

### Community 50 - "Community 50"
Cohesion: 0.17
Nodes (25): backdrop_mouse_down(), clear_notice(), close_modal_immediate(), RawAnyElement, select_tab(), blur(), capture_entity(), capture_window() (+17 more)

### Community 51 - "Community 51"
Cohesion: 0.14
Nodes (20): ACTIVE_CAPS_MASK, all_native_specs(), all_specs_including_fakenitro(), APPLY_LOCK, canonical_plugin_id(), compute_desired_active(), expand_dependencies(), FAKENITRO_SPEC (+12 more)

### Community 52 - "Community 52"
Cohesion: 0.12
Nodes (10): CloudConfig, CONFIG_SAVE_LOCK, CONFIG_TMP_SEQ, default_config_roundtrip(), FakeNitroConfig, load_or_default_sanitizes_overflowing_floats_and_ranges(), PanelConfig, sanitize_replaces_nan_and_infinity_and_clamps_ranges() (+2 more)

### Community 53 - "Community 53"
Cohesion: 0.16
Nodes (16): file_sha256(), cmd_check(), cmd_run(), ensure_starter_assets(), main(), print_usage(), resolve_loader_library(), SAMPLE_GLASS_THEME (+8 more)

### Community 54 - "Community 54"
Cohesion: 0.20
Nodes (22): is_elf_file(), is_patched(), LC_LOAD_DYLIB, LC_SEGMENT_64, linux_orig_path_and_shell_quoting_are_safe(), macho_has_load_dylib(), macho_inject_load_dylib(), macho_inject_rejects_malformed_cmdsize() (+14 more)

### Community 55 - "Community 55"
Cohesion: 0.13
Nodes (13): Color, deterministic_irc_color(), hsl_to_color(), blend_colors(), blend_role_message_color(), build_client_theme_palette(), ClientThemePlugin, color_to_rgb_u32() (+5 more)

### Community 56 - "Community 56"
Cohesion: 0.14
Nodes (13): BlockedUsersStore, ilove_spam_strips_spam_collapse_and_spammer_flags(), message_link_embeds_isolates_dms_and_untrusted_whitelist_guild_ids(), message_link_embeds_valid_reply_valid_user_and_helpers(), message_logger_tracks_edits_deletes_filters_lru_and_css(), no_blocked_messages_and_no_unblock_to_jump_work_as_configured(), NoBlockedMessagesPlugin, text_replace_enforces_output_cap_shared_step_budget_and_group_cap() (+5 more)

### Community 57 - "Community 57"
Cohesion: 0.12
Nodes (16): batch_contains_all_19_unique_plugins_disabled_by_default(), DmPingChannelState, find_plugin(), is_typing_animation_disabled(), keep_current_channel_record(), no_pending_count_filter(), no_pending_count_filters_badges_and_emits_css_per_setting(), no_typing_animation_injects_css_disabling_bounce_animation() (+8 more)

### Community 58 - "Community 58"
Cohesion: 0.12
Nodes (14): console_janitor_filters_spotify_spam_and_respects_whitelist_and_levels(), console_janitor_should_allow(), CONSOLE_JANITOR_STATE, console_janitor_suppressed_count(), ConsoleAllowedLevels, ConsoleJanitorPlugin, ConsoleJanitorPolicy, ConsoleLevel (+6 more)

### Community 59 - "Community 59"
Cohesion: 0.15
Nodes (13): ACTIVE_EDIT, ACTIVE_INCOMING, ACTIVE_OUTGOING, ATTACH_LOCK, ATTACHED_CAPS, BusTargets, ORIG_CREATE_MSG_TO_VALUE, ORIG_EDIT_MSG_POLL (+5 more)

### Community 60 - "Community 60"
Cohesion: 0.21
Nodes (13): RegexAst, Alt, AnchorEnd, AnchorStart, Class, Dot, Empty, Group (+5 more)

### Community 61 - "Community 61"
Cohesion: 0.21
Nodes (14): b64_val(), BoundedVoiceCache<V>, build_voice_message_payload(), cached_voice_message_meta(), decode_waveform(), encode_waveform(), extract_voice_download_entries(), extract_voice_download_urls() (+6 more)

### Community 62 - "Community 62"
Cohesion: 0.12
Nodes (11): BOOTSTRAP_JS, GLOBAL_RUNTIME, HOOK_DISPATCH_TIMEOUT, JsWorkerCtx, MAX_JS_LOG_CHARS, MAX_JS_STACK_BYTES, MAX_PLUGIN_BYTES, PLUGIN_EVAL_TIMEOUT (+3 more)

### Community 63 - "Community 63"
Cohesion: 0.16
Nodes (8): canonicalize_existing_or_ancestor(), is_valid_hex_digest(), PhencordPaths, resolve_contained_blocks_symlink_escape(), resolve_contained_blocks_traversal_and_empty(), sig_cache_path_blocks_traversal(), temp_dir(), TEST_SEQ

### Community 64 - "Community 64"
Cohesion: 0.13
Nodes (14): BETTER_SESSIONS_STATE, BetterSessionsPersisted, BetterSessionsState, CRASH_HANDLER_STATE, GLOBAL_TEST_LOCK, KEEP_CURRENT_CHANNEL_STATE, KeepCurrentChannelPersisted, ONE_PING_TRACKER (+6 more)

### Community 65 - "Community 65"
Cohesion: 0.12
Nodes (16): parse_hex_color(), build_new_guild_settings_payload(), filter_channel_typers(), format_typing_user_style(), format_typing_users(), normalized_hex(), read_select_u8(), typing_indicator_and_typing_tweaks_and_new_guild_settings_work() (+8 more)

### Community 66 - "Community 66"
Cohesion: 0.15
Nodes (17): better_sessions_set_name(), cap_btree_before_insert(), cap_btree_len(), diff_relationship_snapshots(), relationship_notifier_diffs_snapshots_and_honors_all_6_settings(), relationship_notifier_mark_manual_removal(), relationship_notifier_sync_snapshot(), relationship_notifier_take_notices() (+9 more)

### Community 67 - "Community 67"
Cohesion: 0.18
Nodes (15): boosted_max_gain_factor(), boosted_max_volume_percent(), clamp_volume_multiplier(), compute_boosted_gain(), find_plugin(), is_pip_eligible_video(), plugins(), remaining_voice_audio_helpers_honor_settings_and_state() (+7 more)

### Community 68 - "Community 68"
Cohesion: 0.17
Nodes (16): BackdropFit, Contain, Cover, Stretch, GLOBAL_HEALTH, HookHealth, HookState, Active (+8 more)

### Community 69 - "Community 69"
Cohesion: 0.14
Nodes (17): Arm64Insn, AddImm, Adr, Adrp, B, Bl, LdrImm, Other (+9 more)

### Community 71 - "Community 71"
Cohesion: 0.18
Nodes (11): configure_embedded_payload(), embed_windows_resources(), find_rc_exe(), find_windres(), main(), parse_win_version(), embed_windows_resources(), find_rc_exe() (+3 more)

### Community 72 - "Community 72"
Cohesion: 0.20
Nodes (13): apply(), BACKDROP_DRAWN, rejects_unc_and_directory_paths(), set_drawn(), disable(), update(), disable(), SharedJob (+5 more)

### Community 73 - "Community 73"
Cohesion: 0.30
Nodes (13): cls(), draw_once(), Id, init_metal(), msg_send!, metal_shader_compiles_and_uploads_texture_on_gpu(), MetalContext, MTLCreateSystemDefaultDevice() (+5 more)

### Community 74 - "Community 74"
Cohesion: 0.15
Nodes (13): crc32_ieee(), decode_picture_bytes(), decodes_generated_png(), load_picture(), MAX_DECODE_ALLOC_BYTES, MAX_DECODE_HEIGHT, MAX_DECODE_WIDTH, MAX_DIMENSION (+5 more)

### Community 75 - "Community 75"
Cohesion: 0.13
Nodes (19): build_xsoverlay_notification(), calculate_xsoverlay_height(), encode_xsoverlay_udp_json(), enqueue_xsoverlay_udp(), escape_tmp_markup(), format_xsoverlay_mentions(), start_xsoverlay_udp_worker_if_needed(), xsoverlay_builds_udp_and_ws_json_payloads_honoring_all_14_settings() (+11 more)

### Community 76 - "Community 76"
Cohesion: 0.20
Nodes (6): pin_dms_manages_categories_ordering_collapse_and_serialization(), pin_dms_snapshot(), PinDmCategory, PinDmsPlugin, PinDmsStore, setting_bool_with_alias()

### Community 77 - "Community 77"
Cohesion: 0.23
Nodes (16): init(), supports_floating_modal(), install(), install_title_hooks(), is_icon_entry(), locate_mana_icons(), locate_visibility_guards(), locate_visibility_guards_x64() (+8 more)

### Community 78 - "Community 78"
Cohesion: 0.26
Nodes (16): attach_inner(), attach_sret_with_slot(), attach_with_slot(), b_al_and_b_nv_emit_unconditional_jump(), DETOUR_BYTES, emit_abs_jump(), emit_mov_reg(), emit_mov_u64() (+8 more)

### Community 79 - "Community 79"
Cohesion: 0.12
Nodes (6): ExpressionManager, GreetStickerPicker, is_snowflake(), parse_custom_emoji_token(), QuickMention, StickerPaste

### Community 80 - "Community 80"
Cohesion: 0.17
Nodes (8): capped_string_replace(), CompiledTextReplaceRules, parse_replace_rules(), push_str_capped(), ReplaceRule, TextReplacePlugin, truncate_utf8_bytes(), unescape_replacement()

### Community 81 - "Community 81"
Cohesion: 0.15
Nodes (8): EditHistoryEntry, escape_logger_markdown(), LoggedMessage, MessageLoggerPlugin, MessageLoggerState, msg_author_name(), truncate_chars(), unix_now_ms()

### Community 82 - "Community 82"
Cohesion: 0.20
Nodes (11): cache_user_pronouns(), cache_user_pronouns_in_memory(), canonical_api_dependencies_and_bounded_caches_clear_on_disable(), format_pronouns(), mark_message_spoilers_revealed(), record_group_dm_channel_in_memory(), reveal_all_spoilers_strips_delimiters_preserves_code_and_strips_attachment_prefix(), set_friend_nickname() (+3 more)

### Community 83 - "Community 83"
Cohesion: 0.19
Nodes (16): CPU_TYPE_ARM64, CPU_TYPE_X86_64, cstr(), decode_function_starts(), LC_DYLD_CHAINED_FIXUPS, LC_FUNCTION_STARTS, LC_SEGMENT_64, MH_MAGIC_64 (+8 more)

### Community 84 - "Community 84"
Cohesion: 0.14
Nodes (10): SETTINGS_STATE, SettingsLocation, AboveActivity, AboveNitro, BelowActivity, BelowNitro, Bottom, Top (+2 more)

### Community 85 - "Community 85"
Cohesion: 0.13
Nodes (10): better_folders_all_nine_settings_drive_css_and_behavior(), BetterFoldersPlugin, BetterFoldersSettings, FolderIconMode, Always, MoreThanOne, Never, read_select_or_int() (+2 more)

### Community 86 - "Community 86"
Cohesion: 0.14
Nodes (9): HookError, InvalidTarget, MemoryProtect, TrampolineAlloc, UnsupportedArch, UnsupportedInstruction, attach_with_slot(), DETOUR_BYTES (+1 more)

### Community 87 - "Community 87"
Cohesion: 0.16
Nodes (14): ensure_caps(), set_active_caps(), apply_config(), collect_active_indices(), init_at_boot_locked(), HookCaps, .DYNAMIC_THEME, .EDIT_MESSAGE (+6 more)

### Community 88 - "Community 88"
Cohesion: 0.17
Nodes (10): closure_protects_hooks_and_sanitizes_logs(), DeadlineGuard, DeadlineGuard<'a>, format_js_call_err(), interrupts_infinite_loop_in_eval_and_hook_within_timeout(), quickjs_executes_plugins_and_isolates_errors(), read_plugin_source_bounded(), sanitize_js_log() (+2 more)

### Community 89 - "Community 89"
Cohesion: 0.15
Nodes (9): HttpDecision, Allow, Cancel, PluginRuntime, PluginStatus, RuntimeCmd, GatewayDispatch, HttpRequest (+1 more)

### Community 90 - "Community 90"
Cohesion: 0.17
Nodes (7): snowflake_timestamp_ms(), CachedLinkTarget, DiscordMessageLink, extract_discord_message_links(), LinkEmbedCache, MessageLinkEmbedsPlugin, parse_discord_message_url()

### Community 91 - "Community 91"
Cohesion: 0.14
Nodes (16): find_fake_link_spans(), ignores_angle_bracket_suppressed_embed_links(), IncomingTransformCfg, is_escaped_at(), parse_fake_media_url(), ParsedFakeMedia, Emoji, Sticker (+8 more)

### Community 92 - "Community 92"
Cohesion: 0.27
Nodes (9): apply_smyn_to_message(), format_iso8601_utc(), non_empty_str(), parse_iso_date_hm(), resolve_message_timestamp(), reveal_message_spoilers(), reveal_spoilers_in_text(), strip_spoiler_filename_prefix() (+1 more)

### Community 93 - "Community 93"
Cohesion: 0.21
Nodes (12): AutoreleasePool, dismiss_active_toast(), dismiss_if_matching(), dispatch_async_f(), _dispatch_main_q, is_window_in_app(), msg_send!, objc_autoreleasePoolPop() (+4 more)

### Community 94 - "Community 94"
Cohesion: 0.14
Nodes (12): active_notice_for(), selected_tab(), Tab, .ALL, Backup, Cloud, General, Plugins (+4 more)

### Community 96 - "Community 96"
Cohesion: 0.24
Nodes (15): appends_sticker_to_non_empty_content_and_keeps_bypass_disabled_clean(), base_ctx(), format_fake_link(), handles_utf8_and_adjacent_emojis_without_double_spaces(), inserts_word_boundary_spaces_like_vencord(), preserves_real_nitro_user_emojis_when_permitted(), respects_embed_links_permission_and_disable_check_override(), respects_escaped_emojis_and_code_blocks() (+7 more)

### Community 97 - "Community 97"
Cohesion: 0.19
Nodes (9): build_modal_overlay_element(), ModalState, Closing, Open, Opening, live_palette(), LivePalette, rgba_u32_to_hsla() (+1 more)

### Community 98 - "Community 98"
Cohesion: 0.23
Nodes (10): attached_caps(), active_count(), api_dependencies_follow_effective_active_set_for_requires_restart_plugins(), init_at_boot(), is_active(), plugin_bus_has_zero_attached_hooks_in_test_mode(), requires_restart_plugins_set_banner_and_defer_activation_until_relaunch(), reset_for_tests() (+2 more)

### Community 99 - "Community 99"
Cohesion: 0.16
Nodes (5): FixSpotifyEmbedsPlugin, is_valid_id_token(), map_url_to_native_app_uri(), OpenInAppPlugin, SpotifyRef

### Community 100 - "Community 100"
Cohesion: 0.23
Nodes (3): percent_encode(), ReverseImageSearchPlugin, TranslatePlugin

### Community 101 - "Community 101"
Cohesion: 0.21
Nodes (7): should_suppress_typing(), should_suppress_typing_with_ctx(), silent_typing_honors_all_settings_and_locations(), silent_typing_policy(), silent_typing_toggle(), SilentTypingPlugin, SilentTypingPolicy

### Community 102 - "Community 102"
Cohesion: 0.16
Nodes (11): decode_permissions(), DISCORD_PERMISSIONS, GrantedPermission, PermissionFlag, permissions_sort_order_from_ctx(), PermissionsSortOrder, HighestRole, LowestRole (+3 more)

### Community 103 - "Community 103"
Cohesion: 0.22
Nodes (3): cap_timestamp_map_before_insert(), MutualGroupDmIndex, PronounsCache

### Community 104 - "Community 104"
Cohesion: 0.22
Nodes (12): detour_from_str_message(), detour_parse_json_value(), dispatch_edit_content(), dispatch_incoming_json(), dispatch_outgoing_json(), base_config_matching_boot_fakenitro(), dispatch_edit_message(), dispatch_incoming_message() (+4 more)

### Community 105 - "Community 105"
Cohesion: 0.15
Nodes (13): StepOp, AddImm, Addr, Call, CondBranch, Jump, Load, MovImm (+5 more)

### Community 106 - "Community 106"
Cohesion: 0.23
Nodes (13): steps, steps, steps, publish-nightly, steps, needs, runs-on, steps (+5 more)

### Community 107 - "Community 107"
Cohesion: 0.23
Nodes (13): needs, runs-on, steps, steps, steps, build-linux, steps, steps (+5 more)

### Community 108 - "Community 108"
Cohesion: 0.17
Nodes (4): BlurNsfwPlugin, is_media_attachment(), NoProfileThemesPlugin, sanitize_css_attr()

### Community 109 - "Community 109"
Cohesion: 0.19
Nodes (13): can_embed_links(), ChatEmojiCtx, collect_referenced_emoji_ids(), EmojiInfo, EmojiTracker, is_emoji_unusable(), parse_custom_emoji(), rewrite_current_message_content() (+5 more)

### Community 110 - "Community 110"
Cohesion: 0.18
Nodes (7): no_mosaic_updates_multi_image_and_inline_video_metadata_and_css(), reply_timestamp_handles_multibyte_utf8_malformed_timestamps_without_panicking(), setting_select_value(), show_me_your_name_all_modes_display_names_friend_nicks_and_replies(), ShowMeYourNamePlugin, unlocked_avatar_zoom_honors_multiplier_and_clamping(), ViewIconsPlugin

### Community 111 - "Community 111"
Cohesion: 0.19
Nodes (3): StreamerModeOnStreamPlugin, StreamerModeTracker, with_streamer_mode_tracker()

### Community 112 - "Community 112"
Cohesion: 0.21
Nodes (10): close_modal(), dispatch_action(), hardened_http_agent(), open_modal(), PluginModal, FakeNitro, PluginInfo, ThemeInfo (+2 more)

### Community 113 - "Community 113"
Cohesion: 0.21
Nodes (8): collect_support_snapshot(), format_support_debug_report(), redact_local_paths(), sanitize_theme_name_for_support(), support_diagnostics_snapshot(), SUPPORT_HELPER_STATE, SupportDiagnosticsSnapshot, SupportHelperPlugin

### Community 114 - "Community 114"
Cohesion: 0.17
Nodes (3): clear_local_experiment_buckets(), ExperimentsPlugin, ShowTimeoutDurationPlugin

### Community 116 - "Community 116"
Cohesion: 0.18
Nodes (11): default, description, options, required, type, channel, on, push (+3 more)

### Community 117 - "Community 117"
Cohesion: 0.18
Nodes (11): current_notice(), NoticeEntry, NOTICES_STATE, NoticesState, NoticeType, Brand, Danger, Generic (+3 more)

### Community 118 - "Community 118"
Cohesion: 0.22
Nodes (9): update_user_voice_presence(), UserVoiceShowConfig, UserVoiceShowState, voice_indicator_for_user(), VoiceChannelPresence, VoiceIndicatorSurface, MemberList, Messages (+1 more)

### Community 119 - "Community 119"
Cohesion: 0.24
Nodes (4): voice_capture_options(), VOICE_CAPTURE_STATE, VoiceCaptureOptions, VoiceMessagesPlugin

### Community 120 - "Community 120"
Cohesion: 0.42
Nodes (8): clamp_u8(), hex_byte(), hex_nibble(), hsl_to_rgb(), parse_alpha(), parse_channel(), parse_css_color(), parses_hex_rgba_hsl()

### Community 121 - "Community 121"
Cohesion: 0.20
Nodes (10): needs, runs-on, strategy, strategy, arch, runner, target, build-linux (+2 more)

### Community 122 - "Community 122"
Cohesion: 0.20
Nodes (10): with, body, files, make_latest, merge-multiple, name, path, prerelease (+2 more)

### Community 123 - "Community 123"
Cohesion: 0.20
Nodes (10): strategy, needs, runs-on, strategy, arch, runner, target, build-windows (+2 more)

### Community 124 - "Community 124"
Cohesion: 0.38
Nodes (10): phencord-backdrop, phencord-common, phencord-hook, phencord-installer, phencord-launcher, phencord-loader, phencord-runtime, phencord-sigscan (+2 more)

### Community 125 - "Community 125"
Cohesion: 0.20
Nodes (9): ORIG_BUILD_USER_CAPS, ORIG_CAN_STREAM_CORE, ORIG_CHANNEL_PERMS, ORIG_CUSTOM_THEMES_NITRO, ORIG_EMOJI_CTX_BUILDER, ORIG_EMOJI_DISABLED_REASON, ORIG_GOLIVE_PROMO_GUARD, ORIG_HAS_PREMIUM_FEATURE (+1 more)

### Community 126 - "Community 126"
Cohesion: 0.27
Nodes (4): build_message_preview(), MessagePreview, preview_message_handles_multibyte_utf8_safely_without_ephemeral_flag(), PreviewMessagePlugin

### Community 127 - "Community 127"
Cohesion: 0.22
Nodes (3): silent_message_toggle_flags_auto_disable_and_channel_reset(), SilentMessageTogglePlugin, SilentToggleState

### Community 128 - "Community 128"
Cohesion: 0.20
Nodes (7): crash_handler_handle_crash(), CrashHandlerPlugin, CrashRecoveryAction, AbortCrashLoop, Disabled, Recover, sanitize_crash_error()

### Community 129 - "Community 129"
Cohesion: 0.31
Nodes (3): image_zoom_all_seven_settings_drive_css_and_wheel_math(), ImageZoomPlugin, ImageZoomState

### Community 130 - "Community 130"
Cohesion: 0.31
Nodes (6): BoundedStringMap, FRIEND_NICKNAMES_CACHE, MUTUAL_GDM_INDEX, PIN_DMS_STATE, PRONOUNS_CACHE, REVEALED_SPOILER_IDS

### Community 131 - "Community 131"
Cohesion: 0.31
Nodes (5): detour_create_message_to_value(), detour_edit_message_poll(), detour_json_str_to_value(), detour_sched_message_to_value(), ThreadFlagGuard

### Community 132 - "Community 132"
Cohesion: 0.22
Nodes (9): needs, runs-on, jobs, build-windows, meta, outputs, runs-on, commit (+1 more)

### Community 133 - "Community 133"
Cohesion: 0.22
Nodes (8): jobs, publish, name, permissions, contents, if, needs, runs-on

### Community 134 - "Community 134"
Cohesion: 0.22
Nodes (9): with, files, generate_release_notes, make_latest, merge-multiple, name, path, prerelease (+1 more)

### Community 135 - "Community 135"
Cohesion: 0.28
Nodes (4): clamp_notification_volume_percent(), notification_volume_scalar_from_ctx(), NotificationVolumePlugin, scale_notification_volume()

### Community 136 - "Community 136"
Cohesion: 0.32
Nodes (8): env, env, needs, runs-on, env, PHENCORD_BUILD_CHANNEL, PHENCORD_BUILD_COMMIT, build-macos

### Community 137 - "Community 137"
Cohesion: 0.32
Nodes (8): env, env, needs, runs-on, env, PHENCORD_BUILD_CHANNEL, PHENCORD_BUILD_COMMIT, build-macos

### Community 138 - "Community 138"
Cohesion: 0.32
Nodes (4): fake_profile_nitro_first(), FakeProfileThemesPlugin, profile_theme_semantic_tokens(), rgb_u32_to_color()

### Community 139 - "Community 139"
Cohesion: 0.25
Nodes (8): NarratorEvent, Deafen, Join, Leave, Move, Mute, Undeafen, Unmute

### Community 141 - "Community 141"
Cohesion: 0.29
Nodes (6): concurrency, cancel-in-progress, group, name, permissions, contents

### Community 142 - "Community 142"
Cohesion: 0.29
Nodes (7): on, push, schedule, workflow_dispatch, branches, paths-ignore, cron

### Community 146 - "Community 146"
Cohesion: 0.33
Nodes (6): meta, outputs, runs-on, channel, commit, prerelease

### Community 147 - "Community 147"
Cohesion: 0.40
Nodes (6): add_server_list_element(), server_list_elements(), ServerListElement, ServerListRenderPosition, Above, In

### Community 148 - "Community 148"
Cohesion: 0.33
Nodes (6): BadgePosition, End, Start, badges_for_user(), register_badge(), UserBadge

### Community 150 - "Community 150"
Cohesion: 0.40
Nodes (3): AutoDndWhilePlayingPlugin, normalize_online_status(), resolve_auto_dnd_transition()

## Knowledge Gaps
- **267 isolated node(s):** `CheckUpdates`, `ChooseWallpaperImage`, `ClearWallpaperImage`, `ClosePluginModal`, `CloudDownload` (+262 more)
  These have ≤1 connection - possible missing edges. (Counts symbols only; 730 node(s) total have ≤1 connection when file, concept and rationale nodes are included.)
- **24 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `PluginContext` connect `Community 2` to `Community 0`, `Community 1`, `Community 128`, `Community 129`, `Community 4`, `Community 5`, `Community 6`, `Community 7`, `Community 8`, `Community 3`, `Community 138`, `Community 11`, `Community 135`, `Community 13`, `Community 14`, `Community 15`, `Community 143`, `Community 144`, `Community 145`, `Community 19`, `Community 20`, `Community 149`, `Community 150`, `Community 23`, `Community 152`, `Community 25`, `Community 151`, `Community 154`, `Community 28`, `Community 157`, `Community 156`, `Community 29`, `Community 32`, `Community 34`, `Community 42`, `Community 44`, `Community 45`, `Community 49`, `Community 51`, `Community 55`, `Community 56`, `Community 57`, `Community 58`, `Community 61`, `Community 65`, `Community 66`, `Community 67`, `Community 70`, `Community 75`, `Community 76`, `Community 79`, `Community 80`, `Community 81`, `Community 82`, `Community 84`, `Community 85`, `Community 90`, `Community 92`, `Community 99`, `Community 100`, `Community 101`, `Community 102`, `Community 108`, `Community 110`, `Community 111`, `Community 113`, `Community 114`, `Community 115`, `Community 119`, `Community 126`, `Community 127`?**
  _High betweenness centrality (0.166) - this node is a cross-community bridge._
- **What connects `CheckUpdates`, `ChooseWallpaperImage`, `ClearWallpaperImage` to the rest of the system?**
  _267 weakly-connected nodes found - possible missing edges._
- **Should `Community 0` be split into smaller, more focused modules?**
  _Cohesion score 0.025225418634607127 - nodes in this community are weakly interconnected._
- **Why does `PluginSpec` connect `Community 5` to `Community 128`, `Community 1`, `Community 2`, `Community 129`, `Community 4`, `Community 3`, `Community 6`, `Community 7`, `Community 8`, `Community 135`, `Community 138`, `Community 11`, `Community 12`, `Community 13`, `Community 14`, `Community 15`, `Community 143`, `Community 144`, `Community 145`, `Community 19`, `Community 20`, `Community 149`, `Community 150`, `Community 23`, `Community 152`, `Community 25`, `Community 151`, `Community 154`, `Community 28`, `Community 157`, `Community 156`, `Community 29`, `Community 32`, `Community 34`, `Community 42`, `Community 44`, `Community 49`, `Community 51`, `Community 55`, `Community 56`, `Community 57`, `Community 58`, `Community 65`, `Community 67`, `Community 70`, `Community 76`, `Community 79`, `Community 80`, `Community 81`, `Community 82`, `Community 84`, `Community 85`, `Community 87`, `Community 90`, `Community 99`, `Community 100`, `Community 101`, `Community 102`, `Community 108`, `Community 110`, `Community 111`, `Community 113`, `Community 114`, `Community 115`, `Community 119`, `Community 126`, `Community 127`?**
  _High betweenness centrality (0.148) - this node is a cross-community bridge._
- **Should `Community 1` be split into smaller, more focused modules?**
  _Cohesion score 0.02363834422657952 - nodes in this community are weakly interconnected._
- **Why does `PhencordConfig` connect `Community 0` to `Community 1`, `Community 2`, `Community 3`, `Community 4`, `Community 5`, `Community 6`, `Community 8`, `Community 12`, `Community 13`, `Community 14`, `Community 15`, `Community 20`, `Community 25`, `Community 26`, `Community 39`, `Community 40`, `Community 47`, `Community 51`, `Community 52`, `Community 53`, `Community 62`, `Community 68`, `Community 70`, `Community 72`, `Community 87`, `Community 88`, `Community 98`, `Community 104`, `Community 113`?**
  _High betweenness centrality (0.108) - this node is a cross-community bridge._
- **Should `Community 2` be split into smaller, more focused modules?**
  _Cohesion score 0.022286821705426358 - nodes in this community are weakly interconnected._