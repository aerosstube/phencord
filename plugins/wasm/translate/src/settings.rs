//! The settings of `Translate`.

#![forbid(unsafe_code)]

use std::fmt;

use phencord_sdk::Settings;

/// Settings for `Translate`.
///
/// Secrets (`deepl_api_key`, `kagi_session`) are intentionally redacted in
/// `Debug` and must never be logged or persisted to KV store.
#[derive(Clone, PartialEq, Eq, Settings)]
pub struct TranslateSettings {
   #[setting(
      key = "receivedInput",
      label = "Received Input",
      description = "Language of the messages you read, like de or ja. Auto detects it.",
      default = "auto",
      placeholder = "auto",
      requires_restart = false
   )]
   pub received_input:              String,
   #[setting(
      key = "receivedOutput",
      label = "Received Output",
      description = "Language you want to read messages in, like en",
      default = "en",
      placeholder = "en",
      requires_restart = false
   )]
   pub received_output:             String,
   #[setting(
      key = "sentInput",
      label = "Sent Input",
      description = "Language you write in, like en. Auto detects it.",
      default = "auto",
      placeholder = "auto",
      requires_restart = false
   )]
   pub sent_input:                  String,
   #[setting(
      key = "sentOutput",
      label = "Sent Output",
      description = "Language the button at the message box translates to, like es",
      default = "en",
      placeholder = "en",
      requires_restart = false
   )]
   pub sent_output:                 String,
   #[setting(
        key = "service",
        label = "Service",
        description = "Who translates your text. DeepL and Kagi need a key from your account there.",
        default = "google",
        options = [
            ("Google Translate", "google"),
            ("DeepL Free, with your key", "deepl"),
            ("DeepL Pro, with your key", "deepl-pro"),
            ("Kagi Translate, with your session token", "kagi"),
        ],
        requires_restart = false
    )]
   pub service:                     String,
   #[setting(
      key = "deeplApiKey",
      label = "DeepL API Key",
      description = "Key for DeepL Free or DeepL Pro, not needed for the others. You find it in your account on deepl.com.",
      default = "",
      placeholder = "DeepL API key",
      requires_restart = false
   )]
   pub deepl_api_key:               String,
   #[setting(
      key = "kagiSession",
      label = "Kagi Session",
      description = "Session token for Kagi Translate, not needed for the others. You find it in your settings on kagi.com.",
      default = "",
      placeholder = "Kagi session token",
      requires_restart = false
   )]
   pub kagi_session:                String,
   #[setting(
      key = "autoTranslate",
      label = "Reuse Translations",
      description = "Send your earlier translation when you type the same words again. Other messages go out as you typed them.",
      default = false,
      requires_restart = false
   )]
   pub auto_translate:              bool,
   #[setting(
      key = "showAutoTranslateTooltip",
      label = "Show Notice",
      description = "Show a notice when the text in the message box has been translated",
      default = true,
      requires_restart = false
   )]
   pub show_auto_translate_tooltip: bool,
}

impl fmt::Debug for TranslateSettings {
   fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
      f.debug_struct("TranslateSettings")
         .field("received_input", &self.received_input)
         .field("received_output", &self.received_output)
         .field("sent_input", &self.sent_input)
         .field("sent_output", &self.sent_output)
         .field("service", &self.service)
         .field(
            "deepl_api_key",
            if self.deepl_api_key.is_empty() {
               &""
            } else {
               &"<redacted>"
            },
         )
         .field(
            "kagi_session",
            if self.kagi_session.is_empty() {
               &""
            } else {
               &"<redacted>"
            },
         )
         .field("auto_translate", &self.auto_translate)
         .field(
            "show_auto_translate_tooltip",
            &self.show_auto_translate_tooltip,
         )
         .finish()
   }
}

/// Validates and normalizes a BCP-47-like language code (or `"auto"`).
pub fn normalize_lang(raw: &str, fallback: &str) -> String {
   let trimmed = raw.trim();
   if trimmed.is_empty() || trimmed.len() > 20 {
      return fallback.to_owned();
   }
   if trimmed.eq_ignore_ascii_case("auto") {
      return "auto".to_owned();
   }
   let ok = trimmed
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
   if ok {
      trimmed.to_owned()
   } else {
      fallback.to_owned()
   }
}
