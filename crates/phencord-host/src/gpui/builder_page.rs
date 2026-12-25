//! What our pages are made of, in the sizes of Discord's own settings.

use super::{
   builder::Builder,
   raw_div::RawDiv,
};

impl Builder {
   /// A part of a page, with the headings of Discord's own settings.
   pub(super) fn page_section(&self, title: &str, note: &str, body: RawDiv) -> RawDiv {
      let mut head = self.v_stack(4.0);
      head = self.push_div(
         head,
         self.text_line(title, 20.0, Some(600.0), self.pal.text_strong),
      );
      if !note.is_empty() {
         head = self.push_div(head, self.note(note));
      }
      let mut section = self.v_stack(14.0);
      section = self.push_div(section, head);
      self.push_div(section, body)
   }

   /// A control under its title.
   pub(super) fn field(&self, title: &str, control: RawDiv) -> RawDiv {
      let mut field = self.v_stack(8.0);
      field = self.push_div(
         field,
         self.text_line(title, 14.0, Some(500.0), self.pal.text_primary),
      );
      self.push_div(field, control)
   }

   /// Quiet text of 14 points, Discord's size for descriptions.
   pub(super) fn note(&self, text: &str) -> RawDiv {
      self.text_line(text, 14.0, None, self.pal.text_muted)
   }
}
