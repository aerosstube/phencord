//! Native UI & rendering enhancement plugins (A–M) ported from Vencord for Discord Phoenix.
//!
//! Includes 16 native plugins:
//! - `accountPanelServerProfile` (`AccountPanelServerProfile`)
//! - `alwaysAnimate` (`AlwaysAnimate`)
//! - `betterFolders` (`BetterFolders`)
//! - `betterGifAltText` (`BetterGifAltText`)
//! - `betterGifPicker` (`BetterGifPicker`)
//! - `betterSearch` (`BetterSearch`)
//! - `betterSettings` (`BetterSettings`)
//! - `dontRoundMyTimestamps` (`DontRoundMyTimestamps`)
//! - `editUsers` (`EditUsers`)
//! - `hideAttachments` (`HideMedia`)
//! - `imageFilename` (`ImageFilename`)
//! - `imageZoom` (`ImageZoom`)
//! - `jumpToTop` (`JumpToTop`)
//! - `loadingQuotes` (`LoadingQuotes`)
//! - `memberCount` (`MemberCount`)
//! - `mentionAvatars` (`MentionAvatars`)

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::plugins::api::{
    mutate_json_content, parse_hex_color, snowflake_timestamp_ms, transform_outside_code, HookCaps,
    NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

/// Returns all 16 native UI/rendering (A–M) plugins registered in this batch.
pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(AccountPanelServerProfilePlugin),
        Box::new(AlwaysAnimatePlugin),
        Box::new(BetterFoldersPlugin),
        Box::new(BetterGifAltTextPlugin),
        Box::new(BetterGifPickerPlugin),
        Box::new(BetterSearchPlugin),
        Box::new(BetterSettingsPlugin),
        Box::new(DontRoundMyTimestampsPlugin),
        Box::new(EditUsersPlugin),
        Box::new(HideAttachmentsPlugin),
        Box::new(ImageFilenamePlugin),
        Box::new(ImageZoomPlugin),
        Box::new(JumpToTopPlugin),
        Box::new(LoadingQuotesPlugin),
        Box::new(MemberCountPlugin),
        Box::new(MentionAvatarsPlugin),
    ]
}

// ---------------------------------------------------------------------------
// 1. AccountPanelServerProfile
// ---------------------------------------------------------------------------

const ACCOUNT_PANEL_SERVER_PROFILE_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "prioritizeServerProfile",
    label: "Prioritize Server Profile",
    description: "Prioritize Server Profile when left clicking your account panel",
    kind: SettingKind::Bool { default: false },
    requires_restart: false,
}];

pub const ACCOUNT_PANEL_SERVER_PROFILE_SPEC: PluginSpec = PluginSpec {
    id: "accountPanelServerProfile",
    name: "AccountPanelServerProfile",
    description: "Right click your account panel in the bottom left to view your profile in the current server",
    authors: &["aerosstube"],
    tags: &["Appearance", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: ACCOUNT_PANEL_SERVER_PROFILE_SETTINGS,
};

pub struct AccountPanelServerProfilePlugin;

impl NativePlugin for AccountPanelServerProfilePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ACCOUNT_PANEL_SERVER_PROFILE_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let prioritize = ctx.bool("prioritizeServerProfile");
        let prio_flag = u8::from(prioritize);
        let hint_outline = if prioritize {
            "1px solid var(--brand-500, #5865f2)"
        } else {
            "none"
        };
        Some(format!(
            "/* Phencord: AccountPanelServerProfile */\n\
             :root {{\n\
               --phencord-account-panel-server-profile: 1;\n\
               --phencord-account-panel-prioritize-server-profile: {prio_flag};\n\
             }}\n\
             [class*=\"panels_\"] [class*=\"avatarWrapper_\"] {{\n\
               cursor: pointer;\n\
               outline: {hint_outline};\n\
               outline-offset: 2px;\n\
             }}\n"
        ))
    }
}

// ---------------------------------------------------------------------------
// 2. AlwaysAnimate
// ---------------------------------------------------------------------------

pub const ALWAYS_ANIMATE_SPEC: PluginSpec = PluginSpec {
    id: "alwaysAnimate",
    name: "AlwaysAnimate",
    description: "Animates anything that can be animated",
    authors: &["aerosstube"],
    tags: &["Appearance", "Fun"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::INCOMING_MESSAGE.0),
    settings: &[],
};

pub struct AlwaysAnimatePlugin;

/// Upgrades a static Discord CDN URL for animated avatar/icon/banner/emoji assets (`a_*`) to `.gif`.
///
/// Only rewrites `/avatars/`, `/icons/`, `/banners/`, and `/emojis/` paths, and never modifies
/// `/attachments/` or signed URLs containing an `hm=` query parameter.
pub fn upgrade_animated_cdn_url(url: &str) -> Option<String> {
    let host_prefix = if url.starts_with("https://cdn.discordapp.com/") {
        "https://cdn.discordapp.com"
    } else if url.starts_with("https://media.discordapp.net/") {
        "https://media.discordapp.net"
    } else {
        return None;
    };
    let rest = &url[host_prefix.len()..];
    let (path, suffix) = match rest.find(['?', '#']) {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, ""),
    };
    if path.contains("/attachments/")
        || path.contains("/ephemeral-attachments/")
        || path.contains("..")
    {
        return None;
    }
    if let Some(query_with_frag) = suffix.strip_prefix('?') {
        let query = query_with_frag.split('#').next().unwrap_or("");
        if query.split('&').any(|pair| {
            pair.split('=')
                .next()
                .is_some_and(|k| k.eq_ignore_ascii_case("hm"))
        }) {
            return None;
        }
    }
    let is_allowed_asset = path.starts_with("/avatars/")
        || path.starts_with("/icons/")
        || path.starts_with("/banners/")
        || path.starts_with("/emojis/");
    if !is_allowed_asset {
        return None;
    }
    let last_slash = path.rfind('/')?;
    let filename = &path[last_slash + 1..];
    if !filename.starts_with("a_") {
        return None;
    }
    let stem = filename
        .strip_suffix(".webp")
        .or_else(|| filename.strip_suffix(".png"))
        .or_else(|| filename.strip_suffix(".WEBP"))
        .or_else(|| filename.strip_suffix(".PNG"))?;
    let mut rebuilt = String::with_capacity(url.len() + 4);
    rebuilt.push_str(host_prefix);
    rebuilt.push_str(&path[..=last_slash]);
    rebuilt.push_str(stem);
    rebuilt.push_str(".gif");
    rebuilt.push_str(suffix);
    Some(rebuilt)
}

fn upgrade_url_field(obj: &mut Map<String, Value>, key: &str) -> bool {
    let Some(cur) = obj.get(key).and_then(Value::as_str) else {
        return false;
    };
    let Some(upgraded) = upgrade_animated_cdn_url(cur) else {
        return false;
    };
    obj.insert(key.to_owned(), Value::String(upgraded));
    true
}

impl NativePlugin for AlwaysAnimatePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ALWAYS_ANIMATE_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: AlwaysAnimate */\n\
             :root {\n\
               --phencord-always-animate: 1;\n\
             }\n\
             [class*=\"avatar_\"],\n\
             [class*=\"guildIcon_\"],\n\
             [class*=\"banner_\"],\n\
             [class*=\"emoji\"],\n\
             [class*=\"stickerAsset_\"] {\n\
               animation-play-state: running !important;\n\
             }\n"
            .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let mut modified = false;

        if let Some(embeds) = msg.get_mut("embeds").and_then(Value::as_array_mut) {
            for embed in embeds {
                let Some(embed_obj) = embed.as_object_mut() else {
                    continue;
                };
                for sub in ["image", "thumbnail"] {
                    if let Some(sub_obj) = embed_obj.get_mut(sub).and_then(Value::as_object_mut) {
                        if upgrade_url_field(sub_obj, "url") {
                            modified = true;
                        }
                        if upgrade_url_field(sub_obj, "proxy_url") {
                            modified = true;
                        }
                    }
                }
                for sub in ["author", "footer"] {
                    if let Some(sub_obj) = embed_obj.get_mut(sub).and_then(Value::as_object_mut) {
                        if upgrade_url_field(sub_obj, "icon_url") {
                            modified = true;
                        }
                        if upgrade_url_field(sub_obj, "proxy_icon_url") {
                            modified = true;
                        }
                    }
                }
            }
        }

        modified
    }
}

// ---------------------------------------------------------------------------
// 3. BetterFolders
// ---------------------------------------------------------------------------

const BETTER_FOLDERS_SHOW_ICON_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Never",
        value: "0",
    },
    SelectChoice {
        label: "Always",
        value: "1",
    },
    SelectChoice {
        label: "When more than one folder is expanded",
        value: "2",
    },
];

const BETTER_FOLDERS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "sidebar",
        label: "Sidebar",
        description: "Display servers from folder on dedicated sidebar",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "sidebarAnim",
        label: "Sidebar Anim",
        description: "Animate opening the folder sidebar",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "closeAllFolders",
        label: "Close All Folders",
        description: "Close all folders when selecting a server not in a folder",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "closeAllHomeButton",
        label: "Close All Home Button",
        description: "Close all folders when clicking on the home button",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "closeOthers",
        label: "Close Others",
        description: "Close other folders when opening a folder",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "closeServerFolder",
        label: "Close Server Folder",
        description: "Close folder when selecting a server in that folder",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "forceOpen",
        label: "Force Open",
        description: "Force a folder to open when switching to a server of that folder",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "keepIcons",
        label: "Keep Icons",
        description: "Keep showing guild icons in the primary guild bar folder when it's open in the BetterFolders sidebar",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "showFolderIcon",
        label: "Show Folder Icon",
        description: "Show the folder icon above the folder guilds in the BetterFolders sidebar",
        kind: SettingKind::Select {
            default: "1",
            options: BETTER_FOLDERS_SHOW_ICON_OPTIONS,
        },
        requires_restart: true,
    },
];

pub const BETTER_FOLDERS_SPEC: PluginSpec = PluginSpec {
    id: "betterFolders",
    name: "BetterFolders",
    description: "Shows server folders on dedicated sidebar and adds folder related improvements",
    authors: &["aerosstube"],
    tags: &["Organisation", "Servers", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: BETTER_FOLDERS_SETTINGS,
};

/// Folder icon visibility mode for `BetterFolders`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderIconMode {
    Never = 0,
    Always = 1,
    MoreThanOne = 2,
}

/// Resolved `BetterFolders` behavior settings snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BetterFoldersSettings {
    pub sidebar: bool,
    pub sidebar_anim: bool,
    pub close_all_folders: bool,
    pub close_all_home_button: bool,
    pub close_others: bool,
    pub close_server_folder: bool,
    pub force_open: bool,
    pub keep_icons: bool,
    pub show_folder_icon: FolderIconMode,
}

impl BetterFoldersSettings {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        let icon_mode = match read_select_or_int(ctx, "showFolderIcon", "1").as_str() {
            "0" => FolderIconMode::Never,
            "2" => FolderIconMode::MoreThanOne,
            _ => FolderIconMode::Always,
        };
        Self {
            sidebar: ctx.bool("sidebar"),
            sidebar_anim: ctx.bool("sidebarAnim"),
            close_all_folders: ctx.bool("closeAllFolders"),
            close_all_home_button: ctx.bool("closeAllHomeButton"),
            close_others: ctx.bool("closeOthers"),
            close_server_folder: ctx.bool("closeServerFolder"),
            force_open: ctx.bool("forceOpen"),
            keep_icons: ctx.bool("keepIcons"),
            show_folder_icon: icon_mode,
        }
    }

    /// Computes next expanded folder set when toggling `folder_id`.
    #[allow(dead_code)]
    pub fn apply_folder_toggle(&self, expanded: &mut BTreeSet<u64>, folder_id: u64) {
        if expanded.contains(&folder_id) {
            expanded.remove(&folder_id);
        } else {
            if self.close_others {
                expanded.clear();
            }
            expanded.insert(folder_id);
        }
    }

    /// Computes next expanded folder set when navigating to a guild (or home when `is_home`).
    #[allow(dead_code)]
    pub fn apply_guild_navigation(
        &self,
        expanded: &mut BTreeSet<u64>,
        containing_folder: Option<u64>,
        is_home: bool,
    ) {
        if is_home {
            if self.close_all_home_button {
                expanded.clear();
            }
            return;
        }
        match containing_folder {
            None => {
                if self.close_all_folders {
                    expanded.clear();
                }
            }
            Some(fid) => {
                if self.close_server_folder {
                    expanded.remove(&fid);
                } else if self.force_open {
                    if self.close_others {
                        expanded.clear();
                    }
                    expanded.insert(fid);
                }
            }
        }
    }
}

fn read_select_or_int(ctx: &PluginContext<'_>, key: &str, default: &str) -> String {
    if let Some(raw) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get(key))
    {
        if let Some(s) = raw.as_str() {
            return s.to_owned();
        }
        if let Some(n) = raw.as_i64() {
            return n.to_string();
        }
    }
    ctx.str(key).if_empty_then(default).to_owned()
}

trait StrExt {
    fn if_empty_then<'a>(&'a self, fallback: &'a str) -> &'a str;
}

impl StrExt for str {
    fn if_empty_then<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.is_empty() {
            fallback
        } else {
            self
        }
    }
}

pub struct BetterFoldersPlugin;

impl NativePlugin for BetterFoldersPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_FOLDERS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let s = BetterFoldersSettings::from_ctx(ctx);
        let sidebar_display = if s.sidebar { "flex" } else { "none" };
        let anim_rule = if s.sidebar_anim {
            "transition: width 200ms cubic-bezier(0.2, 0.8, 0.2, 1), opacity 180ms ease;"
        } else {
            "transition: none !important; animation: none !important;"
        };
        let folder_icon_css = match s.show_folder_icon {
            FolderIconMode::Never => ".vc-betterFolders-sidebar-icon { display: none !important; }",
            FolderIconMode::Always => ".vc-betterFolders-sidebar-icon { display: flex; align-items: center; justify-content: center; }",
            FolderIconMode::MoreThanOne => {
                ".vc-betterFolders-sidebar[data-expanded-count=\"1\"] .vc-betterFolders-sidebar-icon { display: none; }\n\
                 .vc-betterFolders-sidebar .vc-betterFolders-sidebar-icon { display: flex; align-items: center; justify-content: center; }"
            }
        };
        let keep_icons_css = if s.keep_icons {
            "[class*=\"expandedFolderBackground_\"] ~ ul [class*=\"listItem_\"] { display: flex !important; opacity: 1; }"
        } else {
            ".vc-betterFolders-sidebar-open [class*=\"expandedFolderBackground_\"] ~ ul { display: none; }"
        };

        Some(format!(
            "/* Phencord: BetterFolders */\n\
             :root {{\n\
               --phencord-bf-sidebar: {sidebar};\n\
               --phencord-bf-sidebar-anim: {sidebar_anim};\n\
               --phencord-bf-close-all-folders: {close_all};\n\
               --phencord-bf-close-all-home: {close_home};\n\
               --phencord-bf-close-others: {close_others};\n\
               --phencord-bf-close-server-folder: {close_server};\n\
               --phencord-bf-force-open: {force_open};\n\
               --phencord-bf-keep-icons: {keep_icons};\n\
               --phencord-bf-show-folder-icon: {icon_mode};\n\
             }}\n\
             .vc-betterFolders-sidebar {{\n\
               display: {sidebar_display};\n\
               flex-direction: column;\n\
               width: 72px;\n\
               flex-shrink: 0;\n\
               overflow: hidden auto;\n\
               background: var(--background-tertiary, #1e1f22);\n\
               {anim_rule}\n\
             }}\n\
             {folder_icon_css}\n\
             {keep_icons_css}\n",
            sidebar = u8::from(s.sidebar),
            sidebar_anim = u8::from(s.sidebar_anim),
            close_all = u8::from(s.close_all_folders),
            close_home = u8::from(s.close_all_home_button),
            close_others = u8::from(s.close_others),
            close_server = u8::from(s.close_server_folder),
            force_open = u8::from(s.force_open),
            keep_icons = u8::from(s.keep_icons),
            icon_mode = s.show_folder_icon as u8,
        ))
    }
}

// ---------------------------------------------------------------------------
// 4. BetterGifAltText
// ---------------------------------------------------------------------------

pub const BETTER_GIF_ALT_TEXT_SPEC: PluginSpec = PluginSpec {
    id: "betterGifAltText",
    name: "BetterGifAltText",
    description: "Change GIF alt text from simply being 'GIF' to containing the gif tags / filename",
    authors: &["aerosstube"],
    tags: &["Media", "Accessibility", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE,
    settings: &[],
};

pub struct BetterGifAltTextPlugin;

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_query_and_fragment(url: &str) -> &str {
    match url.find(['?', '#']) {
        Some(pos) => &url[..pos],
        None => url,
    }
}

fn url_filename_segment(url: &str) -> Option<&str> {
    let clean = strip_query_and_fragment(url).trim_end_matches('/');
    let seg = clean.rsplit('/').next()?;
    if seg.is_empty() {
        None
    } else {
        Some(seg)
    }
}

fn is_gif_url_or_name(s: &str) -> bool {
    let lower = strip_query_and_fragment(s).to_ascii_lowercase();
    lower.ends_with(".gif")
        || lower.ends_with(".gifv")
        || lower.contains("tenor.com/")
        || lower.contains("giphy.com/")
        || lower.contains("klipy.com/")
}

fn is_gif_attachment(att: &Map<String, Value>) -> bool {
    if let Some(ct) = att.get("content_type").and_then(Value::as_str) {
        if ct.to_ascii_lowercase().starts_with("image/gif") {
            return true;
        }
    }
    for key in ["filename", "url", "proxy_url"] {
        if let Some(s) = att.get(key).and_then(Value::as_str) {
            if is_gif_url_or_name(s) {
                return true;
            }
        }
    }
    false
}

fn is_gif_embed(embed: &Map<String, Value>) -> bool {
    if let Some(t) = embed.get("type").and_then(Value::as_str) {
        if t.eq_ignore_ascii_case("gifv") {
            return true;
        }
    }
    if let Some(u) = embed.get("url").and_then(Value::as_str) {
        if is_gif_url_or_name(u) {
            return true;
        }
    }
    for sub in ["image", "thumbnail", "video"] {
        if let Some(sub_obj) = embed.get(sub).and_then(Value::as_object) {
            for k in ["url", "proxy_url"] {
                if let Some(u) = sub_obj.get(k).and_then(Value::as_str) {
                    if is_gif_url_or_name(u) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn is_generic_gif_description(desc: Option<&str>) -> bool {
    match desc {
        None => true,
        Some(s) => {
            let trimmed = s.trim();
            trimmed.is_empty() || trimmed.eq_ignore_ascii_case("gif")
        }
    }
}

fn looks_like_opaque_id_token(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    if token.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    // Giphy / Tenor style mixed alphanumeric slug IDs (e.g. `JIX9t2j0ZTN9S`).
    let has_digit = token.bytes().any(|b| b.is_ascii_digit());
    let has_upper = token.bytes().any(|b| b.is_ascii_uppercase());
    let has_lower = token.bytes().any(|b| b.is_ascii_lowercase());
    token.len() >= 8 && has_digit && (has_upper || has_lower) && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Converts a GIF filename or URL slug into human-readable alt text (`"GIF - <words>"`).
pub fn derive_gif_alt_text(raw: &str) -> Option<String> {
    let segment = url_filename_segment(raw)?;
    let decoded = percent_decode(segment);
    let mut base = decoded.trim();

    for ext in [".gifv", ".gif", ".mp4", ".webm", ".webp", ".png", ".jpg", ".jpeg"] {
        if let Some(prefix_len) = base.len().checked_sub(ext.len()) {
            if prefix_len > 0
                && base.is_char_boundary(prefix_len)
                && base[prefix_len..].eq_ignore_ascii_case(ext)
            {
                base = &base[..prefix_len];
                break;
            }
        }
    }

    let mut tokens: Vec<&str> = base
        .split(['-', '_', '+', '.', '/', ' ', '\t'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();

    // Strip trailing numeric/opaque provider IDs (e.g. Tenor `-gif-22954713`) while keeping real words.
    while tokens.len() > 1 {
        let Some(&last) = tokens.last() else {
            break;
        };
        if looks_like_opaque_id_token(last) || last.eq_ignore_ascii_case("gif") {
            tokens.pop();
        } else {
            break;
        }
    }

    if tokens.is_empty() {
        return None;
    }

    let joined = tokens.join(" ");
    let lower = joined.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "gif" | "tenor" | "giphy" | "media" | "image" | "untitled"
    ) || looks_like_opaque_id_token(&joined)
    {
        return None;
    }

    Some(format!("GIF - {joined}"))
}

impl NativePlugin for BetterGifAltTextPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_GIF_ALT_TEXT_SPEC
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let mut modified = false;

        if let Some(attachments) = msg.get_mut("attachments").and_then(Value::as_array_mut) {
            for att in attachments {
                let Some(att_obj) = att.as_object_mut() else {
                    continue;
                };
                if !is_gif_attachment(att_obj) {
                    continue;
                }
                let existing = att_obj.get("description").and_then(Value::as_str);
                if !is_generic_gif_description(existing) {
                    continue;
                }
                let alt = att_obj
                    .get("filename")
                    .and_then(Value::as_str)
                    .and_then(derive_gif_alt_text)
                    .or_else(|| {
                        att_obj
                            .get("url")
                            .and_then(Value::as_str)
                            .and_then(derive_gif_alt_text)
                    })
                    .or_else(|| {
                        att_obj
                            .get("proxy_url")
                            .and_then(Value::as_str)
                            .and_then(derive_gif_alt_text)
                    });
                if let Some(alt_text) = alt {
                    att_obj.insert("description".to_owned(), Value::String(alt_text));
                    modified = true;
                }
            }
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(Value::as_array_mut) {
            for embed in embeds {
                let Some(embed_obj) = embed.as_object_mut() else {
                    continue;
                };
                if !is_gif_embed(embed_obj) {
                    continue;
                }
                let existing = embed_obj.get("description").and_then(Value::as_str);
                if !is_generic_gif_description(existing) {
                    continue;
                }
                let candidate_urls = [
                    embed_obj.get("url").and_then(Value::as_str),
                    embed_obj
                        .get("image")
                        .and_then(|v| v.get("url"))
                        .and_then(Value::as_str),
                    embed_obj
                        .get("thumbnail")
                        .and_then(|v| v.get("url"))
                        .and_then(Value::as_str),
                    embed_obj
                        .get("video")
                        .and_then(|v| v.get("url"))
                        .and_then(Value::as_str),
                ];
                let alt = candidate_urls.into_iter().flatten().find_map(derive_gif_alt_text);
                if let Some(alt_text) = alt {
                    embed_obj.insert("description".to_owned(), Value::String(alt_text));
                    modified = true;
                }
            }
        }

        modified
    }
}

// ---------------------------------------------------------------------------
// 5. BetterGifPicker
// ---------------------------------------------------------------------------

pub const BETTER_GIF_PICKER_SPEC: PluginSpec = PluginSpec {
    id: "betterGifPicker",
    name: "BetterGifPicker",
    description: "Makes the gif picker open the favourite category by default",
    authors: &["aerosstube"],
    tags: &["Emotes", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

pub struct BetterGifPickerPlugin;

impl NativePlugin for BetterGifPickerPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_GIF_PICKER_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: BetterGifPicker */\n\
             :root {\n\
               --phencord-gif-picker-default-tab: favorites;\n\
             }\n\
             [class*=\"gifPicker_\"] [class*=\"categoryFade_\"][data-category=\"favorites\"],\n\
             [class*=\"gifPicker_\"] [class*=\"favoriteCategory_\"] {\n\
               order: -1 !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 6. BetterSearch
// ---------------------------------------------------------------------------

pub const BETTER_SEARCH_SPEC: PluginSpec = PluginSpec {
    id: "betterSearch",
    name: "BetterSearch",
    description: "Allows you to use channel message search options that aren't normally available",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

/// Extended Discord channel search filter tokens unlocked by `BetterSearch`.
pub const EXTENDED_SEARCH_FILTERS: &[&str] = &[
    "from:",
    "mentions:",
    "has:",
    "before:",
    "during:",
    "after:",
    "in:",
    "pinned:",
    "author_type:",
];

pub struct BetterSearchPlugin;

impl NativePlugin for BetterSearchPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_SEARCH_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(format!(
            "/* Phencord: BetterSearch */\n\
             :root {{\n\
               --phencord-better-search: 1;\n\
               --phencord-better-search-filter-count: {};\n\
             }}\n\
             [class*=\"searchFilter_\"],\n\
             [class*=\"searchAnswer_\"] {{\n\
               max-width: none;\n\
             }}\n\
             [class*=\"resultsGroup_\"] {{\n\
               max-height: 70vh;\n\
               overflow-y: auto;\n\
             }}\n",
            EXTENDED_SEARCH_FILTERS.len()
        ))
    }
}

// ---------------------------------------------------------------------------
// 7. BetterSettings
// ---------------------------------------------------------------------------

const BETTER_SETTINGS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "disableFade",
        label: "Disable Fade",
        description: "Disable the crossfade animation",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "organizeMenu",
        label: "Organize Menu",
        description: "Organizes the settings cog context menu into categories",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "eagerLoad",
        label: "Eager Load",
        description: "Removes the loading delay when opening the menu for the first time",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

pub const BETTER_SETTINGS_SPEC: PluginSpec = PluginSpec {
    id: "betterSettings",
    name: "BetterSettings",
    description: "Enhances your settings-menu-opening experience",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation", "Organisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: BETTER_SETTINGS_SETTINGS,
};

pub struct BetterSettingsPlugin;

impl NativePlugin for BetterSettingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_SETTINGS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let disable_fade = ctx.bool("disableFade");
        let organize_menu = ctx.bool("organizeMenu");
        let eager_load = ctx.bool("eagerLoad");

        let mut css = format!(
            "/* Phencord: BetterSettings */\n\
             :root {{\n\
               --phencord-better-settings-disable-fade: {};\n\
               --phencord-better-settings-organize-menu: {};\n\
               --phencord-better-settings-eager-load: {};\n\
             }}\n",
            u8::from(disable_fade),
            u8::from(organize_menu),
            u8::from(eager_load),
        );

        if disable_fade {
            css.push_str(
                "[class*=\"layers_\"] > [class*=\"layer_\"],\n\
                 [class*=\"standardSidebarView_\"] {\n\
                   transition: none !important;\n\
                   animation: none !important;\n\
                 }\n",
            );
        }
        if organize_menu {
            css.push_str(
                "[id=\"user-settings-cog\"] [role=\"group\"] {\n\
                   padding-block: 4px;\n\
                   border-bottom: 1px solid var(--background-modifier-accent, rgba(255,255,255,0.08));\n\
                 }\n",
            );
        }
        if eager_load {
            css.push_str(
                "[class*=\"standardSidebarView_\"] [class*=\"sidebarRegion_\"],\n\
                 [class*=\"standardSidebarView_\"] [class*=\"contentRegion_\"] {\n\
                   content-visibility: visible;\n\
                 }\n",
            );
        }

        Some(css)
    }
}

// ---------------------------------------------------------------------------
// 8. DontRoundMyTimestamps
// ---------------------------------------------------------------------------

pub const DONT_ROUND_MY_TIMESTAMPS_SPEC: PluginSpec = PluginSpec {
    id: "dontRoundMyTimestamps",
    name: "DontRoundMyTimestamps",
    description: "Always rounds relative timestamps down, so 7.6y becomes 7y instead of 8y",
    authors: &["aerosstube"],
    tags: &["Appearance", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

pub struct DontRoundMyTimestampsPlugin;

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

/// Parses an ISO-8601 / RFC-3339 timestamp string into UTC milliseconds since Unix epoch.
pub fn parse_iso8601_timestamp_ms(input: &str) -> Option<u64> {
    let s = input.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }

    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let minute: u32 = s.get(14..16)?.parse().ok()?;
    let second: u32 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    let mut rest = &s[19..];
    let mut millis: i64 = 0;

    if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let frac = &after_dot[..frac_len];
        let mut scale = 100i64;
        for b in frac.bytes().take(3) {
            millis += i64::from(b - b'0') * scale;
            scale /= 10;
        }
        rest = &after_dot[frac_len..];
    }

    let tz_offset_secs: i64 = if rest.is_empty() || rest.eq_ignore_ascii_case("Z") {
        0
    } else if let Some(sign) = rest.as_bytes().first().copied() {
        let mult = match sign {
            b'+' => 1i64,
            b'-' => -1i64,
            _ => return None,
        };
        let tz = &rest[1..];
        let (th, tm) = if tz.len() == 5 && tz.as_bytes().get(2) == Some(&b':') {
            (tz.get(0..2)?.parse::<i64>().ok()?, tz.get(3..5)?.parse::<i64>().ok()?)
        } else if tz.len() == 4 {
            (tz.get(0..2)?.parse::<i64>().ok()?, tz.get(2..4)?.parse::<i64>().ok()?)
        } else {
            return None;
        };
        if th > 23 || tm > 59 {
            return None;
        }
        mult * (th * 3600 + tm * 60)
    } else {
        0
    };

    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?
        .checked_sub(tz_offset_secs)?;
    let total_ms = secs.checked_mul(1000)?.checked_add(millis)?;
    u64::try_from(total_ms).ok()
}

/// Extracts an incoming Discord message's UTC creation timestamp in ms from `timestamp` or `id`.
pub fn extract_message_timestamp_ms(msg: &Value) -> Option<u64> {
    if let Some(ts) = msg.get("timestamp").and_then(Value::as_str) {
        if let Some(ms) = parse_iso8601_timestamp_ms(ts) {
            return Some(ms);
        }
    }
    msg.get("id")
        .and_then(Value::as_str)
        .and_then(snowflake_timestamp_ms)
}

/// Formats UTC epoch milliseconds as an exact unrounded timestamp (`YYYY-MM-DD HH:MM:SS UTC`).
pub fn format_exact_utc_timestamp(timestamp_ms: u64) -> String {
    let total_secs = (timestamp_ms / 1000) as i64;
    let days = total_secs.div_euclid(86_400);
    let sec_of_day = total_secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    let hour = sec_of_day / 3600;
    let minute = (sec_of_day % 3600) / 60;
    let second = sec_of_day % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Formats relative elapsed time strictly rounded DOWN (floored): `7.6y` -> `"7y ago"`.
pub fn format_floored_relative(timestamp_ms: u64, now_ms: u64) -> String {
    const MIN: u64 = 60;
    const HOUR: u64 = 3_600;
    const DAY: u64 = 86_400;
    const MONTH: u64 = 30 * DAY;
    const YEAR: u64 = 365 * DAY;

    let is_future = timestamp_ms > now_ms;
    let diff_secs = timestamp_ms.abs_diff(now_ms) / 1000;

    let unit = if diff_secs >= YEAR {
        format!("{}y", diff_secs / YEAR)
    } else if diff_secs >= MONTH {
        format!("{}mo", diff_secs / MONTH)
    } else if diff_secs >= DAY {
        format!("{}d", diff_secs / DAY)
    } else if diff_secs >= HOUR {
        format!("{}h", diff_secs / HOUR)
    } else if diff_secs >= MIN {
        format!("{}m", diff_secs / MIN)
    } else {
        format!("{diff_secs}s")
    };

    if is_future {
        format!("in {unit}")
    } else {
        format!("{unit} ago")
    }
}

/// Annotates `<t:UNIX:R>` relative timestamp tags outside code blocks with floored values.
fn annotate_relative_tags_in_content(content: &str, now_ms: u64) -> Option<String> {
    let mut changed = false;
    let updated = transform_outside_code(content, |chunk| {
        let mut out = String::with_capacity(chunk.len());
        let mut rest = chunk;
        while let Some(pos) = rest.find("<t:") {
            out.push_str(&rest[..pos]);
            let after = &rest[pos..];
            let Some(close) = after.find('>') else {
                out.push_str(after);
                return out;
            };
            let tag = &after[..=close];
            let inner = &after[3..close];
            let after_tag = &after[close + 1..];

            let mut annotated = false;
            if let Some((secs_str, style)) = inner.split_once(':') {
                if style == "R" && !after_tag.starts_with(" [") {
                    if let Ok(secs) = secs_str.parse::<u64>() {
                        let rel = format_floored_relative(secs.saturating_mul(1000), now_ms);
                        out.push_str(tag);
                        out.push_str(" [");
                        out.push_str(&rel);
                        out.push(']');
                        changed = true;
                        annotated = true;
                    }
                }
            }
            if !annotated {
                out.push_str(tag);
            }
            rest = after_tag;
        }
        out.push_str(rest);
        out
    });
    if changed {
        Some(updated)
    } else {
        None
    }
}

/// Applies unrounded timestamp annotation to `msg` relative to `now_ms` (deterministic for tests).
pub fn annotate_message_timestamps(msg: &mut Value, now_ms: u64) -> bool {
    let mut modified = false;

    if mutate_json_content(msg, |c| annotate_relative_tags_in_content(c, now_ms)) {
        modified = true;
    }

    if let Some(ts_ms) = extract_message_timestamp_ms(msg) {
        let annotation = json!({
            "timestamp_ms": ts_ms,
            "exact_utc": format_exact_utc_timestamp(ts_ms),
            "relative_floored": format_floored_relative(ts_ms, now_ms),
        });
        if let Some(obj) = msg.as_object_mut() {
            if obj.get("phencord_timestamp") != Some(&annotation) {
                obj.insert("phencord_timestamp".to_owned(), annotation);
                modified = true;
            }
        }
    }

    modified
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl NativePlugin for DontRoundMyTimestampsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &DONT_ROUND_MY_TIMESTAMPS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: DontRoundMyTimestamps */\n\
             :root {\n\
               --phencord-timestamp-rounding: floor;\n\
             }\n"
            .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        annotate_message_timestamps(msg, current_unix_ms())
    }
}

// ---------------------------------------------------------------------------
// 9. EditUsers
// ---------------------------------------------------------------------------

pub const EDIT_USERS_SPEC: PluginSpec = PluginSpec {
    id: "editUsers",
    name: "EditUsers",
    description: "Customize how users appear in your Discord client.",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::LOCAL_STORE.0 | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: &[],
};

/// Local per-user visual override managed by `EditUsers`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

const MAX_EDIT_USERS_ENTRIES: usize = 1024;

#[derive(Default)]
struct EditUsersState {
    hydrated: bool,
    users: BTreeMap<String, UserOverride>,
}

static EDIT_USERS_STATE: LazyLock<RwLock<EditUsersState>> =
    LazyLock::new(|| RwLock::new(EditUsersState::default()));

/// Parses persisted `EditUsers` store JSON into a bounded user override map.
pub fn parse_user_overrides_store(val: &Value) -> BTreeMap<String, UserOverride> {
    let source = val
        .get("users")
        .and_then(Value::as_object)
        .or_else(|| val.as_object());
    let Some(map) = source else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (uid, raw) in map {
        if out.len() >= MAX_EDIT_USERS_ENTRIES {
            break;
        }
        if let Ok(ov) = serde_json::from_value::<UserOverride>(raw.clone()) {
            out.insert(uid.clone(), ov);
        }
    }
    out
}

/// Serializes a user override map to the canonical `EditUsers` store JSON format.
#[allow(dead_code)]
pub fn serialize_user_overrides_store(users: &BTreeMap<String, UserOverride>) -> Value {
    json!({ "users": users })
}

fn hydrate_edit_users_if_needed(ctx: &PluginContext<'_>) {
    let already = EDIT_USERS_STATE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .hydrated;
    if already {
        return;
    }
    let loaded = parse_user_overrides_store(&ctx.load_store());
    let mut st = EDIT_USERS_STATE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !st.hydrated {
        for (k, v) in loaded {
            if st.users.len() >= MAX_EDIT_USERS_ENTRIES && !st.users.contains_key(&k) {
                break;
            }
            st.users.entry(k).or_insert(v);
        }
        st.hydrated = true;
    }
}

/// Sets or updates a local per-user override and persists it to `ctx.save_store()`.
#[allow(dead_code)]
pub fn set_user_override(user_id: &str, ov: UserOverride, ctx: &PluginContext<'_>) {
    hydrate_edit_users_if_needed(ctx);
    let snapshot = {
        let mut st = EDIT_USERS_STATE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !st.users.contains_key(user_id) && st.users.len() >= MAX_EDIT_USERS_ENTRIES {
            if let Some(oldest_key) = st.users.keys().next().cloned() {
                st.users.remove(&oldest_key);
            }
        }
        st.users.insert(user_id.to_owned(), ov);
        serialize_user_overrides_store(&st.users)
    };
    ctx.save_store(&snapshot);
}

/// Removes a local per-user override and persists the change to `ctx.save_store()`.
#[allow(dead_code)]
pub fn remove_user_override(user_id: &str, ctx: &PluginContext<'_>) {
    hydrate_edit_users_if_needed(ctx);
    let snapshot = {
        let mut st = EDIT_USERS_STATE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.users.remove(user_id);
        serialize_user_overrides_store(&st.users)
    };
    ctx.save_store(&snapshot);
}

/// Returns the currently active local override for `user_id`, if any.
#[allow(dead_code)]
pub fn get_user_override(user_id: &str) -> Option<UserOverride> {
    EDIT_USERS_STATE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .users
        .get(user_id)
        .cloned()
}

fn apply_single_user_override(
    user_obj: &mut Map<String, Value>,
    member_obj: Option<&mut Map<String, Value>>,
    ov: &UserOverride,
) -> bool {
    let mut modified = false;

    if let Some(ref nick) = ov.nickname {
        if !nick.is_empty() {
            let needs_global = user_obj.get("global_name").and_then(Value::as_str) != Some(nick.as_str());
            if needs_global {
                user_obj.insert("global_name".to_owned(), Value::String(nick.clone()));
                modified = true;
            }
            if let Some(member) = member_obj {
                let needs_nick = member.get("nick").and_then(Value::as_str) != Some(nick.as_str());
                if needs_nick {
                    member.insert("nick".to_owned(), Value::String(nick.clone()));
                    modified = true;
                }
            }
        }
    }

    if let Some(ref avatar) = ov.avatar {
        if !avatar.is_empty() {
            let needs_avatar = user_obj.get("avatar").and_then(Value::as_str) != Some(avatar.as_str());
            if needs_avatar {
                user_obj.insert("avatar".to_owned(), Value::String(avatar.clone()));
                modified = true;
            }
        }
    }

    modified
}

/// Applies `overrides` to author, member, mentions, and replied-to author on an incoming message.
pub fn apply_user_overrides_to_message(
    msg: &mut Value,
    overrides: &BTreeMap<String, UserOverride>,
) -> bool {
    if overrides.is_empty() {
        return false;
    }
    let mut modified = false;

    let author_id = msg
        .get("author")
        .and_then(|a| a.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(uid) = author_id {
        if let Some(ov) = overrides.get(&uid) {
            if let Some(root) = msg.as_object_mut() {
                if let Some(author) = root.get_mut("author").and_then(Value::as_object_mut) {
                    if apply_single_user_override(author, None, ov) {
                        modified = true;
                    }
                }
                if let Some(ref nick) = ov.nickname {
                    if !nick.is_empty() {
                        if let Some(member) = root.get_mut("member").and_then(Value::as_object_mut) {
                            if member.get("nick").and_then(Value::as_str) != Some(nick.as_str()) {
                                member.insert("nick".to_owned(), Value::String(nick.clone()));
                                modified = true;
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(mentions) = msg.get_mut("mentions").and_then(Value::as_array_mut) {
        for mention in mentions {
            let Some(m_obj) = mention.as_object_mut() else {
                continue;
            };
            let Some(uid) = m_obj.get("id").and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };
            let Some(ov) = overrides.get(&uid) else {
                continue;
            };
            if apply_single_user_override(m_obj, None, ov) {
                modified = true;
            }
            if let Some(ref nick) = ov.nickname {
                if !nick.is_empty() {
                    if let Some(member) = m_obj.get_mut("member").and_then(Value::as_object_mut) {
                        if member.get("nick").and_then(Value::as_str) != Some(nick.as_str()) {
                            member.insert("nick".to_owned(), Value::String(nick.clone()));
                            modified = true;
                        }
                    }
                }
            }
        }
    }

    if let Some(ref_msg) = msg.get_mut("referenced_message") {
        if ref_msg.is_object() && apply_user_overrides_to_message(ref_msg, overrides) {
            modified = true;
        }
    }

    modified
}

pub struct EditUsersPlugin;

impl NativePlugin for EditUsersPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &EDIT_USERS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        hydrate_edit_users_if_needed(ctx);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = EDIT_USERS_STATE
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.users.clear();
            st.hydrated = false;
        }
        ctx.clear_css();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        let mut css = String::from(
            "/* Phencord: EditUsers */\n\
             :root {\n\
               --phencord-edit-users: 1;\n\
             }\n\
             .vc-eu-tag {\n\
               display: inline-flex;\n\
               align-items: center;\n\
               margin-left: 4px;\n\
               padding: 0 4px;\n\
               border-radius: 3px;\n\
               font-size: 0.625rem;\n\
               font-weight: 600;\n\
               text-transform: uppercase;\n\
             }\n",
        );

        let st = EDIT_USERS_STATE
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (uid, ov) in &st.users {
            if !uid.bytes().all(|b| b.is_ascii_digit()) || uid.is_empty() {
                continue;
            }
            if let Some(ref raw_color) = ov.color {
                if let Some(c) = parse_hex_color(raw_color) {
                    css.push_str(&format!(
                        "[data-author-id=\"{uid}\"] [class*=\"username_\"] {{\n\
                           color: rgba({}, {}, {}, {:.3}) !important;\n\
                         }}\n",
                        c.r,
                        c.g,
                        c.b,
                        f32::from(c.a) / 255.0
                    ));
                }
            }
        }

        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let st = EDIT_USERS_STATE
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply_user_overrides_to_message(msg, &st.users)
    }
}

// ---------------------------------------------------------------------------
// 10. HideMedia (id: "hideAttachments")
// ---------------------------------------------------------------------------

pub const HIDE_ATTACHMENTS_SPEC: PluginSpec = PluginSpec {
    id: "hideAttachments",
    name: "HideMedia",
    description: "Hide attachments and embeds for individual messages via hover button",
    authors: &["aerosstube"],
    tags: &["Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/messageUpdater"],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: &[],
};

const MSG_FLAG_SUPPRESS_EMBEDS: u64 = 1 << 2;
const MAX_HIDE_MEDIA_IDS: usize = 2048;

#[derive(Default)]
struct HideMediaState {
    hydrated: bool,
    hidden_ids: BTreeSet<String>,
    revealed_ids: BTreeSet<String>,
}

static HIDE_MEDIA_STATE: LazyLock<RwLock<HideMediaState>> =
    LazyLock::new(|| RwLock::new(HideMediaState::default()));

fn insert_bounded_id(set: &mut BTreeSet<String>, id: String) {
    if !set.contains(&id) && set.len() >= MAX_HIDE_MEDIA_IDS {
        if let Some(oldest) = set.iter().next().cloned() {
            set.remove(&oldest);
        }
    }
    set.insert(id);
}

fn hydrate_hide_media_if_needed(ctx: &PluginContext<'_>) {
    let already = HIDE_MEDIA_STATE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .hydrated;
    if already {
        return;
    }
    let val = ctx.load_store();
    let loaded_hidden: Vec<String> = val
        .get("hidden_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(MAX_HIDE_MEDIA_IDS)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let loaded_revealed: Vec<String> = val
        .get("revealed_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(MAX_HIDE_MEDIA_IDS)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut st = HIDE_MEDIA_STATE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !st.hydrated {
        for id in loaded_hidden {
            insert_bounded_id(&mut st.hidden_ids, id);
        }
        for id in loaded_revealed {
            insert_bounded_id(&mut st.revealed_ids, id);
        }
        st.hydrated = true;
    }
}

/// Marks a specific message ID as revealed so `HideMedia` does not strip its media previews.
#[allow(dead_code)]
pub fn reveal_message_media(message_id: &str, ctx: &PluginContext<'_>) {
    hydrate_hide_media_if_needed(ctx);
    let snapshot = {
        let mut st = HIDE_MEDIA_STATE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.hidden_ids.remove(message_id);
        insert_bounded_id(&mut st.revealed_ids, message_id.to_owned());
        json!({
            "hidden_ids": st.hidden_ids,
            "revealed_ids": st.revealed_ids,
        })
    };
    ctx.save_store(&snapshot);
}

/// Explicitly hides media for an individual message ID via user action.
#[allow(dead_code)]
pub fn hide_message_media(message_id: &str, ctx: &PluginContext<'_>) {
    hydrate_hide_media_if_needed(ctx);
    let snapshot = {
        let mut st = HIDE_MEDIA_STATE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.revealed_ids.remove(message_id);
        insert_bounded_id(&mut st.hidden_ids, message_id.to_owned());
        json!({
            "hidden_ids": st.hidden_ids,
            "revealed_ids": st.revealed_ids,
        })
    };
    ctx.save_store(&snapshot);
}

pub struct HideAttachmentsPlugin;

impl NativePlugin for HideAttachmentsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &HIDE_ATTACHMENTS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        hydrate_hide_media_if_needed(ctx);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = HIDE_MEDIA_STATE
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.hidden_ids.clear();
            st.revealed_ids.clear();
            st.hydrated = false;
        }
        ctx.clear_css();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: HideMedia (hideAttachments) */\n\
             :root {\n\
               --phencord-hide-media: 1;\n\
             }\n\
             .vc-hideAttachments-hidden [class*=\"messageAttachment_\"],\n\
             .vc-hideAttachments-hidden [class*=\"embedWrapper_\"],\n\
             .vc-hideAttachments-hidden [class*=\"mediaAttachmentsContainer_\"],\n\
             .vc-hideAttachments-hidden [class*=\"mosaicItem_\"] {\n\
               display: none !important;\n\
             }\n\
             .vc-hideAttachments-btn {\n\
               cursor: pointer;\n\
               opacity: 0.85;\n\
             }\n\
             .vc-hideAttachments-btn:hover {\n\
               opacity: 1;\n\
             }\n"
            .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(msg_id) = msg.get("id").and_then(Value::as_str) else {
            return false;
        };
        let is_explicitly_hidden = {
            let st = HIDE_MEDIA_STATE
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.hidden_ids.contains(msg_id) && !st.revealed_ids.contains(msg_id)
        };
        if !is_explicitly_hidden {
            return false;
        }

        let has_attachments = msg
            .get("attachments")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let has_embeds = msg
            .get("embeds")
            .and_then(Value::as_array)
            .is_some_and(|e| !e.is_empty());

        if !has_attachments && !has_embeds {
            return false;
        }

        let mut modified = false;

        let cur_flags = msg.get("flags").and_then(Value::as_u64).unwrap_or(0);
        let new_flags = cur_flags | MSG_FLAG_SUPPRESS_EMBEDS;
        if let Some(root) = msg.as_object_mut() {
            if new_flags != cur_flags || !root.contains_key("flags") {
                root.insert("flags".to_owned(), Value::from(new_flags));
                modified = true;
            }
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(Value::as_array_mut) {
            if !embeds.is_empty() {
                embeds.clear();
                modified = true;
            }
        }

        if let Some(attachments) = msg.get_mut("attachments").and_then(Value::as_array_mut) {
            for att in attachments {
                let Some(att_obj) = att.as_object_mut() else {
                    continue;
                };
                // Only strip optional preview-dimension/placeholder hints; never remove required
                // Discord `Attachment` fields (`id`, `filename`, `size`, `url`, `proxy_url`).
                for preview_field in ["width", "height", "placeholder", "placeholder_version"] {
                    if att_obj.remove(preview_field).is_some() {
                        modified = true;
                    }
                }
            }
        }

        modified
    }
}

// ---------------------------------------------------------------------------
// 11. ImageFilename
// ---------------------------------------------------------------------------

const IMAGE_FILENAME_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "showFullUrl",
    label: "Show Full Url",
    description: "Show the full URL of the image instead of just the file name. Always enabled for GIFs because they usually have no meaningful file name",
    kind: SettingKind::Bool { default: false },
    requires_restart: false,
}];

pub const IMAGE_FILENAME_SPEC: PluginSpec = PluginSpec {
    id: "imageFilename",
    name: "ImageFilename",
    description: "Display the file name of images & GIFs as a tooltip when hovering over them",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: IMAGE_FILENAME_SETTINGS,
};

pub struct ImageFilenamePlugin;

fn is_image_url_or_name(s: &str) -> bool {
    if is_gif_url_or_name(s) {
        return true;
    }
    let lower = strip_query_and_fragment(s).to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".avif", ".bmp", ".svg", ".ico"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn is_image_or_gif_attachment(att: &Map<String, Value>) -> bool {
    if let Some(ct) = att.get("content_type").and_then(Value::as_str) {
        if ct.to_ascii_lowercase().starts_with("image/") {
            return true;
        }
    }
    for key in ["filename", "url", "proxy_url"] {
        if let Some(s) = att.get(key).and_then(Value::as_str) {
            if is_image_url_or_name(s) {
                return true;
            }
        }
    }
    false
}

/// Computes the hover tooltip label for an image or GIF media item.
pub fn compute_image_filename_label(
    filename: Option<&str>,
    url: Option<&str>,
    is_gif: bool,
    show_full_url: bool,
) -> Option<String> {
    if show_full_url || is_gif {
        if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
            return Some(u.to_owned());
        }
    }
    if let Some(name) = filename.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(percent_decode(name));
    }
    url.and_then(url_filename_segment).map(percent_decode)
}

impl NativePlugin for ImageFilenamePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IMAGE_FILENAME_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_full_url = ctx.bool("showFullUrl");
        Some(format!(
            "/* Phencord: ImageFilename */\n\
             :root {{\n\
               --phencord-image-filename: 1;\n\
               --phencord-image-filename-full-url: {};\n\
             }}\n\
             [class*=\"imageWrapper_\"][title] {{\n\
               position: relative;\n\
             }}\n\
             [class*=\"imageWrapper_\"][title]:hover::after {{\n\
               content: attr(title);\n\
               position: absolute;\n\
               left: 6px;\n\
               bottom: 6px;\n\
               max-width: calc(100% - 12px);\n\
               padding: 2px 6px;\n\
               border-radius: 4px;\n\
               background: rgba(0, 0, 0, 0.78);\n\
               color: #fff;\n\
               font-size: 12px;\n\
               white-space: nowrap;\n\
               overflow: hidden;\n\
               text-overflow: ellipsis;\n\
               pointer-events: none;\n\
               z-index: 10;\n\
             }}\n",
            u8::from(show_full_url),
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let show_full_url = ctx.bool("showFullUrl");
        let mut modified = false;

        if let Some(attachments) = msg.get_mut("attachments").and_then(Value::as_array_mut) {
            for att in attachments {
                let Some(att_obj) = att.as_object_mut() else {
                    continue;
                };
                if !is_image_or_gif_attachment(att_obj) {
                    continue;
                }
                let is_gif = is_gif_attachment(att_obj);
                let filename = att_obj.get("filename").and_then(Value::as_str).map(str::to_owned);
                let url = att_obj
                    .get("url")
                    .and_then(Value::as_str)
                    .or_else(|| att_obj.get("proxy_url").and_then(Value::as_str))
                    .map(str::to_owned);

                // Preserve filename if only URL was supplied.
                if filename.as_deref().is_none_or(|f| f.trim().is_empty()) {
                    if let Some(derived_name) = url.as_deref().and_then(url_filename_segment) {
                        att_obj.insert("filename".to_owned(), Value::String(percent_decode(derived_name)));
                        modified = true;
                    }
                }

                if let Some(label) = compute_image_filename_label(
                    filename.as_deref(),
                    url.as_deref(),
                    is_gif,
                    show_full_url,
                ) {
                    if att_obj.get("title").and_then(Value::as_str) != Some(label.as_str()) {
                        att_obj.insert("title".to_owned(), Value::String(label));
                        modified = true;
                    }
                }
            }
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(Value::as_array_mut) {
            for embed in embeds {
                let Some(embed_obj) = embed.as_object_mut() else {
                    continue;
                };
                let is_gif = is_gif_embed(embed_obj);
                let media_url = embed_obj
                    .get("image")
                    .and_then(|v| v.get("url"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        embed_obj
                            .get("thumbnail")
                            .and_then(|v| v.get("url"))
                            .and_then(Value::as_str)
                    })
                    .or_else(|| embed_obj.get("url").and_then(Value::as_str))
                    .map(str::to_owned);

                let Some(u) = media_url else {
                    continue;
                };
                if !is_gif && !is_image_url_or_name(&u) {
                    continue;
                }
                let has_title = embed_obj
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|t| !t.trim().is_empty());
                if !has_title {
                    if let Some(label) = compute_image_filename_label(None, Some(&u), is_gif, show_full_url) {
                        embed_obj.insert("title".to_owned(), Value::String(label));
                        modified = true;
                    }
                }
            }
        }

        modified
    }
}

// ---------------------------------------------------------------------------
// 12. ImageZoom
// ---------------------------------------------------------------------------

const IMAGE_ZOOM_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "saveZoomValues",
        label: "Save Zoom Values",
        description: "Whether to save zoom and lens size values",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "invertScroll",
        label: "Invert Scroll",
        description: "Invert scroll",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "nearestNeighbour",
        label: "Nearest Neighbour",
        description: "Use Nearest Neighbour Interpolation when scaling images",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "square",
        label: "Square",
        description: "Make the lens square",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "zoom",
        label: "Zoom",
        description: "Zoom of the lens",
        kind: SettingKind::Number {
            default: 2.0,
            min: 1.0,
            max: 50.0,
            step: 0.5,
            unit: "x",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "size",
        label: "Size",
        description: "Radius / Size of the lens",
        kind: SettingKind::Number {
            default: 100.0,
            min: 50.0,
            max: 1000.0,
            step: 25.0,
            unit: "px",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "zoomSpeed",
        label: "Zoom Speed",
        description: "How fast the zoom / lens size changes",
        kind: SettingKind::Number {
            default: 0.5,
            min: 0.1,
            max: 5.0,
            step: 0.1,
            unit: "x",
        },
        requires_restart: false,
    },
];

pub const IMAGE_ZOOM_SPEC: PluginSpec = PluginSpec {
    id: "imageZoom",
    name: "ImageZoom",
    description: "Lets you zoom in to images and gifs. Use scroll wheel to zoom in and shift + scroll wheel to increase lens radius / size",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0),
    settings: IMAGE_ZOOM_SETTINGS,
};

/// Resolved interactive magnifier lens state for `ImageZoom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageZoomState {
    pub save_zoom_values: bool,
    pub invert_scroll: bool,
    pub nearest_neighbour: bool,
    pub square: bool,
    pub zoom: f64,
    pub size: f64,
    pub zoom_speed: f64,
}

impl ImageZoomState {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        Self {
            save_zoom_values: ctx.bool("saveZoomValues"),
            invert_scroll: ctx.bool("invertScroll"),
            nearest_neighbour: ctx.bool("nearestNeighbour"),
            square: ctx.bool("square"),
            zoom: ctx.f64("zoom"),
            size: ctx.f64("size"),
            zoom_speed: ctx.f64("zoomSpeed"),
        }
    }

    /// Applies one scroll-wheel step (positive `wheel_delta` = scroll down).
    /// Holding `shift` adjusts lens size instead of magnification.
    #[allow(dead_code)]
    pub fn apply_wheel(&mut self, wheel_delta: f64, shift: bool) {
        let dir = if wheel_delta >= 0.0 { 1.0 } else { -1.0 };
        let signed = if self.invert_scroll { -dir } else { dir };
        if shift {
            self.size = (self.size + signed * self.zoom_speed * 50.0).clamp(50.0, 1000.0);
        } else {
            self.zoom = (self.zoom + signed * self.zoom_speed).clamp(1.0, 50.0);
        }
    }

    /// Persists current `zoom` and `size` to `ctx.save_store()` when `saveZoomValues` is enabled.
    pub fn persist_if_enabled(&self, ctx: &PluginContext<'_>) {
        if self.save_zoom_values {
            ctx.save_store(&json!({
                "zoom": self.zoom,
                "size": self.size,
            }));
        }
    }
}

pub struct ImageZoomPlugin;

impl NativePlugin for ImageZoomPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IMAGE_ZOOM_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        ImageZoomState::from_ctx(ctx).persist_if_enabled(ctx);
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        ImageZoomState::from_ctx(ctx).persist_if_enabled(ctx);
        self.sync_theme(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let st = ImageZoomState::from_ctx(ctx);
        let radius = if st.square { "0px" } else { "50%" };
        let rendering = if st.nearest_neighbour {
            "pixelated"
        } else {
            "auto"
        };

        Some(format!(
            "/* Phencord: ImageZoom */\n\
             :root {{\n\
               --phencord-iz-save-zoom: {save};\n\
               --phencord-iz-invert-scroll: {invert};\n\
               --phencord-iz-nearest-neighbour: {nn};\n\
               --phencord-iz-square: {square};\n\
               --phencord-iz-zoom: {zoom:.2};\n\
               --phencord-iz-size: {size:.0}px;\n\
               --phencord-iz-zoom-speed: {speed:.2};\n\
             }}\n\
             .vc-imgzoom-lens {{\n\
               width: {size:.0}px;\n\
               height: {size:.0}px;\n\
               border-radius: {radius};\n\
               overflow: hidden;\n\
               pointer-events: none;\n\
               box-shadow: 0 4px 16px rgba(0, 0, 0, 0.45);\n\
               border: 2px solid var(--brand-500, #5865f2);\n\
             }}\n\
             .vc-imgzoom-lens img,\n\
             .vc-imgzoom-lens video {{\n\
               transform: scale({zoom:.2});\n\
               image-rendering: {rendering};\n\
             }}\n",
            save = u8::from(st.save_zoom_values),
            invert = u8::from(st.invert_scroll),
            nn = u8::from(st.nearest_neighbour),
            square = u8::from(st.square),
            zoom = st.zoom,
            size = st.size,
            speed = st.zoom_speed,
        ))
    }
}

// ---------------------------------------------------------------------------
// 13. JumpToTop
// ---------------------------------------------------------------------------

pub const JUMP_TO_TOP_SPEC: PluginSpec = PluginSpec {
    id: "jumpToTop",
    name: "JumpToTop",
    description: "Adds a button to jump to the first message in a channel",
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

/// Builds the Discord route path that jumps to the very first message in a channel.
#[allow(dead_code)]
pub fn first_message_jump_path(guild_id: Option<&str>, channel_id: &str) -> String {
    let guild = guild_id
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .unwrap_or("@me");
    format!("/channels/{guild}/{}/0", channel_id.trim())
}

pub struct JumpToTopPlugin;

impl NativePlugin for JumpToTopPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &JUMP_TO_TOP_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: JumpToTop */\n\
             :root {\n\
               --phencord-jump-to-top: 1;\n\
             }\n\
             [class*=\"toolbar_\"] .vc-jump-to-top-btn {\n\
               display: inline-flex;\n\
               align-items: center;\n\
               justify-content: center;\n\
               cursor: pointer;\n\
               color: var(--interactive-normal, #b5bac1);\n\
             }\n\
             [class*=\"toolbar_\"] .vc-jump-to-top-btn:hover {\n\
               color: var(--interactive-hover, #dbdee1);\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 14. LoadingQuotes
// ---------------------------------------------------------------------------

const LOADING_QUOTES_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "replaceEvents",
        label: "Replace Events",
        description: "Should this plugin also apply during events with special event themed quotes? (e.g. Halloween)",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "enablePluginPresetQuotes",
        label: "Enable Plugin Preset Quotes",
        description: "Enable the quotes preset by this plugin",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "enableDiscordPresetQuotes",
        label: "Enable Discord Preset Quotes",
        description: "Enable Discord's preset quotes (including event quotes, during events)",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "additionalQuotes",
        label: "Additional Quotes",
        description: "Additional custom quotes to possibly appear, separated by the below delimiter",
        kind: SettingKind::String {
            default: "",
            placeholder: "Quote 1|Quote 2|Quote 3",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "additionalQuotesDelimiter",
        label: "Additional Quotes Delimiter",
        description: "Delimiter for additional quotes",
        kind: SettingKind::String {
            default: "|",
            placeholder: "|",
        },
        requires_restart: false,
    },
];

pub const LOADING_QUOTES_SPEC: PluginSpec = PluginSpec {
    id: "loadingQuotes",
    name: "LoadingQuotes",
    description: "Replace Discords loading quotes",
    authors: &["aerosstube"],
    tags: &["Appearance", "Fun", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: LOADING_QUOTES_SETTINGS,
};

/// Curated plugin preset loading quotes.
pub const PLUGIN_PRESET_QUOTES: &[&str] = &[
    "Reticulating splines at native Rust speed...",
    "Did you know? Phencord loads disabled plugins with zero hooks.",
    "Hold tight, polishing the ManaTheme tokens.",
    "Warming up the Wumpus engine...",
    "Pro tip: Hydration improves reaction times in chat.",
    "Calibrating emoji bypass flux capacitors...",
    "Untangling gateway heartbeats...",
    "Loading memes faster than a Discord update.",
];

/// Classic Discord preset loading quotes (enabled when `enableDiscordPresetQuotes` is true).
pub const DISCORD_PRESET_QUOTES: &[&str] = &[
    "Hold Shift while clicking an emoji to send multiple at once.",
    "Press Ctrl+K (or Cmd+K) to jump to any server, channel, or DM.",
    "Click the server name at the top left to configure notification overrides.",
    "You can mark a channel as read by pressing Escape.",
];

const EMPTY_QUOTES_FALLBACK: &str =
    "Did you really disable all loading quotes? What a buffoon you are...";

static QUOTE_ROTATION_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Builds the active pool of loading quotes honoring all 5 `LoadingQuotes` settings.
/// Returns an empty `Vec` when `is_event` is true and `replaceEvents` is false (keep event quote).
pub fn collect_loading_quotes(ctx: &PluginContext<'_>, is_event: bool) -> Vec<String> {
    if is_event && !ctx.bool("replaceEvents") {
        return Vec::new();
    }

    let mut quotes = Vec::new();

    if ctx.bool("enablePluginPresetQuotes") {
        quotes.extend(PLUGIN_PRESET_QUOTES.iter().map(|s| (*s).to_owned()));
    }
    if ctx.bool("enableDiscordPresetQuotes") {
        quotes.extend(DISCORD_PRESET_QUOTES.iter().map(|s| (*s).to_owned()));
    }

    let raw_additional = ctx.str("additionalQuotes");
    if !raw_additional.trim().is_empty() {
        let delimiter = ctx.str("additionalQuotesDelimiter");
        if delimiter.is_empty() {
            quotes.push(raw_additional.trim().to_owned());
        } else {
            for part in raw_additional.split(delimiter) {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    quotes.push(trimmed.to_owned());
                }
            }
        }
    }

    if quotes.is_empty() {
        quotes.push(EMPTY_QUOTES_FALLBACK.to_owned());
    }

    quotes
}

/// Deterministically selects a loading quote for `seed`, or `None` when event quotes are preserved.
pub fn select_loading_quote(ctx: &PluginContext<'_>, is_event: bool, seed: u64) -> Option<String> {
    let pool = collect_loading_quotes(ctx, is_event);
    if pool.is_empty() {
        return None;
    }
    let idx = (seed as usize) % pool.len();
    pool.into_iter().nth(idx)
}

fn escape_css_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(256));
    for ch in raw.chars().take(256) {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            ';' => out.push_str("\\3b "),
            '{' => out.push_str("\\7b "),
            '}' => out.push_str("\\7d "),
            '/' => out.push_str("\\2f "),
            '*' => out.push_str("\\2a "),
            c if c.is_control() => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

pub struct LoadingQuotesPlugin;

impl NativePlugin for LoadingQuotesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &LOADING_QUOTES_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let replace_events = ctx.bool("replaceEvents");
        let seed = QUOTE_ROTATION_COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(current_unix_ms());
        let pool = collect_loading_quotes(ctx, false);
        let chosen = select_loading_quote(ctx, false, seed).unwrap_or_default();
        let escaped = escape_css_string(&chosen);

        Some(format!(
            "/* Phencord: LoadingQuotes */\n\
             :root {{\n\
               --phencord-loading-quotes-replace-events: {};\n\
               --phencord-loading-quotes-count: {};\n\
               --phencord-loading-quote: \"{escaped}\";\n\
             }}\n\
             [class*=\"ready_\"] [class*=\"quote_\"]::after {{\n\
               content: var(--phencord-loading-quote);\n\
             }}\n",
            u8::from(replace_events),
            pool.len(),
        ))
    }
}

// ---------------------------------------------------------------------------
// 15. MemberCount
// ---------------------------------------------------------------------------

const MEMBER_COUNT_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "toolTip",
        label: "Tool Tip",
        description: "Show member count on the server tooltip",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "memberList",
        label: "Member List",
        description: "Show member count in the member list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "voiceActivity",
        label: "Voice Activity",
        description: "Show voice activity with member count in the member list",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

pub const MEMBER_COUNT_SPEC: PluginSpec = PluginSpec {
    id: "memberCount",
    name: "MemberCount",
    description: "Shows the number of online members, total members, and users in voice channels on the server \u{2014} in the member list and tooltip.",
    authors: &["aerosstube"],
    tags: &["Servers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: MEMBER_COUNT_SETTINGS,
};

/// Formats online/total/voice guild counts for member list & tooltip widgets.
#[allow(dead_code)]
pub fn format_member_count_summary(
    online: u64,
    total: u64,
    in_voice: Option<u64>,
    show_voice: bool,
) -> String {
    fn format_thousands(n: u64) -> String {
        let digits = n.to_string();
        let mut out = String::with_capacity(digits.len() + digits.len() / 3);
        for (idx, ch) in digits.chars().enumerate() {
            let rem = digits.len() - idx;
            if idx > 0 && rem.is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }

    let mut parts = vec![
        format!("{} Online", format_thousands(online)),
        format!("{} Members", format_thousands(total)),
    ];
    if show_voice {
        if let Some(v) = in_voice {
            parts.push(format!("{} In Voice", format_thousands(v)));
        }
    }
    parts.join(" • ")
}

pub struct MemberCountPlugin;

impl NativePlugin for MemberCountPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MEMBER_COUNT_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let tooltip = ctx.bool("toolTip");
        let member_list = ctx.bool("memberList");
        let voice_activity = ctx.bool("voiceActivity");

        let tooltip_display = if tooltip { "flex" } else { "none" };
        let list_display = if member_list { "flex" } else { "none" };
        let voice_display = if voice_activity { "inline-flex" } else { "none" };

        Some(format!(
            "/* Phencord: MemberCount */\n\
             :root {{\n\
               --phencord-mc-tooltip: {};\n\
               --phencord-mc-member-list: {};\n\
               --phencord-mc-voice-activity: {};\n\
             }}\n\
             .vc-membercount-widget {{\n\
               gap: 8px;\n\
               align-items: center;\n\
               justify-content: center;\n\
               padding: 8px 12px 0;\n\
               font-size: 12px;\n\
               font-weight: 600;\n\
               color: var(--channels-default, #949ba4);\n\
             }}\n\
             .vc-membercount-tooltip {{ display: {tooltip_display}; }}\n\
             .vc-membercount-memberlist {{ display: {list_display}; }}\n\
             .vc-membercount-voice {{ display: {voice_display}; }}\n",
            u8::from(tooltip),
            u8::from(member_list),
            u8::from(voice_activity),
        ))
    }
}

// ---------------------------------------------------------------------------
// 16. MentionAvatars
// ---------------------------------------------------------------------------

const MENTION_AVATARS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "showAtSymbol",
    label: "Show @ Symbol",
    description: "Whether the the @ symbol should be displayed on user mentions",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

pub const MENTION_AVATARS_SPEC: PluginSpec = PluginSpec {
    id: "mentionAvatars",
    name: "MentionAvatars",
    description: "Shows user avatars and role icons inside mentions",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: MENTION_AVATARS_SETTINGS,
};

/// Resolves inline avatar CDN URLs for every user present in `msg["mentions"]`.
#[allow(dead_code)]
pub fn extract_mention_avatar_urls(msg: &Value) -> Vec<(String, String)> {
    let Some(mentions) = msg.get("mentions").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(mentions.len());
    for u in mentions {
        let Some(id) = u.get("id").and_then(Value::as_str) else {
            continue;
        };
        let url = match u.get("avatar").and_then(Value::as_str).filter(|a| !a.is_empty()) {
            Some(hash) => {
                let ext = if hash.starts_with("a_") { "gif" } else { "webp" };
                format!("https://cdn.discordapp.com/avatars/{id}/{hash}.{ext}?size=32")
            }
            None => {
                let idx = id
                    .parse::<u64>()
                    .map(|n| (n >> 22) % 6)
                    .unwrap_or(0);
                format!("https://cdn.discordapp.com/embed/avatars/{idx}.png")
            }
        };
        out.push((id.to_owned(), url));
    }
    out
}

pub struct MentionAvatarsPlugin;

impl NativePlugin for MentionAvatarsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MENTION_AVATARS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_at = ctx.bool("showAtSymbol");
        let at_display = if show_at { "inline" } else { "none" };
        Some(format!(
            "/* Phencord: MentionAvatars */\n\
             :root {{\n\
               --phencord-mention-avatars: 1;\n\
               --phencord-mention-show-at: {};\n\
             }}\n\
             .vc-mentionAvatars-avatar,\n\
             .vc-mentionAvatars-role-icon {{\n\
               width: 1em;\n\
               height: 1em;\n\
               border-radius: 50%;\n\
               vertical-align: -0.15em;\n\
               margin-right: 0.25em;\n\
               object-fit: cover;\n\
             }}\n\
             .vc-mentionAvatars-at {{\n\
               display: {at_display} !important;\n\
             }}\n",
            u8::from(show_at),
        ))
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use phencord_common::PhencordConfig;
    use serde_json::json;

    use super::*;

    #[test]
    fn batch_contains_all_16_unique_plugins_disabled_by_default() {
        let list = plugins();
        assert_eq!(list.len(), 16, "ui_rendering_a must export exactly 16 plugins");

        let mut ids = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(ids.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(
                !spec.default_enabled,
                "plugin {} must have default_enabled == false",
                spec.id
            );
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
        }

        for expected in [
            "accountPanelServerProfile",
            "alwaysAnimate",
            "betterFolders",
            "betterGifAltText",
            "betterGifPicker",
            "betterSearch",
            "betterSettings",
            "dontRoundMyTimestamps",
            "editUsers",
            "hideAttachments",
            "imageFilename",
            "imageZoom",
            "jumpToTop",
            "loadingQuotes",
            "memberCount",
            "mentionAvatars",
        ] {
            assert!(ids.contains(expected), "missing plugin id {expected}");
        }

        // Verify key metadata invariants from Vencord JSON.
        let hide = list
            .iter()
            .find(|p| p.spec().id == "hideAttachments")
            .expect("hideAttachments present");
        assert_eq!(hide.spec().name, "HideMedia");
        assert_eq!(hide.spec().dependencies, &["_api/messageUpdater"]);

        let ts = list
            .iter()
            .find(|p| p.spec().id == "dontRoundMyTimestamps")
            .expect("dontRoundMyTimestamps present");
        assert!(!ts.spec().requires_restart);
    }

    #[test]
    fn hide_attachments_strips_visual_flags_and_emits_css() {
        let cfg = PhencordConfig::default();
        let plugin = HideAttachmentsPlugin;
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let css = plugin.dynamic_css(&ctx).expect("HideMedia emits CSS");
        assert!(css.contains(".vc-hideAttachments-hidden"));
        assert!(css.contains("display: none !important"));

        let mut msg = json!({
            "id": "999001",
            "flags": 0,
            "content": "look at this",
            "attachments": [{
                "id": "1",
                "filename": "photo.png",
                "width": 1920,
                "height": 1080,
                "placeholder": "blurhash",
                "placeholder_version": 1,
                "url": "https://cdn.discordapp.com/attachments/1/2/photo.png",
                "proxy_url": "https://media.discordapp.net/attachments/1/2/photo.png"
            }],
            "embeds": [{
                "type": "image",
                "url": "https://example.com/a.png"
            }]
        });

        // Untriggered incoming messages must NOT have embeds/attachments destructively wiped.
        assert!(!plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["embeds"].as_array().expect("embeds array").len(), 1);
        assert_eq!(msg["attachments"][0]["width"].as_u64(), Some(1920));

        // Explicitly hidden message suppresses embeds & preview hints without mutating required fields.
        hide_message_media("999001", &ctx);
        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["flags"].as_u64(), Some(MSG_FLAG_SUPPRESS_EMBEDS));
        assert!(msg.get("phencord_media_hidden").is_none());
        assert!(msg["embeds"].as_array().expect("embeds array").is_empty());
        let att = &msg["attachments"][0];
        assert!(att.get("width").is_none());
        assert!(att.get("height").is_none());
        assert!(att.get("placeholder").is_none());
        assert_eq!(
            att["proxy_url"].as_str(),
            Some("https://media.discordapp.net/attachments/1/2/photo.png")
        );
        assert_eq!(att["filename"].as_str(), Some("photo.png"));

        // Explicitly revealed message should not be modified.
        reveal_message_media("999001", &ctx);
        let mut revealed_msg = json!({
            "id": "999001",
            "flags": 0,
            "embeds": [{"type": "rich", "title": "Keep me"}]
        });
        assert!(!plugin.on_incoming_message(&mut revealed_msg, &ctx));
        assert_eq!(revealed_msg["embeds"].as_array().expect("embeds").len(), 1);
        plugin.on_disable(&ctx);
    }

    #[test]
    fn better_gif_alt_text_populates_readable_descriptions() {
        let cfg = PhencordConfig::default();
        let plugin = BetterGifAltTextPlugin;
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let mut msg = json!({
            "id": "1001",
            "attachments": [
                {
                    "id": "a1",
                    "filename": "happy_cat_dancing.gif",
                    "content_type": "image/gif",
                    "url": "https://cdn.discordapp.com/attachments/1/2/happy_cat_dancing.gif"
                },
                {
                    "id": "a2",
                    "filename": "existing.gif",
                    "content_type": "image/gif",
                    "description": "Custom alt text already provided"
                },
                {
                    "id": "a3",
                    "filename": "normal_photo.png",
                    "content_type": "image/png"
                }
            ],
            "embeds": [
                {
                    "type": "gifv",
                    "url": "https://tenor.com/view/rickroll-roll-rick-never-gonna-give-you-up-gif-22954713",
                    "description": "GIF"
                }
            ]
        });

        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(
            msg["attachments"][0]["description"].as_str(),
            Some("GIF - happy cat dancing")
        );
        assert_eq!(
            msg["attachments"][1]["description"].as_str(),
            Some("Custom alt text already provided")
        );
        assert!(msg["attachments"][2].get("description").is_none());
        assert_eq!(
            msg["embeds"][0]["description"].as_str(),
            Some("GIF - rickroll roll rick never gonna give you up")
        );
    }

    #[test]
    fn better_gif_alt_text_handles_multibyte_utf8_filenames_without_panicking() {
        // Multi-byte emoji filenames where `len - ext.len()` lands inside a UTF-8 codepoint.
        assert_eq!(derive_gif_alt_text("🎉🎉"), Some("GIF - 🎉🎉".to_owned()));
        assert_eq!(derive_gif_alt_text("🦀"), Some("GIF - 🦀".to_owned()));
        assert_eq!(
            derive_gif_alt_text("https://cdn.discordapp.com/attachments/1/2/🎉🎉.GIF"),
            Some("GIF - 🎉🎉".to_owned())
        );
        assert_eq!(
            derive_gif_alt_text("https://cdn.discordapp.com/attachments/1/2/🎉_party.gifv"),
            Some("GIF - 🎉 party".to_owned())
        );

        let cfg = PhencordConfig::default();
        let plugin = BetterGifAltTextPlugin;
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut msg = json!({
            "id": "1002",
            "attachments": [
                {
                    "id": "a_utf8",
                    "filename": "🎉🎉",
                    "content_type": "image/gif",
                    "url": "https://cdn.discordapp.com/attachments/1/2/🎉🎉"
                }
            ]
        });
        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(
            msg["attachments"][0]["description"].as_str(),
            Some("GIF - 🎉🎉")
        );
    }

    #[test]
    fn image_filename_honors_show_full_url_and_always_full_for_gifs() {
        let mut cfg = PhencordConfig::default();
        let plugin = ImageFilenamePlugin;

        let make_msg = || {
            json!({
                "id": "2001",
                "attachments": [
                    {
                        "id": "1",
                        "filename": "vacation%20photo.png",
                        "content_type": "image/png",
                        "url": "https://cdn.discordapp.com/attachments/1/2/vacation%20photo.png"
                    },
                    {
                        "id": "2",
                        "filename": "tenor.gif",
                        "content_type": "image/gif",
                        "url": "https://media.tenor.com/abc/party-parrot.gif"
                    }
                ]
            })
        };

        // Default showFullUrl == false: filename for PNG, full URL for GIF.
        let ctx_default = PluginContext::new(plugin.spec(), &cfg);
        let mut msg1 = make_msg();
        assert!(plugin.on_incoming_message(&mut msg1, &ctx_default));
        assert_eq!(msg1["attachments"][0]["title"].as_str(), Some("vacation photo.png"));
        assert_eq!(
            msg1["attachments"][1]["title"].as_str(),
            Some("https://media.tenor.com/abc/party-parrot.gif")
        );
        assert!(plugin
            .dynamic_css(&ctx_default)
            .expect("ImageFilename CSS")
            .contains("--phencord-image-filename-full-url: 0;"));

        // showFullUrl == true: full URL for both PNG and GIF.
        cfg.set_plugin_setting("imageFilename", "showFullUrl", Value::Bool(true));
        let ctx_full = PluginContext::new(plugin.spec(), &cfg);
        let mut msg2 = make_msg();
        assert!(plugin.on_incoming_message(&mut msg2, &ctx_full));
        assert_eq!(
            msg2["attachments"][0]["title"].as_str(),
            Some("https://cdn.discordapp.com/attachments/1/2/vacation%20photo.png")
        );
        assert!(plugin
            .dynamic_css(&ctx_full)
            .expect("ImageFilename CSS")
            .contains("--phencord-image-filename-full-url: 1;"));
    }

    #[test]
    fn loading_quotes_honors_all_five_settings() {
        let mut cfg = PhencordConfig::default();
        let plugin = LoadingQuotesPlugin;

        // Default: plugin presets enabled, Discord presets disabled, replaceEvents true.
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let default_pool = collect_loading_quotes(&ctx, true);
        assert_eq!(default_pool.len(), PLUGIN_PRESET_QUOTES.len());

        // Event preservation when replaceEvents == false.
        cfg.set_plugin_setting("loadingQuotes", "replaceEvents", Value::Bool(false));
        let ctx_evt = PluginContext::new(plugin.spec(), &cfg);
        assert!(collect_loading_quotes(&ctx_evt, true).is_empty());
        assert_eq!(select_loading_quote(&ctx_evt, true, 0), None);

        // Custom quotes only with custom delimiter.
        cfg.set_plugin_setting("loadingQuotes", "replaceEvents", Value::Bool(true));
        cfg.set_plugin_setting("loadingQuotes", "enablePluginPresetQuotes", Value::Bool(false));
        cfg.set_plugin_setting("loadingQuotes", "enableDiscordPresetQuotes", Value::Bool(false));
        cfg.set_plugin_setting(
            "loadingQuotes",
            "additionalQuotes",
            Value::String("Alpha ;; Beta ;; Gamma".to_owned()),
        );
        cfg.set_plugin_setting(
            "loadingQuotes",
            "additionalQuotesDelimiter",
            Value::String(";;".to_owned()),
        );
        let ctx_custom = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(
            collect_loading_quotes(&ctx_custom, false),
            vec!["Alpha".to_owned(), "Beta".to_owned(), "Gamma".to_owned()]
        );
        assert_eq!(
            select_loading_quote(&ctx_custom, false, 1).as_deref(),
            Some("Beta")
        );

        // Enabling Discord preset quotes adds them to the pool.
        cfg.set_plugin_setting("loadingQuotes", "enableDiscordPresetQuotes", Value::Bool(true));
        let ctx_both = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(
            collect_loading_quotes(&ctx_both, false).len(),
            DISCORD_PRESET_QUOTES.len() + 3
        );
    }

    #[test]
    fn better_folders_all_nine_settings_drive_css_and_behavior() {
        let mut cfg = PhencordConfig::default();
        let plugin = BetterFoldersPlugin;
        assert_eq!(plugin.spec().settings.len(), 9);

        cfg.set_plugin_setting("betterFolders", "sidebar", Value::Bool(true));
        cfg.set_plugin_setting("betterFolders", "sidebarAnim", Value::Bool(false));
        cfg.set_plugin_setting("betterFolders", "closeAllFolders", Value::Bool(true));
        cfg.set_plugin_setting("betterFolders", "closeAllHomeButton", Value::Bool(true));
        cfg.set_plugin_setting("betterFolders", "closeOthers", Value::Bool(true));
        cfg.set_plugin_setting("betterFolders", "closeServerFolder", Value::Bool(false));
        cfg.set_plugin_setting("betterFolders", "forceOpen", Value::Bool(true));
        cfg.set_plugin_setting("betterFolders", "keepIcons", Value::Bool(true));
        cfg.set_plugin_setting("betterFolders", "showFolderIcon", Value::String("2".to_owned()));

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let css = plugin.dynamic_css(&ctx).expect("BetterFolders CSS");
        assert!(css.contains("--phencord-bf-sidebar: 1;"));
        assert!(css.contains("--phencord-bf-sidebar-anim: 0;"));
        assert!(css.contains("transition: none !important;"));
        assert!(css.contains("--phencord-bf-keep-icons: 1;"));
        assert!(css.contains("--phencord-bf-show-folder-icon: 2;"));
        assert!(css.contains("data-expanded-count=\"1\""));

        let s = BetterFoldersSettings::from_ctx(&ctx);
        let mut expanded = BTreeSet::new();
        s.apply_folder_toggle(&mut expanded, 10);
        s.apply_folder_toggle(&mut expanded, 20);
        // closeOthers == true keeps only folder 20 open.
        assert_eq!(expanded, BTreeSet::from([20]));
        // Navigating to a server outside any folder closes all when closeAllFolders == true.
        s.apply_guild_navigation(&mut expanded, None, false);
        assert!(expanded.is_empty());
        // forceOpen opens folder 30 when switching to a guild inside folder 30.
        s.apply_guild_navigation(&mut expanded, Some(30), false);
        assert_eq!(expanded, BTreeSet::from([30]));
        // Clicking home closes all when closeAllHomeButton == true.
        s.apply_guild_navigation(&mut expanded, None, true);
        assert!(expanded.is_empty());
    }

    #[test]
    fn image_zoom_all_seven_settings_drive_css_and_wheel_math() {
        let mut cfg = PhencordConfig::default();
        let plugin = ImageZoomPlugin;
        assert_eq!(plugin.spec().settings.len(), 7);

        cfg.set_plugin_setting("imageZoom", "saveZoomValues", Value::Bool(false));
        cfg.set_plugin_setting("imageZoom", "invertScroll", Value::Bool(false));
        cfg.set_plugin_setting("imageZoom", "nearestNeighbour", Value::Bool(true));
        cfg.set_plugin_setting("imageZoom", "square", Value::Bool(true));
        cfg.set_plugin_setting("imageZoom", "zoom", json!(4.5));
        cfg.set_plugin_setting("imageZoom", "size", json!(250.0));
        cfg.set_plugin_setting("imageZoom", "zoomSpeed", json!(1.5));

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let css = plugin.dynamic_css(&ctx).expect("ImageZoom CSS");
        assert!(css.contains("width: 250px;"));
        assert!(css.contains("border-radius: 0px;"));
        assert!(css.contains("transform: scale(4.50);"));
        assert!(css.contains("image-rendering: pixelated;"));
        assert!(css.contains("--phencord-iz-zoom-speed: 1.50;"));

        let mut st = ImageZoomState::from_ctx(&ctx);
        st.apply_wheel(1.0, false);
        assert!((st.zoom - 6.0).abs() < f64::EPSILON);
        st.apply_wheel(1.0, true);
        assert!((st.size - 325.0).abs() < f64::EPSILON);
    }

    #[test]
    fn dont_round_my_timestamps_floors_relative_and_formats_exact_utc() {
        let cfg = PhencordConfig::default();
        let plugin = DontRoundMyTimestampsPlugin;
        let _ctx = PluginContext::new(plugin.spec(), &cfg);

        // 7.6 years in seconds MUST floor to "7y ago" (never "8y ago").
        let base_ms: u64 = 1_500_000_000_000;
        let seven_point_six_years_ms: u64 = (7 * 365 + 219) * 86_400 * 1000;
        let now_ms = base_ms + seven_point_six_years_ms;
        assert_eq!(format_floored_relative(base_ms, now_ms), "7y ago");

        // ISO-8601 timestamp parsing & exact UTC formatting.
        let iso = "2024-06-15T14:30:45.123456+00:00";
        let parsed = parse_iso8601_timestamp_ms(iso).expect("valid ISO-8601");
        assert_eq!(format_exact_utc_timestamp(parsed), "2024-06-15 14:30:45 UTC");

        // Incoming message with timestamp + relative tag outside code span.
        let mut msg = json!({
            "id": "1251543210000000000",
            "timestamp": iso,
            "content": "Since <t:1500000000:R> and code `<t:1500000000:R>`"
        });
        assert!(annotate_message_timestamps(&mut msg, now_ms));
        assert_eq!(
            msg["content"].as_str(),
            Some("Since <t:1500000000:R> [7y ago] and code `<t:1500000000:R>`")
        );
        assert_eq!(
            msg["phencord_timestamp"]["exact_utc"].as_str(),
            Some("2024-06-15 14:30:45 UTC")
        );

        // Snowflake fallback when `timestamp` field is absent.
        let sf_id = "175928847299117063";
        let expected_sf_ms = snowflake_timestamp_ms(sf_id).expect("valid snowflake");
        let mut sf_msg = json!({ "id": sf_id, "content": "hi" });
        assert!(annotate_message_timestamps(&mut sf_msg, expected_sf_ms + 90_000));
        assert_eq!(
            sf_msg["phencord_timestamp"]["timestamp_ms"].as_u64(),
            Some(expected_sf_ms)
        );
        assert_eq!(
            sf_msg["phencord_timestamp"]["relative_floored"].as_str(),
            Some("1m ago")
        );
    }

    #[test]
    fn edit_users_applies_nickname_and_avatar_overrides_and_roundtrips_store() {
        let cfg = PhencordConfig::default();
        let plugin = EditUsersPlugin;
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let ov = UserOverride {
            nickname: Some("Captain Phencord".to_owned()),
            avatar: Some("custom_hash_42".to_owned()),
            color: Some("#ff55aa".to_owned()),
            tag: Some("DEV".to_owned()),
        };

        // Store JSON serialization roundtrip.
        let mut map = BTreeMap::new();
        map.insert("777001".to_owned(), ov.clone());
        let serialized = serialize_user_overrides_store(&map);
        let parsed = parse_user_overrides_store(&serialized);
        assert_eq!(parsed.get("777001"), Some(&ov));

        set_user_override("777001", ov, &ctx);
        assert_eq!(
            get_user_override("777001").and_then(|u| u.nickname),
            Some("Captain Phencord".to_owned())
        );

        let mut msg = json!({
            "id": "555",
            "author": {
                "id": "777001",
                "username": "original",
                "global_name": "Original Name",
                "avatar": "old_hash"
            },
            "member": {
                "nick": "Old Nick"
            },
            "mentions": [
                { "id": "777001", "username": "original", "global_name": "Original Name" }
            ]
        });

        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["author"]["global_name"].as_str(), Some("Captain Phencord"));
        assert_eq!(msg["author"]["avatar"].as_str(), Some("custom_hash_42"));
        assert_eq!(msg["member"]["nick"].as_str(), Some("Captain Phencord"));
        assert_eq!(
            msg["mentions"][0]["global_name"].as_str(),
            Some("Captain Phencord")
        );

        let css = plugin.dynamic_css(&ctx).expect("EditUsers CSS");
        assert!(css.contains("[data-author-id=\"777001\"]"));

        remove_user_override("777001", &ctx);
        assert!(get_user_override("777001").is_none());
    }

    #[test]
    fn remaining_ui_plugins_emit_setting_driven_css_and_helpers() {
        let mut cfg = PhencordConfig::default();

        // AccountPanelServerProfile
        cfg.set_plugin_setting(
            "accountPanelServerProfile",
            "prioritizeServerProfile",
            Value::Bool(true),
        );
        let ap = AccountPanelServerProfilePlugin;
        let ap_css = ap
            .dynamic_css(&PluginContext::new(ap.spec(), &cfg))
            .expect("AccountPanelServerProfile CSS");
        assert!(ap_css.contains("--phencord-account-panel-prioritize-server-profile: 1;"));

        // AlwaysAnimate
        let aa = AlwaysAnimatePlugin;
        let mut anim_msg = json!({
            "embeds": [{
                "thumbnail": {
                    "url": "https://cdn.discordapp.com/avatars/123/a_deadbeef.webp?size=128"
                }
            }]
        });
        assert!(aa.on_incoming_message(&mut anim_msg, &PluginContext::new(aa.spec(), &cfg)));
        assert_eq!(
            anim_msg["embeds"][0]["thumbnail"]["url"].as_str(),
            Some("https://cdn.discordapp.com/avatars/123/a_deadbeef.gif?size=128")
        );

        // BetterSettings (3 settings)
        cfg.set_plugin_setting("betterSettings", "disableFade", Value::Bool(false));
        cfg.set_plugin_setting("betterSettings", "organizeMenu", Value::Bool(true));
        cfg.set_plugin_setting("betterSettings", "eagerLoad", Value::Bool(true));
        let bs = BetterSettingsPlugin;
        let bs_css = bs
            .dynamic_css(&PluginContext::new(bs.spec(), &cfg))
            .expect("BetterSettings CSS");
        assert!(bs_css.contains("--phencord-better-settings-disable-fade: 0;"));
        assert!(bs_css.contains("--phencord-better-settings-organize-menu: 1;"));
        assert!(bs_css.contains("--phencord-better-settings-eager-load: 1;"));

        // BetterGifPicker & BetterSearch & JumpToTop
        let bgp = BetterGifPickerPlugin;
        assert!(bgp
            .dynamic_css(&PluginContext::new(bgp.spec(), &cfg))
            .expect("BetterGifPicker CSS")
            .contains("favorites"));
        let bsearch = BetterSearchPlugin;
        assert!(bsearch
            .dynamic_css(&PluginContext::new(bsearch.spec(), &cfg))
            .expect("BetterSearch CSS")
            .contains("--phencord-better-search-filter-count: 9;"));
        assert_eq!(
            first_message_jump_path(Some("12345"), "67890"),
            "/channels/12345/67890/0"
        );
        assert_eq!(first_message_jump_path(None, "67890"), "/channels/@me/67890/0");

        // MemberCount (3 settings)
        cfg.set_plugin_setting("memberCount", "toolTip", Value::Bool(false));
        cfg.set_plugin_setting("memberCount", "memberList", Value::Bool(true));
        cfg.set_plugin_setting("memberCount", "voiceActivity", Value::Bool(false));
        let mc = MemberCountPlugin;
        let mc_css = mc
            .dynamic_css(&PluginContext::new(mc.spec(), &cfg))
            .expect("MemberCount CSS");
        assert!(mc_css.contains(".vc-membercount-tooltip { display: none; }"));
        assert!(mc_css.contains(".vc-membercount-memberlist { display: flex; }"));
        assert!(mc_css.contains(".vc-membercount-voice { display: none; }"));
        assert_eq!(
            format_member_count_summary(1234, 56789, Some(12), true),
            "1,234 Online • 56,789 Members • 12 In Voice"
        );

        // MentionAvatars
        cfg.set_plugin_setting("mentionAvatars", "showAtSymbol", Value::Bool(false));
        let ma = MentionAvatarsPlugin;
        let ma_css = ma
            .dynamic_css(&PluginContext::new(ma.spec(), &cfg))
            .expect("MentionAvatars CSS");
        assert!(ma_css.contains("--phencord-mention-show-at: 0;"));
        assert!(ma_css.contains("display: none !important;"));
        let urls = extract_mention_avatar_urls(&json!({
            "mentions": [{ "id": "42", "avatar": "a_999" }]
        }));
        assert_eq!(
            urls,
            vec![(
                "42".to_owned(),
                "https://cdn.discordapp.com/avatars/42/a_999.gif?size=32".to_owned()
            )]
        );
    }

    #[test]
    fn always_animate_preserves_attachments_and_hmac_signed_urls() {
        // `/attachments/` URLs must NEVER be rewritten even if the filename begins with `a_`.
        assert_eq!(
            upgrade_animated_cdn_url(
                "https://cdn.discordapp.com/attachments/111/222/a_clip.png?ex=6600&is=6500&hm=deadbeef"
            ),
            None
        );
        assert_eq!(
            upgrade_animated_cdn_url(
                "https://media.discordapp.net/attachments/111/222/a_clip.webp"
            ),
            None
        );
        // Any URL carrying an `hm=` HMAC signature must NEVER be modified.
        assert_eq!(
            upgrade_animated_cdn_url(
                "https://cdn.discordapp.com/avatars/123/a_deadbeef.webp?ex=1&hm=abcd1234"
            ),
            None
        );
        // Allowed unsigned asset paths ARE upgraded to `.gif`.
        assert_eq!(
            upgrade_animated_cdn_url("https://cdn.discordapp.com/emojis/a_12345.webp?size=96")
                .as_deref(),
            Some("https://cdn.discordapp.com/emojis/a_12345.gif?size=96")
        );

        let aa = AlwaysAnimatePlugin;
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(aa.spec(), &cfg);
        let signed_att =
            "https://cdn.discordapp.com/attachments/111/222/a_photo.png?ex=1&is=2&hm=beef";
        let mut msg = json!({
            "attachments": [{
                "id": "1",
                "filename": "a_photo.png",
                "url": signed_att,
                "proxy_url": "https://media.discordapp.net/attachments/111/222/a_photo.png?ex=1&is=2&hm=beef"
            }]
        });
        assert!(!aa.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["attachments"][0]["url"].as_str(), Some(signed_att));
    }
}
