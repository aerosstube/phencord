//! CustomRPC activity builder and plugin implementation.

use std::sync::LazyLock;

use serde_json::{json, Map, Value};

use crate::plugins::api::{NativePlugin, PluginContext, PluginSpec};

use super::custom_rpc_spec::CUSTOM_RPC_SPEC;
use super::helpers::{
    current_epoch_ms, is_valid_http_url, is_valid_stream_url, read_select_setting,
    sanitize_rpc_text, validate_snowflake,
};

static APP_OPENED_EPOCH_MS: LazyLock<u64> = LazyLock::new(current_epoch_ms);

fn resolve_rpc_field(ctx: &PluginContext<'_>, key: &str, cfg_obj: Option<&Map<String, Value>>) -> String {
    let direct = ctx.str(key).trim();
    if !direct.is_empty() {
        return direct.to_owned();
    }
    if let Some(obj) = cfg_obj {
        if let Some(val) = obj.get(key) {
            if let Some(s) = val.as_str() {
                return s.trim().to_owned();
            }
            if let Some(n) = val.as_i64() {
                return n.to_string();
            }
            if let Some(n) = val.as_u64() {
                return n.to_string();
            }
        }
    }
    String::new()
}

fn resolve_rpc_u64(ctx: &PluginContext<'_>, key: &str, cfg_obj: Option<&Map<String, Value>>) -> u64 {
    let direct = ctx.f64(key);
    if direct > 0.0 {
        return direct.round() as u64;
    }
    if let Some(obj) = cfg_obj {
        if let Some(val) = obj.get(key) {
            if let Some(u) = val.as_u64() {
                return u;
            }
            if let Some(f) = val.as_f64() {
                if f > 0.0 {
                    return f.round() as u64;
                }
            }
        }
    }
    0
}

/// Constructs a validated Discord Rich Presence activity JSON payload from `CustomRPC` settings.
///
/// Returns `Ok(None)` when `enablePresence` is `false`, `Ok(Some(activity))` when valid, or
/// `Err(reason)` if required fields or URLs fail validation.
pub fn build_custom_rpc_activity(
    ctx: &PluginContext<'_>,
    app_started_ms: u64,
    now_ms: u64,
) -> Result<Option<Value>, String> {
    if !ctx.bool("enablePresence") {
        return Ok(None);
    }

    let parsed_cfg_value: Option<Value> = {
        let raw_cfg = ctx.str("config").trim();
        if raw_cfg.is_empty() {
            None
        } else {
            serde_json::from_str::<Value>(raw_cfg).ok()
        }
    };
    let cfg_obj = parsed_cfg_value.as_ref().and_then(Value::as_object);

    let app_id_raw = resolve_rpc_field(ctx, "appID", cfg_obj);
    let app_id = validate_snowflake(&app_id_raw)
        .ok_or_else(|| "CustomRPC requires a valid numeric Discord Application ID".to_owned())?;

    let app_name = sanitize_rpc_text(&resolve_rpc_field(ctx, "appName", cfg_obj), 128);
    if app_name.is_empty() {
        return Err("CustomRPC requires a non-empty Application Name".to_owned());
    }

    let type_str = {
        let s = read_select_setting(ctx, "type", "0");
        if s.is_empty() {
            resolve_rpc_field(ctx, "type", cfg_obj)
        } else {
            s
        }
    };
    let activity_type: u8 = match type_str.trim() {
        "" | "0" | "Playing" | "playing" => 0,
        "1" | "Streaming" | "streaming" => 1,
        "2" | "Listening" | "listening" => 2,
        "3" | "Watching" | "watching" => 3,
        "5" | "Competing" | "competing" => 5,
        other => {
            return Err(format!("Unsupported CustomRPC activity type: {other}"));
        }
    };

    let mut activity = Map::new();
    activity.insert("application_id".to_owned(), Value::String(app_id.to_owned()));
    activity.insert("name".to_owned(), Value::String(app_name));
    activity.insert("type".to_owned(), Value::from(activity_type));

    if activity_type == 1 {
        let stream_link = resolve_rpc_field(ctx, "streamLink", cfg_obj);
        if !is_valid_stream_url(&stream_link) {
            return Err(
                "CustomRPC Streaming type requires a valid Twitch or YouTube streamLink".to_owned(),
            );
        }
        activity.insert("url".to_owned(), Value::String(stream_link));
    }

    let details = sanitize_rpc_text(&resolve_rpc_field(ctx, "details", cfg_obj), 128);
    if !details.is_empty() {
        activity.insert("details".to_owned(), Value::String(details));
    }

    let state = sanitize_rpc_text(&resolve_rpc_field(ctx, "state", cfg_obj), 128);
    if !state.is_empty() {
        activity.insert("state".to_owned(), Value::String(state));
    }

    // Timestamps
    let ts_mode = {
        let s = read_select_setting(ctx, "timestampMode", "0");
        if s.is_empty() {
            resolve_rpc_field(ctx, "timestampMode", cfg_obj)
        } else {
            s
        }
    };
    let mut timestamps = Map::new();
    match ts_mode.trim() {
        "1" => {
            timestamps.insert("start".to_owned(), Value::from(app_started_ms));
        }
        "2" => {
            timestamps.insert("start".to_owned(), Value::from(now_ms));
        }
        "3" => {
            let start_s = resolve_rpc_u64(ctx, "startTime", cfg_obj);
            let end_s = resolve_rpc_u64(ctx, "endTime", cfg_obj);
            if start_s > 0 && end_s > 0 && end_s < start_s {
                return Err("CustomRPC endTime cannot be earlier than startTime".to_owned());
            }
            if start_s > 0 {
                timestamps.insert(
                    "start".to_owned(),
                    Value::from(start_s.saturating_mul(1000)),
                );
            }
            if end_s > 0 {
                timestamps.insert("end".to_owned(), Value::from(end_s.saturating_mul(1000)));
            }
        }
        _ => {}
    }
    if !timestamps.is_empty() {
        activity.insert("timestamps".to_owned(), Value::Object(timestamps));
    }

    // Assets (imageBig / imageSmall)
    let mut assets = Map::new();
    let img_big = resolve_rpc_field(ctx, "imageBig", cfg_obj);
    if !img_big.is_empty() {
        assets.insert("large_image".to_owned(), Value::String(img_big));
        let tip = sanitize_rpc_text(&resolve_rpc_field(ctx, "imageBigTooltip", cfg_obj), 128);
        if !tip.is_empty() {
            assets.insert("large_text".to_owned(), Value::String(tip));
        }
    }
    let img_small = resolve_rpc_field(ctx, "imageSmall", cfg_obj);
    if !img_small.is_empty() {
        assets.insert("small_image".to_owned(), Value::String(img_small));
        let tip = sanitize_rpc_text(&resolve_rpc_field(ctx, "imageSmallTooltip", cfg_obj), 128);
        if !tip.is_empty() {
            assets.insert("small_text".to_owned(), Value::String(tip));
        }
    }
    if !assets.is_empty() {
        activity.insert("assets".to_owned(), Value::Object(assets));
    }

    // Buttons (up to 2)
    let mut buttons: Vec<Value> = Vec::new();
    let mut button_urls: Vec<Value> = Vec::new();
    for (text_key, url_key) in [
        ("buttonOneText", "buttonOneURL"),
        ("buttonTwoText", "buttonTwoURL"),
    ] {
        let label = sanitize_rpc_text(&resolve_rpc_field(ctx, text_key, cfg_obj), 32);
        let url = resolve_rpc_field(ctx, url_key, cfg_obj);
        if !label.is_empty() {
            if !is_valid_http_url(&url) {
                return Err(format!(
                    "CustomRPC button '{label}' requires a valid http(s) URL"
                ));
            }
            buttons.push(Value::String(label));
            button_urls.push(Value::String(url));
        }
    }
    if !buttons.is_empty() {
        activity.insert("buttons".to_owned(), Value::Array(buttons));
        activity.insert(
            "metadata".to_owned(),
            json!({ "button_urls": button_urls }),
        );
    }

    Ok(Some(Value::Object(activity)))
}

pub(super) struct CustomRpcPlugin;

impl NativePlugin for CustomRpcPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CUSTOM_RPC_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        match build_custom_rpc_activity(ctx, *APP_OPENED_EPOCH_MS, current_epoch_ms()) {
            Ok(Some(payload)) => {
                let app_id = payload
                    .get("application_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                ctx.save_store(&payload);
                crate::rpc_ipc::update_custom_rpc(crate::rpc_ipc::CustomRpcSnapshot {
                    active: true,
                    app_id,
                    activity: Some(payload),
                });
            }
            _ => {
                crate::rpc_ipc::update_custom_rpc(crate::rpc_ipc::CustomRpcSnapshot::default());
            }
        }
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        crate::rpc_ipc::update_custom_rpc(crate::rpc_ipc::CustomRpcSnapshot::default());
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        if !ctx.bool("enablePresence") {
            return None;
        }
        Some(
            "/* Phencord: CustomRPC */\n\
             [class*=\"activity\"][class*=\"customRpc\"] [class*=\"buttons\"] {\n\
               display: flex;\n\
               flex-direction: column;\n\
               gap: 6px;\n\
             }\n"
            .to_owned(),
        )
    }
}
