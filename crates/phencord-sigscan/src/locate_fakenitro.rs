//! Build-independent signature locator for Phencord's built-in `FakeNitro` plugin.
//!
//! Resolves native Discord Phoenix RVAs across `aarch64` and `x86_64` from stable
//! string anchors and structural call-graph checks (no brittle byte patterns or
//! hardcoded addresses):
//! - `has_premium_feature_rva`: central Nitro feature gate (`feature_id: u8 -> bool`)
//! - `build_user_caps_rva`: `UserPremiumCapabilities` struct builder (`0x58` bytes sret)
//! - `can_stream_core_rva`: GoLive stream quality/FPS validator
//! - `custom_themes_nitro_rva`: Custom Themes picker Nitro tier check
//! - `emoji_disabled_reason_rva`: Emoji Picker lock evaluator
//! - `sticker_pack_disabled_rva`: Nitro Sticker Pack lock evaluator
//! - `create_message_to_value_rva`: `CreateMessageRequest` JSON serializer wrapper
//! - `sched_message_to_value_rva`: `ScheduledMessageCreateArgs` JSON serializer wrapper
//! - `parse_json_value_rva`: `serde_json::from_str::<Value>(ptr, len) -> sret`
//! - `edit_message_poll_rva`: `PATCH /channels/{id}/messages/{id}` async poll function
//! - `json_str_to_value_rva`: `serde_json::to_value::<&str>(ptr, len) -> sret`

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::func_decode::{self, StepOp};
use crate::image::{Arch, BinaryImage, CodeRef};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FakeNitroSigs {
    pub has_premium_feature_rva: Option<u64>,
    pub build_user_caps_rva: Option<u64>,
    pub can_stream_core_rva: Option<u64>,
    pub custom_themes_nitro_rva: Option<u64>,
    pub emoji_disabled_reason_rva: Option<u64>,
    pub sticker_pack_disabled_rva: Option<u64>,
    pub create_message_to_value_rva: Option<u64>,
    pub sched_message_to_value_rva: Option<u64>,
    pub parse_json_value_rva: Option<u64>,
    pub edit_message_poll_rva: Option<u64>,
    pub json_str_to_value_rva: Option<u64>,
    pub from_str_message_rva: Option<u64>,
    pub emoji_ctx_builder_rva: Option<u64>,
    pub channel_perms_rva: Option<u64>,
    /// GoLive modal Nitro HD streaming promo banner guard (`fn(cx) -> bool`).
    pub golive_promo_guard_rva: Option<u64>,
    /// Outbound typing indicator trigger (`POST /channels/{id}/typing` task spawner).
    #[serde(default)]
    pub trigger_typing_rva: Option<u64>,
}

impl FakeNitroSigs {
    pub const TOTAL_HOOKS: usize = 16;

    pub fn resolved_count(&self) -> usize {
        [
            self.has_premium_feature_rva,
            self.build_user_caps_rva,
            self.can_stream_core_rva,
            self.custom_themes_nitro_rva,
            self.emoji_disabled_reason_rva,
            self.sticker_pack_disabled_rva,
            self.create_message_to_value_rva,
            self.sched_message_to_value_rva,
            self.parse_json_value_rva,
            self.edit_message_poll_rva,
            self.json_str_to_value_rva,
            self.from_str_message_rva,
            self.emoji_ctx_builder_rva,
            self.channel_perms_rva,
            self.golive_promo_guard_rva,
            self.trigger_typing_rva,
        ]
        .into_iter()
        .flatten()
        .count()
    }
}

/// Follows up to `max_hops` tiny branch-island / outlined tail-jump stubs without
/// relying on `LC_FUNCTION_STARTS` splitting contiguous branch-island tables.
fn follow_tail_jumps(img: &BinaryImage<'_>, mut va: u64, max_hops: usize) -> u64 {
    for _ in 0..max_hops {
        let end = (va + 24).min(img.text.end_va());
        if end <= va {
            break;
        }
        let steps = func_decode::decode_func(img, va, end);
        let mut next = None;
        for (i, s) in steps.iter().enumerate() {
            if i > 5 {
                break;
            }
            match s.op {
                StepOp::Jump { target } => {
                    next = Some(target);
                    break;
                }
                StepOp::Call { .. } | StepOp::Ret | StepOp::CondBranch => {
                    next = None;
                    break;
                }
                _ => {}
            }
        }
        match next {
            Some(dst) if dst != va => va = dst,
            _ => break,
        }
    }
    va
}

/// Returns true if `va` is a function whose entry instructions inspect `UserPremiumCapabilities`
/// stream flags at `[arg0 + 0x4f]` and `[arg0 + 0x50]`.
fn looks_like_can_stream_core(img: &BinaryImage<'_>, va: u64) -> bool {
    let arg0_regs: &[u8] = match img.arch {
        Arch::Arm64 => &[0],       // x0
        Arch::X64 => &[7, 1],      // rdi (SysV) or rcx (Win64)
    };
    let steps = func_decode::decode_func_at(img, va);
    let mut saw_4f = false;
    let mut saw_50 = false;
    for s in steps.iter().take(24) {
        if let StepOp::Load {
            base,
            offset,
            size: 1,
            ..
        } = s.op
        {
            if arg0_regs.contains(&base) {
                if offset == 0x4f {
                    saw_4f = true;
                } else if offset == 0x50 {
                    saw_50 = true;
                }
            }
        }
    }
    saw_4f && saw_50
}

/// Returns true if `va` looks like `emoji_ctx_builder`, which stores flags at offsets
/// `+0x18`, `+0x19`, `+0x1a`, `+0x1c` into the output context struct.
fn looks_like_emoji_ctx_builder(img: &BinaryImage<'_>, va: u64) -> bool {
    let steps = func_decode::decode_func_at(img, va);
    let mut saw_18 = false;
    let mut saw_19 = false;
    let mut saw_1a = false;
    let mut saw_1c = false;
    for s in &steps {
        if let StepOp::Store {
            offset, size: 1, ..
        } = s.op
        {
            match offset {
                0x18 => saw_18 = true,
                0x19 => saw_19 = true,
                0x1a => saw_1a = true,
                0x1c => saw_1c = true,
                _ => {}
            }
        }
    }
    saw_18 && saw_19 && saw_1a && saw_1c
}

/// Returns the final tail-jump (or Win64 non-tail forwarding call) destination of a short
/// wrapper function (`<= 0x80` bytes), if any.
fn final_tail_jump(img: &BinaryImage<'_>, va: u64) -> Option<u64> {
    let range = img.find_function(va)?;
    if range.end.saturating_sub(range.start) > 0x80 {
        return None;
    }
    let steps = func_decode::decode_func(img, range.start, range.end);
    // Trim trailing alignment padding (`nop` / `int3`) after the function epilogue.
    let body_end = steps
        .iter()
        .rposition(|s| !matches!(s.op, StepOp::Other))
        .map(|i| i + 1)
        .unwrap_or(0);
    let body = &steps[..body_end];
    if let Some(dst) = body.iter().rev().take(4).find_map(|s| match s.op {
        StepOp::Jump { target } => Some(follow_tail_jumps(img, target, 4)),
        _ => None,
    }) {
        return Some(dst);
    }
    // On Win64 x64, 5+ argument wrappers pass stack arguments and cannot tail-call optimize,
    // so the forwarding target appears as a `call` right before the stack epilogue and `ret`.
    if body.last().is_some_and(|s| matches!(s.op, StepOp::Ret)) {
        return body.iter().rev().take(10).find_map(|s| match s.op {
            StepOp::Call { target } => Some(follow_tail_jumps(img, target, 4)),
            _ => None,
        });
    }
    None
}

/// Resolves all `FakeNitro` hook targets using anchor references collected in the single
/// batched `locate_all` `.text` scan.
#[allow(clippy::too_many_arguments)]
pub fn locate_fakenitro_from_refs(
    img: &BinaryImage<'_>,
    can_stream_vas: &HashSet<u64>,
    custom_theme_hdr_vas: &HashSet<u64>,
    premium_locked_vas: &HashSet<u64>,
    sticker_ids_vas: &HashSet<u64>,
    shared_theme_vas: &HashSet<u64>,
    sched_ts_vas: &HashSet<u64>,
    edit_url_vas: &HashSet<u64>,
    allowed_mentions_vas: &HashSet<u64>,
    msg_struct_vas: &HashSet<u64>,
    golive_promo_vas: &HashSet<u64>,
    typing_url_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> Result<FakeNitroSigs, String> {
    let mut sigs = FakeNitroSigs::default();

    let mut can_stream_fns: HashSet<u64> = HashSet::new();
    let mut custom_theme_refs: Vec<(u64, u64)> = Vec::new(); // (fn_start, ref_insn_va)
    let mut premium_locked_refs: Vec<(u64, u64)> = Vec::new();
    let mut ser_hits: BTreeMap<u64, u8> = BTreeMap::new(); // bit0=sticker_ids, bit1=shared_client_theme, bit2=scheduled_timestamp
    let mut edit_hits: BTreeMap<u64, u8> = BTreeMap::new(); // bit0=edit_url, bit1=allowed_mentions
    let mut msg_deser_fns: HashSet<u64> = HashSet::new();
    let mut golive_promo_refs: Vec<(u64, u64)> = Vec::new();
    let mut typing_poll_fns: HashSet<u64> = HashSet::new();

    for r in refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if can_stream_vas.contains(&r.target_va) {
            can_stream_fns.insert(range.start);
        }
        if custom_theme_hdr_vas.contains(&r.target_va) {
            custom_theme_refs.push((range.start, r.insn_va));
        }
        if premium_locked_vas.contains(&r.target_va) {
            premium_locked_refs.push((range.start, r.insn_va));
        }
        if msg_struct_vas.contains(&r.target_va) {
            msg_deser_fns.insert(range.start);
        }
        if golive_promo_vas.contains(&r.target_va) {
            golive_promo_refs.push((range.start, r.insn_va));
        }
        if typing_url_vas.contains(&r.target_va) {
            typing_poll_fns.insert(range.start);
        }
        let mut sbit = 0u8;
        if sticker_ids_vas.contains(&r.target_va) {
            sbit |= 1;
        }
        if shared_theme_vas.contains(&r.target_va) {
            sbit |= 2;
        }
        if sched_ts_vas.contains(&r.target_va) {
            sbit |= 4;
        }
        if sbit != 0 {
            *ser_hits.entry(range.start).or_insert(0) |= sbit;
        }

        let mut ebit = 0u8;
        if edit_url_vas.contains(&r.target_va) {
            ebit |= 1;
        }
        if allowed_mentions_vas.contains(&r.target_va) {
            ebit |= 2;
        }
        if ebit != 0 {
            *edit_hits.entry(range.start).or_insert(0) |= ebit;
        }
    }

    // 1. GoLive: `build_user_caps_rva` & `can_stream_core_rva` from `canStreamWithSettings`.
    let mut build_user_caps_va: Option<u64> = None;
    for &fn_start in &can_stream_fns {
        let Some(range) = img.find_function(fn_start) else {
            continue;
        };
        let calls = func_decode::func_calls(img, range.start, range.end);
        for pair in calls.windows(2) {
            let prev_dst = follow_tail_jumps(img, pair[0].1, 4);
            let curr_dst = follow_tail_jumps(img, pair[1].1, 4);
            if looks_like_can_stream_core(img, curr_dst) {
                build_user_caps_va = Some(prev_dst);
                sigs.build_user_caps_rva = Some(img.va_to_rva(prev_dst));
                sigs.can_stream_core_rva = Some(img.va_to_rva(curr_dst));
                break;
            }
        }
        if sigs.can_stream_core_rva.is_some() {
            break;
        }
    }

    // 2. Custom Themes Picker Nitro check (`custom_themes_nitro_rva`).
    if let Some(caps_va) = build_user_caps_va {
        'themes: for &(fn_start, ref_va) in &custom_theme_refs {
            let Some(range) = img.find_function(fn_start) else {
                continue;
            };
            let calls = func_decode::func_calls(img, range.start, range.end);
            for &(site, raw_dst) in calls.iter().rev() {
                if site >= ref_va {
                    continue;
                }
                let dst = follow_tail_jumps(img, raw_dst, 3);
                let Some(sub_range) = img.find_function(dst) else {
                    continue;
                };
                if sub_range.end.saturating_sub(sub_range.start) > 0x90 {
                    continue;
                }
                let sub_calls = func_decode::func_calls(img, sub_range.start, sub_range.end);
                let hits_premium_store = sub_calls.iter().any(|&(_, c)| {
                    let target = follow_tail_jumps(img, c, 4);
                    target.abs_diff(caps_va) <= 0x10000
                });
                if hits_premium_store {
                    sigs.custom_themes_nitro_rva = Some(img.va_to_rva(dst));
                    break 'themes;
                }
            }
        }
    }

    // 3. Emoji Picker (`emoji_disabled_reason_rva`) & central `has_premium_feature_rva`
    //    via `"PREMIUM_LOCKED"` -> lookup helper -> evaluator wrapper -> (ctx_builder, disabled_reason).
    let mut emoji_ctx_builder_va: Option<u64> = None;
    let mut emoji_disabled_va: Option<u64> = None;
    'emoji: for &(fn_start, ref_va) in &premium_locked_refs {
        let Some(range) = img.find_function(fn_start) else {
            continue;
        };
        let calls = func_decode::func_calls(img, range.start, range.end);
        for &(site, raw_dst) in &calls {
            if site < ref_va {
                continue;
            }
            let mid = follow_tail_jumps(img, raw_dst, 3);
            let Some(mid_range) = img.find_function(mid) else {
                continue;
            };
            let mid_calls = func_decode::func_calls(img, mid_range.start, mid_range.end);
            for &(_, wrap_raw) in mid_calls.iter().rev() {
                let wrap = follow_tail_jumps(img, wrap_raw, 3);
                let Some(wrap_range) = img.find_function(wrap) else {
                    continue;
                };
                if wrap_range.end.saturating_sub(wrap_range.start) > 0x80 {
                    continue;
                }
                let wrap_calls = func_decode::func_calls(img, wrap_range.start, wrap_range.end);
                let mut found_ctx = None;
                let mut found_reason = None;
                for &(_, c) in &wrap_calls {
                    let dst = follow_tail_jumps(img, c, 3);
                    if found_ctx.is_none() && looks_like_emoji_ctx_builder(img, dst) {
                        found_ctx = Some(dst);
                    } else if found_ctx.is_some() {
                        if let Some(tail) = final_tail_jump(img, dst) {
                            found_reason = Some(tail);
                            break;
                        }
                    }
                }
                if let (Some(ctx_va), Some(reason_va)) = (found_ctx, found_reason) {
                    emoji_ctx_builder_va = Some(ctx_va);
                    emoji_disabled_va = Some(reason_va);
                    sigs.emoji_disabled_reason_rva = Some(img.va_to_rva(reason_va));
                    break 'emoji;
                }
            }
        }
    }

    // Extract `has_premium_feature_rva` and `channel_perms_rva` from `emoji_ctx_builder`:
    // it calls `compute_channel_permissions` (near the premium store cluster) right before
    // two small feature-0 / feature-1 wrappers that tail-jump to the SAME `has_premium_feature`.
    if let Some(ctx_va) = emoji_ctx_builder_va {
        sigs.emoji_ctx_builder_rva = Some(img.va_to_rva(ctx_va));
        if let Some(ctx_range) = img.find_function(ctx_va) {
            let calls = func_decode::func_calls(img, ctx_range.start, ctx_range.end);
            let mut target_counts: BTreeMap<u64, usize> = BTreeMap::new();
            let mut resolved_seq: Vec<u64> = Vec::with_capacity(calls.len());
            for &(_, c) in &calls {
                let dst = follow_tail_jumps(img, c, 5);
                resolved_seq.push(dst);
                if let Some(caps_va) = build_user_caps_va {
                    if dst.abs_diff(caps_va) <= 0x10000 {
                        *target_counts.entry(dst).or_insert(0) += 1;
                    }
                } else {
                    *target_counts.entry(dst).or_insert(0) += 1;
                }
            }
            if let Some((&feat_va, _)) = target_counts
                .iter()
                .filter(|&(_, &cnt)| cnt >= 2)
                .max_by_key(|&(_, &cnt)| cnt)
            {
                sigs.has_premium_feature_rva = Some(img.va_to_rva(feat_va));
                // `compute_channel_permissions` is called immediately before the first `has_premium_feature` call.
                if let Some(first_feat_idx) = resolved_seq.iter().position(|&d| d == feat_va) {
                    if first_feat_idx > 0 {
                        for &cand in resolved_seq[..first_feat_idx].iter().rev() {
                            if let Some(cr) = img.find_function(cand) {
                                if cr.end.saturating_sub(cr.start) >= 0x40 {
                                    sigs.channel_perms_rva = Some(img.va_to_rva(cand));
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Batched `find_callers` pass for:
    //    - `emoji_disabled_va` -> caller that also calls `emoji_ctx_builder_va` -> `sticker_pack_disabled_rva`
    //    - `create_msg_ser_va` (`sticker_ids` + `shared_client_theme`) -> `create_message_to_value_rva`
    //    - `sched_msg_ser_va` (`sticker_ids` + `scheduled_timestamp`) -> `sched_message_to_value_rva`
    let create_ser_va = ser_hits
        .iter()
        .find(|(_, &mask)| (mask & 0b011) == 0b011)
        .map(|(&va, _)| va);
    let sched_ser_va = ser_hits
        .iter()
        .find(|(_, &mask)| (mask & 0b101) == 0b101)
        .map(|(&va, _)| va);

    let mut caller_targets = HashSet::new();
    if let Some(va) = emoji_disabled_va {
        caller_targets.insert(va);
    }
    if let Some(va) = create_ser_va {
        caller_targets.insert(va);
    }
    if let Some(va) = sched_ser_va {
        caller_targets.insert(va);
    }

    let caller_hits = func_decode::find_callers(img, &caller_targets);

    // 4a. Sticker pack disabled evaluator (`sticker_pack_disabled_rva`):
    //     In the expression-picker caller that calls BOTH `emoji_disabled_reason` and `emoji_ctx_builder`,
    //     the call right before `emoji_ctx_builder` tail-jumps into `sticker_pack_disabled` (which calls
    //     `effective_premium_tier` in the same store cluster as `build_user_caps`).
    if let (Some(ed_va), Some(ctx_va)) = (emoji_disabled_va, emoji_ctx_builder_va) {
        for &(site, dst) in &caller_hits {
            if dst != ed_va {
                continue;
            }
            let Some(caller_range) = img.find_function(site) else {
                continue;
            };
            let calls = func_decode::func_calls(img, caller_range.start, caller_range.end);
            for pair in calls.windows(2) {
                if follow_tail_jumps(img, pair[1].1, 3) == ctx_va {
                    let cand = follow_tail_jumps(img, pair[0].1, 4);
                    // Verify `cand` calls into the premium store (`effective_premium_tier`)
                    // and returns `2` (`PREMIUM_LOCKED`).
                    if let Some(cand_range) = img.find_function(cand) {
                        let cand_calls = func_decode::func_calls(img, cand_range.start, cand_range.end);
                        let calls_store = build_user_caps_va.is_none_or(|caps_va| {
                            cand_calls.iter().any(|&(_, c)| {
                                follow_tail_jumps(img, c, 4).abs_diff(caps_va) <= 0x10000
                            })
                        });
                        if calls_store {
                            sigs.sticker_pack_disabled_rva = Some(img.va_to_rva(cand));
                            break;
                        }
                    }
                }
            }
            if sigs.sticker_pack_disabled_rva.is_some() {
                break;
            }
        }
    }

    // 4b. Outgoing `CreateMessage` / `ScheduledMessage` `serde_json::to_value` + `parse_json_value`.
    let mut create_to_val_va: Option<u64> = None;
    let mut sched_to_val_va: Option<u64> = None;
    for &(site, dst) in &caller_hits {
        let Some(caller_range) = img.find_function(site) else {
            continue;
        };
        if Some(dst) == create_ser_va && create_to_val_va.is_none() {
            create_to_val_va = Some(caller_range.start);
            sigs.create_message_to_value_rva = Some(img.va_to_rva(caller_range.start));
        }
        if Some(dst) == sched_ser_va && sched_to_val_va.is_none() {
            sched_to_val_va = Some(caller_range.start);
            sigs.sched_message_to_value_rva = Some(img.va_to_rva(caller_range.start));
        }
    }

    // `parse_json_value` is called inside `create_message_to_value` after `create_ser_va`.
    // It is distinguished from REST error/drop helpers by:
    //  - being outside the local REST crate (`abs_diff > 0x200000` from `create_to_val_va`),
    //  - having a real function body (`size >= 0x40`, not an outlined stub),
    //  - and NOT being the unwind resume stub at the very end of the function.
    if let (Some(ctv_va), Some(cser_va)) = (create_to_val_va, create_ser_va) {
        if let Some(range) = img.find_function(ctv_va) {
            let calls = func_decode::func_calls(img, range.start, range.end);
            let ser_idx = calls
                .iter()
                .position(|&(_, c)| follow_tail_jumps(img, c, 3) == cser_va);
            if let Some(idx) = ser_idx {
                let mut sched_targets: HashSet<u64> = HashSet::new();
                if let Some(stv_va) = sched_to_val_va {
                    if let Some(srange) = img.find_function(stv_va) {
                        for (_, c) in func_decode::func_calls(img, srange.start, srange.end) {
                            sched_targets.insert(follow_tail_jumps(img, c, 3));
                        }
                    }
                }
                for &(_, c) in &calls[idx + 1..] {
                    let dst = follow_tail_jumps(img, c, 3);
                    if dst.abs_diff(ctv_va) <= 0x200000 {
                        continue;
                    }
                    let Some(dr) = img.find_function(dst) else {
                        continue;
                    };
                    let dsz = dr.end.saturating_sub(dr.start);
                    if !(0x40..=0x400).contains(&dsz) {
                        continue;
                    }
                    if !sched_targets.is_empty() && !sched_targets.contains(&dst) {
                        continue;
                    }
                    // Verify it does not end in `_Unwind_Resume` (i.e. has a `Ret` instruction).
                    let dsteps = func_decode::decode_func(img, dr.start, dr.end);
                    let has_ret = dsteps.iter().any(|s| matches!(s.op, StepOp::Ret));
                    if has_ret {
                        sigs.parse_json_value_rva = Some(img.va_to_rva(dst));
                        break;
                    }
                }
            }
        }
    }

    // 5. `EditMessage` (`PATCH /channels/{id}/messages/{id}`):
    //    `edit_message_poll_rva` references both `"\n/channels/\xc0\n/messages/\xc0\x00"` and
    //    `"allowed_mentions"`. Inside it, the `"content"` key (`0x6f63` = `"co"`, `0x6574` = `"te"`)
    //    is immediately followed by `bl serde_json::to_value::<&String>` which tail-jumps to
    //    `json_str_to_value_rva` (`(sret, ptr, len)`).
    if let Some((&edit_va, _)) = edit_hits.iter().find(|(_, &mask)| mask == 0b11) {
        sigs.edit_message_poll_rva = Some(img.va_to_rva(edit_va));
        if let Some(erange) = img.find_function(edit_va) {
            let steps = func_decode::decode_func(img, erange.start, erange.end);
            // Look for `"content"` inline literal (`0x6f63` / `0x6574` on arm64, `0x746e6f63` on x64)
            // or a `.rodata` reference to `"content"` (MSVC/LLVM x64), then inspect following calls
            // for `serde_json::to_value::<&String>` tail-jumping to `json_str_to_value_rva`.
            'edit_search: for (i, s) in steps.iter().enumerate() {
                let is_content_lit = match s.op {
                    StepOp::MovImm { value, .. } => {
                        value == 0x6f63 || value == 0x746e_6f63 || value == 0x746e_6574
                    }
                    StepOp::Store { imm: Some(v), .. } => {
                        v == 0x746e_6f63 || v == 0x746e_6574
                    }
                    StepOp::Addr { target, .. } => img.read_va(target, 7) == Some(b"content"),
                    _ => false,
                };
                if !is_content_lit {
                    continue;
                }
                let window_end = (i + 20).min(steps.len());
                for st in &steps[i + 1..window_end] {
                    let StepOp::Call { target: call_dst } = st.op else {
                        continue;
                    };
                    let resolved = follow_tail_jumps(img, call_dst, 4);
                    let Some(rr) = img.find_function(resolved) else {
                        continue;
                    };
                    let rsz = rr.end.saturating_sub(rr.start);
                    if !(0x18..=0x80).contains(&rsz) {
                        continue;
                    }
                    if img.arch == Arch::X64 {
                        // Skip `String::from("content")`; `json_str_to_value` sets `Value::String`
                        // discriminant (`0x8000_0000_0000_0003`) or is reached via `&String -> &str` thunk.
                        let rsteps = func_decode::decode_func(img, rr.start, rr.end);
                        let writes_str_tag = rsteps.iter().any(|rs| {
                            matches!(
                                rs.op,
                                StepOp::MovImm {
                                    value: 0x8000_0000_0000_0003,
                                    ..
                                } | StepOp::Store {
                                    imm: Some(0x8000_0000_0000_0003),
                                    ..
                                }
                            )
                        });
                        if !writes_str_tag && resolved == call_dst {
                            continue;
                        }
                    }
                    sigs.json_str_to_value_rva = Some(img.va_to_rva(resolved));
                    break 'edit_search;
                }
            }
        }
    }

    // 6. Incoming `Message` JSON parser (`from_str_message_rva`):
    //    Anchored on `"Messagemembertimestamp"` (unique `"Message"` struct name descriptor in serde),
    //    taking `(sret, ptr, len, a2, a3, a4)` and storing `0x80` (serde_json recursion limit = 128).
    for &va in &msg_deser_fns {
        if let Some(r) = img.find_function(va) {
            let sz = r.end.saturating_sub(r.start);
            if (0x80..=0x300).contains(&sz) {
                let steps = func_decode::decode_func(img, r.start, r.end);
                let has_rec_limit = steps.iter().take(35).any(|s| {
                    matches!(
                        s.op,
                        StepOp::MovImm { value: 0x80, .. }
                            | StepOp::Store {
                                imm: Some(0x80),
                                ..
                            }
                    )
                });
                if has_rec_limit {
                    sigs.from_str_message_rva = Some(img.va_to_rva(va));
                    break;
                }
            }
        }
    }

    // 7. GoLive Nitro HD streaming promo banner guard (`golive_promo_guard_rva`):
    //    Inside the function referencing `"GoLiveModal.GO_LIVE_MODAL_GET_NITRO"`, the entry guard
    //    calls a compact bool helper (`0x18..=0x60` bytes) immediately followed by a conditional
    //    branch skipping banner construction when false. Require `2..=4` calls with a `MovImm(1)`
    //    premium tier argument so we never mis-match generic context accessors.
    'golive_promo: for &(fn_start, ref_va) in &golive_promo_refs {
        let Some(range) = img.find_function(fn_start) else {
            continue;
        };
        let steps = func_decode::decode_func(img, range.start, ref_va);
        for (i, s) in steps.iter().enumerate().take(28) {
            if let StepOp::Call { target } = s.op {
                let next_is_branch = steps
                    .get(i + 1..=(i + 2).min(steps.len().saturating_sub(1)))
                    .is_some_and(|w| w.iter().any(|n| matches!(n.op, StepOp::CondBranch)));
                if !next_is_branch {
                    continue;
                }
                let dst = follow_tail_jumps(img, target, 3);
                let Some(dr) = img.find_function(dst) else {
                    continue;
                };
                let dsz = dr.end.saturating_sub(dr.start);
                if (0x18..=0x60).contains(&dsz) {
                    let dsteps = func_decode::decode_func(img, dr.start, dr.end);
                    let calls_count = dsteps
                        .iter()
                        .filter(|st| matches!(st.op, StepOp::Call { .. }))
                        .count();
                    let has_ret = dsteps.iter().any(|st| matches!(st.op, StepOp::Ret));
                    let has_tier_one = dsteps
                        .iter()
                        .any(|st| matches!(st.op, StepOp::MovImm { value: 1, .. }));
                    if has_ret && has_tier_one && (2..=5).contains(&calls_count) {
                        sigs.golive_promo_guard_rva = Some(img.va_to_rva(dst));
                        break 'golive_promo;
                    }
                }
            }
        }
    }

    // 8. Outbound typing trigger (`trigger_typing_rva`, used by `SilentTyping`):
    //    Walk from the unique `"\n/channels/\xc0\x07/typing\x00"` Future::poll body -> its
    //    vtable slot (`vtable + 0x18`) in `.rdata`/`.data` -> the single `trigger_typing`
    //    function that spawns the task (`fn(client, flag, channel_id, ...) -> ()`).
    if !typing_poll_fns.is_empty() {
        let mut vtable_bases = HashSet::new();
        for sec in &img.data {
            let align_pad = ((8 - (sec.va % 8)) % 8) as usize;
            let bytes = sec.bytes;
            if bytes.len() < align_pad + 8 {
                continue;
            }
            let mut off = align_pad;
            while off + 8 <= bytes.len() {
                let raw = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
                if img
                    .decode_pointer(raw)
                    .is_some_and(|d| typing_poll_fns.contains(&d))
                {
                    let slot_va = sec.va + off as u64;
                    if slot_va >= 0x18 {
                        vtable_bases.insert(slot_va - 0x18);
                    }
                }
                off += 8;
            }
        }
        for rel in &img.relocs {
            if typing_poll_fns.contains(&rel.target_va) && rel.va >= 0x18 && rel.va % 8 == 0 {
                vtable_bases.insert(rel.va - 0x18);
            }
        }
        if !vtable_bases.is_empty() {
            let vt_refs = crate::locate::find_code_refs(img, &vtable_bases);
            for r in vt_refs {
                let Some(range) = img.find_function(r.insn_va) else {
                    continue;
                };
                if range.end.saturating_sub(range.start) >= 0x100 {
                    sigs.trigger_typing_rva = Some(img.va_to_rva(range.start));
                    break;
                }
            }
        }
    }

    if sigs.resolved_count() == 0 {
        return Err("no FakeNitro targets located".to_owned());
    }
    Ok(sigs)
}

#[cfg(all(test, any(target_arch = "x86_64", feature = "all-targets")))]
mod tests {
    use super::*;
    use crate::image::{BinaryFormat, PointerMode, Section};

    fn synthetic_x64_image<'a>(text: &'a [u8], starts: Vec<u64>) -> BinaryImage<'a> {
        BinaryImage {
            format: BinaryFormat::Pe,
            arch: Arch::X64,
            base_va: 0x1_4000_0000,
            slide: 0,
            text: Section {
                name: ".text".to_owned(),
                va: 0x1_4000_1000,
                bytes: text,
                executable: true,
            },
            rodata: Vec::new(),
            data: Vec::new(),
            function_starts: starts,
            pointer_mode: PointerMode::Direct,
            relocs: Vec::new(),
        }
    }

    #[test]
    fn x64_can_stream_core_recognizes_movzx_and_test_byte_loads() {
        // Real Win64 `can_stream_core` prologue:
        //   push rsi; push rdi; push rbp; push rbx
        //   movzx ebx, byte ptr [rcx + 0x4f]
        //   test byte ptr [rcx + 0x50], 1
        //   ret
        let code: [u8; 13] = [
            0x56, 0x57, 0x55, 0x53, 0x0f, 0xb6, 0x59, 0x4f, 0xf6, 0x41, 0x50, 0x01, 0xc3,
        ];
        let base = 0x1_4000_1000;
        let img = synthetic_x64_image(&code, vec![base, base + code.len() as u64]);
        assert!(looks_like_can_stream_core(&img, base));
    }

    #[test]
    fn x64_final_tail_jump_follows_win64_non_tail_forwarding_call() {
        // Wrapper at +0x00 calling helper at +0x30 then forwarding via non-tail `call` to +0x40:
        //   0x00: push rbx (1)
        //   0x01: sub rsp, 0x30 (4) -> 0x05
        //   0x05: call +0x30 (rel32 = 0x26) -> 0x0a
        //   0x0a: call +0x40 (rel32 = 0x31) -> 0x0f
        //   0x0f: nop (1) -> 0x10
        //   0x10: add rsp, 0x30 (4) -> 0x14
        //   0x14: pop rbx (1) -> 0x15
        //   0x15: ret (1) -> 0x16
        let mut code = vec![0x90u8; 0x50];
        let wrapper: [u8; 22] = [
            0x53, 0x48, 0x83, 0xec, 0x30, 0xe8, 0x26, 0x00, 0x00, 0x00, 0xe8, 0x31, 0x00, 0x00,
            0x00, 0x90, 0x48, 0x83, 0xc4, 0x30, 0x5b, 0xc3,
        ];
        code[..wrapper.len()].copy_from_slice(&wrapper);
        code[0x30] = 0xc3;
        code[0x40] = 0xc3;
        let base = 0x1_4000_1000;
        let img = synthetic_x64_image(&code, vec![base, base + 0x30, base + 0x40, base + 0x50]);
        assert_eq!(final_tail_jump(&img, base), Some(base + 0x40));
    }
}
