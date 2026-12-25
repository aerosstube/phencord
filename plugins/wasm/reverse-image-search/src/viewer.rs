//! Finds out which picture the person clicked and which one the viewer shows.
//! Discord names neither of them in its menus.

#![forbid(unsafe_code)]

use phencord_sdk::{
   DispatchPhase,
   MouseButton,
   ParentTarget,
   UiLeafTarget,
   UiMouseBinding,
   UiMouseEvent,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
};

use crate::{
   cache::ImageCache,
   url::validate_snowflake,
};

const TARGET_MESSAGE: u16 = 0;
const TARGET_PICTURE: u16 = 1;
const TARGET_VIEWER: u16 = 2;
const TARGET_THUMB: u16 = 3;
const ACTION: &str = "reverse_image_search_picture";
/// The viewer opens at once after a click on a picture.
const OPENS_WITHIN_MS: u64 = 3_000;
const MAX_THUMBS: usize = 64;

/// The message, its pictures, the viewer and the small pictures at its bottom.
pub(crate) fn targets() -> Vec<UiTarget> {
   vec![
      UiTarget::Leaf(UiLeafTarget::Id("msg".to_owned())),
      UiTarget::ParentOf(ParentTarget {
         child: UiLeafTarget::Id("{}-img".to_owned()),
         depth: 3,
      }),
      UiTarget::Leaf(UiLeafTarget::Id("media-viewer".to_owned())),
      UiTarget::Leaf(UiLeafTarget::IdPrefix("media-viewer-thumb".to_owned())),
   ]
}

/// A picture of a message, by the element that Discord puts around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picture {
   pub(crate) message_id: String,
   pub(crate) frame:      u64,
}

/// What the viewer shows.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Shown<'a> {
   Picture(&'a Picture),
   /// One of the attached pictures and videos of the message.
   Attachment {
      message_id: &'a str,
      index:      usize,
      count:      usize,
   },
}

#[derive(Debug, Default)]
pub(crate) struct Viewer {
   /// The picture the left button went down on, and when.
   opening:      Option<(Picture, u64)>,
   /// The picture the right button went down on.
   right_click:  Option<Picture>,
   /// Every opened viewer has a number of its own.
   window:       Option<u64>,
   opened:       Option<Picture>,
   thumb_labels: Vec<String>,
}

/// The message ID of a `msg` row (`chat-messages-<channel>-<message>` or
/// `id_number`).
fn message_id_of(node: &UiNodeSnapshot) -> Option<String> {
   if let Some((_, message)) = node
      .automation_id
      .as_deref()
      .and_then(|s| s.strip_prefix("chat-messages-"))
      .and_then(|s| s.split_once('-'))
   {
      if let Some(valid) = validate_snowflake(message) {
         return Some(valid.to_owned());
      }
   }
   let num = node.id_number?.to_string();
   validate_snowflake(&num).map(str::to_owned)
}

/// The picture that `node` is the frame of. The message around it is named
/// `chat-messages-<channel>-<message>`.
fn picture_in(node: &UiNodeSnapshot) -> Option<Picture> {
   let row = node
      .ancestors
      .iter()
      .find(|a| a.id_name.as_deref() == Some("msg"))?;
   let (_, message) = row
      .automation_id
      .as_deref()?
      .strip_prefix("chat-messages-")?
      .split_once('-')?;
   Some(Picture {
      message_id: validate_snowflake(message)?.to_owned(),
      frame:      node.id_number?,
   })
}

fn listen(picture: Option<&Picture>) -> Vec<UiOp> {
   [MouseButton::Left, MouseButton::Right]
      .map(|button| {
         UiOp::AttachMouseDown(UiMouseBinding {
            action_id: ACTION.to_owned(),
            button,
            phase: DispatchPhase::Capture,
            target_id: picture.map(|p| p.message_id.clone()),
            payload_json: picture.map(|p| p.frame.to_string()),
         })
      })
      .into()
}

impl Viewer {
   /// What to listen to on `node`. Plain-text messages without cached images
   /// receive no bindings so they do not spend the shared per-frame UI op cap.
   pub(crate) fn on_ui(
      &mut self,
      node: &UiNodeSnapshot,
      now_ms: impl FnOnce() -> u64,
      cache: &mut ImageCache,
   ) -> Vec<UiOp> {
      match node.matched_target_idx {
         TARGET_MESSAGE => {
            if message_id_of(node).is_some_and(|id| cache.get(&id).is_some()) {
               return listen(None);
            }
         },
         TARGET_PICTURE => {
            if let Some(picture) = picture_in(node) {
               cache.record_frame(&picture);
               return listen(Some(&picture));
            }
         },
         TARGET_VIEWER => self.on_viewer(node, now_ms),
         TARGET_THUMB => {
            self.on_viewer(node, now_ms);
            let index = node.id_number.and_then(|n| usize::try_from(n).ok());
            if let Some(index) = index.filter(|&i| i < MAX_THUMBS) {
               if self.thumb_labels.len() <= index {
                  self.thumb_labels.resize(index + 1, String::new());
               }
               self.thumb_labels[index] = node.label.clone().unwrap_or_default();
            }
         },
         _ => {},
      }
      Vec::new()
   }

   fn on_viewer(&mut self, node: &UiNodeSnapshot, now_ms: impl FnOnce() -> u64) {
      let window = node
         .ancestors
         .iter()
         .find(|a| a.id_name.as_deref() == Some("modal-host"))
         .and_then(|a| a.id_number);
      if window == self.window {
         return;
      }
      self.window = window;
      self.thumb_labels.clear();
      self.opened = self
         .opening
         .take()
         .filter(|(_, at)| now_ms().saturating_sub(*at) <= OPENS_WITHIN_MS)
         .map(|(picture, _)| picture);
   }

   /// Notes the picture under the mouse, `None` when there is no picture.
   pub(crate) fn on_mouse_down(&mut self, ev: &UiMouseEvent, now_ms: u64) {
      if ev.action_id != ACTION {
         return;
      }
      // The message hears the click first and forgets the picture before.
      let frame = ev.payload_json.as_deref().and_then(|raw| raw.parse().ok());
      let picture = ev.target_id.clone().zip(frame);
      let picture = picture.map(|(message_id, frame)| Picture { message_id, frame });
      if ev.button == MouseButton::Right {
         self.right_click = picture;
      } else {
         self.opening = picture.map(|p| (p, now_ms));
      }
   }

   /// The picture of `message_id` whose menu is open.
   pub(crate) fn right_clicked(&self, message_id: &str) -> Option<&Picture> {
      self
         .right_click
         .as_ref()
         .filter(|p| p.message_id == message_id)
   }

   pub(crate) fn shown(&self) -> Option<Shown<'_>> {
      let opened = self.opened.as_ref()?;
      let count = self.thumb_labels.len();
      if count < 2 {
         return Some(Shown::Picture(opened));
      }
      // Discord says "(current)" after the label of one of them, in the
      // language of the person.
      let words = |label: &str| label.chars().filter(|c| !c.is_ascii_digit()).count();
      let longest = self.thumb_labels.iter().map(|l| words(l)).max()?;
      let mut current = self
         .thumb_labels
         .iter()
         .enumerate()
         .filter(|(_, l)| words(l) == longest);
      match (current.next(), current.next()) {
         (Some((index, _)), None) => {
            Some(Shown::Attachment {
               message_id: &opened.message_id,
               index,
               count,
            })
         },
         _ => None,
      }
   }
}
