//! What still has to be translated. One request runs at a time, and a text too
//! long for one goes in parts.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use phencord_sdk::HttpRequest;

use crate::{
   api::{
      TranslateService,
      TranslationResult,
      build_translate_request,
   },
   parse::{
      MAX_MSG_TEXT_BYTES,
      sanitize_text,
      split_text,
      truncate_utf8_bytes,
      url_bytes,
   },
   settings::TranslateSettings,
};

const MAX_JOBS: usize = 16;
/// Google gets the text inside the address, and that has room for this much.
const MAX_GOOGLE_PART_BYTES: usize = 1_850;

/// Who asked for a translation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobKind {
   Message(String),
   /// The text of the message box.
   Draft(String),
}

#[derive(Debug)]
pub struct Job {
   pub kind:    JobKind,
   pub service: TranslateService,
   src:         String,
   dst:         String,
   parts:       VecDeque<String>,
   done:        String,
   detected:    Option<String>,
}

impl Job {
   fn next_request(&self, settings: &TranslateSettings) -> Result<HttpRequest, &'static str> {
      let part = self.parts.front().ok_or("Nothing to translate")?;
      build_translate_request(settings, self.service, part, &self.src, &self.dst)
   }

   /// The translation of the next part.
   fn add(&mut self, result: TranslationResult) {
      let part = self.parts.pop_front().unwrap_or_default();
      self.done.push_str(&result.text);
      if !self.parts.is_empty() {
         self
            .done
            .push(if part.ends_with('\n') { '\n' } else { ' ' });
      }
      self.detected = self.detected.take().or(result.detected_source);
   }

   pub fn result(self) -> TranslationResult {
      TranslationResult {
         text:            self.done,
         detected_source: self.detected,
      }
   }
}

#[derive(Debug, Default)]
pub struct Jobs {
   queue:       VecDeque<Job>,
   /// The request for the first job.
   pub request: Option<u64>,
   /// Tries again after Phencord has said that it is too early.
   pub timer:   Option<u64>,
}

impl Jobs {
   /// Puts `text` into the queue, or says why not.
   pub fn add(
      &mut self,
      settings: &TranslateSettings,
      kind: JobKind,
      text: &str,
      src: &str,
      dst: &str,
   ) -> Result<(), &'static str> {
      if self.queue.iter().any(|job| job.kind == kind) {
         return Ok(());
      }
      if self.queue.len() >= MAX_JOBS {
         return Err("Too many translations at once. Try again in a moment.");
      }
      let service = TranslateService::from_setting(&settings.service);
      let clean = sanitize_text(text, true);
      let text = truncate_utf8_bytes(clean.trim(), MAX_MSG_TEXT_BYTES);
      let parts = match service {
         TranslateService::Google => split_text(&text, MAX_GOOGLE_PART_BYTES, url_bytes),
         _ => vec![text.as_str()],
      };
      let job = Job {
         kind,
         service,
         src: src.to_owned(),
         dst: dst.to_owned(),
         parts: parts.into_iter().map(str::to_owned).collect(),
         done: String::new(),
         detected: None,
      };
      job.next_request(settings)?;
      self.queue.push_back(job);
      Ok(())
   }

   /// What to ask for next, none while an answer or the timer is awaited.
   pub fn next_request(
      &self,
      settings: &TranslateSettings,
   ) -> Option<Result<HttpRequest, &'static str>> {
      if self.request.is_some() || self.timer.is_some() {
         return None;
      }
      self.queue.front().map(|job| job.next_request(settings))
   }

   pub fn service(&self) -> Option<TranslateService> {
      self.queue.front().map(|job| job.service)
   }

   /// Takes the answer for the first job and gives the job back when it was
   /// the last one.
   pub fn answer(&mut self, result: TranslationResult) -> Option<Job> {
      let job = self.queue.front_mut()?;
      job.add(result);
      job.parts.is_empty().then(|| self.queue.pop_front())?
   }

   pub fn drop_first(&mut self) -> Option<Job> {
      self.queue.pop_front()
   }

   pub fn has_message(&self, id: &str) -> bool {
      self
         .queue
         .iter()
         .any(|job| matches!(&job.kind, JobKind::Message(m) if m == id))
   }
}
