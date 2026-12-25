//! Zero-DOM typed message deserializers and bounded FIFO image URL cache.

#![forbid(unsafe_code)]

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   fmt,
};

use phencord_sdk::deserialize_opt_id;
use serde::{
   Deserialize,
   Deserializer,
   de::{
      self,
      IgnoredAny,
      SeqAccess,
      Visitor,
   },
};

use crate::{
   url::{
      MAX_IMAGE_URL_BYTES,
      is_image_attachment,
      validate_https_url,
      validate_snowflake,
   },
   viewer::{
      Picture,
      Shown,
   },
};

pub const MAX_CACHED_MESSAGES: usize = 1024;
pub const MAX_IMAGES_PER_MESSAGE: usize = 16;
const MAX_ATTACHMENTS_PER_MESSAGE: usize = 32;
const MAX_EMBEDS_PER_MESSAGE: usize = 16;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct AttachmentField {
   #[serde(default)]
   pub(crate) url:          Option<String>,
   #[serde(default)]
   pub(crate) proxy_url:    Option<String>,
   #[serde(default)]
   pub(crate) content_type: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct EmbedMediaField {
   #[serde(default)]
   pub(crate) url:       Option<String>,
   #[serde(default)]
   pub(crate) proxy_url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct EmbedField {
   #[serde(rename = "type", default)]
   pub(crate) kind:      Option<String>,
   #[serde(default)]
   pub(crate) url:       Option<String>,
   #[serde(default)]
   pub(crate) image:     Option<EmbedMediaField>,
   #[serde(default)]
   pub(crate) thumbnail: Option<EmbedMediaField>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MessagePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) id:          Option<String>,
   #[serde(default, deserialize_with = "deserialize_attachments")]
   pub(crate) attachments: Option<Vec<AttachmentField>>,
   #[serde(default, deserialize_with = "deserialize_embeds")]
   pub(crate) embeds:      Option<Vec<EmbedField>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MessageDeletePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) id: Option<String>,
}

fn deserialize_bounded_vec<'de, T, D>(d: D, cap: usize) -> Result<Option<Vec<T>>, D::Error>
where
   T: Deserialize<'de>,
   D: Deserializer<'de>,
{
   struct BoundedVecVisitor<T>(usize, std::marker::PhantomData<T>);

   impl<'de, T: Deserialize<'de>> Visitor<'de> for BoundedVecVisitor<T> {
      type Value = Option<Vec<T>>;

      fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
         f.write_str("a JSON array or null")
      }

      fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
         Ok(None)
      }

      fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
         Ok(None)
      }

      fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
         d.deserialize_any(self)
      }

      fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
         let mut out = Vec::new();
         while out.len() < self.0 {
            let Some(item) = seq.next_element::<T>()? else {
               return Ok(Some(out));
            };
            out.push(item);
         }
         while seq.next_element::<IgnoredAny>()?.is_some() {}
         Ok(Some(out))
      }
   }

   d.deserialize_any(BoundedVecVisitor(cap, std::marker::PhantomData))
}

fn deserialize_attachments<'de, D: Deserializer<'de>>(
   d: D,
) -> Result<Option<Vec<AttachmentField>>, D::Error> {
   deserialize_bounded_vec(d, MAX_ATTACHMENTS_PER_MESSAGE)
}

fn deserialize_embeds<'de, D: Deserializer<'de>>(
   d: D,
) -> Result<Option<Vec<EmbedField>>, D::Error> {
   deserialize_bounded_vec(d, MAX_EMBEDS_PER_MESSAGE)
}

fn resolve_image_url<'a>(
   primary: Option<&'a str>,
   fallback: Option<&'a str>,
   require_image_ext: bool,
   ct: Option<&str>,
) -> Option<&'a str> {
   [primary, fallback].into_iter().flatten().find(|raw| {
      let Some(valid) = validate_https_url(raw, MAX_IMAGE_URL_BYTES) else {
         return false;
      };
      !require_image_ext || is_image_attachment(valid, ct)
   })
}

fn push_unique_url(out: &mut Vec<String>, url: &str) {
   if out.len() < MAX_IMAGES_PER_MESSAGE && !out.iter().any(|existing| existing == url) {
      out.push(url.to_owned());
   }
}

fn extract_attachment_urls(attachments: &[AttachmentField]) -> Vec<String> {
   let mut urls = Vec::new();
   for att in attachments {
      let ct = att.content_type.as_deref();
      if let Some(valid) = resolve_image_url(att.url.as_deref(), att.proxy_url.as_deref(), true, ct)
      {
         push_unique_url(&mut urls, valid);
      }
   }
   urls
}

/// What the viewer shows for the message, `None` in place of a video.
fn viewer_urls(attachments: &[AttachmentField]) -> Vec<Option<String>> {
   attachments
      .iter()
      .filter_map(|att| {
         let ct = att.content_type.as_deref();
         let image = resolve_image_url(att.url.as_deref(), att.proxy_url.as_deref(), true, ct);
         let video = ct.is_some_and(|ct| ct.starts_with("video/"));
         (image.is_some() || video).then(|| image.map(str::to_owned))
      })
      .collect()
}

fn extract_embed_urls(embeds: &[EmbedField]) -> Vec<String> {
   let mut urls = Vec::new();
   for embed in embeds {
      if let Some(img) = embed.image.as_ref() {
         if let Some(valid) =
            resolve_image_url(img.url.as_deref(), img.proxy_url.as_deref(), false, None)
         {
            push_unique_url(&mut urls, valid);
         }
      }
      if let Some(thumb) = embed.thumbnail.as_ref() {
         if let Some(valid) = resolve_image_url(
            thumb.url.as_deref(),
            thumb.proxy_url.as_deref(),
            false,
            None,
         ) {
            push_unique_url(&mut urls, valid);
         }
      }
      if embed
         .kind
         .as_deref()
         .is_some_and(|k| k.eq_ignore_ascii_case("image"))
      {
         if let Some(valid) = resolve_image_url(embed.url.as_deref(), None, false, None) {
            push_unique_url(&mut urls, valid);
         }
      }
   }
   urls
}

#[derive(Debug, Default)]
struct CachedMessageImages {
   attachments: Vec<String>,
   embeds:      Vec<String>,
   viewer:      Vec<Option<String>>,
   combined:    Vec<String>,
   /// The elements around the pictures, in the order they are drawn.
   frames:      Vec<u64>,
}

/// Fixed-capacity FIFO cache mapping `message_id` to validated attachment/embed
/// image URLs.
#[derive(Debug, Default)]
pub(crate) struct ImageCache {
   map:   HashMap<String, CachedMessageImages>,
   order: VecDeque<String>,
}

impl ImageCache {
   pub(crate) fn record_message(&mut self, msg: &MessagePayload) {
      let Some(id) = msg.id.as_deref().and_then(validate_snowflake) else {
         return;
      };
      if msg.attachments.is_none() && msg.embeds.is_none() {
         return;
      }
      let known = self.map.get(id);
      let (attachments, viewer) = match msg.attachments.as_deref() {
         Some(attached) => (extract_attachment_urls(attached), viewer_urls(attached)),
         None => {
            known
               .map(|e| (e.attachments.clone(), e.viewer.clone()))
               .unwrap_or_default()
         },
      };
      let embeds = match msg.embeds.as_deref() {
         Some(raw_embeds) => extract_embed_urls(raw_embeds),
         None => known.map(|e| e.embeds.clone()).unwrap_or_default(),
      };
      let mut combined = attachments.clone();
      for url in &embeds {
         push_unique_url(&mut combined, url);
      }
      if combined.is_empty() {
         self.remove(id);
         return;
      }
      let frames = known
         .filter(|e| e.combined == combined)
         .map(|e| e.frames.clone())
         .unwrap_or_default();
      if !self.map.contains_key(id) {
         while self.order.len() >= MAX_CACHED_MESSAGES {
            let Some(oldest) = self.order.pop_front() else {
               break;
            };
            self.map.remove(&oldest);
         }
         self.order.push_back(id.to_owned());
      }
      self.map.insert(id.to_owned(), CachedMessageImages {
         attachments,
         embeds,
         viewer,
         combined,
         frames,
      });
   }

   pub(crate) fn get(&self, message_id: &str) -> Option<&[String]> {
      self.map.get(message_id).map(|e| e.combined.as_slice())
   }

   /// Notes a picture that is being drawn.
   pub(crate) fn record_frame(&mut self, picture: &Picture) {
      if let Some(entry) = self.map.get_mut(&picture.message_id) {
         if !entry.frames.contains(&picture.frame) && entry.frames.len() < MAX_IMAGES_PER_MESSAGE {
            entry.frames.push(picture.frame);
         }
      }
   }

   /// The address of a picture. `None` when the message shows something else
   /// too and the pictures cannot be told apart by their order.
   pub(crate) fn url_of(&self, picture: &Picture) -> Option<&str> {
      let entry = self.map.get(&picture.message_id)?;
      if let [only] = entry.combined.as_slice() {
         return Some(only);
      }
      if entry.frames.len() != entry.combined.len() {
         return None;
      }
      let index = entry.frames.iter().position(|&f| f == picture.frame)?;
      entry.combined.get(index).map(String::as_str)
   }

   pub(crate) fn url_shown(&self, shown: &Shown<'_>) -> Option<&str> {
      match *shown {
         Shown::Picture(picture) => self.url_of(picture),
         Shown::Attachment {
            message_id,
            index,
            count,
         } => {
            let viewer = &self.map.get(message_id)?.viewer;
            viewer
               .get(index)
               .filter(|_| viewer.len() == count)?
               .as_deref()
         },
      }
   }

   pub(crate) fn remove(&mut self, message_id: &str) {
      if self.map.remove(message_id).is_some() {
         self.order.retain(|existing| existing != message_id);
      }
   }

   pub(crate) fn clear(&mut self) {
      self.map.clear();
      self.order.clear();
   }

   #[cfg(test)]
   pub(crate) fn len(&self) -> usize {
      self.map.len()
   }
}
