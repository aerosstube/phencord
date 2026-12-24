//! What the plugin draws, a button in the message box and translations below
//! messages.

#![forbid(unsafe_code)]

use phencord_sdk::{
   ParentTarget,
   UiBoxSpec,
   UiColor,
   UiElement,
   UiIconButtonSpec,
   UiInsert,
   UiLeafElement,
   UiLeafTarget,
   UiOp,
   UiTarget,
   UiTextSpec,
};

use crate::{
   api::TranslateService,
   parse::split_text,
   settings::{
      TranslateSettings,
      normalize_lang,
   },
};

pub const CHAT_BAR_ACTION: &str = "translate.chatbar";
pub const DISMISS_ACTION: &str = "translate.dismiss";
pub const TARGET_MESSAGE_BOX: u16 = 0;
pub const TARGET_MESSAGE_TEXT: u16 = 1;
const MAX_TEXT_BYTES: usize = 512;
/// A box holds sixteen elements.
const MAX_TEXTS: usize = 15;

#[derive(Clone, Debug)]
pub struct CachedTranslation {
   pub text:            String,
   pub detected_source: Option<String>,
   pub service:         TranslateService,
}

/// The buttons in the message box, and what holds the text of a message.
pub fn translate_ui_targets() -> Vec<UiTarget> {
   let parent = |child| UiTarget::ParentOf(ParentTarget { child, depth: 1 });
   vec![
      parent(UiLeafTarget::Id("emoji-tooltip".to_owned())),
      parent(UiLeafTarget::IdPrefix("message-content-".to_owned())),
   ]
}

fn text(text: String, color: &str, size: f32) -> UiLeafElement {
   UiLeafElement::Text(UiTextSpec {
      text,
      color: Some(UiColor::SemanticToken(color.to_owned())),
      font_size_px: Some(size),
      bold: false,
      tooltip: None,
   })
}

fn row(children: Vec<UiLeafElement>) -> UiElement {
   UiElement::Row(UiBoxSpec {
      gap_px: Some(4.0),
      padding_px: None,
      children,
   })
}

/// The button beside the one for emoji.
pub fn chat_bar_button(settings: &TranslateSettings) -> UiOp {
   let service = TranslateService::from_setting(&settings.service).display_name();
   let language = normalize_lang(&settings.sent_output, "en");
   UiOp::InsertElement(UiInsert {
      index:   0,
      element: UiElement::Leaf(UiLeafElement::IconButton(UiIconButtonSpec {
         action_id:    CHAT_BAR_ACTION.to_owned(),
         icon_name:    "Language".to_owned(),
         tooltip:      Some(format!("Translate to {language} with {service}")),
         target_id:    None,
         payload_json: None,
         color:        Some(UiColor::SemanticToken("muted".to_owned())),
         active:       false,
      })),
   })
}

/// Stands below a message until its translation is there.
pub fn waiting(index: u32) -> UiOp {
   UiOp::InsertElement(UiInsert {
      index,
      element: row(vec![text("Translating...".to_owned(), "muted", 12.0)]),
   })
}

/// The translation of a message, and below it where it comes from.
pub fn translation(cached: &CachedTranslation, msg_id: String, index: u32) -> Vec<UiOp> {
   let mut parts = split_text(&cached.text, MAX_TEXT_BYTES, char::len_utf8);
   let cut = parts.len() > MAX_TEXTS;
   parts.truncate(MAX_TEXTS);
   let mut children: Vec<_> = parts
      .into_iter()
      .map(|part| text(part.trim_end().to_owned(), "text", 16.0))
      .collect();
   if cut {
      children.push(text("...".to_owned(), "text", 16.0));
   }
   let from = cached
      .detected_source
      .as_deref()
      .map_or_else(String::new, |lang| format!("from {} ", lang.to_lowercase()));
   let about = format!("Translated {from}with {}", cached.service.display_name());
   vec![
      UiOp::InsertElement(UiInsert {
         index,
         element: UiElement::Column(UiBoxSpec {
            gap_px: Some(0.0),
            padding_px: None,
            children,
         }),
      }),
      UiOp::InsertElement(UiInsert {
         index:   index + 1,
         element: row(vec![
            text(about, "muted", 12.0),
            UiLeafElement::IconButton(UiIconButtonSpec {
               action_id:    DISMISS_ACTION.to_owned(),
               icon_name:    "XSmall".to_owned(),
               tooltip:      Some("Dismiss Translation".to_owned()),
               target_id:    Some(msg_id),
               payload_json: None,
               color:        Some(UiColor::SemanticToken("muted".to_owned())),
               active:       false,
            }),
         ]),
      }),
   ]
}
