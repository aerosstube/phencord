//! Additional tests for `viewRaw`: copy error handling, 256 KiB cap, dotted
//! chat-row, and snowflakes.

use phencord_sdk::{
   Cx,
   CxV2,
   HostError,
   MenuKind,
   MenuTarget,
   Plugin,
   PluginV2,
   StoreSnapshotEntry,
   ToastKind,
   UiAncestorInfo,
   UiNodeSnapshot,
   helpers::READ_BEFORE,
};
use serde_json::json;

use super::MockRawHost;
use crate::ViewRaw;

#[test]
fn handles_dotted_chat_row_copy_failures_oversized_snapshot_and_short_snowflakes() {
   let mut host = MockRawHost::default();
   let mut p = ViewRaw::default();
   p.apply_enable(&mut CxV2::new(&mut host)).unwrap();

   let mid = 140_000_000_000_000_011u64;
   let msg = json!({ "id": mid.to_string(), "content": "dotted" }).to_string();
   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &msg);

   let ops = p.on_ui(&mut CxV2::new(&mut host), &UiNodeSnapshot {
      node_handle:        0,
      matched_target_idx: 0,
      id_name:            None,
      id_number:          None,
      automation_id:      None,
      label:              None,
      child_count:        3,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          vec![UiAncestorInfo {
         id_name:       None,
         id_number:     None,
         automation_id: Some(format!("chat-row-{mid}.3.0.0.0.0.ktext-0.1")),
         label:         Some("Message Actions".to_owned()),
      }],
   });
   assert_eq!(ops.len(), 1);

   // Invalid short snowflake rejected before StoreQuery.
   let bad_guild = MenuTarget {
      kind:       MenuKind::Guild,
      guild_id:   Some("1001".to_owned()),
      channel_id: None,
      message_id: None,
      user_id:    None,
      role_id:    None,
      query_text: None,
      url:        None,
   };
   assert!(
      p.build_menu_items(&mut CxV2::new(&mut host), &bad_guild)
         .is_empty()
   );
   p.on_menu_click(
      &mut CxV2::new(&mut host),
      "phencord-view-raw-guild",
      &bad_guild,
   );
   assert!(host.store_reads.is_empty());

   // copy_text error must emit Failure toast, never Success.
   host.copy_ok = Some(Err(HostError::LimitExceeded));
   p.copy_message(&mut CxV2::new(&mut host), None, &mid.to_string());
   assert!(matches!(host.toasts.as_slice(), [(_, ToastKind::Failure)]));

   host.toasts.clear();
   host.copy_ok = Some(Ok(false));
   p.copy_message(&mut CxV2::new(&mut host), None, &mid.to_string());
   assert!(matches!(host.toasts.as_slice(), [(_, ToastKind::Failure)]));

   // Oversized store snapshot (> 256 KiB pretty JSON) emits Failure toast
   // before copy_text.
   host.toasts.clear();
   host.copy_ok = None;
   let good_guild = MenuTarget {
      guild_id: Some("110000000000001001".to_owned()),
      ..bad_guild
   };
   p.on_menu_click(
      &mut CxV2::new(&mut host),
      "phencord-view-raw-guild",
      &good_guild,
   );
   let (req, _) = host.store_reads.pop().unwrap();
   let huge = json!({ "id": "110000000000001001", "blob": "A".repeat(260 * 1024) }).to_string();
   p.on_store_response(
      &mut CxV2::new(&mut host),
      req,
      Ok(&[StoreSnapshotEntry {
         query_index:   0,
         found:         true,
         snapshot_json: Some(huge),
      }]),
   );
   assert!(host.clipboard.is_empty());
   assert!(matches!(host.toasts.as_slice(), [(_, ToastKind::Failure)]));
}

#[test]
fn partial_message_update_keeps_original_content_and_attachments() {
   let mut host = MockRawHost::default();
   let mut p = ViewRaw::default();
   p.apply_enable(&mut CxV2::new(&mut host)).unwrap();

   let mid = "140000000000000077";
   let full = json!({
      "id": mid,
      "channel_id": "130000000000000077",
      "author": { "id": "110000000000000077", "username": "alice" },
      "content": "look https://example.com",
      "attachments": [{ "id": "150000000000000077", "filename": "photo.png" }]
   })
   .to_string();
   let preview_update = json!({
      "id": mid,
      "channel_id": "130000000000000077",
      "embeds": [{ "title": "Example Domain" }],
      "flags": 0
   })
   .to_string();
   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &full);
   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &preview_update);

   p.copy_message(&mut CxV2::new(&mut host), None, mid);
   let copied: serde_json::Value =
      serde_json::from_str(host.clipboard.last().expect("copied json")).expect("valid json");
   assert_eq!(copied["content"], "look https://example.com");
   assert_eq!(copied["attachments"][0]["filename"], "photo.png");
   assert_eq!(copied["author"]["username"], "alice");
   assert_eq!(copied["embeds"][0]["title"], "Example Domain");

   // A later content edit updates content while still keeping attachments.
   host.clipboard.clear();
   let edit_update = json!({
      "id": mid,
      "channel_id": "130000000000000077",
      "content": "edited https://example.com"
   })
   .to_string();
   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &edit_update);
   p.copy_message(&mut CxV2::new(&mut host), None, mid);
   let edited: serde_json::Value =
      serde_json::from_str(host.clipboard.last().expect("copied json")).expect("valid json");
   assert_eq!(edited["content"], "edited https://example.com");
   assert_eq!(edited["attachments"][0]["filename"], "photo.png");
   assert_eq!(edited["embeds"][0]["title"], "Example Domain");

   // An embed-only update that would push the merged entry over 16 KiB keeps
   // the cached body instead of dropping content or exceeding the byte cap.
   host.clipboard.clear();
   let big_mid = "140000000000000078";
   let big_body = json!({
      "id": big_mid,
      "content": "a".repeat(10 * 1024),
      "author": { "id": "110000000000000077", "username": "alice" }
   })
   .to_string();
   let big_embed = json!({
      "id": big_mid,
      "embeds": [{ "description": "b".repeat(10 * 1024) }]
   })
   .to_string();
   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &big_body);
   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &big_embed);
   p.copy_message(&mut CxV2::new(&mut host), None, big_mid);
   let kept: serde_json::Value =
      serde_json::from_str(host.clipboard.last().expect("kept json")).expect("valid json");
   assert_eq!(kept["content"].as_str().unwrap().len(), 10 * 1024);
   assert!(kept.get("embeds").is_none());
}

#[test]
fn replayed_message_leaves_out_phencord_read_before_mark() {
   let mut host = MockRawHost::default();
   let mut p = ViewRaw::default();
   p.apply_enable(&mut CxV2::new(&mut host)).unwrap();

   let mid = "140000000000000088";
   let original = json!({
      "id": mid,
      "channel_id": "130000000000000088",
      "author": { "id": "110000000000000088", "username": "mia" },
      "content": "read before enable"
   })
   .to_string();
   let replayed = format!("{READ_BEFORE}{}", &original[1..]);

   let _ = p.on_incoming_message(&mut Cx::new(&mut host), &replayed);
   p.copy_message(&mut CxV2::new(&mut host), None, mid);

   let copied_text = host.clipboard.last().expect("copied json");
   assert!(!copied_text.contains("phencord_read_before"));
   let copied: serde_json::Value = serde_json::from_str(copied_text).expect("valid json");
   assert_eq!(copied["id"], mid);
   assert_eq!(copied["channel_id"], "130000000000000088");
   assert_eq!(copied["author"]["username"], "mia");
   assert_eq!(copied["content"], "read before enable");
}
