//! Native UI/UX rendering plugins (M–V) ported from Vencord into Phencord.
//!
//! Includes all 16 plugins from the `ui_rendering_b` batch:
//! `mutualGroupDMs`, `noMosaic`, `noOnboardingDelay`, `overrideForumDefaults`, `pinDms`,
//! `platformIndicators`, `replyTimestamp`, `revealAllSpoilers`, `serverListIndicators`,
//! `showAllMessageButtons`, `showConnections`, `showMeYourName`, `unlockedAvatarZoom`,
//! `userMessagesPronouns`, `vencordToolbox`, and `viewIcons`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{LazyLock, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::plugins::api::{
    mutate_json_content, snowflake_timestamp_ms, transform_outside_code, HookCaps, NativePlugin,
    PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// ---------------------------------------------------------------------------
// Shared Setting & JSON Helpers
// ---------------------------------------------------------------------------

/// Reads a `Select` setting value accepting either string or integer JSON values.
fn setting_select_value(ctx: &PluginContext<'_>, key: &str) -> String {
    if let Some(val) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get(key))
    {
        if let Some(s) = val.as_str() {
            return s.to_owned();
        }
        if let Some(i) = val.as_i64() {
            return i.to_string();
        }
        if let Some(u) = val.as_u64() {
            return u.to_string();
        }
        if let Some(f) = val.as_f64() {
            return f.to_string();
        }
    }
    ctx.str(key).to_owned()
}

/// Reads a boolean setting, optionally checking an alias key before falling back to the schema default.
fn setting_bool_with_alias(ctx: &PluginContext<'_>, key: &str, alias: &str) -> bool {
    if let Some(map) = ctx.config.plugin_settings.get(ctx.spec.id) {
        if let Some(v) = map.get(key).and_then(Value::as_bool) {
            return v;
        }
        if let Some(v) = map.get(alias).and_then(Value::as_bool) {
            return v;
        }
    }
    ctx.bool(key)
}

fn non_empty_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_escaped(bytes: &[u8], idx: usize) -> bool {
    let mut backslashes = 0usize;
    let mut k = idx;
    while k > 0 && bytes[k - 1] == b'\\' {
        backslashes += 1;
        k -= 1;
    }
    backslashes % 2 == 1
}

/// Formats UTC epoch milliseconds into `(year, month, day, hour, minute, second)`.
fn utc_components_from_ms(ms: u64) -> (i64, u32, u32, u32, u32, u32) {
    let total_secs = ms / 1_000;
    let days = (total_secs / 86_400) as i64;
    let secs_of_day = (total_secs % 86_400) as u32;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's Gregorian civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(month <= 2);

    (year, month, day, hour, minute, second)
}

fn format_iso8601_utc(ms: u64) -> String {
    let (y, mo, d, h, mi, s) = utc_components_from_ms(ms);
    let millis = ms % 1_000;
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
}

const MAX_CACHE_ENTRIES: usize = 4096;
const MAX_MUTUAL_GDM_TOTAL_EDGES: usize = 8192;
const MAX_GDM_CHANNEL_NAME_CHARS: usize = 128;
const MAX_PIN_DM_USERS: usize = 64;
const MAX_PIN_DM_CATEGORIES_PER_USER: usize = 64;
const MAX_PIN_DM_CHANNELS_PER_CATEGORY: usize = 256;
const MAX_PIN_DM_NAME_CHARS: usize = 128;
const MAX_FRIEND_NICK_CHARS: usize = 64;
const MAX_PRONOUNS_CHARS: usize = 64;
const MAX_ID_LEN: usize = 64;

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let truncated: String = iter.by_ref().take(max_chars).collect();
    truncated
}

/// Bounded map with insertion-order FIFO eviction (avoids lexicographical snowflake eviction).
#[derive(Clone, Debug, Default)]
struct BoundedStringMap {
    entries: BTreeMap<String, String>,
    order: VecDeque<String>,
}

impl BoundedStringMap {
    #[allow(dead_code)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[allow(dead_code)]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get(&self, key: &str) -> Option<&String> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, val: String, max_entries: usize) -> bool {
        if let Some(existing) = self.entries.get_mut(&key) {
            if *existing == val {
                return false;
            }
            *existing = val;
            return true;
        }
        while self.entries.len() >= max_entries {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.entries.remove(&oldest);
                }
                None => {
                    if self.entries.pop_first().is_none() {
                        break;
                    }
                }
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, val);
        true
    }

    #[allow(dead_code)]
    fn remove(&mut self, key: &str) -> Option<String> {
        let removed = self.entries.remove(key);
        if removed.is_some() {
            self.order.retain(|k| k != key);
        }
        removed
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

/// Evicts oldest timestamp entries until `map.len() < max_entries` before inserting `key`.
fn cap_timestamp_map_before_insert(map: &mut BTreeMap<String, u64>, key: &str, max_entries: usize) {
    if !map.contains_key(key) {
        while map.len() >= max_entries {
            let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, &ts)| ts)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
    }
}

/// Extracts `(YYYY-MM-DD, HH:MM)` from an ISO-8601 timestamp string such as `2026-04-12T15:30:45+00:00`.
fn parse_iso_date_hm(ts: &str) -> Option<(String, String)> {
    let trimmed = ts.trim();
    let (date_part, time_part) = trimmed.split_once('T').or_else(|| trimmed.split_once(' '))?;
    let date = date_part.get(..10)?;
    let hm = time_part.get(..5)?;
    if !date.is_ascii() || !hm.is_ascii() {
        return None;
    }
    if date.as_bytes().get(4) == Some(&b'-')
        && date.as_bytes().get(7) == Some(&b'-')
        && hm.as_bytes().get(2) == Some(&b':')
    {
        Some((date.to_owned(), hm.to_owned()))
    } else {
        None
    }
}

// ===========================================================================
// 1. MutualGroupDMs (`mutualGroupDMs`)
// ===========================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct MutualGroupDmIndex {
    /// `user_id` -> set of Group DM `channel_id`s they share with the local user.
    by_user: BTreeMap<String, BTreeSet<String>>,
    /// `channel_id` -> human-readable group title (if known).
    channel_names: BTreeMap<String, String>,
    /// FIFO insertion queue of `(user_id, channel_id)` edges enforcing `MAX_MUTUAL_GDM_TOTAL_EDGES`.
    #[serde(skip)]
    edge_order: VecDeque<(String, String)>,
    /// FIFO insertion queue of `channel_id` keys enforcing `channel_names` cap.
    #[serde(skip)]
    channel_name_order: VecDeque<String>,
}

impl MutualGroupDmIndex {
    #[allow(dead_code)]
    fn total_edges(&self) -> usize {
        self.edge_order.len()
    }

    fn evict_oldest_edge(&mut self) -> bool {
        while let Some((old_uid, old_cid)) = self.edge_order.pop_front() {
            if let Some(chans) = self.by_user.get_mut(&old_uid) {
                if chans.remove(&old_cid) {
                    if chans.is_empty() {
                        self.by_user.remove(&old_uid);
                    }
                    return true;
                }
            }
        }
        false
    }

    fn insert_edge(&mut self, uid: &str, channel_id: &str) -> bool {
        if self
            .by_user
            .get(uid)
            .is_some_and(|set| set.contains(channel_id))
        {
            return false;
        }
        while self.edge_order.len() >= MAX_MUTUAL_GDM_TOTAL_EDGES {
            if !self.evict_oldest_edge() {
                break;
            }
        }
        if !self.by_user.contains_key(uid) {
            while self.by_user.len() >= MAX_CACHE_ENTRIES {
                if !self.evict_oldest_edge() {
                    break;
                }
            }
        }
        self.by_user
            .entry(uid.to_owned())
            .or_default()
            .insert(channel_id.to_owned());
        self.edge_order
            .push_back((uid.to_owned(), channel_id.to_owned()));
        true
    }

    fn insert_channel_name(&mut self, channel_id: &str, title: &str) -> bool {
        let capped = truncate_chars(title, MAX_GDM_CHANNEL_NAME_CHARS);
        if capped.is_empty() {
            return false;
        }
        if let Some(existing) = self.channel_names.get_mut(channel_id) {
            if *existing == capped {
                return false;
            }
            *existing = capped;
            return true;
        }
        while self.channel_names.len() >= MAX_CACHE_ENTRIES {
            match self.channel_name_order.pop_front() {
                Some(oldest) => {
                    self.channel_names.remove(&oldest);
                }
                None => {
                    if self.channel_names.pop_first().is_none() {
                        break;
                    }
                }
            }
        }
        self.channel_name_order.push_back(channel_id.to_owned());
        self.channel_names.insert(channel_id.to_owned(), capped);
        true
    }

    fn clear(&mut self) {
        self.by_user.clear();
        self.channel_names.clear();
        self.edge_order.clear();
        self.channel_name_order.clear();
    }
}

static MUTUAL_GDM_INDEX: LazyLock<RwLock<MutualGroupDmIndex>> =
    LazyLock::new(|| RwLock::new(MutualGroupDmIndex::default()));

fn record_group_dm_channel_in_memory(
    channel_id: &str,
    name: Option<&str>,
    participant_ids: &[&str],
) -> bool {
    if channel_id.is_empty() || channel_id.len() > MAX_ID_LEN {
        return false;
    }
    let mut changed = false;
    let mut idx = MUTUAL_GDM_INDEX
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(title) = name.filter(|s| !s.is_empty()) {
        if idx.insert_channel_name(channel_id, title) {
            changed = true;
        }
    }
    for &uid in participant_ids {
        if !uid.is_empty() && uid.len() <= MAX_ID_LEN && idx.insert_edge(uid, channel_id) {
            changed = true;
        }
    }
    changed
}

/// Records participants observed in a Group DM channel for profile mutual-GDM queries.
#[allow(dead_code)]
pub fn record_group_dm_channel(
    channel_id: &str,
    name: Option<&str>,
    participant_ids: &[&str],
) -> Option<Value> {
    if !record_group_dm_channel_in_memory(channel_id, name, participant_ids) {
        return None;
    }
    let idx = MUTUAL_GDM_INDEX
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    serde_json::to_value(&*idx).ok()
}

/// Returns sorted mutual Group DM channel IDs recorded for `user_id`.
#[allow(dead_code)]
pub fn mutual_group_dms_for_user(user_id: &str) -> Vec<String> {
    let idx = MUTUAL_GDM_INDEX
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    idx.by_user
        .get(user_id)
        .map(|set| set.iter().cloned().collect())
        .unwrap_or_default()
}

pub struct MutualGroupDmsPlugin;

pub const MUTUAL_GROUP_DMS_SPEC: PluginSpec = PluginSpec {
    id: "mutualGroupDMs",
    name: "MutualGroupDMs",
    description: "Shows mutual group dms in profiles",
    authors: &["aerosstube"],
    tags: &["Friends", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::DYNAMIC_THEME.0 | HookCaps::INCOMING_MESSAGE.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: &[],
};

impl NativePlugin for MutualGroupDmsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MUTUAL_GROUP_DMS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        // Keep Group DM participant relationships strictly RAM-only (no private DM social graph on disk).
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        MUTUAL_GDM_INDEX
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --phencord-mutual-gdms-enabled: 1; }\n\
             .vc-mutual-gdms-list { display: flex; flex-direction: column; gap: 6px; padding: 8px 12px; }\n\
             .vc-mutual-gdms-row { display: flex; align-items: center; gap: 10px; padding: 6px 8px; border-radius: 6px; cursor: pointer; }\n\
             .vc-mutual-gdms-row:hover { background-color: var(--background-modifier-hover); }\n\
             .vc-mutual-gdms-icon { width: 32px; height: 32px; border-radius: 50%; object-fit: cover; }\n\
             .vc-mutual-gdms-name { font-weight: 500; color: var(--header-primary); }\n"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        // Track Group DM participants (channel_type == 3, or non-guild messages carrying recipients).
        let is_non_guild = msg.get("guild_id").is_none_or(Value::is_null);
        if !is_non_guild {
            return false;
        }
        let Some(channel_id) = non_empty_str(msg, "channel_id") else {
            return false;
        };
        let is_group_dm = msg.get("channel_type").and_then(Value::as_u64) == Some(3)
            || msg
                .get("recipients")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.len() >= 2);
        if !is_group_dm {
            return false;
        }

        let mut participants: Vec<String> = Vec::new();
        if let Some(uid) = msg.get("author").and_then(|a| non_empty_str(a, "id")) {
            participants.push(uid.to_owned());
        }
        if let Some(recs) = msg.get("recipients").and_then(Value::as_array) {
            for r in recs {
                if let Some(uid) = non_empty_str(r, "id") {
                    participants.push(uid.to_owned());
                }
            }
        }
        if participants.is_empty() {
            return false;
        }

        let channel_name = non_empty_str(msg, "channel_name");
        let refs: Vec<&str> = participants.iter().map(String::as_str).collect();
        // Update bounded RAM-only index; cleared in `on_disable()`.
        let _ = record_group_dm_channel_in_memory(channel_id, channel_name, &refs);
        false
    }
}

// ===========================================================================
// 2. NoMosaic (`noMosaic`)
// ===========================================================================

pub struct NoMosaicPlugin;

const NO_MOSAIC_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "inlineVideo",
    label: "Inline Video",
    description: "Play videos without carousel modal",
    kind: SettingKind::Bool { default: true },
    requires_restart: true,
}];

pub const NO_MOSAIC_SPEC: PluginSpec = PluginSpec {
    id: "noMosaic",
    name: "NoMosaic",
    description: "Removes Discord image mosaic",
    authors: &["aerosstube"],
    tags: &["Media", "Appearance", "Chat"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: NO_MOSAIC_SETTINGS,
};

impl NativePlugin for NoMosaicPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_MOSAIC_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let inline_video = ctx.bool("inlineVideo");
        let inline_flag = u8::from(inline_video);
        let video_rule = if inline_video {
            "[class*=\"mediaAttachmentsContainer\"] video, [class*=\"inlineMediaEmbed\"] video { display: block; max-width: 550px; max-height: 400px; width: auto !important; height: auto !important; object-fit: contain !important; }\n"
        } else {
            "[class*=\"mediaAttachmentsContainer\"] [class*=\"videoContainer\"] { cursor: pointer; }\n"
        };
        Some(format!(
            ":root {{ --phencord-no-mosaic: 1; --phencord-no-mosaic-inline-video: {inline_flag}; }}\n\
             [class*=\"mediaAttachmentsContainer\"] [class*=\"oneByOneGrid\"],\n\
             [class*=\"mediaAttachmentsContainer\"] [class*=\"twoByTwoGrid\"],\n\
             [class*=\"mediaAttachmentsContainer\"] [class*=\"threeByThreeGrid\"],\n\
             [class*=\"mediaAttachmentsContainer\"] [class*=\"imageGrid\"] {{\n\
               display: flex !important;\n\
               flex-direction: column !important;\n\
               gap: 8px !important;\n\
               grid-template-columns: none !important;\n\
               max-width: 550px !important;\n\
             }}\n\
             [class*=\"mediaAttachmentsContainer\"] [class*=\"imageWrapper\"],\n\
             [class*=\"mediaAttachmentsContainer\"] [class*=\"mosaicItem\"] {{\n\
               width: auto !important;\n\
               height: auto !important;\n\
               max-width: 550px !important;\n\
               aspect-ratio: auto !important;\n\
               overflow: visible !important;\n\
             }}\n\
             [class*=\"mediaAttachmentsContainer\"] img {{\n\
               object-fit: contain !important;\n\
               width: auto !important;\n\
               height: auto !important;\n\
               max-height: 350px !important;\n\
             }}\n\
             {video_rule}"
        ))
    }
}

// ===========================================================================
// 3. NoOnboardingDelay (`noOnboardingDelay`)
// ===========================================================================

/// Returns the effective onboarding transition delay in milliseconds (`0` when active).
pub fn onboarding_delay_ms(plugin_enabled: bool) -> u64 {
    if plugin_enabled { 0 } else { 3_000 }
}

pub struct NoOnboardingDelayPlugin;

pub const NO_ONBOARDING_DELAY_SPEC: PluginSpec = PluginSpec {
    id: "noOnboardingDelay",
    name: "NoOnboardingDelay",
    description: "Skips the slow and annoying onboarding delay",
    authors: &["aerosstube"],
    tags: &["Utility", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for NoOnboardingDelayPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_ONBOARDING_DELAY_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        let delay = onboarding_delay_ms(true);
        Some(format!(
            ":root {{ --phencord-onboarding-delay: {delay}ms; }}\n\
             [class*=\"onboarding\"],\n\
             [class*=\"onboarding\"] *,\n\
             [class*=\"promptContent\"],\n\
             [class*=\"welcomeScreen\"] {{\n\
               animation-delay: 0ms !important;\n\
               animation-duration: 0ms !important;\n\
               transition-delay: 0ms !important;\n\
               transition-duration: 0ms !important;\n\
             }}\n"
        ))
    }
}

// ===========================================================================
// 4. OverrideForumDefaults (`overrideForumDefaults`)
// ===========================================================================

const FORUM_LAYOUT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "List",
        value: "1",
    },
    SelectChoice {
        label: "Gallery",
        value: "2",
    },
];

const FORUM_SORT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Recently Active",
        value: "0",
    },
    SelectChoice {
        label: "Date Posted",
        value: "1",
    },
];

const OVERRIDE_FORUM_DEFAULTS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "defaultLayout",
        label: "Default Layout",
        description: "Which layout to use as default",
        kind: SettingKind::Select {
            default: "1",
            options: FORUM_LAYOUT_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "defaultSortOrder",
        label: "Default Sort Order",
        description: "Which sort order to use as default",
        kind: SettingKind::Select {
            default: "0",
            options: FORUM_SORT_OPTIONS,
        },
        requires_restart: false,
    },
];

/// Resolves `(layout, sort_order)` for a forum channel, keeping any explicit per-channel choice.
pub fn resolve_forum_defaults(
    channel_layout: Option<u8>,
    channel_sort: Option<u8>,
    default_layout: u8,
    default_sort: u8,
) -> (u8, u8) {
    let layout = match channel_layout {
        Some(v) if v == 1 || v == 2 => v,
        _ => if default_layout == 2 { 2 } else { 1 },
    };
    let sort = match channel_sort {
        Some(v) if v <= 1 => v,
        _ => if default_sort == 1 { 1 } else { 0 },
    };
    (layout, sort)
}

pub struct OverrideForumDefaultsPlugin;

pub const OVERRIDE_FORUM_DEFAULTS_SPEC: PluginSpec = PluginSpec {
    id: "overrideForumDefaults",
    name: "OverrideForumDefaults",
    description: "Allows you to override default forum layout/sort order. you can still change it on a per-channel basis",
    authors: &["aerosstube"],
    tags: &["Servers", "Organisation", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: OVERRIDE_FORUM_DEFAULTS_SETTINGS,
};

impl NativePlugin for OverrideForumDefaultsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &OVERRIDE_FORUM_DEFAULTS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let layout_raw = setting_select_value(ctx, "defaultLayout");
        let sort_raw = setting_select_value(ctx, "defaultSortOrder");
        let (layout, sort) = resolve_forum_defaults(
            None,
            None,
            layout_raw.parse::<u8>().unwrap_or(1),
            sort_raw.parse::<u8>().unwrap_or(0),
        );
        let layout_name = if layout == 2 { "gallery" } else { "list" };
        let sort_name = if sort == 1 {
            "date-posted"
        } else {
            "recently-active"
        };
        let grid_rule = if layout == 2 {
            "[class*=\"forumOrHome\"] [class*=\"list\"] { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 12px; }\n"
        } else {
            "[class*=\"forumOrHome\"] [class*=\"list\"] { display: flex; flex-direction: column; gap: 8px; }\n"
        };
        Some(format!(
            ":root {{\n\
               --phencord-forum-default-layout: {layout};\n\
               --phencord-forum-default-layout-name: \"{layout_name}\";\n\
               --phencord-forum-default-sort-order: {sort};\n\
               --phencord-forum-default-sort-name: \"{sort_name}\";\n\
             }}\n\
             {grid_rule}"
        ))
    }
}

// ===========================================================================
// 5. PinDMs (`pinDms`)
// ===========================================================================

const PIN_ORDER_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Most recent message",
        value: "0",
    },
    SelectChoice {
        label: "Custom (right click channels to reorder)",
        value: "1",
    },
];

const PIN_DMS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "pinOrder",
        label: "Pin Order",
        description: "Which order should pinned DMs be displayed in?",
        kind: SettingKind::Select {
            default: "0",
            options: PIN_ORDER_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "canCollapseDmSection",
        label: "Can Collapse DM Section",
        description: "Allow uncategorised DMs section to be collapsable",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "dmSectionCollapsed",
        label: "DM Section Collapsed",
        description: "Collapse DM section",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "userBasedCategoryList",
        label: "User Based Category List",
        description: "",
        kind: SettingKind::String {
            default: "{}",
            placeholder: "{}",
        },
        requires_restart: false,
    },
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PinDmCategory {
    pub id: String,
    pub name: String,
    pub color: u32,
    pub collapsed: bool,
    #[serde(alias = "ids")]
    pub channels: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PinDmsStore {
    /// `0` = Most recent message, `1` = Custom order.
    pub pin_order: u8,
    pub can_collapse_dm_section: bool,
    pub dm_section_collapsed: bool,
    /// `user_id` -> ordered list of pinned DM categories.
    pub user_categories: BTreeMap<String, Vec<PinDmCategory>>,
    /// `channel_id` -> last message UTC timestamp in ms (used when `pin_order == 0`).
    pub last_message_ts: BTreeMap<String, u64>,
}

impl PinDmsStore {
    fn enforce_caps(&mut self) {
        while self.user_categories.len() > MAX_PIN_DM_USERS {
            if self.user_categories.pop_last().is_none() {
                break;
            }
        }
        for cats in self.user_categories.values_mut() {
            cats.truncate(MAX_PIN_DM_CATEGORIES_PER_USER);
            for cat in cats.iter_mut() {
                cat.id = truncate_chars(&cat.id, MAX_ID_LEN);
                cat.name = truncate_chars(&cat.name, MAX_PIN_DM_NAME_CHARS);
                cat.channels.truncate(MAX_PIN_DM_CHANNELS_PER_CATEGORY);
                for ch in &mut cat.channels {
                    if ch.len() > MAX_ID_LEN {
                        *ch = truncate_chars(ch, MAX_ID_LEN);
                    }
                }
            }
        }
        while self.last_message_ts.len() > MAX_CACHE_ENTRIES {
            let Some(oldest_key) = self
                .last_message_ts
                .iter()
                .min_by_key(|(_, &ts)| ts)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.last_message_ts.remove(&oldest_key);
        }
    }

    pub fn from_value(val: &Value) -> Self {
        let mut store: Self = serde_json::from_value(val.clone()).unwrap_or_default();
        store.enforce_caps();
        store
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }

    /// Applies all 4 settings from `ctx` into this store without touching disk (safe under locks).
    fn sync_from_context_in_memory(&mut self, ctx: &PluginContext<'_>) {
        let order_raw = setting_select_value(ctx, "pinOrder");
        self.pin_order = if order_raw == "1" { 1 } else { 0 };
        self.can_collapse_dm_section = ctx.bool("canCollapseDmSection");
        self.dm_section_collapsed =
            setting_bool_with_alias(ctx, "dmSectionCollapsed", "dmSectioncollapsed");

        // Parse `userBasedCategoryList` from either a JSON object or a JSON-encoded string.
        let parsed_categories: Option<BTreeMap<String, Vec<PinDmCategory>>> = ctx
            .config
            .plugin_settings
            .get(ctx.spec.id)
            .and_then(|m| m.get("userBasedCategoryList"))
            .and_then(|v| match v {
                Value::Object(_) => serde_json::from_value(v.clone()).ok(),
                Value::String(s) => serde_json::from_str(s).ok(),
                _ => None,
            })
            .or_else(|| {
                let raw = ctx.str("userBasedCategoryList");
                serde_json::from_str(raw).ok()
            });

        if let Some(cats) = parsed_categories {
            if !cats.is_empty() {
                for (uid, list) in cats {
                    for cat in list {
                        self.upsert_category(&uid, cat);
                    }
                }
            }
        }
        self.enforce_caps();
    }

    /// Synchronizes all 4 settings from `ctx` into this store and persists via `ctx.save_store()`.
    /// Callers holding `PIN_DMS_STATE` MUST call `sync_from_context_in_memory` and drop the lock first.
    #[allow(dead_code)]
    pub fn sync_from_context(&mut self, ctx: &PluginContext<'_>) {
        self.sync_from_context_in_memory(ctx);
        ctx.save_store(&self.to_value());
    }

    pub fn upsert_category(&mut self, user_id: &str, mut category: PinDmCategory) {
        if user_id.is_empty() || user_id.len() > MAX_ID_LEN {
            return;
        }
        if !self.user_categories.contains_key(user_id)
            && self.user_categories.len() >= MAX_PIN_DM_USERS
        {
            return;
        }
        category.id = truncate_chars(&category.id, MAX_ID_LEN);
        category.name = truncate_chars(&category.name, MAX_PIN_DM_NAME_CHARS);
        category.channels.truncate(MAX_PIN_DM_CHANNELS_PER_CATEGORY);
        let list = self.user_categories.entry(user_id.to_owned()).or_default();
        if let Some(existing) = list.iter_mut().find(|c| c.id == category.id) {
            *existing = category;
        } else if list.len() < MAX_PIN_DM_CATEGORIES_PER_USER {
            list.push(category);
        }
    }

    #[allow(dead_code)]
    pub fn pin_channel(&mut self, user_id: &str, category_id: &str, channel_id: &str) -> bool {
        if channel_id.is_empty() || channel_id.len() > MAX_ID_LEN {
            return false;
        }
        let Some(list) = self.user_categories.get_mut(user_id) else {
            return false;
        };
        let Some(cat) = list.iter_mut().find(|c| c.id == category_id) else {
            return false;
        };
        if cat.channels.len() >= MAX_PIN_DM_CHANNELS_PER_CATEGORY
            || cat.channels.iter().any(|c| c == channel_id)
        {
            return false;
        }
        cat.channels.push(channel_id.to_owned());
        true
    }

    #[allow(dead_code)]
    pub fn unpin_channel(&mut self, user_id: &str, channel_id: &str) -> bool {
        let Some(list) = self.user_categories.get_mut(user_id) else {
            return false;
        };
        let mut removed = false;
        for cat in list.iter_mut() {
            let before = cat.channels.len();
            cat.channels.retain(|c| c != channel_id);
            if cat.channels.len() != before {
                removed = true;
            }
        }
        removed
    }

    #[allow(dead_code)]
    pub fn reorder_channel(
        &mut self,
        user_id: &str,
        category_id: &str,
        channel_id: &str,
        new_index: usize,
    ) -> bool {
        let Some(list) = self.user_categories.get_mut(user_id) else {
            return false;
        };
        let Some(cat) = list.iter_mut().find(|c| c.id == category_id) else {
            return false;
        };
        let Some(pos) = cat.channels.iter().position(|c| c == channel_id) else {
            return false;
        };
        let item = cat.channels.remove(pos);
        let dest = new_index.min(cat.channels.len());
        cat.channels.insert(dest, item);
        true
    }

    pub fn record_channel_activity(&mut self, channel_id: &str, ts_ms: u64) -> bool {
        let is_pinned = self
            .user_categories
            .values()
            .flat_map(|cats| cats.iter())
            .any(|cat| cat.channels.iter().any(|c| c == channel_id));
        if !is_pinned {
            return false;
        }
        let prev = self.last_message_ts.get(channel_id).copied().unwrap_or(0);
        if ts_ms > prev {
            cap_timestamp_map_before_insert(&mut self.last_message_ts, channel_id, MAX_CACHE_ENTRIES);
            self.last_message_ts.insert(channel_id.to_owned(), ts_ms);
            true
        } else {
            false
        }
    }

    /// Returns pinned channel IDs in `category_id`, ordered according to `self.pin_order`.
    pub fn ordered_channels(&self, user_id: &str, category_id: &str) -> Vec<String> {
        let Some(cat) = self
            .user_categories
            .get(user_id)
            .and_then(|cats| cats.iter().find(|c| c.id == category_id))
        else {
            return Vec::new();
        };

        if self.pin_order == 1 {
            return cat.channels.clone();
        }

        let mut indexed: Vec<(usize, &String)> = cat.channels.iter().enumerate().collect();
        indexed.sort_by(|(idx_a, ch_a), (idx_b, ch_b)| {
            let ts_a = self.last_message_ts.get(*ch_a).copied().unwrap_or(0);
            let ts_b = self.last_message_ts.get(*ch_b).copied().unwrap_or(0);
            ts_b.cmp(&ts_a).then_with(|| idx_a.cmp(idx_b))
        });
        indexed.into_iter().map(|(_, ch)| ch.clone()).collect()
    }
}

static PIN_DMS_STATE: LazyLock<RwLock<PinDmsStore>> =
    LazyLock::new(|| RwLock::new(PinDmsStore::default()));

/// Returns a snapshot of the live in-memory `PinDmsStore`.
pub fn pin_dms_snapshot() -> PinDmsStore {
    PIN_DMS_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

pub struct PinDmsPlugin;

pub const PIN_DMS_SPEC: PluginSpec = PluginSpec {
    id: "pinDms",
    name: "PinDMs",
    description: "Allows you to pin private channels to the top of your DM list. To pin/unpin or re-order pins, right click DMs",
    authors: &["aerosstube"],
    tags: &["Friends", "Organisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: PIN_DMS_SETTINGS,
};

impl NativePlugin for PinDmsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PIN_DMS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let loaded = PinDmsStore::from_value(&ctx.load_store());
        let snapshot = {
            let mut st = PIN_DMS_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            if !loaded.user_categories.is_empty() || !loaded.last_message_ts.is_empty() {
                *st = loaded;
            }
            st.sync_from_context_in_memory(ctx);
            st.to_value()
        };
        ctx.save_store(&snapshot);
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let snapshot = {
            let mut st = PIN_DMS_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.sync_from_context_in_memory(ctx);
            st.to_value()
        };
        ctx.save_store(&snapshot);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        let snapshot = {
            let mut st = PIN_DMS_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let val = if !st.user_categories.is_empty() || !st.last_message_ts.is_empty() {
                Some(st.to_value())
            } else {
                None
            };
            *st = PinDmsStore::default();
            val
        };
        if let Some(val) = snapshot {
            ctx.save_store(&val);
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let order = if setting_select_value(ctx, "pinOrder") == "1" {
            1
        } else {
            0
        };
        let can_collapse = ctx.bool("canCollapseDmSection");
        let collapsed = setting_bool_with_alias(ctx, "dmSectionCollapsed", "dmSectioncollapsed");

        let collapse_header_rule = if can_collapse {
            ".vc-pindms-dm-header { cursor: pointer; user-select: none; }\n\
             .vc-pindms-collapse-icon { display: inline-flex; transition: transform 150ms ease; }\n"
        } else {
            ".vc-pindms-collapse-icon { display: none; }\n"
        };
        let collapsed_list_rule = if collapsed {
            ".vc-pindms-uncategorised-list { display: none !important; }\n\
             .vc-pindms-collapse-icon { transform: rotate(-90deg); }\n"
        } else {
            ".vc-pindms-uncategorised-list { display: block; }\n"
        };

        let snapshot = pin_dms_snapshot();
        let pinned_total: usize = snapshot
            .user_categories
            .iter()
            .flat_map(|(uid, cats)| {
                cats.iter()
                    .map(|cat| snapshot.ordered_channels(uid, &cat.id).len())
            })
            .sum();

        Some(format!(
            ":root {{\n\
               --phencord-pindms-order: {order};\n\
               --phencord-pindms-can-collapse: {};\n\
               --phencord-pindms-collapsed: {};\n\
               --phencord-pindms-pinned-count: {pinned_total};\n\
             }}\n\
             .vc-pindms-section-container {{ padding: 4px 8px; }}\n\
             {collapse_header_rule}\
             {collapsed_list_rule}",
            u8::from(can_collapse),
            u8::from(collapsed),
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        if msg.get("guild_id").is_some_and(|v| !v.is_null()) {
            return false;
        }
        let Some(channel_id) = non_empty_str(msg, "channel_id") else {
            return false;
        };
        let Some(ts_ms) = non_empty_str(msg, "id").and_then(snowflake_timestamp_ms) else {
            return false;
        };
        // Update bounded in-memory activity cache only; persisted in `on_disable()` to avoid
        // synchronous disk writes on Discord's message parser thread.
        let mut st = PIN_DMS_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.record_channel_activity(channel_id, ts_ms);
        false
    }
}

// ===========================================================================
// 6. PlatformIndicators (`platformIndicators`)
// ===========================================================================

const PLATFORM_INDICATORS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "list",
        label: "List",
        description: "Show indicators in the member list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "badges",
        label: "Badges",
        description: "Show indicators in user profiles, as badges",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "messages",
        label: "Messages",
        description: "Show indicators inside messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "colorMobileIndicator",
        label: "Color Mobile Indicator",
        description: "Whether to make the mobile indicator match the color of the user status.",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

/// Returns the CSS color value for a mobile indicator given Discord presence `status`.
pub fn platform_indicator_color(status: &str, color_mobile: bool) -> &'static str {
    if !color_mobile {
        return "var(--status-positive, #23a55a)";
    }
    match status {
        "online" => "var(--status-positive, #23a55a)",
        "idle" => "var(--status-warning, #f0b232)",
        "dnd" => "var(--status-danger, #f23f43)",
        _ => "var(--interactive-muted, #80848e)",
    }
}

pub struct PlatformIndicatorsPlugin;

pub const PLATFORM_INDICATORS_SPEC: PluginSpec = PluginSpec {
    id: "platformIndicators",
    name: "PlatformIndicators",
    description: "Adds platform indicators (Desktop, Mobile, Web...) to users",
    authors: &["aerosstube"],
    tags: &["Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/messageDecorations", "_api/memberListDecorators"],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: PLATFORM_INDICATORS_SETTINGS,
};

impl NativePlugin for PlatformIndicatorsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PLATFORM_INDICATORS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_list = ctx.bool("list");
        let show_badges = ctx.bool("badges");
        let show_messages = ctx.bool("messages");
        let color_mobile = ctx.bool("colorMobileIndicator");

        let list_disp = if show_list { "inline-flex" } else { "none" };
        let badge_disp = if show_badges { "inline-flex" } else { "none" };
        let msg_disp = if show_messages { "inline-flex" } else { "none" };
        let mobile_idle = platform_indicator_color("idle", color_mobile);
        let mobile_dnd = platform_indicator_color("dnd", color_mobile);

        Some(format!(
            ":root {{\n\
               --phencord-platform-list: {};\n\
               --phencord-platform-badges: {};\n\
               --phencord-platform-messages: {};\n\
               --phencord-platform-color-mobile: {};\n\
             }}\n\
             .vc-platform-indicator {{ align-items: center; gap: 3px; margin-left: 4px; }}\n\
             .vc-platform-indicator-list {{ display: {list_disp} !important; }}\n\
             .vc-platform-indicator-badge {{ display: {badge_disp} !important; }}\n\
             .vc-platform-indicator-message {{ display: {msg_disp} !important; }}\n\
             .vc-platform-indicator-mobile[data-status=\"idle\"] {{ color: {mobile_idle}; }}\n\
             .vc-platform-indicator-mobile[data-status=\"dnd\"] {{ color: {mobile_dnd}; }}\n",
            u8::from(show_list),
            u8::from(show_badges),
            u8::from(show_messages),
            u8::from(color_mobile),
        ))
    }
}

// ===========================================================================
// 7. ReplyTimestamp (`replyTimestamp`)
// ===========================================================================

fn resolve_message_timestamp(msg: &Value) -> Option<(Option<u64>, String, String)> {
    let ts_ms = non_empty_str(msg, "id").and_then(snowflake_timestamp_ms);
    if let Some(iso) = non_empty_str(msg, "timestamp") {
        if let Some((date, hm)) = parse_iso_date_hm(iso) {
            return Some((ts_ms, date, hm));
        }
    }
    let ms = ts_ms?;
    let (y, mo, d, h, mi, _) = utc_components_from_ms(ms);
    Some((Some(ms), format!("{y:04}-{mo:02}-{d:02}"), format!("{h:02}:{mi:02}")))
}

pub struct ReplyTimestampPlugin;

pub const REPLY_TIMESTAMP_SPEC: PluginSpec = PluginSpec {
    id: "replyTimestamp",
    name: "ReplyTimestamp",
    description: "Shows a timestamp on replied-message previews",
    authors: &["aerosstube"],
    tags: &["Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for ReplyTimestampPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REPLY_TIMESTAMP_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --phencord-reply-timestamp: 1; }\n\
             .vc-reply-timestamp { margin-left: 4px; font-size: 0.75rem; line-height: 1.375rem; color: var(--text-muted); vertical-align: baseline; }\n"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let parent_date = resolve_message_timestamp(msg).map(|(_, d, _)| d);
        let Some(ref_msg) = msg.get_mut("referenced_message") else {
            return false;
        };
        if !ref_msg.is_object() {
            return false;
        }
        let Some((ref_ms, ref_date, ref_hm)) = resolve_message_timestamp(ref_msg) else {
            return false;
        };

        let formatted = if parent_date.as_deref() == Some(ref_date.as_str()) {
            format!("{ref_hm} UTC")
        } else {
            format!("{ref_date} {ref_hm} UTC")
        };

        let Some(obj) = ref_msg.as_object_mut() else {
            return false;
        };
        let mut modified = false;
        if obj.get("timestamp").and_then(Value::as_str).is_none() {
            if let Some(ms) = ref_ms {
                obj.insert("timestamp".to_owned(), Value::String(format_iso8601_utc(ms)));
                modified = true;
            }
        }
        if obj
            .get("reply_timestamp_formatted")
            .and_then(Value::as_str)
            != Some(formatted.as_str())
        {
            obj.insert(
                "reply_timestamp_formatted".to_owned(),
                Value::String(formatted),
            );
            modified = true;
        }
        if let Some(ms) = ref_ms {
            if obj.get("reply_timestamp_ms").and_then(Value::as_u64) != Some(ms) {
                obj.insert("reply_timestamp_ms".to_owned(), Value::from(ms));
                modified = true;
            }
        }
        modified
    }
}

// ===========================================================================
// 8. RevealAllSpoilers (`revealAllSpoilers`)
// ===========================================================================

fn strip_spoilers_in_plain_chunk(chunk: &str) -> String {
    let bytes = chunk.as_bytes();
    let mut out = String::with_capacity(chunk.len());
    let mut i = 0usize;

    while i < bytes.len() {
        if i + 1 < bytes.len()
            && bytes[i] == b'|'
            && bytes[i + 1] == b'|'
            && !is_escaped(bytes, i)
        {
            let mut j = i + 2;
            let mut closing = None;
            while j + 1 < bytes.len() {
                if bytes[j] == b'|' && bytes[j + 1] == b'|' && !is_escaped(bytes, j) {
                    if j > i + 2 {
                        closing = Some(j);
                    }
                    break;
                }
                j += 1;
            }
            if let Some(end) = closing {
                out.push_str(&chunk[i + 2..end]);
                i = end + 2;
                continue;
            }
            out.push_str("||");
            i += 2;
            continue;
        }
        if let Some(ch) = chunk[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Removes Markdown `||...||` spoiler delimiters outside inline and fenced code blocks.
pub fn reveal_spoilers_in_text(text: &str) -> String {
    if !text.contains("||") {
        return text.to_owned();
    }
    transform_outside_code(text, strip_spoilers_in_plain_chunk)
}

/// Strips leading `SPOILER_` prefix(es) from a Discord attachment filename.
pub fn strip_spoiler_filename_prefix(filename: &str) -> Option<String> {
    let mut current = filename;
    let mut stripped = false;
    while let Some(rest) = current.strip_prefix("SPOILER_") {
        if rest.is_empty() {
            break;
        }
        current = rest;
        stripped = true;
    }
    if stripped {
        Some(current.to_owned())
    } else {
        None
    }
}

/// Reveals all spoilers in a single message payload when explicitly triggered by the user
/// (e.g., Ctrl-click on a spoiler).
pub fn reveal_message_spoilers(msg: &mut Value) -> bool {
    let mut modified = mutate_json_content(msg, |content| {
        let revealed = reveal_spoilers_in_text(content);
        if revealed != content {
            Some(revealed)
        } else {
            None
        }
    });

    if let Some(attachments) = msg.get_mut("attachments").and_then(Value::as_array_mut) {
        for att in attachments.iter_mut() {
            let Some(obj) = att.as_object_mut() else {
                continue;
            };
            if let Some(name) = obj.get("filename").and_then(Value::as_str) {
                if let Some(clean_name) = strip_spoiler_filename_prefix(name) {
                    obj.insert("filename".to_owned(), Value::String(clean_name));
                    modified = true;
                }
            }
            if obj.get("spoiler").and_then(Value::as_bool) == Some(true) {
                obj.insert("spoiler".to_owned(), Value::Bool(false));
                modified = true;
            }
        }
    }

    modified
}

static REVEALED_SPOILER_IDS: LazyLock<RwLock<BoundedStringMap>> =
    LazyLock::new(|| RwLock::new(BoundedStringMap::default()));

/// Marks an individual message ID as explicitly spoiler-revealed via UI trigger.
#[allow(dead_code)]
pub fn mark_message_spoilers_revealed(message_id: &str) {
    if message_id.is_empty() || message_id.len() > MAX_ID_LEN {
        return;
    }
    let mut state = REVEALED_SPOILER_IDS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    state.insert(message_id.to_owned(), String::new(), MAX_CACHE_ENTRIES);
}

pub struct RevealAllSpoilersPlugin;

pub const REVEAL_ALL_SPOILERS_SPEC: PluginSpec = PluginSpec {
    id: "revealAllSpoilers",
    name: "RevealAllSpoilers",
    description: "Reveal all spoilers in a message by Ctrl-clicking a spoiler, or in the chat with Ctrl+Shift-click",
    authors: &["aerosstube"],
    tags: &["Accessibility", "Chat", "Shortcuts", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for RevealAllSpoilersPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REVEAL_ALL_SPOILERS_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        REVEALED_SPOILER_IDS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --phencord-reveal-all-spoilers: 1; }\n\
             .vc-reveal-all-spoilers-revealed [class*=\"spoilerContent\"][class*=\"hidden\"] { opacity: 1 !important; filter: none !important; }\n\
             .vc-reveal-all-spoilers-revealed [class*=\"obscuredTextContent\"] { opacity: 1 !important; }\n"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        // Never destructively wipe spoilers on untriggered incoming messages.
        let Some(msg_id) = non_empty_str(msg, "id") else {
            return false;
        };
        let explicitly_revealed = REVEALED_SPOILER_IDS
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(msg_id)
            .is_some();
        if !explicitly_revealed {
            return false;
        }
        reveal_message_spoilers(msg)
    }
}

// ===========================================================================
// 9. ServerListIndicators (`serverListIndicators`)
// ===========================================================================

const SERVER_LIST_INDICATORS_MODE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Only online friend count",
        value: "2",
    },
    SelectChoice {
        label: "Only server count",
        value: "1",
    },
    SelectChoice {
        label: "Both server and online friend counts",
        value: "3",
    },
];

const SERVER_LIST_INDICATORS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "mode",
    label: "Mode",
    description: "Mode",
    kind: SettingKind::Select {
        default: "2",
        options: SERVER_LIST_INDICATORS_MODE_OPTIONS,
    },
    requires_restart: false,
}];

/// Formats indicator labels enabled by bitmask `mode` (`1` = servers, `2` = online friends, `3` = both).
pub fn format_server_list_indicators(
    mode: u8,
    online_friends: usize,
    server_count: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    if (mode & 2) != 0 {
        out.push(format!("{online_friends} Online"));
    }
    if (mode & 1) != 0 {
        out.push(format!("{server_count} Servers"));
    }
    out
}

pub struct ServerListIndicatorsPlugin;

pub const SERVER_LIST_INDICATORS_SPEC: PluginSpec = PluginSpec {
    id: "serverListIndicators",
    name: "ServerListIndicators",
    description: "Add online friend count or server count in the server list",
    authors: &["aerosstube"],
    tags: &["Servers", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/serverList"],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: SERVER_LIST_INDICATORS_SETTINGS,
};

impl NativePlugin for ServerListIndicatorsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SERVER_LIST_INDICATORS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mode_bits = match setting_select_value(ctx, "mode").as_str() {
            "1" => 1u8,
            "3" => 3u8,
            _ => 2u8,
        };
        let show_servers = (mode_bits & 1) != 0;
        let show_friends = (mode_bits & 2) != 0;
        let active_slots = format_server_list_indicators(mode_bits, 0, 0).len();
        let servers_disp = if show_servers { "flex" } else { "none" };
        let friends_disp = if show_friends { "flex" } else { "none" };

        Some(format!(
            ":root {{ --phencord-sli-mode: {mode_bits}; --phencord-sli-slots: {active_slots}; }}\n\
             .vc-sli-container {{ display: flex; flex-direction: column; align-items: center; gap: 4px; font-size: 11px; font-weight: 600; color: var(--text-muted); }}\n\
             .vc-sli-friends-count {{ display: {friends_disp} !important; align-items: center; gap: 4px; }}\n\
             .vc-sli-servers-count {{ display: {servers_disp} !important; align-items: center; gap: 4px; }}\n"
        ))
    }
}

// ===========================================================================
// 10. ShowAllMessageButtons (`showAllMessageButtons`)
// ===========================================================================

pub struct ShowAllMessageButtonsPlugin;

pub const SHOW_ALL_MESSAGE_BUTTONS_SPEC: PluginSpec = PluginSpec {
    id: "showAllMessageButtons",
    name: "ShowAllMessageButtons",
    description: "Always show all message buttons no matter if you are holding the shift key or not.",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for ShowAllMessageButtonsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_ALL_MESSAGE_BUTTONS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --phencord-show-all-message-buttons: 1; }\n\
             [class*=\"messageListItem\"] [class*=\"buttonsInner\"] [data-shift-only=\"true\"],\n\
             [class*=\"message\"] [class*=\"buttonContainer\"] [class*=\"dangerous\"] {\n\
               display: inline-flex !important;\n\
               opacity: 1 !important;\n\
               visibility: visible !important;\n\
             }\n"
                .to_owned(),
        )
    }
}

// ===========================================================================
// 11. ShowConnections (`showConnections`)
// ===========================================================================

const SHOW_CONNECTIONS_SPACING_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Compact",
        value: "0",
    },
    SelectChoice {
        label: "Cozy",
        value: "1",
    },
    SelectChoice {
        label: "Roomy",
        value: "2",
    },
];

const SHOW_CONNECTIONS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "iconSize",
        label: "Icon Size",
        description: "Icon size (px)",
        kind: SettingKind::Number {
            default: 32.0,
            min: 8.0,
            max: 128.0,
            step: 1.0,
            unit: "px",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "iconSpacing",
        label: "Icon Spacing",
        description: "Icon margin",
        kind: SettingKind::Select {
            default: "1",
            options: SHOW_CONNECTIONS_SPACING_OPTIONS,
        },
        requires_restart: false,
    },
];

pub struct ShowConnectionsPlugin;

pub const SHOW_CONNECTIONS_SPEC: PluginSpec = PluginSpec {
    id: "showConnections",
    name: "ShowConnections",
    description: "Show connected accounts in user popouts and the DM sidebar",
    authors: &["aerosstube"],
    tags: &["Friends", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: SHOW_CONNECTIONS_SETTINGS,
};

impl NativePlugin for ShowConnectionsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_CONNECTIONS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let raw_size = ctx.f64("iconSize");
        let icon_size = if raw_size.is_finite() {
            raw_size.clamp(8.0, 128.0).round() as u32
        } else {
            32
        };
        let gap_px = match setting_select_value(ctx, "iconSpacing").as_str() {
            "0" => 4u32,
            "2" => 12u32,
            _ => 8u32,
        };
        Some(format!(
            ":root {{\n\
               --phencord-connections-icon-size: {icon_size}px;\n\
               --phencord-connections-icon-spacing: {gap_px}px;\n\
             }}\n\
             .vc-sc-container {{ display: flex; flex-wrap: wrap; gap: {gap_px}px; padding-top: 6px; }}\n\
             .vc-sc-connection {{ width: {icon_size}px; height: {icon_size}px; border-radius: 6px; display: inline-flex; align-items: center; justify-content: center; cursor: pointer; }}\n"
        ))
    }
}

// ===========================================================================
// 12. ShowMeYourName (`showMeYourName`)
// ===========================================================================

const SMYN_MODE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Username then nickname",
        value: "user-nick",
    },
    SelectChoice {
        label: "Nickname then username",
        value: "nick-user",
    },
    SelectChoice {
        label: "Username only",
        value: "user",
    },
    SelectChoice {
        label: "Nickname only",
        value: "nick",
    },
];

const SMYN_FRIEND_NICKNAMES_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Show friend nicknames only in direct messages",
        value: "dms",
    },
    SelectChoice {
        label: "Prefer friend nicknames over server nicknames",
        value: "always",
    },
    SelectChoice {
        label: "Prefer server nicknames over friend nicknames",
        value: "fallback",
    },
];

const SHOW_ME_YOUR_NAME_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "mode",
        label: "Mode",
        description: "How to display usernames and nicks",
        kind: SettingKind::Select {
            default: "user-nick",
            options: SMYN_MODE_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "friendNicknames",
        label: "Friend Nicknames",
        description: "How to prioritise friend nicknames over server nicknames",
        kind: SettingKind::Select {
            default: "dms",
            options: SMYN_FRIEND_NICKNAMES_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "displayNames",
        label: "Display Names",
        description: "Use display names in place of usernames",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "inReplies",
        label: "In Replies",
        description: "Also apply functionality to reply previews",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

static FRIEND_NICKNAMES_CACHE: LazyLock<RwLock<BoundedStringMap>> =
    LazyLock::new(|| RwLock::new(BoundedStringMap::default()));

/// Registers or removes a trusted local friend nickname for `user_id` used by `ShowMeYourName`.
#[allow(dead_code)]
pub fn set_friend_nickname(user_id: &str, nickname: Option<&str>) {
    if user_id.is_empty() || user_id.len() > MAX_ID_LEN {
        return;
    }
    let mut cache = FRIEND_NICKNAMES_CACHE
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    match nickname.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => {
            cache.insert(
                user_id.to_owned(),
                truncate_chars(n, MAX_FRIEND_NICK_CHARS),
                MAX_CACHE_ENTRIES,
            );
        }
        None => {
            cache.remove(user_id);
        }
    }
}

/// Author identity fields supplied to `format_smyn_name`.
pub struct SmynAuthor<'a> {
    pub username: &'a str,
    pub global_name: Option<&'a str>,
    pub server_nick: Option<&'a str>,
    pub friend_nick: Option<&'a str>,
}

/// Display options supplied to `format_smyn_name`.
pub struct SmynOptions<'a> {
    pub is_dm: bool,
    pub mode: &'a str,
    pub friend_nicknames_mode: &'a str,
    pub display_names: bool,
}

/// Formats an author display name according to `ShowMeYourName`'s settings.
pub fn format_smyn_name(author: &SmynAuthor<'_>, opts: &SmynOptions<'_>) -> String {
    let base_name = if opts.display_names {
        author
            .global_name
            .filter(|s| !s.is_empty())
            .unwrap_or(author.username)
    } else {
        author.username
    };

    let clean_server = author.server_nick.filter(|s| !s.is_empty());
    let clean_friend = author.friend_nick.filter(|s| !s.is_empty());
    let clean_global = author.global_name.filter(|s| !s.is_empty());

    let effective_nick = if opts.is_dm {
        clean_friend.or(clean_global)
    } else {
        match opts.friend_nicknames_mode {
            "always" => clean_friend.or(clean_server).or(clean_global),
            "fallback" => clean_server.or(clean_friend).or(clean_global),
            _ => clean_server.or(clean_global),
        }
    };

    match opts.mode {
        "user" => base_name.to_owned(),
        "nick" => effective_nick.unwrap_or(base_name).to_owned(),
        "nick-user" => match effective_nick {
            Some(nick) if nick != base_name => format!("{nick} ({base_name})"),
            _ => base_name.to_owned(),
        },
        // Default: `"user-nick"`
        _ => match effective_nick {
            Some(nick) if nick != base_name => format!("{base_name} ({nick})"),
            _ => base_name.to_owned(),
        },
    }
}

fn apply_smyn_to_message(
    msg: &mut Value,
    inherited_is_dm: bool,
    mode: &str,
    friend_nicknames_mode: &str,
    display_names: bool,
) -> bool {
    let is_dm = match msg.get("guild_id") {
        Some(v) => v.is_null(),
        None => inherited_is_dm,
    };

    let Some(username) = msg
        .get("author")
        .and_then(|a| non_empty_str(a, "username"))
        .map(|s| truncate_chars(s, MAX_FRIEND_NICK_CHARS))
    else {
        return false;
    };

    let author_id = msg
        .get("author")
        .and_then(|a| non_empty_str(a, "id"))
        .map(str::to_owned);
    let global_name = msg
        .get("author")
        .and_then(|a| non_empty_str(a, "global_name"))
        .map(|s| truncate_chars(s, MAX_FRIEND_NICK_CHARS));
    let server_nick = msg
        .get("member")
        .and_then(|m| non_empty_str(m, "nick"))
        .map(|s| truncate_chars(s, MAX_FRIEND_NICK_CHARS));
    // Never let untrusted incoming `friend_nick` poison the global `FRIEND_NICKNAMES_CACHE`.
    // Prefer the trusted local cache, falling back to an inline field for this message only.
    let cached_friend_nick = author_id.as_deref().and_then(|uid| {
        FRIEND_NICKNAMES_CACHE
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(uid)
            .cloned()
    });
    let friend_nick = cached_friend_nick.or_else(|| {
        msg.get("author")
            .and_then(|a| non_empty_str(a, "friend_nick"))
            .or_else(|| non_empty_str(msg, "friend_nick"))
            .map(|s| truncate_chars(s, MAX_FRIEND_NICK_CHARS))
    });

    let formatted = format_smyn_name(
        &SmynAuthor {
            username: &username,
            global_name: global_name.as_deref(),
            server_nick: server_nick.as_deref(),
            friend_nick: friend_nick.as_deref(),
        },
        &SmynOptions {
            is_dm,
            mode,
            friend_nicknames_mode,
            display_names,
        },
    );

    let mut modified = false;
    if let Some(member) = msg.get_mut("member").and_then(Value::as_object_mut) {
        if member.get("nick").and_then(Value::as_str) != Some(formatted.as_str()) {
            member.insert("nick".to_owned(), Value::String(formatted.clone()));
            modified = true;
        }
    }
    if let Some(author) = msg.get_mut("author").and_then(Value::as_object_mut) {
        if author.get("global_name").and_then(Value::as_str) != Some(formatted.as_str()) {
            author.insert("global_name".to_owned(), Value::String(formatted));
            modified = true;
        }
    }
    modified
}

pub struct ShowMeYourNamePlugin;

pub const SHOW_ME_YOUR_NAME_SPEC: PluginSpec = PluginSpec {
    id: "showMeYourName",
    name: "ShowMeYourName",
    description: "Display usernames next to nicks, or no nicks at all",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: SHOW_ME_YOUR_NAME_SETTINGS,
};

impl NativePlugin for ShowMeYourNamePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_ME_YOUR_NAME_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        FRIEND_NICKNAMES_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mode = match setting_select_value(ctx, "mode").as_str() {
            "nick-user" => "nick-user",
            "user" => "user",
            "nick" => "nick",
            _ => "user-nick",
        };
        let in_replies = u8::from(ctx.bool("inReplies"));
        Some(format!(
            ":root {{ --phencord-smyn-mode: \"{mode}\"; --phencord-smyn-in-replies: {in_replies}; }}\n\
             .vc-smyn-suffix {{ color: var(--text-muted); margin-left: 0.25rem; font-weight: 400; }}\n"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let mode = setting_select_value(ctx, "mode");
        let friend_nicknames = setting_select_value(ctx, "friendNicknames");
        let display_names = ctx.bool("displayNames");
        let in_replies = ctx.bool("inReplies");

        let is_dm = msg.get("guild_id").is_none_or(Value::is_null);
        let mut modified =
            apply_smyn_to_message(msg, is_dm, &mode, &friend_nicknames, display_names);

        if in_replies {
            if let Some(ref_msg) = msg.get_mut("referenced_message") {
                if ref_msg.is_object()
                    && apply_smyn_to_message(ref_msg, is_dm, &mode, &friend_nicknames, display_names)
                {
                    modified = true;
                }
            }
        }
        modified
    }
}

// ===========================================================================
// 13. UnlockedAvatarZoom (`unlockedAvatarZoom`)
// ===========================================================================

const UNLOCKED_AVATAR_ZOOM_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "zoomMultiplier",
    label: "Zoom Multiplier",
    description: "Zoom multiplier",
    kind: SettingKind::Number {
        default: 4.0,
        min: 1.0,
        max: 16.0,
        step: 0.5,
        unit: "x",
    },
    requires_restart: false,
}];

/// Computes the effective avatar crop max zoom factor (Discord's default 2x scaled by `zoomMultiplier`).
pub fn effective_avatar_max_zoom(multiplier: f64) -> f64 {
    2.0 * multiplier.clamp(1.0, 16.0)
}

pub struct UnlockedAvatarZoomPlugin;

pub const UNLOCKED_AVATAR_ZOOM_SPEC: PluginSpec = PluginSpec {
    id: "unlockedAvatarZoom",
    name: "UnlockedAvatarZoom",
    description: "Allows you to zoom in further in the image crop tool when changing your avatar",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: UNLOCKED_AVATAR_ZOOM_SETTINGS,
};

impl NativePlugin for UnlockedAvatarZoomPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &UNLOCKED_AVATAR_ZOOM_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let raw_multiplier = ctx.f64("zoomMultiplier");
        let multiplier = if raw_multiplier.is_finite() {
            raw_multiplier.clamp(1.0, 16.0)
        } else {
            4.0
        };
        let max_zoom = effective_avatar_max_zoom(multiplier);
        Some(format!(
            ":root {{\n\
               --phencord-avatar-zoom-multiplier: {multiplier};\n\
               --phencord-avatar-zoom-max: {max_zoom};\n\
             }}\n\
             [class*=\"imageCrop\"] [class*=\"zoomSlider\"],\n\
             [class*=\"avatarUploader\"] [class*=\"slider\"] {{\n\
               --max-zoom: {max_zoom};\n\
             }}\n"
        ))
    }
}

// ===========================================================================
// 14. UserMessagesPronouns (`userMessagesPronouns`)
// ===========================================================================

const PRONOUNS_FORMAT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Lowercase",
        value: "LOWERCASE",
    },
    SelectChoice {
        label: "Capitalized",
        value: "CAPITALIZED",
    },
];

const USER_MESSAGES_PRONOUNS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "pronounsFormat",
        label: "Pronouns Format",
        description: "The format for pronouns to appear in chat",
        kind: SettingKind::Select {
            default: "LOWERCASE",
            options: PRONOUNS_FORMAT_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "showSelf",
        label: "Show Self",
        description: "Enable or disable showing pronouns for yourself",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PronounsCache {
    self_user_id: Option<String>,
    by_user: BTreeMap<String, String>,
    #[serde(skip)]
    order: VecDeque<String>,
}

impl PronounsCache {
    fn insert(&mut self, user_id: String, pronouns: String) -> bool {
        if let Some(existing) = self.by_user.get_mut(&user_id) {
            if *existing == pronouns {
                return false;
            }
            *existing = pronouns;
            return true;
        }
        while self.by_user.len() >= MAX_CACHE_ENTRIES {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.by_user.remove(&oldest);
                }
                None => {
                    if self.by_user.pop_first().is_none() {
                        break;
                    }
                }
            }
        }
        self.order.push_back(user_id.clone());
        self.by_user.insert(user_id, pronouns);
        true
    }

    fn remove(&mut self, user_id: &str) -> bool {
        let removed = self.by_user.remove(user_id).is_some();
        if removed {
            self.order.retain(|k| k != user_id);
        }
        removed
    }

    fn clear(&mut self) {
        self.self_user_id = None;
        self.by_user.clear();
        self.order.clear();
    }
}

static PRONOUNS_CACHE: LazyLock<RwLock<PronounsCache>> =
    LazyLock::new(|| RwLock::new(PronounsCache::default()));

/// Formats a pronouns string according to `"LOWERCASE"` or `"CAPITALIZED"`.
pub fn format_pronouns(raw: &str, format_mode: &str) -> String {
    let trimmed = truncate_chars(raw.trim(), MAX_PRONOUNS_CHARS);
    if trimmed.is_empty() {
        return String::new();
    }
    if format_mode.eq_ignore_ascii_case("CAPITALIZED") {
        let mut out = String::with_capacity(trimmed.len());
        let mut cap_next = true;
        for ch in trimmed.chars() {
            if ch == '/' || ch == '-' || ch.is_whitespace() {
                out.push(ch);
                cap_next = true;
            } else if cap_next {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                cap_next = false;
            } else {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        }
        out
    } else {
        trimmed.to_lowercase()
    }
}

fn cache_user_pronouns_in_memory(user_id: &str, pronouns: &str) -> bool {
    if user_id.is_empty() || user_id.len() > MAX_ID_LEN {
        return false;
    }
    let trimmed = truncate_chars(pronouns.trim(), MAX_PRONOUNS_CHARS);
    let mut cache = PRONOUNS_CACHE
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if trimmed.is_empty() {
        cache.remove(user_id)
    } else {
        cache.insert(user_id.to_owned(), trimmed)
    }
}

/// Caches pronouns for `user_id` in memory for `UserMessagesPronouns`, returning a store snapshot
/// when the cache changed.
#[allow(dead_code)]
pub fn cache_user_pronouns(user_id: &str, pronouns: &str) -> Option<Value> {
    if !cache_user_pronouns_in_memory(user_id, pronouns) {
        return None;
    }
    let cache = PRONOUNS_CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    serde_json::to_value(&*cache).ok()
}

/// Records the local user ID so `showSelf: false` suppresses self-pronoun annotations.
#[allow(dead_code)]
pub fn set_pronouns_self_user(user_id: Option<&str>) {
    let mut cache = PRONOUNS_CACHE
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    cache.self_user_id = user_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
}

pub struct UserMessagesPronounsPlugin;

pub const USER_MESSAGES_PRONOUNS_SPEC: PluginSpec = PluginSpec {
    id: "userMessagesPronouns",
    name: "UserMessagesPronouns",
    description: "Adds pronouns to chat user messages",
    authors: &["aerosstube"],
    tags: &["Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: USER_MESSAGES_PRONOUNS_SETTINGS,
};

impl NativePlugin for UserMessagesPronounsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &USER_MESSAGES_PRONOUNS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let saved = ctx.load_store();
        if let Ok(parsed) = serde_json::from_value::<PronounsCache>(saved) {
            let mut cache = PRONOUNS_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            if cache.self_user_id.is_none() {
                cache.self_user_id = parsed
                    .self_user_id
                    .filter(|s| !s.is_empty() && s.len() <= MAX_ID_LEN);
            }
            for (uid, p) in parsed.by_user {
                if !uid.is_empty() && uid.len() <= MAX_ID_LEN {
                    let capped = truncate_chars(p.trim(), MAX_PRONOUNS_CHARS);
                    if !capped.is_empty() {
                        cache.insert(uid, capped);
                    }
                }
            }
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        PRONOUNS_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let (fmt, transform) = if setting_select_value(ctx, "pronounsFormat")
            .eq_ignore_ascii_case("CAPITALIZED")
        {
            ("CAPITALIZED", "capitalize")
        } else {
            ("LOWERCASE", "lowercase")
        };
        let show_self = ctx.bool("showSelf");
        let self_rule = if show_self {
            ".vc-pronouns-self { display: inline; }\n"
        } else {
            ".vc-pronouns-self { display: none !important; }\n"
        };
        Some(format!(
            ":root {{ --phencord-pronouns-format: \"{fmt}\"; --phencord-pronouns-show-self: {}; }}\n\
             .vc-pronouns {{ margin-left: 0.25rem; font-size: 0.75rem; color: var(--text-muted); text-transform: {transform}; }}\n\
             {self_rule}",
            u8::from(show_self),
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let show_self = ctx.bool("showSelf");
        let format_mode = setting_select_value(ctx, "pronounsFormat");

        let author_id = msg
            .get("author")
            .and_then(|a| non_empty_str(a, "id"))
            .map(str::to_owned);
        // Never allow untrusted incoming `author.is_self` to overwrite global `PRONOUNS_CACHE.self_user_id`.
        let explicit_self = msg
            .get("author")
            .and_then(|a| a.get("is_self"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let is_self = explicit_self
            || author_id.as_deref().is_some_and(|uid| {
                PRONOUNS_CACHE
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .self_user_id
                    .as_deref()
                    == Some(uid)
            });

        // Cache any raw pronouns arriving on the payload before checking `showSelf`.
        let incoming_raw = msg
            .get("author")
            .and_then(|a| non_empty_str(a, "pronouns"))
            .or_else(|| msg.get("member").and_then(|m| non_empty_str(m, "pronouns")))
            .map(str::to_owned);

        if let (Some(uid), Some(raw)) = (author_id.as_deref(), incoming_raw.as_deref()) {
            // Update bounded in-memory cache only; persisted in `on_disable()` to avoid
            // synchronous disk writes or JSON snapshot serialization on Discord's parser thread.
            let _ = cache_user_pronouns_in_memory(uid, raw);
        }

        if is_self && !show_self {
            if let Some(author) = msg.get_mut("author").and_then(Value::as_object_mut) {
                let removed_badge = author.remove("pronouns_badge").is_some();
                let removed_raw = author.remove("pronouns").is_some();
                return removed_badge || removed_raw;
            }
            return false;
        }

        let resolved_raw = incoming_raw.or_else(|| {
            author_id.as_deref().and_then(|uid| {
                PRONOUNS_CACHE
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .by_user
                    .get(uid)
                    .cloned()
            })
        });
        let Some(raw) = resolved_raw else {
            return false;
        };

        let formatted = format_pronouns(&raw, &format_mode);
        if formatted.is_empty() {
            return false;
        }

        let Some(author) = msg.get_mut("author").and_then(Value::as_object_mut) else {
            return false;
        };
        let mut modified = false;
        if author.get("pronouns").and_then(Value::as_str) != Some(formatted.as_str()) {
            author.insert("pronouns".to_owned(), Value::String(formatted.clone()));
            modified = true;
        }
        if author.get("pronouns_badge").and_then(Value::as_str) != Some(formatted.as_str()) {
            author.insert("pronouns_badge".to_owned(), Value::String(formatted));
            modified = true;
        }
        modified
    }
}

// ===========================================================================
// 15. VencordToolbox (`vencordToolbox`)
// ===========================================================================

const VENCORD_TOOLBOX_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "showPluginMenu",
    label: "Show Plugin Menu",
    description: "Show the plugins menu in the toolbox",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

/// Returns the quick-action entries rendered inside the VencordToolbox titlebar menu.
pub fn toolbox_quick_actions(show_plugin_menu: bool) -> Vec<&'static str> {
    let mut actions = vec!["Open QuickCSS", "Reload Themes", "Toggle Safe Mode"];
    if show_plugin_menu {
        actions.push("Plugins");
    }
    actions
}

pub struct VencordToolboxPlugin;

pub const VENCORD_TOOLBOX_SPEC: PluginSpec = PluginSpec {
    id: "vencordToolbox",
    name: "VencordToolbox",
    description: "Adds a button to the titlebar that houses Vencord quick actions",
    authors: &["aerosstube"],
    tags: &["Utility", "Developers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: VENCORD_TOOLBOX_SETTINGS,
};

impl NativePlugin for VencordToolboxPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VENCORD_TOOLBOX_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_plugin_menu = ctx.bool("showPluginMenu");
        let action_count = toolbox_quick_actions(show_plugin_menu).len();
        let submenu_disp = if show_plugin_menu { "block" } else { "none" };
        Some(format!(
            ":root {{ --phencord-toolbox-show-plugin-menu: {}; --phencord-toolbox-action-count: {action_count}; }}\n\
             .vc-toolbox-btn {{ display: inline-flex; align-items: center; justify-content: center; width: 28px; height: 28px; border-radius: 4px; cursor: pointer; }}\n\
             .vc-toolbox-btn:hover {{ background-color: var(--background-modifier-hover); }}\n\
             .vc-toolbox-plugin-submenu {{ display: {submenu_disp} !important; }}\n",
            u8::from(show_plugin_menu),
        ))
    }
}

// ===========================================================================
// 16. ViewIcons (`viewIcons`)
// ===========================================================================

const VIEW_ICONS_FORMAT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "webp",
        value: "webp",
    },
    SelectChoice {
        label: "png",
        value: "png",
    },
    SelectChoice {
        label: "jpg",
        value: "jpg",
    },
];

const VIEW_ICONS_SIZE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "128",
        value: "128",
    },
    SelectChoice {
        label: "256",
        value: "256",
    },
    SelectChoice {
        label: "512",
        value: "512",
    },
    SelectChoice {
        label: "1024",
        value: "1024",
    },
    SelectChoice {
        label: "2048",
        value: "2048",
    },
    SelectChoice {
        label: "4096",
        value: "4096",
    },
];

const VIEW_ICONS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "format",
        label: "Format",
        description: "Choose the image format to use for non-animated images. Animated images will always use .webp",
        kind: SettingKind::Select {
            default: "webp",
            options: VIEW_ICONS_FORMAT_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "imgSize",
        label: "Image Size",
        description: "The image size to use",
        kind: SettingKind::Select {
            default: "1024",
            options: VIEW_ICONS_SIZE_OPTIONS,
        },
        requires_restart: false,
    },
];

/// Builds a full-resolution Discord CDN icon/banner URL honoring `format` and `imgSize`.
/// Animated hashes (`a_*`) always use `.webp` with `animated=true`, matching Vencord.
#[allow(dead_code)]
pub fn build_view_icon_url(cdn_base: &str, hash: &str, format: &str, size: &str) -> String {
    let clean_base = cdn_base.trim_end_matches('/');
    let valid_size = match size {
        "128" | "256" | "512" | "1024" | "2048" | "4096" => size,
        _ => "1024",
    };
    if hash.starts_with("a_") {
        format!("{clean_base}/{hash}.webp?size={valid_size}&animated=true")
    } else {
        let ext = match format {
            "png" | "jpg" | "webp" => format,
            _ => "webp",
        };
        format!("{clean_base}/{hash}.{ext}?size={valid_size}")
    }
}

pub struct ViewIconsPlugin;

pub const VIEW_ICONS_SPEC: PluginSpec = PluginSpec {
    id: "viewIcons",
    name: "ViewIcons",
    description: "Makes avatars and banners in user profiles clickable, adds View Icon/Banner/Avatar Decoration entries in the user, server and group channel context menu.",
    authors: &["aerosstube"],
    tags: &["Media", "Servers", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/dynamicImageModalApi"],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: VIEW_ICONS_SETTINGS,
};

impl NativePlugin for ViewIconsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VIEW_ICONS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let fmt = match setting_select_value(ctx, "format").as_str() {
            "png" => "png",
            "jpg" => "jpg",
            _ => "webp",
        };
        let size_raw = setting_select_value(ctx, "imgSize");
        let size = match size_raw.as_str() {
            "128" | "256" | "512" | "1024" | "2048" | "4096" => size_raw.as_str(),
            _ => "1024",
        };
        Some(format!(
            ":root {{\n\
               --phencord-view-icons-format: \"{fmt}\";\n\
               --phencord-view-icons-size: {size}px;\n\
             }}\n\
             [class*=\"userProfile\"] [class*=\"avatar\"],\n\
             [class*=\"userProfile\"] [class*=\"banner\"] {{\n\
               cursor: pointer;\n\
               transition: filter 120ms ease;\n\
             }}\n\
             [class*=\"userProfile\"] [class*=\"avatar\"]:hover,\n\
             [class*=\"userProfile\"] [class*=\"banner\"]:hover {{\n\
               filter: brightness(1.08);\n\
             }}\n"
        ))
    }
}

// ===========================================================================
// Batch Registration
// ===========================================================================

pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(MutualGroupDmsPlugin),
        Box::new(NoMosaicPlugin),
        Box::new(NoOnboardingDelayPlugin),
        Box::new(OverrideForumDefaultsPlugin),
        Box::new(PinDmsPlugin),
        Box::new(PlatformIndicatorsPlugin),
        Box::new(ReplyTimestampPlugin),
        Box::new(RevealAllSpoilersPlugin),
        Box::new(ServerListIndicatorsPlugin),
        Box::new(ShowAllMessageButtonsPlugin),
        Box::new(ShowConnectionsPlugin),
        Box::new(ShowMeYourNamePlugin),
        Box::new(UnlockedAvatarZoomPlugin),
        Box::new(UserMessagesPronounsPlugin),
        Box::new(VencordToolboxPlugin),
        Box::new(ViewIconsPlugin),
    ]
}

// ===========================================================================
// Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use phencord_common::PhencordConfig;

    use super::*;
    use crate::plugins::api::ALL_PLUGIN_TAGS;

    static GLOBAL_CACHE_TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    #[test]
    fn registers_all_16_unique_plugins_with_valid_metadata() {
        let list = plugins();
        assert_eq!(list.len(), 16);

        let mut ids = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(ids.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(!spec.default_enabled, "{} must default to disabled", spec.id);
            for tag in spec.tags {
                assert!(
                    ALL_PLUGIN_TAGS.contains(tag),
                    "invalid tag {tag} on {}",
                    spec.id
                );
            }
        }

        for expected in [
            "mutualGroupDMs",
            "noMosaic",
            "noOnboardingDelay",
            "overrideForumDefaults",
            "pinDms",
            "platformIndicators",
            "replyTimestamp",
            "revealAllSpoilers",
            "serverListIndicators",
            "showAllMessageButtons",
            "showConnections",
            "showMeYourName",
            "unlockedAvatarZoom",
            "userMessagesPronouns",
            "vencordToolbox",
            "viewIcons",
        ] {
            assert!(ids.contains(expected), "missing plugin {expected}");
        }
    }

    #[test]
    fn reveal_all_spoilers_strips_delimiters_preserves_code_and_strips_attachment_prefix() {
        let _cache_guard = GLOBAL_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let cfg = PhencordConfig::default();
        let plugin = RevealAllSpoilersPlugin;
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let mut msg = json!({
            "id": "spoiler_msg_1",
            "content": "Look ||secret|| and `inline ||code||` plus ```rs\nlet x = a || b || c;\n``` and ||second spoiler|| plus \\||escaped||",
            "attachments": [
                { "id": "1", "filename": "SPOILER_cat.png", "spoiler": true },
                { "id": "2", "filename": "SPOILER_SPOILER_clip.mp4" },
                { "id": "3", "filename": "normal.jpg" }
            ]
        });

        // Untriggered incoming messages must NOT have spoilers destructively stripped.
        assert!(!plugin.on_incoming_message(&mut msg, &ctx));
        assert!(msg["content"].as_str().unwrap().contains("||secret||"));
        assert_eq!(msg["attachments"][0]["filename"].as_str(), Some("SPOILER_cat.png"));

        // Explicit UI trigger reveals spoilers, preserves code blocks, and cleans attachment prefixes.
        mark_message_spoilers_revealed("spoiler_msg_1");
        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(
            msg["content"].as_str(),
            Some("Look secret and `inline ||code||` plus ```rs\nlet x = a || b || c;\n``` and second spoiler plus \\||escaped||")
        );
        assert_eq!(msg["attachments"][0]["filename"].as_str(), Some("cat.png"));
        assert_eq!(msg["attachments"][0]["spoiler"].as_bool(), Some(false));
        assert_eq!(msg["attachments"][1]["filename"].as_str(), Some("clip.mp4"));
        assert_eq!(msg["attachments"][2]["filename"].as_str(), Some("normal.jpg"));

        // Plain code-only message with spoilers inside code blocks must not be modified even when triggered.
        let mut code_only = json!({
            "id": "spoiler_msg_2",
            "content": "```js\nif (a || b || c) {}\n``` and `||stay||`",
            "attachments": [{ "id": "4", "filename": "readme.md" }]
        });
        assert!(!reveal_message_spoilers(&mut code_only));
        assert_eq!(
            code_only["content"].as_str(),
            Some("```js\nif (a || b || c) {}\n``` and `||stay||`")
        );
        plugin.on_disable(&ctx);
    }

    #[test]
    fn show_me_your_name_all_modes_display_names_friend_nicks_and_replies() {
        let _cache_guard = GLOBAL_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let plugin = ShowMeYourNamePlugin;
        let make_msg = || {
            json!({
                "guild_id": "999",
                "author": {
                    "id": "u1",
                    "username": "alice",
                    "global_name": "Alice Display",
                    "friend_nick": "Bestie"
                },
                "member": { "nick": "GuildAlice" },
                "referenced_message": {
                    "author": { "id": "u2", "username": "bob", "global_name": "Bobby" },
                    "member": { "nick": "ServerBob" }
                }
            })
        };

        // 1. Default: user-nick, displayNames=false, friendNicknames=dms, inReplies=false
        {
            let cfg = PhencordConfig::default();
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            let mut msg = make_msg();
            assert!(plugin.on_incoming_message(&mut msg, &ctx));
            assert_eq!(msg["member"]["nick"].as_str(), Some("alice (GuildAlice)"));
            assert_eq!(
                msg["referenced_message"]["member"]["nick"].as_str(),
                Some("ServerBob")
            );
        }

        // 2. nick-user + friendNicknames=always + inReplies=true
        {
            let mut cfg = PhencordConfig::default();
            cfg.set_plugin_setting("showMeYourName", "mode", json!("nick-user"));
            cfg.set_plugin_setting("showMeYourName", "friendNicknames", json!("always"));
            cfg.set_plugin_setting("showMeYourName", "inReplies", json!(true));
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            let mut msg = make_msg();
            assert!(plugin.on_incoming_message(&mut msg, &ctx));
            assert_eq!(msg["member"]["nick"].as_str(), Some("Bestie (alice)"));
            assert_eq!(
                msg["referenced_message"]["member"]["nick"].as_str(),
                Some("ServerBob (bob)")
            );
        }

        // 3. user-only + displayNames=true
        {
            let mut cfg = PhencordConfig::default();
            cfg.set_plugin_setting("showMeYourName", "mode", json!("user"));
            cfg.set_plugin_setting("showMeYourName", "displayNames", json!(true));
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            let mut msg = make_msg();
            assert!(plugin.on_incoming_message(&mut msg, &ctx));
            assert_eq!(msg["member"]["nick"].as_str(), Some("Alice Display"));
        }

        // 4. nick-only + DM friend nickname
        {
            let mut cfg = PhencordConfig::default();
            cfg.set_plugin_setting("showMeYourName", "mode", json!("nick"));
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            let mut dm = json!({
                "author": { "id": "u1", "username": "alice", "global_name": "Alice Display", "friend_nick": "Bestie" }
            });
            assert!(plugin.on_incoming_message(&mut dm, &ctx));
            assert_eq!(dm["author"]["global_name"].as_str(), Some("Bestie"));
        }
    }

    #[test]
    fn no_mosaic_updates_multi_image_and_inline_video_metadata_and_css() {
        let plugin = NoMosaicPlugin;

        // Default inlineVideo = true
        let cfg_inline = PhencordConfig::default();
        let ctx_inline = PluginContext::new(plugin.spec(), &cfg_inline);
        let css_inline = plugin.dynamic_css(&ctx_inline).unwrap();
        assert!(css_inline.contains("flex-direction: column"));
        assert!(css_inline.contains("--phencord-no-mosaic-inline-video: 1"));

        // Must NOT inject unread synthetic JSON fields (`mosaic_disabled`, etc.) on incoming messages.
        let mut msg = json!({
            "attachments": [
                { "id": "1", "filename": "a.png", "content_type": "image/png" },
                { "id": "2", "filename": "b.jpg", "content_type": "image/jpeg" },
                { "id": "3", "filename": "c.mp4", "content_type": "video/mp4" }
            ]
        });
        assert!(!plugin.on_incoming_message(&mut msg, &ctx_inline));
        assert!(msg["attachments"][0].get("mosaic_disabled").is_none());

        // inlineVideo = false: CSS flag is 0
        let mut cfg_carousel = PhencordConfig::default();
        cfg_carousel.set_plugin_setting("noMosaic", "inlineVideo", json!(false));
        let ctx_carousel = PluginContext::new(plugin.spec(), &cfg_carousel);
        let css_carousel = plugin.dynamic_css(&ctx_carousel).unwrap();
        assert!(css_carousel.contains("--phencord-no-mosaic-inline-video: 0"));
    }

    #[test]
    fn pin_dms_manages_categories_ordering_collapse_and_serialization() {
        let plugin = PinDmsPlugin;
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("pinDms", "pinOrder", json!("0"));
        cfg.set_plugin_setting("pinDms", "canCollapseDmSection", json!(true));
        cfg.set_plugin_setting("pinDms", "dmSectionCollapsed", json!(true));
        cfg.set_plugin_setting(
            "pinDms",
            "userBasedCategoryList",
            json!(r#"{"u_self":[{"id":"fav","name":"Favorites","color":16711680,"collapsed":false,"channels":["ch_1","ch_2","ch_3"]}]}"#),
        );

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut store = PinDmsStore::default();
        store.sync_from_context(&ctx);

        assert_eq!(store.pin_order, 0);
        assert!(store.can_collapse_dm_section);
        assert!(store.dm_section_collapsed);
        assert!(store.pin_channel("u_self", "fav", "ch_4"));
        assert!(!store.pin_channel("u_self", "fav", "ch_4"));

        // Activity timestamps control ordering when pin_order == 0 (most recent message).
        assert!(store.record_channel_activity("ch_2", 5_000));
        assert!(store.record_channel_activity("ch_4", 9_000));
        assert!(store.record_channel_activity("ch_1", 1_000));
        assert_eq!(
            store.ordered_channels("u_self", "fav"),
            vec!["ch_4", "ch_2", "ch_1", "ch_3"]
        );

        // Switching to custom order (pinOrder == "1") honors manual reorder + unpin.
        cfg.set_plugin_setting("pinDms", "pinOrder", json!("1"));
        let ctx_custom = PluginContext::new(plugin.spec(), &cfg);
        store.sync_from_context(&ctx_custom);
        assert_eq!(store.pin_order, 1);
        assert!(store.reorder_channel("u_self", "fav", "ch_3", 0));
        assert!(store.unpin_channel("u_self", "ch_2"));
        assert_eq!(store.ordered_channels("u_self", "fav"), vec!["ch_3", "ch_1"]);

        // Round-trip persistence value.
        let encoded = store.to_value();
        let decoded = PinDmsStore::from_value(&encoded);
        assert_eq!(decoded, store);

        // CSS honors canCollapseDmSection & dmSectionCollapsed.
        let css = plugin.dynamic_css(&ctx_custom).unwrap();
        assert!(css.contains("--phencord-pindms-can-collapse: 1"));
        assert!(css.contains("--phencord-pindms-collapsed: 1"));
        assert!(css.contains(".vc-pindms-uncategorised-list { display: none !important; }"));
    }

    #[test]
    fn unlocked_avatar_zoom_honors_multiplier_and_clamping() {
        let plugin = UnlockedAvatarZoomPlugin;

        let default_cfg = PhencordConfig::default();
        let ctx_default = PluginContext::new(plugin.spec(), &default_cfg);
        let css_default = plugin.dynamic_css(&ctx_default).unwrap();
        assert!(css_default.contains("--phencord-avatar-zoom-multiplier: 4;"));
        assert!(css_default.contains("--phencord-avatar-zoom-max: 8;"));

        let mut custom_cfg = PhencordConfig::default();
        custom_cfg.set_plugin_setting("unlockedAvatarZoom", "zoomMultiplier", json!(12.0));
        let ctx_custom = PluginContext::new(plugin.spec(), &custom_cfg);
        let css_custom = plugin.dynamic_css(&ctx_custom).unwrap();
        assert!(css_custom.contains("--phencord-avatar-zoom-multiplier: 12;"));
        assert!(css_custom.contains("--phencord-avatar-zoom-max: 24;"));

        // Out-of-range values clamp cleanly to [1.0, 16.0].
        assert_eq!(effective_avatar_max_zoom(0.1), 2.0);
        assert_eq!(effective_avatar_max_zoom(50.0), 32.0);
    }

    #[test]
    fn reply_timestamp_pronouns_and_other_setting_driven_helpers() {
        let _cache_guard = GLOBAL_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // ReplyTimestamp enriches referenced_message from ISO timestamp or snowflake.
        let rt = ReplyTimestampPlugin;
        let cfg = PhencordConfig::default();
        let ctx_rt = PluginContext::new(rt.spec(), &cfg);
        let mut reply_msg = json!({
            "id": "1234567890123456789",
            "timestamp": "2026-04-12T18:00:00Z",
            "referenced_message": {
                "id": "1234567890000000000",
                "timestamp": "2026-04-12T15:45:10.000Z"
            }
        });
        assert!(rt.on_incoming_message(&mut reply_msg, &ctx_rt));
        assert_eq!(
            reply_msg["referenced_message"]["reply_timestamp_formatted"].as_str(),
            Some("15:45 UTC")
        );

        // UserMessagesPronouns honors format & showSelf.
        let pr = UserMessagesPronounsPlugin;
        let mut pr_cfg = PhencordConfig::default();
        pr_cfg.set_plugin_setting("userMessagesPronouns", "pronounsFormat", json!("CAPITALIZED"));
        pr_cfg.set_plugin_setting("userMessagesPronouns", "showSelf", json!(false));
        let ctx_pr = PluginContext::new(pr.spec(), &pr_cfg);

        let mut other_msg = json!({
            "author": { "id": "u_other", "username": "sam", "pronouns": "they/them" }
        });
        assert!(pr.on_incoming_message(&mut other_msg, &ctx_pr));
        assert_eq!(
            other_msg["author"]["pronouns_badge"].as_str(),
            Some("They/Them")
        );

        let mut self_msg = json!({
            "author": { "id": "u_me", "username": "me", "is_self": true, "pronouns": "he/him" }
        });
        assert!(pr.on_incoming_message(&mut self_msg, &ctx_pr));
        assert!(self_msg["author"].get("pronouns_badge").is_none());

        // ViewIcons CDN URL builder always uses .webp for animated hashes.
        assert_eq!(
            build_view_icon_url("https://cdn.discordapp.com/avatars/1", "a_deadbeef", "png", "2048"),
            "https://cdn.discordapp.com/avatars/1/a_deadbeef.webp?size=2048&animated=true"
        );
        assert_eq!(
            build_view_icon_url("https://cdn.discordapp.com/avatars/1", "deadbeef", "png", "512"),
            "https://cdn.discordapp.com/avatars/1/deadbeef.png?size=512"
        );

        // ServerListIndicators mode bitmask.
        assert_eq!(
            format_server_list_indicators(3, 12, 40),
            vec!["12 Online", "40 Servers"]
        );
        assert_eq!(format_server_list_indicators(1, 12, 40), vec!["40 Servers"]);

        // VencordToolbox quick actions respect showPluginMenu.
        assert!(toolbox_quick_actions(true).contains(&"Plugins"));
        assert!(!toolbox_quick_actions(false).contains(&"Plugins"));

        // MutualGroupDMs helper tracking.
        record_group_dm_channel("gdm_1", Some("Weekend Crew"), &["u_alice", "u_bob"]);
        assert!(mutual_group_dms_for_user("u_alice").contains(&"gdm_1".to_owned()));
    }

    #[test]
    fn reply_timestamp_handles_multibyte_utf8_malformed_timestamps_without_panicking() {
        // Malformed UTF-8 timestamps where byte offsets 10 or 5 split multi-byte characters.
        assert_eq!(parse_iso_date_hm("🎉🎉🎉T🎉🎉"), None);
        assert_eq!(parse_iso_date_hm("2026-🎉🎉T12:🎉"), None);
        assert_eq!(parse_iso_date_hm("2026-04-12T🎉🎉"), None);
        assert_eq!(parse_iso_date_hm("éééé-éé-ééTéé:éé"), None);

        let rt = ReplyTimestampPlugin;
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(rt.spec(), &cfg);
        let mut msg = json!({
            "id": "not_a_snowflake",
            "timestamp": "🎉🎉🎉T🎉🎉",
            "referenced_message": {
                "id": "also_not_a_snowflake",
                "timestamp": "2026-🎉🎉T12:🎉"
            }
        });
        assert!(!rt.on_incoming_message(&mut msg, &ctx));
    }

    #[test]
    fn canonical_api_dependencies_and_bounded_caches_clear_on_disable() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _cache_guard = GLOBAL_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        assert_eq!(
            PLATFORM_INDICATORS_SPEC.dependencies,
            &["_api/messageDecorations", "_api/memberListDecorators"]
        );
        assert_eq!(SERVER_LIST_INDICATORS_SPEC.dependencies, &["_api/serverList"]);
        assert_eq!(VIEW_ICONS_SPEC.dependencies, &["_api/dynamicImageModalApi"]);

        let cfg = PhencordConfig::default();

        // FRIEND_NICKNAMES_CACHE capped at MAX_CACHE_ENTRIES and cleared in on_disable().
        for i in 0..(MAX_CACHE_ENTRIES + 32) {
            set_friend_nickname(&format!("u_{i:05}"), Some("nick"));
        }
        assert!(
            FRIEND_NICKNAMES_CACHE
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .len()
                <= MAX_CACHE_ENTRIES
        );
        let smyn = ShowMeYourNamePlugin;
        smyn.on_disable(&PluginContext::new(smyn.spec(), &cfg));
        assert!(FRIEND_NICKNAMES_CACHE
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty());

        // PRONOUNS_CACHE capped at MAX_CACHE_ENTRIES and cleared in on_disable().
        for i in 0..(MAX_CACHE_ENTRIES + 32) {
            let _ = cache_user_pronouns_in_memory(&format!("p_{i:05}"), "they/them");
        }
        assert!(
            PRONOUNS_CACHE
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .by_user
                .len()
                <= MAX_CACHE_ENTRIES
        );
        let pr = UserMessagesPronounsPlugin;
        pr.on_disable(&PluginContext::new(pr.spec(), &cfg));
        assert!(PRONOUNS_CACHE
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .by_user
            .is_empty());

        // MUTUAL_GDM_INDEX capped at MAX_CACHE_ENTRIES and cleared in on_disable().
        for i in 0..(MAX_CACHE_ENTRIES + 32) {
            let cid = format!("ch_{i:05}");
            let uid = format!("mu_{i:05}");
            let _ = record_group_dm_channel_in_memory(&cid, Some("Crew"), &[uid.as_str()]);
        }
        {
            let idx = MUTUAL_GDM_INDEX
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(idx.by_user.len() <= MAX_CACHE_ENTRIES);
            assert!(idx.channel_names.len() <= MAX_CACHE_ENTRIES);
            assert!(idx.total_edges() <= MAX_MUTUAL_GDM_TOTAL_EDGES);
        }
        let gdm = MutualGroupDmsPlugin;
        gdm.on_disable(&PluginContext::new(gdm.spec(), &cfg));
        {
            let idx = MUTUAL_GDM_INDEX
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(idx.by_user.is_empty());
            assert!(idx.channel_names.is_empty());
            assert_eq!(idx.total_edges(), 0);
        }

        // Untrusted incoming `is_self` / `friend_nick` must NOT poison global caches.
        set_pronouns_self_user(Some("real_self_id"));
        let mut spoofed_self = json!({
            "author": { "id": "attacker_id", "username": "eve", "is_self": true, "pronouns": "any" }
        });
        let _ = pr.on_incoming_message(&mut spoofed_self, &PluginContext::new(pr.spec(), &cfg));
        assert_eq!(
            PRONOUNS_CACHE
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .self_user_id
                .as_deref(),
            Some("real_self_id")
        );
        pr.on_disable(&PluginContext::new(pr.spec(), &cfg));

        let mut spoofed_nick = json!({
            "author": { "id": "victim_id", "username": "bob", "friend_nick": "POISONED" }
        });
        let _ = smyn.on_incoming_message(&mut spoofed_nick, &PluginContext::new(smyn.spec(), &cfg));
        assert!(FRIEND_NICKNAMES_CACHE
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get("victim_id")
            .is_none());
    }
}
