use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::image::{Arch, BinaryFormat, BinaryImage, CodeRef};
use crate::locate_fakenitro::{self, FakeNitroSigs};
use crate::locate_gpui::{self, GpuiSigs};
use crate::locate_settings::{self, SettingsSigs};
use crate::{arch_arm64, arch_x64};

/// Increment whenever `ScanReport` fields change so stale disk caches auto-refresh.
pub const SCAN_SCHEMA_VERSION: u32 = 20;

const ACCESS_EXPERIMENTS: &[&str] = &[
    "2026-11-phoenix-app-access",
    "2026-12-phoenix-app-access-desktop",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccessGateSigs {
    /// Function RVAs (relative to `base_va`) to patch with `return true`.
    pub evaluator_rvas: Vec<u64>,
    pub matched_experiments: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SemanticTokenEntry {
    pub name: String,
    pub string_rva: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ManaThemeSigs {
    /// Functions referencing `"mana_gpui::theme::ManaTheme"` (`App::global` / `App::set_global`).
    pub mana_theme_ref_rvas: Vec<u64>,
    /// `mana_gpui::theme::active_theme(app: &App) -> &ManaTheme` RVA.
    pub active_theme_rva: Option<u64>,
    /// `App::global::<ManaTheme>(app: &App) -> &ManaTheme` RVA.
    pub global_theme_rva: Option<u64>,
    /// `sizeof(ManaTheme)` decoded from override-stack stride (`0x180`).
    pub mana_theme_bytes: usize,
    /// `SemanticColors::get_mut(&mut self, name: &str) -> Option<&mut u32>` RVA.
    pub semantic_get_mut_rva: Option<u64>,
    /// `SemanticColors::get(&self, name: &str) -> Option<u32>` RVA.
    pub semantic_get_rva: Option<u64>,
    /// Total byte size of the `SemanticColors` token table (`max_offset + 4`).
    pub semantic_table_bytes: usize,
    /// Discovered `SemanticColors` token count inside `get_mut` / `rodata`.
    pub semantic_anchor_count: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GatewaySigs {
    /// Functions referencing `"gateway connect adopted the early socket"`.
    pub socket_adopt_rvas: Vec<u64>,
    /// Functions referencing `"dispatch observer panicked"`.
    pub dispatch_observer_rvas: Vec<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanReport {
    #[serde(default)]
    pub schema_version: u32,
    pub format: BinaryFormat,
    pub arch: Arch,
    pub base_va: u64,
    pub text_size: usize,
    pub function_count: usize,
    pub access_gate: Result<AccessGateSigs, String>,
    pub mana_theme: Result<ManaThemeSigs, String>,
    pub gateway: Result<GatewaySigs, String>,
    pub settings: Result<SettingsSigs, String>,
    pub gpui: Result<GpuiSigs, String>,
    pub fake_nitro: Result<FakeNitroSigs, String>,
}

pub(crate) fn find_code_refs(img: &BinaryImage<'_>, targets: &HashSet<u64>) -> Vec<CodeRef> {
    match img.arch {
        Arch::Arm64 => arch_arm64::find_references(&img.text, targets),
        Arch::X64 => arch_x64::find_references(&img.text, targets),
    }
}

fn fn_returns_loaded_u32(img: &BinaryImage<'_>, start: u64, end: u64) -> bool {
    match img.arch {
        Arch::Arm64 => arch_arm64::function_returns_loaded_u32(&img.text, start, end),
        Arch::X64 => arch_x64::function_returns_loaded_u32(&img.text, start, end),
    }
}

/// Finds Rust `(&str)` descriptor slots `(ptr: u64, len: u64)` in data segments referencing
/// any address in `string_vas`, plus one level of pointer indirection (GOT / static table).
fn find_str_descriptor_slots(img: &BinaryImage<'_>, string_vas: &HashSet<u64>, str_len: u64) -> HashSet<u64> {
    let mut slots = HashSet::new();
    for sec in &img.data {
        let align_pad = ((8 - (sec.va % 8)) % 8) as usize;
        let bytes = sec.bytes;
        if bytes.len() < align_pad + 16 {
            continue;
        }
        let mut off = align_pad;
        while off + 16 <= bytes.len() {
            let len_val = u64::from_le_bytes(bytes[off + 8..off + 16].try_into().unwrap());
            if len_val == str_len {
                let raw_ptr = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
                if let Some(decoded) = img.decode_pointer(raw_ptr) {
                    if string_vas.contains(&decoded) {
                        slots.insert(sec.va + off as u64);
                    }
                }
            }
            off += 8;
        }
    }

    // ELF64 RELA relative relocations store pointers as addends.
    for rel in &img.relocs {
        if string_vas.contains(&rel.target_va) && rel.va % 8 == 0 {
            if let Some(len_bytes) = img.read_va(rel.va + 8, 8) {
                let len_val = u64::from_le_bytes(len_bytes.try_into().unwrap());
                if len_val == str_len {
                    slots.insert(rel.va);
                }
            }
        }
    }

    // One level of pointer indirection (e.g. GOT or static pointer table).
    if !slots.is_empty() {
        let defs = slots.clone();
        for sec in &img.data {
            let align_pad = ((8 - (sec.va % 8)) % 8) as usize;
            let bytes = sec.bytes;
            let mut off = align_pad;
            while off + 8 <= bytes.len() {
                let raw = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
                if let Some(decoded) = img.decode_pointer(raw) {
                    if defs.contains(&decoded) {
                        slots.insert(sec.va + off as u64);
                    }
                }
                off += 8;
            }
        }
        for rel in &img.relocs {
            if defs.contains(&rel.target_va) && rel.va % 8 == 0 {
                slots.insert(rel.va);
            }
        }
    }

    slots
}

/// Locates Phoenix access-gate evaluator functions in the binary.
pub fn locate_access_gate(img: &BinaryImage<'_>) -> Result<AccessGateSigs, String> {
    let mut all_slots = HashSet::new();
    let mut matched = Vec::new();

    for &exp in ACCESS_EXPERIMENTS {
        let vas: HashSet<u64> = img.find_bytes_in_rodata(exp.as_bytes()).into_iter().collect();
        if vas.is_empty() {
            continue;
        }
        matched.push(exp.to_owned());
        let slots = find_str_descriptor_slots(img, &vas, exp.len() as u64);
        all_slots.extend(slots);
    }

    if matched.is_empty() {
        return Err("no phoenix-app-access experiment strings found".to_owned());
    }
    if all_slots.is_empty() {
        return Err("experiment strings found, but no descriptor table slots matched".to_owned());
    }

    let refs = find_code_refs(img, &all_slots);
    let mut funcs = BTreeSet::new();
    for r in refs {
        if let Some(range) = img.find_function(r.insn_va) {
            funcs.insert(img.va_to_rva(range.start));
        }
    }

    if funcs.is_empty() {
        return Err("descriptor slots found, but no code references resolved to functions".to_owned());
    }

    Ok(AccessGateSigs {
        evaluator_rvas: funcs.into_iter().collect(),
        matched_experiments: matched,
    })
}

/// Locates `ManaTheme` global accessors and `SemanticColors::get` / `get_mut`.
pub fn locate_mana_theme(img: &BinaryImage<'_>) -> Result<ManaThemeSigs, String> {
    let mana_anchor = b"mana_gpui::theme::ManaTheme";
    let tok_a = b"background-base-low";
    let tok_b = b"background-base-lower";
    let tok_c = b"background-base-lowest";

    let mana_vas: HashSet<u64> = img.find_bytes_in_rodata(mana_anchor).into_iter().collect();
    let tok_a_vas: HashSet<u64> = img.find_bytes_in_rodata(tok_a).into_iter().collect();
    let tok_b_vas: HashSet<u64> = img.find_bytes_in_rodata(tok_b).into_iter().collect();
    let tok_c_vas: HashSet<u64> = img.find_bytes_in_rodata(tok_c).into_iter().collect();

    if mana_vas.is_empty() {
        return Err("missing mana_gpui::theme::ManaTheme string anchor".to_owned());
    }

    // Batch all target VAs into a SINGLE linear code pass for speed (~120ms on 340MB binary).
    let mut all_targets = HashSet::new();
    all_targets.extend(&mana_vas);
    all_targets.extend(&tok_a_vas);
    all_targets.extend(&tok_b_vas);
    all_targets.extend(&tok_c_vas);

    let refs = find_code_refs(img, &all_targets);

    let mut mana_funcs = BTreeSet::new();
    let mut tok_hits: BTreeMap<u64, (u64, u8)> = BTreeMap::new();

    for r in refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if mana_vas.contains(&r.target_va) {
            mana_funcs.insert(img.va_to_rva(range.start));
        }
        let mut bit = 0u8;
        if tok_a_vas.contains(&r.target_va) {
            bit |= 1;
        }
        if tok_b_vas.contains(&r.target_va) {
            bit |= 2;
        }
        if tok_c_vas.contains(&r.target_va) {
            bit |= 4;
        }
        if bit != 0 {
            let entry = tok_hits.entry(range.start).or_insert((range.end, 0));
            entry.1 |= bit;
        }
    }

    let semantic_candidates: Vec<(u64, u64)> = tok_hits
        .into_iter()
        .filter(|(_, (_, mask))| *mask == 0b111)
        .map(|(start, (end, _))| (start, end))
        .collect();

    let mut semantic_get_rva = None;
    let mut semantic_get_mut_rva = None;
    for &(start, end) in &semantic_candidates {
        if fn_returns_loaded_u32(img, start, end) {
            semantic_get_rva = Some(img.va_to_rva(start));
        } else {
            semantic_get_mut_rva = Some(img.va_to_rva(start));
        }
    }

    Ok(build_mana_theme_sigs(
        img,
        &mana_funcs,
        semantic_get_mut_rva,
        semantic_get_rva,
        semantic_candidates.len(),
    ))
}

fn build_mana_theme_sigs(
    img: &BinaryImage<'_>,
    mana_funcs: &BTreeSet<u64>,
    semantic_get_mut_rva: Option<u64>,
    semantic_get_rva: Option<u64>,
    semantic_anchor_count: usize,
) -> ManaThemeSigs {
    use crate::func_decode::{self, Step, StepOp};

    fn find_mana_stride(img: &BinaryImage<'_>, steps: &[Step]) -> Option<usize> {
        steps.iter().find_map(|s| match s.op {
            StepOp::MovImm { value, .. }
                if (0x100..=0x300).contains(&value) && value % 8 == 0 =>
            {
                Some(value as usize)
            }
            // x64 computes last element of `Vec<ManaTheme>` via `add rax, -0x180` (never stack `sub rsp`).
            StepOp::AddImm { rd, rn, imm }
                if !func_decode::is_stack_reg(img.arch, rd)
                    && !func_decode::is_stack_reg(img.arch, rn)
                    && (-0x300..=-0x100).contains(&imm)
                    && (-imm) % 8 == 0 =>
            {
                Some((-imm) as usize)
            }
            _ => None,
        })
    }

    let arg0 = func_decode::arg0_reg(img);
    let mut active_theme_rva = None;
    let mut global_theme_rva = None;
    let mut mana_theme_bytes = 0x180usize;

    for &rva in mana_funcs {
        let va = img.base_va + rva;
        let Some(range) = img.find_function(va) else {
            continue;
        };
        let fn_size = range.end.saturating_sub(range.start);
        let steps = func_decode::decode_func(img, range.start, range.end);

        // `active_theme` & `App::global::<ManaTheme>` both take `app: &App` in arg0
        // (`x0` on arm64, `rcx` on Win64, `rdi` on SysV x64) and inspect `app.globals` at `+0x380..=0x680`.
        let mut app_regs = HashSet::new();
        app_regs.insert(arg0);
        let mut arg0_is_app = false;
        for s in steps.iter().take(32) {
            match s.op {
                StepOp::MovReg { rd, rm } => {
                    if app_regs.contains(&rm) {
                        app_regs.insert(rd);
                    } else {
                        app_regs.remove(&rd);
                    }
                }
                StepOp::Load {
                    base,
                    offset,
                    size: 8,
                    ..
                } if app_regs.contains(&base) && (0x380..=0x680).contains(&offset) => {
                    arg0_is_app = true;
                    break;
                }
                _ => {}
            }
        }
        if !arg0_is_app {
            continue;
        }

        // `active_theme` checks the `Vec<ManaTheme>` override stack (stride `0x100..=0x300`, `0x180` in 2.0.101081).
        if let Some(st) = find_mana_stride(img, &steps) {
            if active_theme_rva.is_none() {
                active_theme_rva = Some(rva);
                mana_theme_bytes = st;
            }
        } else if fn_size <= 0x240 && global_theme_rva.is_none() {
            global_theme_rva = Some(rva);
        }
    }

    // On Windows x64, `active_theme(app)` calls `App::global::<ManaTheme>(app)` instead of
    // inlining its panic string, so locate `active_theme` among compact callers of `global_theme`.
    if active_theme_rva.is_none() {
        if let Some(grva) = global_theme_rva {
            let mut targets = HashSet::new();
            targets.insert(img.base_va + grva);
            let callers = func_decode::find_callers(img, &targets);
            let mut seen = HashSet::new();
            for (site, _) in callers {
                let Some(range) = img.find_function(site) else {
                    continue;
                };
                if !seen.insert(range.start) {
                    continue;
                }
                let fn_size = range.end.saturating_sub(range.start);
                if fn_size > 0x300 {
                    continue;
                }
                let steps = func_decode::decode_func(img, range.start, range.end);
                if let Some(st) = find_mana_stride(img, &steps) {
                    active_theme_rva = Some(img.va_to_rva(range.start));
                    mana_theme_bytes = st;
                    break;
                }
            }
        }
    }

    // Measure `SemanticColors` table byte length from the largest `AddImm` offset in `get_mut` / `get`.
    let mut max_off = 0usize;
    for rva in [semantic_get_mut_rva, semantic_get_rva].into_iter().flatten() {
        let va = img.base_va + rva;
        for s in func_decode::decode_func_at(img, va) {
            if let StepOp::AddImm { imm, .. } = s.op {
                if imm > 0 && imm <= 0x3ffc && imm % 4 == 0 {
                    max_off = max_off.max(imm as usize);
                }
            }
        }
        if max_off > 0 {
            break;
        }
    }
    let semantic_table_bytes = if max_off > 0 { max_off + 4 } else { 0xbc0 };

    ManaThemeSigs {
        mana_theme_ref_rvas: mana_funcs.iter().copied().collect(),
        active_theme_rva,
        global_theme_rva,
        mana_theme_bytes,
        semantic_get_mut_rva,
        semantic_get_rva,
        semantic_table_bytes,
        semantic_anchor_count,
    }
}

/// Locates Gateway `SocketSink` and `DispatchObserver` anchor functions.
pub fn locate_gateway(img: &BinaryImage<'_>) -> Result<GatewaySigs, String> {
    let adopt_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"gateway connect adopted the early socket")
        .into_iter()
        .collect();
    let dispatch_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"dispatch observer panicked")
        .into_iter()
        .collect();

    if adopt_vas.is_empty() && dispatch_vas.is_empty() {
        return Err("missing gateway string anchors".to_owned());
    }

    let mut all = HashSet::new();
    all.extend(&adopt_vas);
    all.extend(&dispatch_vas);
    let refs = find_code_refs(img, &all);

    let mut adopt_funcs = BTreeSet::new();
    let mut dispatch_funcs = BTreeSet::new();
    for r in refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if adopt_vas.contains(&r.target_va) {
            adopt_funcs.insert(img.va_to_rva(range.start));
        }
        if dispatch_vas.contains(&r.target_va) {
            dispatch_funcs.insert(img.va_to_rva(range.start));
        }
    }

    Ok(GatewaySigs {
        socket_adopt_rvas: adopt_funcs.into_iter().collect(),
        dispatch_observer_rvas: dispatch_funcs.into_iter().collect(),
    })
}

/// Runs all Phoenix locators in a single batched pass over `__TEXT,__text` for maximum speed.
pub fn locate_all(img: &BinaryImage<'_>) -> ScanReport {
    // Collect ALL target addresses up front so we only scan the 140MB text section ONCE!
    let mut access_slots = HashSet::new();
    let mut matched_exps = Vec::new();
    for &exp in ACCESS_EXPERIMENTS {
        let vas: HashSet<u64> = img.find_bytes_in_rodata(exp.as_bytes()).into_iter().collect();
        if !vas.is_empty() {
            matched_exps.push(exp.to_owned());
            access_slots.extend(find_str_descriptor_slots(img, &vas, exp.len() as u64));
        }
    }

    let mana_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"mana_gpui::theme::ManaTheme")
        .into_iter()
        .collect();
    let tok_a_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"background-base-low")
        .into_iter()
        .collect();
    let tok_b_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"background-base-lower")
        .into_iter()
        .collect();
    let tok_c_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"background-base-lowest")
        .into_iter()
        .collect();
    let adopt_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"gateway connect adopted the early socket")
        .into_iter()
        .collect();
    let dispatch_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"dispatch observer panicked")
        .into_iter()
        .collect();
    let settings_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"DESKTOP_PHOENIX")
        .into_iter()
        .collect();
    let privacy_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"privacy-loading")
        .into_iter()
        .collect();
    let notif_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"notifications-loading")
        .into_iter()
        .collect();
    let logout_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"us-logout")
        .into_iter()
        .collect();
    let lang_time_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"LANGUAGE_AND_TIME")
        .into_iter()
        .collect();
    let devmode_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"set-devmodeDeveloper Mode")
        .into_iter()
        .collect();
    let upload_logs_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"phoenix-upload-logs")
        .into_iter()
        .collect();
    let style_ref_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"StyleRefinement")
        .into_iter()
        .collect();
    let justify_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"justify_content")
        .into_iter()
        .collect();
    let sidebar_landmark_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"user-settings-sidebar-landmark")
        .into_iter()
        .collect();
    let nav_overlay_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"nav-overlay")
        .into_iter()
        .collect();
    let overlay_dialog_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"overlay-dialog")
        .into_iter()
        .collect();
    let tooltip_hover_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"mana-tooltip-hover")
        .into_iter()
        .collect();
    let fn_can_stream_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"canStreamWithSettings")
        .into_iter()
        .collect();
    let fn_custom_theme_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"New! Custom Themes")
        .into_iter()
        .collect();
    let fn_premium_locked_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"PREMIUM_LOCKED")
        .into_iter()
        .collect();
    let fn_sticker_ids_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"sticker_ids")
        .into_iter()
        .collect();
    let fn_shared_theme_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"shared_client_theme")
        .into_iter()
        .collect();
    let fn_sched_ts_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"scheduled_timestamp")
        .into_iter()
        .collect();
    let fn_edit_url_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"\n/channels/\xc0\n/messages/\xc0\x00")
        .into_iter()
        .collect();
    let fn_allowed_mentions_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"allowed_mentions")
        .into_iter()
        .collect();
    let fn_msg_struct_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"Messagemembertimestamp")
        .into_iter()
        .collect();
    let fn_golive_promo_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"GoLiveModal.GO_LIVE_MODAL_GET_NITRO")
        .into_iter()
        .collect();
    let fn_typing_url_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"\n/channels/\xc0\x07/typing\x00")
        .into_iter()
        .collect();
    let banner_art_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"custom-themes-banner-art")
        .into_iter()
        .collect();
    let add_game_select_vas: HashSet<u64> = img
        .find_bytes_in_rodata(b"add-game-select")
        .into_iter()
        .collect();

    let mut all_targets = HashSet::new();
    all_targets.extend(&access_slots);
    all_targets.extend(&mana_vas);
    all_targets.extend(&tok_a_vas);
    all_targets.extend(&tok_b_vas);
    all_targets.extend(&tok_c_vas);
    all_targets.extend(&adopt_vas);
    all_targets.extend(&dispatch_vas);
    all_targets.extend(&settings_vas);
    all_targets.extend(&privacy_vas);
    all_targets.extend(&notif_vas);
    all_targets.extend(&logout_vas);
    all_targets.extend(&lang_time_vas);
    all_targets.extend(&devmode_vas);
    all_targets.extend(&upload_logs_vas);
    all_targets.extend(&style_ref_vas);
    all_targets.extend(&justify_vas);
    all_targets.extend(&sidebar_landmark_vas);
    all_targets.extend(&nav_overlay_vas);
    all_targets.extend(&overlay_dialog_vas);
    all_targets.extend(&tooltip_hover_vas);
    all_targets.extend(&fn_can_stream_vas);
    all_targets.extend(&fn_custom_theme_vas);
    all_targets.extend(&fn_premium_locked_vas);
    all_targets.extend(&fn_sticker_ids_vas);
    all_targets.extend(&fn_shared_theme_vas);
    all_targets.extend(&fn_sched_ts_vas);
    all_targets.extend(&fn_edit_url_vas);
    all_targets.extend(&fn_allowed_mentions_vas);
    all_targets.extend(&fn_msg_struct_vas);
    all_targets.extend(&fn_golive_promo_vas);
    all_targets.extend(&fn_typing_url_vas);
    all_targets.extend(&banner_art_vas);
    all_targets.extend(&add_game_select_vas);

    let refs = find_code_refs(img, &all_targets);

    let mut gate_funcs = BTreeSet::new();
    let mut mana_funcs = BTreeSet::new();
    let mut tok_hits: BTreeMap<u64, (u64, u8)> = BTreeMap::new();
    let mut adopt_funcs = BTreeSet::new();
    let mut dispatch_funcs = BTreeSet::new();

    for r in &refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        let rva = img.va_to_rva(range.start);
        if access_slots.contains(&r.target_va) {
            gate_funcs.insert(rva);
        }
        if mana_vas.contains(&r.target_va) {
            mana_funcs.insert(rva);
        }
        let mut bit = 0u8;
        if tok_a_vas.contains(&r.target_va) {
            bit |= 1;
        }
        if tok_b_vas.contains(&r.target_va) {
            bit |= 2;
        }
        if tok_c_vas.contains(&r.target_va) {
            bit |= 4;
        }
        if bit != 0 {
            let entry = tok_hits.entry(range.start).or_insert((range.end, 0));
            entry.1 |= bit;
        }
        if adopt_vas.contains(&r.target_va) {
            adopt_funcs.insert(rva);
        }
        if dispatch_vas.contains(&r.target_va) {
            dispatch_funcs.insert(rva);
        }
    }

    let access_gate = if matched_exps.is_empty() {
        Err("no phoenix-app-access experiment strings found".to_owned())
    } else if gate_funcs.is_empty() {
        Err("no code references resolved to access gate functions".to_owned())
    } else {
        Ok(AccessGateSigs {
            evaluator_rvas: gate_funcs.into_iter().collect(),
            matched_experiments: matched_exps,
        })
    };

    let semantic_candidates: Vec<(u64, u64)> = tok_hits
        .into_iter()
        .filter(|(_, (_, mask))| *mask == 0b111)
        .map(|(s, (e, _))| (s, e))
        .collect();
    let mut semantic_get_rva = None;
    let mut semantic_get_mut_rva = None;
    for &(start, end) in &semantic_candidates {
        if fn_returns_loaded_u32(img, start, end) {
            semantic_get_rva = Some(img.va_to_rva(start));
        } else {
            semantic_get_mut_rva = Some(img.va_to_rva(start));
        }
    }

    let mana_theme = if mana_vas.is_empty() {
        Err("missing mana_gpui::theme::ManaTheme anchor".to_owned())
    } else {
        Ok(build_mana_theme_sigs(
            img,
            &mana_funcs,
            semantic_get_mut_rva,
            semantic_get_rva,
            semantic_candidates.len(),
        ))
    };

    let gateway = if adopt_vas.is_empty() && dispatch_vas.is_empty() {
        Err("missing gateway anchors".to_owned())
    } else {
        Ok(GatewaySigs {
            socket_adopt_rvas: adopt_funcs.into_iter().collect(),
            dispatch_observer_rvas: dispatch_funcs.into_iter().collect(),
        })
    };

    let settings = locate_settings::locate_settings_from_refs(
        img,
        &settings_vas,
        &privacy_vas,
        &notif_vas,
        &logout_vas,
        &lang_time_vas,
        &nav_overlay_vas,
        &overlay_dialog_vas,
        &refs,
    );

    let gpui = locate_gpui::locate_gpui_from_refs(
        img,
        &devmode_vas,
        &upload_logs_vas,
        &style_ref_vas,
        &justify_vas,
        &sidebar_landmark_vas,
        &tooltip_hover_vas,
        &banner_art_vas,
        &add_game_select_vas,
        &refs,
    );

    let fake_nitro = locate_fakenitro::locate_fakenitro_from_refs(
        img,
        &fn_can_stream_vas,
        &fn_custom_theme_vas,
        &fn_premium_locked_vas,
        &fn_sticker_ids_vas,
        &fn_shared_theme_vas,
        &fn_sched_ts_vas,
        &fn_edit_url_vas,
        &fn_allowed_mentions_vas,
        &fn_msg_struct_vas,
        &fn_golive_promo_vas,
        &fn_typing_url_vas,
        &refs,
    );

    ScanReport {
        schema_version: SCAN_SCHEMA_VERSION,
        format: img.format,
        arch: img.arch,
        base_va: img.base_va,
        text_size: img.text.bytes.len(),
        function_count: img.function_starts.len(),
        access_gate,
        mana_theme,
        gateway,
        settings,
        gpui,
        fake_nitro,
    }
}
