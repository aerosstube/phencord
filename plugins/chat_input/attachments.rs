use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
    transform_outside_code,
};

use super::helpers::{random_alnum, read_setting_string_tolerant, split_filename_parts};

static LAST_TEXT_ATTACHMENTS: AtomicUsize = AtomicUsize::new(0);

fn is_text_attachment(att: &Value) -> bool {
    if let Some(ct) = att.get("content_type").and_then(|v| v.as_str()) {
        let lower = ct.to_ascii_lowercase();
        if lower.starts_with("text/")
            || lower.starts_with("application/json")
            || lower.starts_with("application/xml")
            || lower.starts_with("application/javascript")
            || lower.starts_with("application/toml")
            || lower.starts_with("application/x-yaml")
        {
            return true;
        }
    }
    if let Some(name) = att.get("filename").and_then(|v| v.as_str()) {
        if let Some((_, ext)) = name.rsplit_once('.') {
            let ext_lower = ext.to_ascii_lowercase();
            return matches!(
                ext_lower.as_str(),
                "txt"
                    | "md"
                    | "rs"
                    | "js"
                    | "ts"
                    | "tsx"
                    | "jsx"
                    | "json"
                    | "toml"
                    | "yaml"
                    | "yml"
                    | "py"
                    | "sh"
                    | "log"
                    | "csv"
                    | "xml"
                    | "html"
                    | "css"
                    | "c"
                    | "cpp"
                    | "h"
                    | "go"
                    | "java"
                    | "ini"
                    | "cfg"
            );
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 1. AddAttachments
// ---------------------------------------------------------------------------

pub(super) struct AddAttachments;

static ADD_ATTACHMENTS_SPEC: PluginSpec = PluginSpec {
    id: "addAttachments",
    name: "AddAttachments",
    description: "Allows you to add new attachments while editing messages",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::EDIT_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for AddAttachments {
    fn spec(&self) -> &'static PluginSpec {
        &ADD_ATTACHMENTS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-add-attachments: 1; }\n\
             [class*=\"operations\"] .vc-add-attachments-btn { display: inline-flex; align-items: center; gap: 4px; cursor: pointer; }\n"
                .to_owned(),
        )
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        // Supports appending attachment links while editing via `/attach <url>` or `[attach:<url>]`.
        let mut changed = false;
        let updated = transform_outside_code(content, |chunk| {
            let mut out_lines = Vec::new();
            for line in chunk.split('\n') {
                let trimmed = line.trim();
                if let Some(url) = trimmed.strip_prefix("/attach ").map(str::trim) {
                    if url.starts_with("http://") || url.starts_with("https://") {
                        out_lines.push(url.to_owned());
                        changed = true;
                        continue;
                    }
                }
                if let Some(rest) = trimmed
                    .strip_prefix("[attach:")
                    .and_then(|s| s.strip_suffix(']'))
                    .map(str::trim)
                {
                    if rest.starts_with("http://") || rest.starts_with("https://") {
                        out_lines.push(rest.to_owned());
                        changed = true;
                        continue;
                    }
                }
                out_lines.push(line.to_owned());
            }
            out_lines.join("\n")
        });
        if changed && updated != *content {
            *content = updated;
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// 2. AnonymiseFileNames
// ---------------------------------------------------------------------------

pub(super) struct AnonymiseFileNames;

static ANON_METHOD_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Random Characters",
        value: "0",
    },
    SelectChoice {
        label: "Consistent",
        value: "1",
    },
    SelectChoice {
        label: "Timestamp",
        value: "2",
    },
];

static ANONYMISE_FILE_NAMES_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "anonymiseByDefault",
        label: "Anonymise By Default",
        description: "Whether to anonymise file names by default",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "method",
        label: "Method",
        description: "Anonymising method",
        kind: SettingKind::Select {
            default: "0",
            options: ANON_METHOD_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "randomisedLength",
        label: "Randomised Length",
        description: "Random characters length",
        kind: SettingKind::Number {
            default: 7.0,
            min: 1.0,
            max: 64.0,
            step: 1.0,
            unit: "",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "consistent",
        label: "Consistent",
        description: "Consistent filename",
        kind: SettingKind::String {
            default: "image",
            placeholder: "image",
        },
        requires_restart: false,
    },
];

static ANONYMISE_FILE_NAMES_SPEC: PluginSpec = PluginSpec {
    id: "anonymiseFileNames",
    name: "AnonymiseFileNames",
    description: "Anonymise uploaded file names",
    authors: &["aerosstube"],
    tags: &["Privacy", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: ANONYMISE_FILE_NAMES_SETTINGS,
};

impl NativePlugin for AnonymiseFileNames {
    fn spec(&self) -> &'static PluginSpec {
        &ANONYMISE_FILE_NAMES_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("anonymiseByDefault") {
            return false;
        }
        let Some(attachments) = msg.get_mut("attachments").and_then(|v| v.as_array_mut()) else {
            return false;
        };
        if attachments.is_empty() {
            return false;
        }

        let method = read_setting_string_tolerant(ctx, "method");
        let rand_len = ctx.usize("randomisedLength").clamp(1, 64);
        let consistent_raw = ctx.str("consistent").trim();
        let consistent_base: String = if consistent_raw.is_empty() {
            "image".to_owned()
        } else {
            consistent_raw
                .chars()
                .filter(|&c| c != '/' && c != '\\')
                .collect()
        };
        let consistent_name = if consistent_base.is_empty() {
            "image"
        } else {
            consistent_base.as_str()
        };

        let base_ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);

        let mut modified = false;
        for (idx, att) in attachments.iter_mut().enumerate() {
            let Some(obj) = att.as_object_mut() else {
                continue;
            };
            let Some(orig_name) = obj.get("filename").and_then(|v| v.as_str()) else {
                continue;
            };
            if orig_name.is_empty() {
                continue;
            }
            let (spoiler, orig_stem, ext) = split_filename_parts(orig_name);
            let new_stem = match method.trim() {
                "1" => consistent_name.to_owned(),
                "2" => (base_ts_ms + idx as u128).to_string(),
                _ => {
                    let mut candidate = random_alnum(rand_len);
                    if candidate == orig_stem {
                        candidate = random_alnum(rand_len);
                    }
                    candidate
                }
            };
            let new_name = format!("{spoiler}{new_stem}{ext}");
            if new_name != orig_name {
                obj.insert("filename".to_owned(), Value::String(new_name));
                modified = true;
            }
        }
        modified
    }
}

// ---------------------------------------------------------------------------
// 3. BetterUploadButton
// ---------------------------------------------------------------------------

pub(super) struct BetterUploadButton;

static BETTER_UPLOAD_BUTTON_SPEC: PluginSpec = PluginSpec {
    id: "betterUploadButton",
    name: "BetterUploadButton",
    description: "Upload with a single click, open menu with right click",
    authors: &["aerosstube"],
    tags: &["Utility", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for BetterUploadButton {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_UPLOAD_BUTTON_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-better-upload-button: 1; }\n\
             [class*=\"attachButton\"]:hover { cursor: pointer; filter: brightness(1.1); }\n"
                .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 6. CopyFileContents
// ---------------------------------------------------------------------------

pub(super) struct CopyFileContents;

static COPY_FILE_CONTENTS_SPEC: PluginSpec = PluginSpec {
    id: "copyFileContents",
    name: "CopyFileContents",
    description: "Adds a button to text file attachments to copy their contents",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for CopyFileContents {
    fn spec(&self) -> &'static PluginSpec {
        &COPY_FILE_CONTENTS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ".vc-cfc-button { position: absolute; top: 8px; right: 40px; opacity: 0.85; cursor: pointer; \
             border-radius: 4px; padding: 4px; background: var(--background-secondary); }\n\
             .vc-cfc-button:hover { opacity: 1; background: var(--background-modifier-hover); }\n"
                .to_owned(),
        )
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        LAST_TEXT_ATTACHMENTS.store(0, Ordering::Relaxed);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        if let Some(attachments) = msg.get("attachments").and_then(|v| v.as_array()) {
            let text_count = attachments.iter().filter(|a| is_text_attachment(a)).count();
            if text_count > 0 {
                LAST_TEXT_ATTACHMENTS.store(text_count, Ordering::Relaxed);
            }
        }
        false
    }
}
