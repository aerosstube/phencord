//! Grant-filtered ABI v2 event dispatch helpers for [`WasmPluginHost`].

#![forbid(unsafe_code)]

use phencord_sdk::types::{HostError, Verdict};
use phencord_sdk::types_v2::{GrantV2, OpenUrlRequest, UrlVerdict};
use phencord_sdk::types_v2_rest::{
    AttachmentPayload, PickerSendEvent, PickerVerdict, RestInterceptEvent, RestResponse,
    StoreSnapshotEntry,
};
use phencord_sdk::types_v2_ui::{
    DynamicMenuItem, MenuTarget, UiMouseEvent, UiMouseVerdict, UiNodeSnapshot, UiOp, UiTextOp,
    UiTextSnapshot,
};

use super::WasmPluginHost;
use crate::security_v2::validate_url_verdict;
use crate::security_v2_ops::{
    sanitize_upload_filename, validate_and_bound_ui_ops, validate_and_bound_ui_text_ops,
    MAX_DYNAMIC_MENU_ITEMS, MAX_MENU_LABEL_BYTES,
};

impl WasmPluginHost {
    pub(crate) fn eligible_ids_for_v2(&self, grant: GrantV2) -> Vec<String> {
        self.slots
            .iter()
            .filter(|(_, s)| {
                s.grants.contains_v2(grant) && (s.active.is_some() || s.breaker.needs_restart())
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Evaluates an `OPEN_URL` request across active `open-url` plugins, re-validating every rewrite.
    pub fn dispatch_open_url(&mut self, req: &OpenUrlRequest) -> UrlVerdict {
        for id in self.eligible_ids_for_v2(GrantV2::OpenUrl) {
            if !self.prepare_dispatch(&id) {
                continue;
            }
            if let Some(raw) = self.invoke_on_slot(&id, |i, wd| i.call_evaluate_open_url(wd, req)) {
                let checked = validate_url_verdict(raw);
                if !matches!(checked, UrlVerdict::Pass) {
                    return checked;
                }
            }
        }
        UrlVerdict::Pass
    }

    /// Dispatches a UI layout snapshot to `id`, enforcing per-node, per-frame, and mouse-grant caps.
    pub fn dispatch_ui(
        &mut self,
        id: &str,
        node: &UiNodeSnapshot,
        frame_ops_used: &mut usize,
    ) -> Vec<UiOp> {
        let Some(slot) = self.slots.get(id) else {
            return Vec::new();
        };
        if !slot.grants.contains_v2(GrantV2::UiTapLayout) {
            return Vec::new();
        }
        let allow_mouse = slot.grants.contains_v2(GrantV2::UiTapMouse);
        if !self.prepare_dispatch(id) {
            return Vec::new();
        }
        let Some(ops) = self.invoke_on_slot(id, |i, wd| i.call_on_ui(wd, node)) else {
            return Vec::new();
        };
        validate_and_bound_ui_ops(ops, allow_mouse, frame_ops_used).unwrap_or_default()
    }

    /// Dispatches a UI text snapshot to `id`, enforcing the `<= 64` ops cap.
    pub fn dispatch_ui_text(&mut self, id: &str, snap: &UiTextSnapshot) -> Vec<UiTextOp> {
        if !self
            .slots
            .get(id)
            .is_some_and(|s| s.grants.contains_v2(GrantV2::UiTapText))
        {
            return Vec::new();
        }
        if !self.prepare_dispatch(id) {
            return Vec::new();
        }
        let Some(ops) = self.invoke_on_slot(id, |i, wd| i.call_on_ui_text(wd, snap)) else {
            return Vec::new();
        };
        validate_and_bound_ui_text_ops(ops).unwrap_or_default()
    }

    /// Dispatches a mouse action event to `id` if it holds `GrantV2::UiTapMouse`.
    pub fn dispatch_ui_mouse_action(&mut self, id: &str, ev: &UiMouseEvent) -> UiMouseVerdict {
        if !self
            .slots
            .get(id)
            .is_some_and(|s| s.grants.contains_v2(GrantV2::UiTapMouse))
        {
            return UiMouseVerdict::default();
        }
        if !self.prepare_dispatch(id) {
            return UiMouseVerdict::default();
        }
        self.invoke_on_slot(id, |i, wd| i.call_on_ui_mouse_action(wd, ev))
            .unwrap_or_default()
    }

    /// Collects up to `16` bounded context menu items from `id`.
    pub fn dispatch_build_menu_items(
        &mut self,
        id: &str,
        target: &MenuTarget,
    ) -> Vec<DynamicMenuItem> {
        if !self
            .slots
            .get(id)
            .is_some_and(|s| s.grants.contains_v2(GrantV2::ContextMenus))
        {
            return Vec::new();
        }
        if !self.prepare_dispatch(id) {
            return Vec::new();
        }
        let items = self
            .invoke_on_slot(id, |i, wd| i.call_build_menu_items(wd, target))
            .unwrap_or_default();
        items
            .into_iter()
            .filter(|item| !item.item_id.is_empty() && item.label.len() <= MAX_MENU_LABEL_BYTES)
            .take(MAX_DYNAMIC_MENU_ITEMS)
            .collect()
    }

    pub fn dispatch_menu_click(&mut self, id: &str, item_id: &str, target: &MenuTarget) {
        if !self
            .slots
            .get(id)
            .is_some_and(|s| s.grants.contains_v2(GrantV2::ContextMenus))
            || !self.prepare_dispatch(id)
        {
            return;
        }
        self.invoke_on_slot(id, |i, wd| i.call_on_menu_click(wd, item_id, target));
    }

    pub fn dispatch_picker_send(&mut self, ev: &PickerSendEvent) -> PickerVerdict {
        for id in self.eligible_ids_for_v2(GrantV2::PickerSend) {
            if !self.prepare_dispatch(&id) {
                continue;
            }
            if let Some(v) = self.invoke_on_slot(&id, |i, wd| i.call_on_picker_send(wd, ev)) {
                if !matches!(v, PickerVerdict::Pass) {
                    return v;
                }
            }
        }
        PickerVerdict::Pass
    }

    /// Runs `rewrite-upload-filename` across active `upload-filename` plugins with strict sanitization.
    pub fn dispatch_rewrite_upload_filename(&mut self, original_name: &str) -> Option<String> {
        for id in self.eligible_ids_for_v2(GrantV2::UploadFilename) {
            if !self.prepare_dispatch(&id) {
                continue;
            }
            if let Some(Some(raw)) =
                self.invoke_on_slot(&id, |i, wd| i.call_rewrite_upload_filename(wd, original_name))
            {
                if let Some(clean) = sanitize_upload_filename(&raw) {
                    return Some(clean);
                }
            }
        }
        None
    }

    pub fn dispatch_rest_response(
        &mut self,
        id: &str,
        req_id: u64,
        res: Result<&RestResponse, HostError>,
    ) {
        if self.prepare_dispatch(id) {
            self.invoke_on_slot(id, |i, wd| i.call_on_rest_response(wd, req_id, res));
        }
    }

    pub fn dispatch_rest_intercept(&mut self, ev: &RestInterceptEvent) -> Verdict {
        for id in self.eligible_ids_for_v2(GrantV2::DiscordRestIntercept) {
            if !self.prepare_dispatch(&id) {
                continue;
            }
            if let Some(v) = self.invoke_on_slot(&id, |i, wd| i.call_on_rest_intercept(wd, ev)) {
                if !matches!(v, Verdict::Pass) {
                    return v;
                }
            }
        }
        Verdict::Pass
    }

    pub fn dispatch_attachment_response(
        &mut self,
        id: &str,
        req_id: u64,
        res: Result<&AttachmentPayload, HostError>,
    ) {
        if self.prepare_dispatch(id) {
            self.invoke_on_slot(id, |i, wd| i.call_on_attachment_response(wd, req_id, res));
        }
    }

    pub fn dispatch_store_response(
        &mut self,
        id: &str,
        req_id: u64,
        res: Result<&[StoreSnapshotEntry], HostError>,
    ) {
        if self.prepare_dispatch(id) {
            self.invoke_on_slot(id, |i, wd| i.call_on_store_response(wd, req_id, res));
        }
    }

    pub fn dispatch_composer_text(&mut self, id: &str, req_id: u64, text: Option<&str>) {
        if self.prepare_dispatch(id) {
            self.invoke_on_slot(id, |i, wd| i.call_on_composer_text(wd, req_id, text));
        }
    }

    pub fn dispatch_visible_channel(&mut self, id: &str, req_id: u64, channel_id: Option<&str>) {
        if self.prepare_dispatch(id) {
            self.invoke_on_slot(id, |i, wd| {
                i.call_on_visible_channel(wd, req_id, channel_id)
            });
        }
    }

    pub fn dispatch_timer(&mut self, id: &str, timer_id: u64, now_ms: u64) {
        if self
            .slots
            .get(id)
            .is_some_and(|s| s.grants.contains_v2(GrantV2::Timers))
            && self.prepare_dispatch(id)
        {
            self.invoke_on_slot(id, |i, wd| i.call_on_timer(wd, timer_id, now_ms));
        }
    }
}
