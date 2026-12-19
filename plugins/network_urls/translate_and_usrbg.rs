//! Translate and USRBG plugins.

use std::sync::{
   Mutex,
   PoisonError,
};

use super::helpers::{
   BoundedUserMap,
   is_snowflake,
   percent_encode,
};
use crate::plugins::api::{
   HookCaps,
   NativePlugin,
   PluginContext,
   PluginSpec,
   SelectChoice,
   SettingDef,
   SettingKind,
   mutate_json_content,
};

// ---------------------------------------------------------------------------
// 17. Translate
// ---------------------------------------------------------------------------

static TRANSLATE_SERVICE_CHOICES: &[SelectChoice] = &[
   SelectChoice {
      label: "Google Translate",
      value: "google",
   },
   SelectChoice {
      label: "DeepL Free \u{2014} API key required",
      value: "deepl",
   },
   SelectChoice {
      label: "DeepL Pro \u{2014} API key required",
      value: "deepl-pro",
   },
   SelectChoice {
      label: "Kagi Translate \u{2014} API key required",
      value: "kagi",
   },
];

static TRANSLATE_SETTINGS: &[SettingDef] = &[
   SettingDef {
      key:              "receivedInput",
      label:            "Received Input",
      description:      "Language incoming messages are translated from",
      kind:             SettingKind::String {
         default:     "auto",
         placeholder: "auto",
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "receivedOutput",
      label:            "Received Output",
      description:      "Language incoming messages are translated to",
      kind:             SettingKind::String {
         default:     "en",
         placeholder: "en",
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "sentInput",
      label:            "Sent Input",
      description:      "Language your messages are translated from",
      kind:             SettingKind::String {
         default:     "auto",
         placeholder: "auto",
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "sentOutput",
      label:            "Sent Output",
      description:      "Language your messages are translated to",
      kind:             SettingKind::String {
         default:     "en",
         placeholder: "en",
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "service",
      label:            "Service",
      description:      "Translation provider",
      kind:             SettingKind::Select {
         default: "google",
         options: TRANSLATE_SERVICE_CHOICES,
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "deeplApiKey",
      label:            "DeepL API Key",
      description:      "Your DeepL API key (from deepl.com/your-account)",
      kind:             SettingKind::String {
         default:     "",
         placeholder: "DeepL API key",
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "kagiSession",
      label:            "Kagi Session",
      description:      "Your Kagi session token (from kagi.com/settings?p=user_details)",
      kind:             SettingKind::String {
         default:     "",
         placeholder: "Kagi session token",
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "autoTranslate",
      label:            "Auto Translate",
      description:      "Automatically translate your messages before sending. You can also Shift+click or right-click the translate button to toggle this",
      kind:             SettingKind::Bool { default: false },
      requires_restart: false,
   },
   SettingDef {
      key:              "showAutoTranslateTooltip",
      label:            "Show Auto Translate Tooltip",
      description:      "Show a tooltip on the chat bar button when a message is auto-translated",
      kind:             SettingKind::Bool { default: true },
      requires_restart: false,
   },
   SettingDef {
      key:              "manageTranslateSettings",
      label:            "Manage Translate Settings",
      description:      "",
      kind:             SettingKind::String {
         default:     "",
         placeholder: "Translate settings",
      },
      requires_restart: false,
   },
];

static TRANSLATE_SPEC: PluginSpec = PluginSpec {
   id:               "translate",
   name:             "Translate",
   description:      "Translate messages with Google Translate, DeepL or Kagi.",
   authors:          &["aerosstube"],
   tags:             &["Chat", "Utility"],
   required:         false,
   hidden:           false,
   requires_restart: false,
   default_enabled:  false,
   dependencies:     &[],
   capabilities:     HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
   settings:         TRANSLATE_SETTINGS,
};

pub(super) struct TranslatePlugin;

impl TranslatePlugin {
   fn is_lang_code(token: &str) -> bool {
      let len = token.len();
      if len == 2 {
         token.bytes().all(|b| b.is_ascii_alphabetic())
      } else if len == 5 {
         let b = token.as_bytes();
         b[2] == b'-'
            && b[0].is_ascii_alphabetic()
            && b[1].is_ascii_alphabetic()
            && b[3].is_ascii_alphabetic()
            && b[4].is_ascii_alphabetic()
      } else {
         false
      }
   }

   fn effective_service<'a>(ctx: &'a PluginContext<'_>) -> &'a str {
      let svc = ctx.str("service");
      match svc {
         "deepl" | "deepl-pro" => {
            if ctx.str("deeplApiKey").trim().is_empty() {
               "google"
            } else {
               svc
            }
         },
         "kagi" => {
            if ctx.str("kagiSession").trim().is_empty() {
               "google"
            } else {
               "kagi"
            }
         },
         _ => "google",
      }
   }

   fn sanitize_lang_code(raw: &str, default: &str) -> String {
      let trimmed = raw.trim();
      if trimmed.eq_ignore_ascii_case("auto") {
         return "auto".to_owned();
      }
      if Self::is_lang_code(trimmed) {
         return percent_encode(&trimmed.to_ascii_lowercase());
      }
      default.to_owned()
   }

   fn build_translate_url(service: &str, from: &str, to: &str, text: &str) -> String {
      let from_clean = Self::sanitize_lang_code(from, "auto");
      let to_clean = Self::sanitize_lang_code(to, "en");
      let enc = percent_encode(text.trim());
      match service {
         "deepl" | "deepl-pro" => {
            format!("https://www.deepl.com/translator#{from_clean}/{to_clean}/{enc}")
         },
         "kagi" => {
            format!("https://translate.kagi.com/?from={from_clean}&to={to_clean}&text={enc}")
         },
         _ => {
            format!(
               "https://translate.google.com/?sl={from_clean}&tl={to_clean}&text={enc}&op=translate"
            )
         },
      }
   }
}

impl NativePlugin for TranslatePlugin {
   fn spec(&self) -> &'static PluginSpec {
      &TRANSLATE_SPEC
   }

   fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
      let auto = ctx.bool("autoTranslate");
      let show_tooltip = ctx.bool("showAutoTranslateTooltip");
      let mut css = String::from("/* Phencord: Translate */\n");
      if auto {
         css.push_str(
            ".vc-trans-chat-button { color: var(--brand-experiment, #5865f2) !important; }\n",
         );
      }
      if !show_tooltip {
         css.push_str(".vc-trans-auto-tooltip { display: none !important; }\n");
      }
      Some(css)
   }

   fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
      let service = Self::effective_service(ctx);
      let sent_in = ctx.str("sentInput");
      let sent_out = ctx.str("sentOutput");

      mutate_json_content(msg, |text| {
         let trimmed = text.trim();
         let rest = trimmed.strip_prefix("/translate ")?;
         let rest = rest.trim();
         if rest.is_empty() {
            return None;
         }
         let (target_lang, body) = match rest.split_once(' ') {
            Some((first, tail)) if Self::is_lang_code(first) && !tail.trim().is_empty() => {
               (first, tail.trim())
            },
            _ => (sent_out, rest),
         };
         // Wrap in `<...>` to prevent Discord from auto-unfurling private DM
         // text via crawler.
         Some(format!(
            "<{}>",
            Self::build_translate_url(service, sent_in, target_lang, body)
         ))
      })
   }
}

// ---------------------------------------------------------------------------
// 18. USRBG
// ---------------------------------------------------------------------------

static USRBG_NITRO_FIRST_CHOICES: &[SelectChoice] = &[
   SelectChoice {
      label: "Nitro banner",
      value: "true",
   },
   SelectChoice {
      label: "USRBG banner",
      value: "false",
   },
];

static USRBG_SETTINGS: &[SettingDef] = &[
   SettingDef {
      key:              "nitroFirst",
      label:            "Nitro First",
      description:      "Banner to use if both Nitro and USRBG banners are present",
      kind:             SettingKind::Select {
         default: "true",
         options: USRBG_NITRO_FIRST_CHOICES,
      },
      requires_restart: false,
   },
   SettingDef {
      key:              "voiceBackground",
      label:            "Voice Background",
      description:      "Use USRBG banners as voice chat backgrounds",
      kind:             SettingKind::Bool { default: true },
      requires_restart: true,
   },
];

static USRBG_SPEC: PluginSpec = PluginSpec {
   id:               "usrbg",
   name:             "USRBG",
   description:      "Displays user banners from USRBG, allowing anyone to get a banner without Nitro",
   authors:          &["aerosstube"],
   tags:             &["Appearance", "Customisation"],
   required:         false,
   hidden:           false,
   requires_restart: false,
   default_enabled:  false,
   dependencies:     &[],
   capabilities:     HookCaps(
      HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
   ),
   settings:         USRBG_SETTINGS,
};

pub(super) struct UsrbgPlugin {
   user_etags: Mutex<BoundedUserMap>,
}

impl UsrbgPlugin {
   pub(super) fn new() -> Self {
      Self {
         user_etags: Mutex::new(BoundedUserMap::default()),
      }
   }

   fn prefer_nitro(ctx: &PluginContext<'_>) -> bool {
      match ctx.str("nitroFirst") {
         "false" | "0" => false,
         "true" | "1" => true,
         _ => {
            ctx.config
               .plugin_setting_bool(USRBG_SPEC.id, "nitroFirst", true)
         },
      }
   }

   fn banner_url(user_id: &str, etag: Option<&str>) -> Option<String> {
      if !is_snowflake(user_id) {
         return None;
      }
      match etag.map(str::trim).filter(|e| !e.is_empty()) {
         Some(tag) => {
            Some(format!(
               "https://usrbg.is-hardly.online/usrbg/v2/{user_id}?{}",
               percent_encode(tag)
            ))
         },
         None => Some(format!("https://usrbg.is-hardly.online/usrbg/v2/{user_id}")),
      }
   }

   #[cfg(test)]
   pub(super) fn hydrate_users(&self, store: &serde_json::Value) {
      let mut cache = self
         .user_etags
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      cache.hydrate_from_store(store);
   }
}

impl NativePlugin for UsrbgPlugin {
   fn spec(&self) -> &'static PluginSpec {
      &USRBG_SPEC
   }

   fn on_enable(&self, ctx: &PluginContext<'_>) {
      let store = ctx.load_store();
      {
         let mut cache = self
            .user_etags
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
         cache.hydrate_from_store(&store);
      }
      self.sync_theme(ctx);
   }

   fn on_disable(&self, ctx: &PluginContext<'_>) {
      {
         let mut cache = self
            .user_etags
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
         cache.clear();
      }
      ctx.clear_css();
      ctx.clear_semantic_tokens();
   }

   fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
      let nitro_first = Self::prefer_nitro(ctx);
      let voice_bg = ctx.bool("voiceBackground");
      let mut css = format!(
         "/* Phencord: USRBG (nitroFirst={nitro_first}) */\n\
             [class*='profileBanner'][data-usrbg] {{ background-size: cover; background-position: center; }}\n"
      );
      if voice_bg {
         css.push_str(
                "[class*='voiceCallTile'][data-usrbg] { background-size: cover; background-position: center; }\n",
            );
      }
      Some(css)
   }

   fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
      let nitro_first = Self::prefer_nitro(ctx);
      let Some(author) = msg.get_mut("author").and_then(|v| v.as_object_mut()) else {
         return false;
      };
      let has_nitro_banner = author
         .get("banner")
         .and_then(|v| v.as_str())
         .is_some_and(|b| !b.is_empty());
      if nitro_first && has_nitro_banner {
         return false;
      }
      let Some(user_id) = author.get("id").and_then(|v| v.as_str()).map(str::to_owned) else {
         return false;
      };
      let etag = {
         let cache = self
            .user_etags
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
         cache.get(&user_id).map(str::to_owned)
      };
      let Some(etag) = etag else {
         return false;
      };
      let Some(url) = Self::banner_url(&user_id, Some(&etag)) else {
         return false;
      };
      author.insert(
         "usrbg_banner_url".to_owned(),
         serde_json::Value::String(url),
      );
      true
   }
}
