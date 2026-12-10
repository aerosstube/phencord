//! Build-independent User Settings locators for Discord Phoenix (`aarch64` & `x86_64`).
//!
//! Resolves:
//! - `is_page_visible` guard (`pages 9..=24` -> lower to `9..=23` so page 24 is always visible)
//! - `host::section` render function + active `page_offset` in `HostState`
//! - `sidebar_render`, `PushFn`, `entry_size`, `RowFn`, Log Out `click_vtable` & `click_offset`
//! - Native sidebar category `HeadingFn`, `Experience` descriptor, and `separator` tag
//! - `selected` page map & call site, `page_changed`, `setter`, `select`, and `App::notify`
//! - `page_name`, `translate`, and `title_helper` for native header titles
//! - Native `ManaIcon` enum IDs (`Settings`, `PuzzlePiece`, `PaintbrushThin`, `Download`, `Refresh`, `Cloud`)

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::func_decode::{self, Step, StepOp};
use crate::image::{Arch, BinaryImage, CodeRef};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VisibilityGuardSig {
    /// RVA of the `cmp` instruction (`cmp wN, #0xf` on arm64, `cmp r32, 0xf` on x64).
    pub cmp_rva: u64,
    /// Instruction length in bytes (`4` on arm64, `3`/`4` on x64).
    pub len: u8,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsIcons {
    pub settings: u16,
    pub plugins: u16,
    pub themes: u16,
    pub updater: u16,
    pub backup: u16,
    pub cloud: u16,
    #[serde(default)]
    pub info: u16,
    #[serde(default)]
    pub close: u16,
    #[serde(default)]
    pub chevron_down: u16,
    #[serde(default)]
    pub chevron_up: u16,
    #[serde(default)]
    pub check: u16,
    #[serde(default)]
    pub star: u16,
    #[serde(default)]
    pub star_outline: u16,
    #[serde(default)]
    pub globe: u16,
    #[serde(default)]
    pub code: u16,
    #[serde(default)]
    pub image: u16,
    #[serde(default)]
    pub trash: u16,
    #[serde(default)]
    pub plus: u16,
    #[serde(default)]
    pub user: u16,
    #[serde(default)]
    pub folder: u16,
    #[serde(default)]
    pub retry: u16,
    #[serde(default)]
    pub cloud_upload: u16,
    #[serde(default)]
    pub cloud_download: u16,
    #[serde(default)]
    pub log_doc: u16,
    #[serde(default)]
    pub pencil_sparkle: u16,
    #[serde(default)]
    pub chevron_right: u16,
    #[serde(default)]
    pub close_large: u16,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsSigs {
    /// Functions referencing `"DESKTOP_PHOENIX"`.
    pub desktop_phoenix_rvas: Vec<u64>,
    /// `is_page_visible` range-guard `cmp` sites (`pages 9..=24`).
    pub visibility_guards: Vec<VisibilityGuardSig>,
    /// `host::section` render function RVA (`privacy-loading` + `notifications-loading`).
    pub section_rva: Option<u64>,
    /// Active page byte offset inside `HostState` (`0x65c` on 2.0.101081).
    pub page_offset: Option<usize>,
    /// User Settings sidebar render function RVA (`us-logout`).
    pub sidebar_rva: Option<u64>,
    /// `Vec<Entry>::push` RVA for sidebar entries.
    pub push_rva: Option<u64>,
    /// Byte size of one sidebar `Entry` (`0xa8` on 2.0.101081).
    pub entry_size: Option<usize>,
    /// Log Out's row constructor `RowFn` RVA.
    pub row_rva: Option<u64>,
    /// Log Out's click closure vtable RVA.
    pub click_vtable_rva: Option<u64>,
    /// Byte offset of click vtable pointer inside `Entry` (`0x58` on 2.0.101081).
    pub click_offset: Option<usize>,
    /// Category constructor `HeadingFn` RVA.
    pub heading_rva: Option<u64>,
    /// `USER_SETTINGS_EXPERIENCE_SECTION` descriptor RVA (we insert Phencord right after Experience).
    pub experience_desc_rva: Option<u64>,
    /// `Heading.kind` value for normal sections (`0` on 2.0.101081).
    pub experience_kind: Option<usize>,
    /// Sidebar separator enum discriminant tag (`7` on 2.0.101081).
    pub separator_tag: Option<u32>,
    /// `fn(page: u8) -> u8` selected-page mapper RVA.
    pub selected_rva: Option<u64>,
    /// Call site of `selected` inside `sidebar_render` (rewritten on macOS arm64 where `selected` is 16 bytes).
    pub selected_call_rva: Option<u64>,
    /// `page_changed(state, cx)` RVA.
    pub page_changed_rva: Option<u64>,
    /// `setter(state, page, cx)` RVA (stores page, calls `page_changed`, tail-calls `cx.notify()`).
    pub setter_rva: Option<u64>,
    /// `select(state, page, cx)` RVA (runs on every sidebar row click).
    pub select_rva: Option<u64>,
    /// `gpui::App::notify(app, gen, idx)` RVA (tail-called by `cx.notify()`).
    pub app_notify_rva: Option<u64>,
    /// Full-window nav-overlay layer stack render function (`"nav-overlay"` + `"overlay-dialog"`).
    /// Returns `Vec<AnyElement>` rendered directly above the entire Discord window (including Settings).
    #[serde(default)]
    pub overlay_render_rva: Option<u64>,
    /// `Vec<AnyElement>::push(&mut Vec<AnyElement>, &mut AnyElement)` called by `overlay_render_rva`.
    #[serde(default)]
    pub overlay_vec_push_rva: Option<u64>,
    /// `<gpui::Deferred as IntoElement>::into_any_element(sret, &mut Deferred)` called right before `overlay_vec_push_rva`.
    #[serde(default)]
    pub overlay_deferred_into_any_rva: Option<u64>,
    /// `WithLayerPriority::new(sret, priority: usize, child: *mut AnyElement)` called in `overlay_render_rva`
    /// so nested `Mana::Select` popovers and tooltips inherit our modal's z-index layer via Discord's TLS stack.
    #[serde(default)]
    pub overlay_with_layer_priority_rva: Option<u64>,
    /// `MaybeMarkModalLayer(sret, is_modal: u8, child: *mut AnyElement)` called right before `WithLayerPriority::new`.
    #[serde(default)]
    pub overlay_mark_modal_rva: Option<u64>,
    /// `gpui::WindowInvalidator::set_dirty(inv, dirty)` RVA (refreshes the entire GPUI window).
    #[serde(default)]
    pub window_set_dirty_rva: Option<u64>,
    /// Byte offset of `Window.invalidator` pointer inside `gpui::Window` (`0x36c8`).
    #[serde(default)]
    pub window_invalidator_off: Option<usize>,
    /// Byte offset of `Window.refreshing` bool inside `gpui::Window` (`0x403a`).
    #[serde(default)]
    pub window_refreshing_off: Option<usize>,
    /// `fn(page: u8) -> Text` page-name translator RVA.
    pub page_name_rva: Option<u64>,
    /// `translate(sret, key, key_len, hash, &Untranslated)` RVA.
    pub translate_rva: Option<u64>,
    /// Header title helper (`fn(sret, page: u8) -> Titles`) RVA.
    pub title_helper_rva: Option<u64>,
    /// Second call to `page_name` inside `title_helper` RVA.
    pub title_call_rva: Option<u64>,
    /// Resolved native Mana icon IDs for Phencord sidebar rows.
    pub icons: Option<SettingsIcons>,
    /// Fallback relabel RVAs for page 24 (`Phoenix` / `PHOENIX`).
    pub phoenix_name_rva: Option<u64>,
    pub phoenix_suffix_rva: Option<u64>,
}

/// Returns `true` if `va` is a tiny outlined register-setup stub (<= 24 bytes, no calls/jumps, ends in `ret`).
pub(crate) fn is_tiny_ret_stub(img: &BinaryImage<'_>, va: u64) -> bool {
    let Some(range) = img.find_function(va) else {
        return false;
    };
    let size = range.end.saturating_sub(range.start);
    if size == 0 || size > 24 {
        return false;
    }
    let steps = func_decode::decode_func(img, range.start, range.end);
    let mut saw_ret = false;
    for s in steps {
        match s.op {
            StepOp::Call { .. } | StepOp::Jump { .. } => return false,
            StepOp::Ret => {
                saw_ret = true;
                break;
            }
            _ => {}
        }
    }
    saw_ret
}

/// Resolves real call target skipping tiny outlined `ret` setup stubs and following tail-jump stubs.
pub(crate) fn resolve_real_call(img: &BinaryImage<'_>, target: u64) -> Option<u64> {
    if is_tiny_ret_stub(img, target) {
        return None;
    }
    Some(func_decode::through_outlined(img, target))
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
fn locate_visibility_guards_x64(img: &BinaryImage<'_>) -> Vec<VisibilityGuardSig> {
    use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

    fn gpr_id(r: Register) -> Option<u8> {
        Some(match r {
            Register::RAX | Register::EAX | Register::AX | Register::AL => 0,
            Register::RCX | Register::ECX | Register::CX | Register::CL => 1,
            Register::RDX | Register::EDX | Register::DX | Register::DL => 2,
            Register::RBX | Register::EBX | Register::BX | Register::BL => 3,
            Register::RSP | Register::ESP | Register::SP | Register::SPL => 4,
            Register::RBP | Register::EBP | Register::BP | Register::BPL => 5,
            Register::RSI | Register::ESI | Register::SI | Register::SIL => 6,
            Register::RDI | Register::EDI | Register::DI | Register::DIL => 7,
            Register::R8 | Register::R8D | Register::R8W | Register::R8L => 8,
            Register::R9 | Register::R9D | Register::R9W | Register::R9L => 9,
            Register::R10 | Register::R10D | Register::R10W | Register::R10L => 10,
            Register::R11 | Register::R11D | Register::R11W | Register::R11L => 11,
            Register::R12 | Register::R12D | Register::R12W | Register::R12L => 12,
            Register::R13 | Register::R13D | Register::R13W | Register::R13L => 13,
            Register::R14 | Register::R14D | Register::R14W | Register::R14L => 14,
            Register::R15 | Register::R15D | Register::R15W | Register::R15L => 15,
            _ => return None,
        })
    }

    fn imm_signed(insn: &Instruction, op: u32) -> Option<i64> {
        match insn.op_kind(op) {
            OpKind::Immediate8 => Some(insn.immediate8() as i8 as i64),
            OpKind::Immediate8to16 => Some(insn.immediate8to16() as i64),
            OpKind::Immediate8to32 => Some(insn.immediate8to32() as i64),
            OpKind::Immediate8to64 => Some(insn.immediate8to64()),
            OpKind::Immediate32 => Some(insn.immediate32() as i32 as i64),
            OpKind::Immediate32to64 => Some(insn.immediate32to64()),
            _ => None,
        }
    }

    fn is_sub9_producer(insn: &Instruction) -> Option<u8> {
        if insn.op0_kind() != OpKind::Register {
            return None;
        }
        let dst = gpr_id(insn.op0_register())?;
        match insn.mnemonic() {
            Mnemonic::Sub if imm_signed(insn, 1) == Some(9) => Some(dst),
            Mnemonic::Add if imm_signed(insn, 1) == Some(-9) => Some(dst),
            Mnemonic::Lea
                if insn.op1_kind() == OpKind::Memory
                    && insn.memory_base() != Register::None
                    && insn.memory_base() != Register::RIP
                    && insn.memory_index() == Register::None
                    && (insn.memory_displacement64() as i64) == -9 =>
            {
                Some(dst)
            }
            _ => None,
        }
    }

    fn is_unsigned_cmp_consumer(m: Mnemonic) -> bool {
        matches!(
            m,
            Mnemonic::Ja
                | Mnemonic::Jae
                | Mnemonic::Jb
                | Mnemonic::Jbe
                | Mnemonic::Seta
                | Mnemonic::Setae
                | Mnemonic::Setb
                | Mnemonic::Setbe
                | Mnemonic::Cmova
                | Mnemonic::Cmovae
                | Mnemonic::Cmovb
                | Mnemonic::Cmovbe
        )
    }

    let bytes = img.text.bytes;
    let base_va = img.text.va;
    if bytes.len() < 4 {
        return Vec::new();
    }

    // Fast pre-filter: locate functions containing an `imm8 == 0x0f` cmp byte pattern near entry,
    // then decode from the real function start with `iced-x86` to enforce instruction boundaries
    // and exact register matching.
    let mut candidate_funcs = BTreeSet::new();
    for i in 0..bytes.len().saturating_sub(2) {
        let is_cmp_0f = ((bytes[i] == 0x83 || bytes[i] == 0x80)
            && (bytes[i + 1] & 0xf8) == 0xf8
            && bytes[i + 2] == 0x0f)
            || (bytes[i] == 0x3c && bytes[i + 1] == 0x0f);
        if !is_cmp_0f {
            continue;
        }
        let va = base_va + i as u64;
        if let Some(range) = img.find_function(va) {
            if va.saturating_sub(range.start) < 160 {
                candidate_funcs.insert((range.start, range.end));
            }
        }
    }

    let mut found = Vec::new();
    let mut insns = Vec::with_capacity(64);

    for (fstart, fend) in candidate_funcs {
        let scan_len = fend.saturating_sub(fstart).min(180) as usize;
        let Some(fbytes) = img.text.slice_at(fstart, scan_len) else {
            continue;
        };
        insns.clear();
        let mut dec = Decoder::with_ip(64, fbytes, fstart, DecoderOptions::NONE);
        while dec.can_decode() {
            let insn = dec.decode();
            if insn.is_invalid() {
                break;
            }
            insns.push(insn);
        }

        for i in 0..insns.len() {
            let Some(dst_reg) = is_sub9_producer(&insns[i]) else {
                continue;
            };
            let max_j = (i + 4).min(insns.len());
            for j in (i + 1)..max_j {
                let cand = &insns[j];
                if cand.mnemonic() == Mnemonic::Cmp
                    && cand.op0_kind() == OpKind::Register
                    && gpr_id(cand.op0_register()) == Some(dst_reg)
                    && matches!(
                        cand.op1_kind(),
                        OpKind::Immediate8
                            | OpKind::Immediate8to16
                            | OpKind::Immediate8to32
                            | OpKind::Immediate8to64
                    )
                    && imm_signed(cand, 1) == Some(0x0f)
                {
                    if cand.ip().saturating_sub(fstart) < 160 {
                        let cmp_len = cand.len();
                        let last_byte = img
                            .text
                            .slice_at(cand.ip(), cmp_len)
                            .and_then(|s| s.last().copied());
                        let followed_by_unsigned = insns[j + 1..]
                            .iter()
                            .take(2)
                            .any(|n| is_unsigned_cmp_consumer(n.mnemonic()));
                        if last_byte == Some(0x0f) && followed_by_unsigned {
                            found.push(VisibilityGuardSig {
                                cmp_rva: img.va_to_rva(cand.ip()),
                                len: cmp_len as u8,
                            });
                        }
                    }
                    break;
                }
                // Stop searching if an intervening instruction overwrites `dst_reg`.
                if cand.op0_kind() == OpKind::Register
                    && gpr_id(cand.op0_register()) == Some(dst_reg)
                    && !matches!(cand.mnemonic(), Mnemonic::Cmp | Mnemonic::Test)
                {
                    break;
                }
            }
        }
    }

    found
}

/// Locates `is_page_visible` page-range guards (`sub page, #9; cmp page, #15`).
pub fn locate_visibility_guards(img: &BinaryImage<'_>) -> Vec<VisibilityGuardSig> {
    let mut found = Vec::new();
    let bytes = img.text.bytes;
    let base_va = img.text.va;

    match img.arch {
        Arch::Arm64 => {
            let count = bytes.len() / 4;
            for i in 0..count.saturating_sub(5) {
                let w0 = u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
                // `sub wD, wN, #9`: 0x5100_2400 (bits[31:10] == 0x5100_2400 >> 10)
                if (w0 & 0xffff_fc00) == 0x5100_2400 {
                    let rd = w0 & 0x1f;
                    let expected_cmp = 0x7100_3c1f | (rd << 5); // `cmp wD, #15`
                    for j in 1..=3 {
                        let w1 = u32::from_le_bytes(
                            bytes[(i + j) * 4..(i + j) * 4 + 4].try_into().unwrap(),
                        );
                        if w1 == expected_cmp {
                            let va = base_va + (i as u64) * 4;
                            if let Some(range) = img.find_function(va) {
                                if va.saturating_sub(range.start) < 160 {
                                    let cmp_va = base_va + ((i + j) as u64) * 4;
                                    found.push(VisibilityGuardSig {
                                        cmp_rva: img.va_to_rva(cmp_va),
                                        len: 4,
                                    });
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
        Arch::X64 => {
            #[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
            {
                found = locate_visibility_guards_x64(img);
            }
        }
    }

    found.sort_by_key(|g| g.cmp_rva);
    found.dedup_by_key(|g| g.cmp_rva);
    found
}

/// Decodes a sidebar category descriptor `{ kind: u64, key_ptr: u64, key_len: u64, ... }`.
fn category_key<'a>(img: &'a BinaryImage<'_>, va: u64) -> Option<(usize, &'a [u8])> {
    let kind = img.read_u64(va)? as usize;
    if kind > 1 {
        return None;
    }
    let key_ptr = img.read_ptr(va + 8)?;
    let key_len = img.read_u64(va + 16)? as usize;
    if !(4..=64).contains(&key_len) {
        return None;
    }
    let key = img.read_va(key_ptr, key_len)?;
    Some((kind, key))
}

/// Resolves ManaIcon enum indices by locating `"DoorExit"` in the icon metadata table.
fn locate_mana_icons(img: &BinaryImage<'_>) -> Option<SettingsIcons> {
    const ANCHOR: &[u8] = b"DoorExit";
    let anchor_vas: HashSet<u64> = img.find_bytes_in_rodata(ANCHOR).into_iter().collect();
    if anchor_vas.is_empty() {
        return None;
    }

    for sec in &img.data {
        let bytes = sec.bytes;
        if bytes.len() < 32 {
            continue;
        }
        let align_pad = ((8 - (sec.va % 8)) % 8) as usize;
        let mut off = align_pad;
        while off + 16 <= bytes.len() {
            let len_val = u64::from_le_bytes(bytes[off + 8..off + 16].try_into().unwrap());
            if len_val == ANCHOR.len() as u64 {
                let slot_va = sec.va + off as u64;
                if let Some(ptr) = img.read_ptr(slot_va) {
                    if anchor_vas.contains(&ptr) {
                        if let Some(icons) = scan_icon_table_from(img, sec.va, sec.end_va(), slot_va) {
                            return Some(icons);
                        }
                    }
                }
            }
            off += 8;
        }
    }

    // Fallback for split pointer/length tables (Windows PE).
    for sec in &img.data {
        let bytes = sec.bytes;
        let align_pad = ((8 - (sec.va % 8)) % 8) as usize;
        let mut off = align_pad;
        while off + 8 <= bytes.len() {
            let slot_va = sec.va + off as u64;
            if let Some(ptr) = img.read_ptr(slot_va) {
                if anchor_vas.contains(&ptr) {
                    if let Some(icons) = scan_split_icon_table(img, sec.va, sec.end_va(), slot_va) {
                        return Some(icons);
                    }
                }
            }
            off += 8;
        }
    }

    None
}

fn is_icon_entry(img: &BinaryImage<'_>, va: u64) -> Option<String> {
    let ptr = img.read_ptr(va)?;
    let len = img.read_u64(va + 8)? as usize;
    if !(1..=64).contains(&len) {
        return None;
    }
    let bytes = img.read_va(ptr, len)?;
    if !bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        return None;
    }
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

fn scan_icon_table_from(
    img: &BinaryImage<'_>,
    sec_start: u64,
    sec_end: u64,
    slot_va: u64,
) -> Option<SettingsIcons> {
    for stride in (16u64..=256).step_by(8) {
        if slot_va + stride + 16 > sec_end || slot_va < sec_start + stride {
            continue;
        }
        if is_icon_entry(img, slot_va - stride).is_none()
            || is_icon_entry(img, slot_va + stride).is_none()
        {
            continue;
        }
        let mut start = slot_va;
        while start >= sec_start + stride && is_icon_entry(img, start - stride).is_some() {
            start -= stride;
        }
        let mut end = slot_va;
        while end + stride + 16 <= sec_end && is_icon_entry(img, end + stride).is_some() {
            end += stride;
        }
        let count = ((end - start) / stride + 1) as usize;
        if count < 200 {
            continue;
        }
        let mut names = Vec::with_capacity(count);
        for i in 0..count {
            let s = is_icon_entry(img, start + (i as u64) * stride).unwrap_or_default();
            names.push(s);
        }
        if let Some(icons) = pick_icons(&names) {
            return Some(icons);
        }
    }
    None
}

fn scan_split_icon_table(
    img: &BinaryImage<'_>,
    sec_start: u64,
    sec_end: u64,
    slot_va: u64,
) -> Option<SettingsIcons> {
    let valid_ptr = |va: u64| img.read_ptr(va).and_then(|p| img.read_va(p, 1)).is_some();
    let mut start = slot_va;
    while start >= sec_start + 8 && valid_ptr(start - 8) {
        start -= 8;
    }
    let mut end = slot_va;
    while end + 16 <= sec_end && valid_ptr(end + 8) {
        end += 8;
    }
    let count = ((end - start) / 8 + 1) as usize;
    if count < 200 {
        return None;
    }
    let lengths = start.checked_sub((count as u64) * 8)?;
    if lengths < sec_start {
        return None;
    }
    let mut names = Vec::with_capacity(count);
    for i in 0..count {
        let ptr = img.read_ptr(start + (i as u64) * 8)?;
        let len = img.read_u64(lengths + (i as u64) * 8)? as usize;
        let bytes = img.read_va(ptr, len)?;
        names.push(std::str::from_utf8(bytes).ok()?.to_owned());
    }
    pick_icons(&names)
}

fn pick_icons(names: &[String]) -> Option<SettingsIcons> {
    let find = |candidates: &[&str]| -> Option<u16> {
        for &c in candidates {
            if let Some(idx) = names.iter().position(|n| n == c) {
                return u16::try_from(idx).ok();
            }
        }
        None
    };
    let settings = find(&["Settings", "Cog"])?;
    Some(SettingsIcons {
        settings,
        plugins: find(&["PuzzlePiece", "Wrench"]).unwrap_or(settings),
        themes: find(&["PencilSparkle", "PaintbrushThick", "PaintbrushThin", "PaintPalette"]).unwrap_or(settings),
        updater: find(&["Download", "CloudDownload"]).unwrap_or(settings),
        backup: find(&["Refresh", "Retry", "Rotate", "Save"]).unwrap_or(settings),
        cloud: find(&["Cloud", "CloudUpload"]).unwrap_or(settings),
        info: find(&["CircleInformation", "Info", "Help"]).unwrap_or(settings),
        close: find(&["XSmall", "XLarge", "XSmallBold"]).unwrap_or(settings),
        chevron_down: find(&["ChevronSmallDown", "ChevronLargeDown"]).unwrap_or(settings),
        chevron_up: find(&["ChevronSmallUp", "ChevronLargeUp"]).unwrap_or(settings),
        check: find(&["CheckmarkSmall", "CheckmarkSmallBold", "CheckmarkLarge"]).unwrap_or(settings),
        star: find(&["Star", "StarShooting"]).unwrap_or(settings),
        star_outline: find(&["StarOutline", "Star"]).unwrap_or(settings),
        globe: find(&["GlobeEarth", "Browser"]).unwrap_or(settings),
        code: find(&["AngleBrackets", "LinkExternalSmall"]).unwrap_or(settings),
        image: find(&["Image", "ImagePlus"]).unwrap_or(settings),
        trash: find(&["Trash", "XSmall"]).unwrap_or(settings),
        plus: find(&["PlusSmall", "PlusMedium"]).unwrap_or(settings),
        user: find(&["UserCircle", "User"]).unwrap_or(settings),
        folder: find(&["Folder", "FolderPlus"]).unwrap_or(settings),
        retry: find(&["Retry", "Rotate", "Refresh"]).unwrap_or(settings),
        cloud_upload: find(&["CloudUpload", "Upload", "Cloud"]).unwrap_or(settings),
        cloud_download: find(&["CloudDownload", "Download", "Cloud"]).unwrap_or(settings),
        log_doc: find(&["Book", "File", "BookCheck", "CircleInformation"]).unwrap_or(settings),
        pencil_sparkle: find(&["PencilSparkle", "PaintbrushThick", "PaintbrushThin"]).unwrap_or(settings),
        chevron_right: find(&["ChevronSmallRight", "ChevronLargeRight"]).unwrap_or(settings),
        close_large: find(&["XLarge", "XLargeBold", "XSmall"]).unwrap_or(settings),
    })
}

/// Locates `setter`, `page_changed`, `select`, and `App::notify` from stores to `[arg0 + page_offset]`.
fn locate_page_setters(
    img: &BinaryImage<'_>,
    page_offset: usize,
) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
    let mut candidates = Vec::<u64>::new();
    let bytes = img.text.bytes;
    let base_va = img.text.va;

    match img.arch {
        Arch::Arm64 => {
            if page_offset < 0x1000 {
                // `strb w1, [x0, #page_offset]` = 0x3900_0001 | (page_offset << 10)
                let pat = 0x3900_0001u32 | ((page_offset as u32) << 10);
                for (i, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
                    let w = u32::from_le_bytes(*chunk);
                    if w == pat {
                        let va = base_va + (i as u64) * 4;
                        if let Some(range) = img.find_function(va) {
                            if va.saturating_sub(range.start) <= 48 {
                                candidates.push(range.start);
                            }
                        }
                    }
                }
            }
        }
        Arch::X64 => {
            // `mov byte ptr [rdi + off], sil` (SysV: 40 88 b7 <off32>) or `[rcx + off], dl` (Win64: 88 91 <off32>)
            let off_bytes = (page_offset as u32).to_le_bytes();
            if bytes.len() >= 8 {
                for i in 0..bytes.len() - 7 {
                    let sysv = bytes[i] == 0x40
                        && bytes[i + 1] == 0x88
                        && bytes[i + 2] == 0xb7
                        && bytes[i + 3..i + 7] == off_bytes;
                    let win = bytes[i] == 0x88
                        && bytes[i + 1] == 0x91
                        && bytes[i + 2..i + 6] == off_bytes;
                    if sysv || win {
                        let va = base_va + i as u64;
                        if let Some(range) = img.find_function(va) {
                            if va.saturating_sub(range.start) <= 48 {
                                candidates.push(range.start);
                            }
                        }
                    }
                }
            }
        }
    }

    candidates.sort_unstable();
    candidates.dedup();
    if candidates.is_empty() {
        return (None, None, None, None);
    }

    // Find callers of all candidate setters in one scan.
    let cand_set: HashSet<u64> = candidates.iter().copied().collect();
    let caller_sites = func_decode::find_callers(img, &cand_set);

    let mut chosen_setter = None;
    let mut chosen_select = None;

    for &(site, callee) in &caller_sites {
        let Some(range) = img.find_function(site) else {
            continue;
        };
        let steps = func_decode::decode_func(img, range.start, range.end);
        let Some(call_idx) = steps.iter().position(|s| s.va == site) else {
            continue;
        };
        // Look back up to 14 steps for a conditional branch preceded within 6 steps by a real call (`select`).
        let win_start = call_idx.saturating_sub(14);
        let win = &steps[win_start..call_idx];
        if let Some(br_rel) = win.iter().rposition(|s| matches!(s.op, StepOp::CondBranch)) {
            let before_br = &win[..br_rel];
            if let Some(sel_target) = before_br
                .iter()
                .rev()
                .take(6)
                .find_map(|s| match s.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                })
            {
                if sel_target != callee
                    && img
                        .find_function(sel_target)
                        .is_some_and(|r| r.end.saturating_sub(r.start) >= 128)
                {
                    chosen_setter = Some(callee);
                    chosen_select = Some(sel_target);
                    break;
                }
            }
        }
    }

    let setter_va = chosen_setter.or_else(|| candidates.first().copied());
    let mut page_changed_va = None;
    let mut app_notify_va = None;

    if let Some(sva) = setter_va {
        let steps = func_decode::decode_func_at(img, sva);
        // Find the tail jump (`cx.notify()`) and the last real call before it (`page_changed`).
        if let Some((tail_idx, cx_notify_va)) = steps.iter().enumerate().find_map(|(i, s)| {
            if let StepOp::Jump { target } = s.op {
                Some((i, target))
            } else {
                None
            }
        }) {
            page_changed_va = steps[..tail_idx].iter().rev().find_map(|s| match s.op {
                StepOp::Call { target } => resolve_real_call(img, target),
                _ => None,
            });
            // `cx.notify()` is a tiny 4-insn thunk tail-calling `gpui::App::notify(app, gen, idx)`.
            let notify_steps = func_decode::decode_func_at(img, cx_notify_va);
            app_notify_va = notify_steps.iter().take(12).find_map(|s| match s.op {
                StepOp::Jump { target } | StepOp::Call { target } => Some(target),
                _ => None,
            });
        }
    }

    (
        setter_va.map(|v| img.va_to_rva(v)),
        page_changed_va.map(|v| img.va_to_rva(v)),
        chosen_select.map(|v| img.va_to_rva(v)),
        app_notify_va.map(|v| img.va_to_rva(v)),
    )
}

/// Locates `(window_set_dirty_rva, window_invalidator_off, window_refreshing_off)` from the
/// `gpui::app` helper immediately preceding `App::notify`.
fn locate_window_refresh(
    img: &BinaryImage<'_>,
    app_notify_rva: u64,
) -> (Option<u64>, Option<usize>, Option<usize>) {
    let notify_va = img.base_va + app_notify_rva;
    let Ok(idx) = img.function_starts.binary_search(&notify_va) else {
        return (None, None, None);
    };
    let arg1 = func_decode::arg1_reg(img);
    let start = idx.saturating_sub(24);
    for &cand in img.function_starts[start..idx].iter().rev() {
        let Some(range) = img.find_function(cand) else {
            continue;
        };
        if range.end.saturating_sub(range.start) > 0x200 {
            continue;
        }
        let steps = func_decode::decode_func(img, range.start, range.end);
        let Some((load_i, inv_off)) = steps.iter().enumerate().find_map(|(i, s)| match s.op {
            StepOp::Load {
                base,
                offset,
                size: 8,
                ..
            } if !func_decode::is_stack_reg(img.arch, base)
                && (0x2000..=0x6000).contains(&offset) =>
            {
                Some((i, offset as usize))
            }
            _ => None,
        }) else {
            continue;
        };
        for (rel, s) in steps[load_i + 1..].iter().enumerate() {
            let ref_off = match s.op {
                StepOp::MovImm { value, .. }
                    if (0x2000..=0x6000).contains(&value) && value as usize != inv_off =>
                {
                    value as usize
                }
                StepOp::Store {
                    base,
                    offset,
                    size: 1,
                    imm: Some(1),
                    ..
                } if !func_decode::is_stack_reg(img.arch, base)
                    && (0x2000..=0x6000).contains(&offset)
                    && offset as usize != inv_off =>
                {
                    offset as usize
                }
                _ => continue,
            };
            let pos = load_i + 1 + rel;
            let tail = &steps[pos + 1..];
            let has_set_one = tail
                .iter()
                .take(6)
                .any(|n| matches!(n.op, StepOp::MovImm { reg, value: 1 } if reg == arg1));
            let call_va = tail.iter().take(7).find_map(|n| match n.op {
                StepOp::Call { target } => resolve_real_call(img, target),
                _ => None,
            });
            if let (true, Some(dirty_va)) = (has_set_one, call_va) {
                return (
                    Some(img.va_to_rva(dirty_va)),
                    Some(inv_off),
                    Some(ref_off),
                );
            }
        }
    }
    (None, None, None)
}

/// Checks whether `va` is a compact `Vec<AnyElement>::push(&mut Vec<AnyElement>, &mut AnyElement)`
/// function (32-byte element stride: `add xd, xn, xm, lsl #5` on arm64, `shl reg, 5` on x64).
fn is_vec_push_any_element(img: &BinaryImage<'_>, va: u64) -> bool {
    let Some(range) = img.find_function(va) else {
        return false;
    };
    let size = range.end.saturating_sub(range.start) as usize;
    if !(0x20..=0x90).contains(&size) {
        return false;
    }
    let Some(bytes) = img.read_va(range.start, size) else {
        return false;
    };
    match img.arch {
        Arch::Arm64 => bytes.as_chunks::<4>().0.iter().any(|c| {
            let w = u32::from_le_bytes(*c);
            // `add xd, xn, xm, lsl #5`: sf=1, op=0, S=0, 01011, shift=00 (LSL), 0, rm, imm6=5
            (w & 0xffe0_fc00) == 0x8b00_1400
        }),
        Arch::X64 => bytes
            .windows(4)
            .any(|w| (w[0] == 0x48 || w[0] == 0x49) && w[1] == 0xc1 && (w[2] & 0xf8) == 0xe0 && w[3] == 5),
    }
}

type OverlayRvas = (
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
);

/// Locates the full-window nav-overlay layer stack renderer (`"nav-overlay"` + `"overlay-dialog"`),
/// its `Vec<AnyElement>::push` helper, and `<gpui::Deferred as IntoElement>::into_any_element`.
fn locate_full_window_overlay(
    img: &BinaryImage<'_>,
    nav_overlay_vas: &HashSet<u64>,
    overlay_dialog_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> OverlayRvas {
    let mut nav_funcs = HashSet::new();
    let mut dlg_funcs = HashSet::new();
    for r in refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if nav_overlay_vas.contains(&r.target_va) {
            nav_funcs.insert(range.start);
        }
        if overlay_dialog_vas.contains(&r.target_va) {
            dlg_funcs.insert(range.start);
        }
    }
    let both: Vec<u64> = nav_funcs.intersection(&dlg_funcs).copied().collect();
    if both.is_empty() {
        return (None, None, None, None, None);
    }

    // Two functions reference both strings: the outer layer-stack renderer (`Vec<AnyElement>`)
    // calls the inner single-overlay renderer. Pick the caller (or the sole match).
    let both_set: HashSet<u64> = both.iter().copied().collect();
    let overlay_va = if both.len() == 1 {
        both[0]
    } else {
        both.iter()
            .copied()
            .find(|&f| {
                func_decode::decode_func_at(img, f).iter().any(|s| {
                    matches!(s.op, StepOp::Call { target } if target != f && both_set.contains(&target))
                })
            })
            .unwrap_or(both[0])
    };

    // Inside `overlay_va`, locate `Vec<AnyElement>::push` near the tail of the overlay loop,
    // `<gpui::Deferred as IntoElement>::into_any_element` immediately preceding that push,
    // and the adjacent `(MaybeMarkModalLayer, WithLayerPriority)` wrapper pair in the same module.
    let steps = func_decode::decode_func_at(img, overlay_va);
    let push_hit = steps.iter().enumerate().rev().find_map(|(idx, s)| {
        let StepOp::Call { target } = s.op else {
            return None;
        };
        let real = resolve_real_call(img, target)?;
        is_vec_push_any_element(img, real).then_some((idx, real))
    });
    let (push_va, deferred_va, with_prio_va, mark_modal_va) = match push_hit {
        Some((push_idx, pva)) => {
            let dva = steps[..push_idx].iter().rev().find_map(|s| {
                let StepOp::Call { target } = s.op else {
                    return None;
                };
                let real = resolve_real_call(img, target)?;
                if real == pva {
                    return None;
                }
                let r = img.find_function(real)?;
                let sz = r.end.saturating_sub(r.start);
                (0x18..=0x80).contains(&sz).then_some(real)
            });

            // Collect resolved calls up to `push_idx` and locate the adjacent
            // `(MaybeMarkModalLayer, WithLayerPriority)` pair: two small one-call wrappers
            // in the same module (`abs_diff <= 0x1000`) where `WithLayerPriority` is called
            // before `RawDeferred::into_any_element`.
            let calls: Vec<u64> = steps[..push_idx]
                .iter()
                .filter_map(|s| match s.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                })
                .collect();
            let is_tiny_wrapper = |va: u64| -> bool {
                let Some(r) = img.find_function(va) else {
                    return false;
                };
                let sz = r.end.saturating_sub(r.start);
                if !(0x18..=0x80).contains(&sz) {
                    return false;
                }
                let csteps = func_decode::decode_func_at(img, va);
                let call_cnt = csteps
                    .iter()
                    .filter(|st| matches!(st.op, StepOp::Call { .. }))
                    .count();
                call_cnt == 1
            };
            let pair = calls
                .windows(2)
                .rev()
                .find_map(|w| {
                    let (mark, prio) = (w[0], w[1]);
                    if mark == prio || Some(mark) == dva || Some(prio) == dva || mark == pva || prio == pva {
                        return None;
                    }
                    if mark.abs_diff(prio) > 0x1000 {
                        return None;
                    }
                    (is_tiny_wrapper(mark) && is_tiny_wrapper(prio)).then_some((prio, mark))
                });
            match pair {
                Some((prio, mark)) => (Some(pva), dva, Some(prio), Some(mark)),
                None => (Some(pva), dva, None, None),
            }
        }
        None => (None, None, None, None),
    };

    (
        Some(img.va_to_rva(overlay_va)),
        push_va.map(|v| img.va_to_rva(v)),
        deferred_va.map(|v| img.va_to_rva(v)),
        with_prio_va.map(|v| img.va_to_rva(v)),
        mark_modal_va.map(|v| img.va_to_rva(v)),
    )
}

/// Locates User Settings anchors from batched code references + local function decoding.
#[allow(clippy::too_many_arguments)]
pub fn locate_settings_from_refs(
    img: &BinaryImage<'_>,
    desktop_phoenix_vas: &HashSet<u64>,
    privacy_vas: &HashSet<u64>,
    notif_vas: &HashSet<u64>,
    logout_vas: &HashSet<u64>,
    lang_time_vas: &HashSet<u64>,
    nav_overlay_vas: &HashSet<u64>,
    overlay_dialog_vas: &HashSet<u64>,
    refs: &[CodeRef],
) -> Result<SettingsSigs, String> {
    let mut dp_funcs = BTreeSet::new();
    let mut privacy_funcs = HashSet::new();
    let mut notif_funcs = HashSet::new();
    let mut logout_funcs = BTreeSet::new();
    let mut lang_funcs = HashSet::new();

    for r in refs {
        let Some(range) = img.find_function(r.insn_va) else {
            continue;
        };
        if desktop_phoenix_vas.contains(&r.target_va) {
            dp_funcs.insert(range.start);
        }
        if privacy_vas.contains(&r.target_va) {
            privacy_funcs.insert(range.start);
        }
        if notif_vas.contains(&r.target_va) {
            notif_funcs.insert(range.start);
        }
        if logout_vas.contains(&r.target_va) {
            logout_funcs.insert(range.start);
        }
        if lang_time_vas.contains(&r.target_va) {
            lang_funcs.insert(range.start);
        }
    }

    let visibility_guards = locate_visibility_guards(img);

    // 1. `host::section` (loads BOTH `privacy-loading` and `notifications-loading`).
    let section_va = privacy_funcs
        .intersection(&notif_funcs)
        .copied()
        .next();
    let page_offset = section_va.and_then(|va| {
        let steps = func_decode::decode_func_at(img, va);
        steps.iter().take(64).find_map(|s| match s.op {
            StepOp::Load {
                base,
                offset,
                size: 1,
                ..
            } if !func_decode::is_stack_reg(img.arch, base)
                && (0x100..0x2000).contains(&offset) =>
            {
                Some(offset as usize)
            }
            _ => None,
        })
    });

    // 2. `sidebar_render`, `push`, `entry_size`, `row`, `click_vtable`, `click_offset`, category `heading`, `Experience`, `separator`, `selected`.
    let mut sidebar_va = None;
    let mut push_va = None;
    let mut row_va = None;
    let mut sidebar_steps: Vec<Step> = Vec::new();

    for &cand_va in &logout_funcs {
        let steps = func_decode::decode_func_at(img, cand_va);
        let Some(load_idx) = steps.iter().position(|s| {
            matches!(s.op, StepOp::Addr { target, .. } if logout_vas.contains(&target))
        }) else {
            continue;
        };
        let mut real_calls = steps[load_idx + 1..]
            .iter()
            .filter_map(|s| match s.op {
                StepOp::Call { target } => resolve_real_call(img, target),
                _ => None,
            });
        let (Some(r_fn), Some(p_fn)) = (real_calls.next(), real_calls.next()) else {
            continue;
        };
        let push_count = steps
            .iter()
            .filter(|s| matches!(s.op, StepOp::Call { target } if func_decode::through_outlined(img, target) == p_fn))
            .count();
        if push_count >= 3 {
            sidebar_va = Some(cand_va);
            row_va = Some(r_fn);
            push_va = Some(p_fn);
            sidebar_steps = steps;
            break;
        }
    }

    let entry_size = push_va.and_then(|pva| {
        let steps = func_decode::decode_func_at(img, pva);
        steps.iter().find_map(|s| match s.op {
            StepOp::MovImm { value, .. } if (0x20..=0x200).contains(&value) => Some(value as usize),
            _ => None,
        })
    });

    let (click_vtable_rva, click_offset) = match (row_va, entry_size) {
        (Some(rva), Some(esize)) => {
            let steps = func_decode::decode_func_at(img, rva);
            let found = steps.iter().enumerate().rev().find_map(|(i, s)| {
                let StepOp::Addr { reg, target } = s.op else {
                    return None;
                };
                steps[i + 1..].iter().take(4).find_map(|next| match next.op {
                    StepOp::Store {
                        reg: Some(sr),
                        offset,
                        size: 8,
                        ..
                    } if sr == reg && offset >= 8 && (offset as usize) + 8 <= esize => {
                        Some((img.va_to_rva(target), offset as usize))
                    }
                    _ => None,
                })
            });
            match found {
                Some((v, o)) => (Some(v), Some(o)),
                None => (None, None),
            }
        }
        _ => (None, None),
    };

    // Category descriptor (`USER_SETTINGS_UTILITY_SECTION` -> `heading_rva`, `Experience`, `separator_tag`).
    let mut heading_rva = None;
    let mut experience_desc_rva = None;
    let mut experience_kind = None;
    let mut separator_tag = None;

    if let (Some(p_fn), false) = (push_va, sidebar_steps.is_empty()) {
        if let Some((util_idx, util_va)) = sidebar_steps.iter().enumerate().find_map(|(i, s)| {
            let StepOp::Addr { target, .. } = s.op else {
                return None;
            };
            let (_, key) = category_key(img, target)?;
            (key == b"USER_SETTINGS_UTILITY_SECTION").then_some((i, target))
        }) {
            heading_rva = sidebar_steps[util_idx + 1..]
                .iter()
                .take(8)
                .find_map(|s| match s.op {
                    StepOp::Call { target } => resolve_real_call(img, target),
                    _ => None,
                })
                .map(|v| img.va_to_rva(v));

            // Walk backward up to 512 bytes from `USER_SETTINGS_UTILITY_SECTION` descriptor for `EXPERIENCE`.
            let search_start = util_va.saturating_sub(512);
            let mut probe = search_start;
            while probe < util_va {
                if let Some((kind, key)) = category_key(img, probe) {
                    if key == b"USER_SETTINGS_EXPERIENCE_SECTION" {
                        experience_desc_rva = Some(img.va_to_rva(probe));
                        experience_kind = Some(kind);
                        break;
                    }
                }
                probe += 8;
            }

            // Separator tag: immediate written right before the `push` preceding `USER_SETTINGS_UTILITY_SECTION`.
            // Prefer 4-byte discriminant stores (`mov dword ptr [rdx], 7`) or values `>= 2` so Windows SEH
            // drop-flag writes (`mov al, 1; mov [rbp+...], al`) never mask the enum tag.
            let back_start = util_idx.saturating_sub(12);
            if let Some(push_rel) = sidebar_steps[back_start..util_idx].iter().rposition(|s| {
                matches!(s.op, StepOp::Call { target } if func_decode::through_outlined(img, target) == p_fn)
            }) {
                let push_idx = back_start + push_rel;
                let win = &sidebar_steps[push_idx.saturating_sub(8)..push_idx];
                separator_tag = win
                    .iter()
                    .rev()
                    .find_map(|s| match s.op {
                        StepOp::Store {
                            base,
                            offset: 0,
                            size: 4,
                            imm: Some(value),
                            ..
                        } if !func_decode::is_stack_reg(img.arch, base)
                            && (2..32).contains(&value) =>
                        {
                            Some(value as u32)
                        }
                        _ => None,
                    })
                    .or_else(|| {
                        win.iter().rev().find_map(|s| match s.op {
                            StepOp::MovImm { value, .. } if (2..32).contains(&value) => {
                                Some(value as u32)
                            }
                            StepOp::Store {
                                imm: Some(value), ..
                            } if (2..32).contains(&value) => Some(value as u32),
                            _ => None,
                        })
                    });
            }
        }
    }

    // `selected` mapper & call site inside `sidebar_render`.
    let (selected_rva, selected_call_rva) = match (page_offset, sidebar_steps.is_empty()) {
        (Some(poff), false) => {
            let found = sidebar_steps.iter().enumerate().find_map(|(i, s)| {
                let StepOp::Load {
                    offset,
                    size: 1,
                    ..
                } = s.op
                else {
                    return None;
                };
                if offset as usize != poff {
                    return None;
                }
                sidebar_steps[i + 1..].iter().take(4).find_map(|next| {
                    if let StepOp::Call { target } = next.op {
                        let resolved = func_decode::through_outlined(img, target);
                        let min_len = match img.arch {
                            Arch::Arm64 => 16,
                            Arch::X64 => 14,
                        };
                        let hookable = img
                            .find_function(resolved)
                            .is_some_and(|r| r.end.saturating_sub(r.start) >= min_len);
                        let sel = hookable.then(|| img.va_to_rva(resolved));
                        Some((sel, img.va_to_rva(next.va)))
                    } else {
                        None
                    }
                })
            });
            match found {
                Some((s, c)) => (s, Some(c)),
                None => (None, None),
            }
        }
        _ => (None, None),
    };

    // 3. `setter`, `page_changed`, `select`, `app_notify`, plus `overlay_render_rva` & `Window::refresh`.
    let (setter_rva, page_changed_rva, select_rva, app_notify_rva) = match page_offset {
        Some(poff) => locate_page_setters(img, poff),
        None => (None, None, None, None),
    };
    let (
        overlay_render_rva,
        overlay_vec_push_rva,
        overlay_deferred_into_any_rva,
        overlay_with_layer_priority_rva,
        overlay_mark_modal_rva,
    ) = locate_full_window_overlay(img, nav_overlay_vas, overlay_dialog_vas, refs);
    let (window_set_dirty_rva, window_invalidator_off, window_refreshing_off) = match app_notify_rva {
        Some(rva) => locate_window_refresh(img, rva),
        None => (None, None, None),
    };

    // 4. `page_name`, `translate`, `title_helper`, `title_call`.
    let page_name_va = dp_funcs
        .iter()
        .copied()
        .find(|f| lang_funcs.contains(f));
    let translate_rva = page_name_va.and_then(|pn| {
        let steps = func_decode::decode_func_at(img, pn);
        steps
            .iter()
            .rev()
            .find_map(|s| match s.op {
                StepOp::Call { target } => resolve_real_call(img, target),
                _ => None,
            })
            .map(|v| img.va_to_rva(v))
    });
    let (title_helper_rva, title_call_rva) = match page_name_va {
        Some(pn) => {
            let mut set = HashSet::new();
            set.insert(pn);
            let callers = func_decode::find_callers(img, &set);
            let mut by_fn: std::collections::BTreeMap<u64, Vec<u64>> =
                std::collections::BTreeMap::new();
            for (site, _) in callers {
                if let Some(range) = img.find_function(site) {
                    if Some(range.start) != sidebar_va && range.end - range.start <= 400 {
                        by_fn.entry(range.start).or_default().push(site);
                    }
                }
            }
            let found = by_fn
                .into_iter()
                .find(|(_, sites)| sites.len() == 2)
                .map(|(fva, mut sites)| {
                    sites.sort_unstable();
                    (img.va_to_rva(fva), img.va_to_rva(sites[1]))
                });
            match found {
                Some((h, c)) => (Some(h), Some(c)),
                None => (None, None),
            }
        }
        None => (None, None),
    };

    // 5. Fallback page 24 relabel strings (`Phoenix` + `PHOENIX` inside `page_name`).
    let (phoenix_name_rva, phoenix_suffix_rva) = match page_name_va {
        Some(pn) => {
            let steps = func_decode::decode_func_at(img, pn);
            let mut name_rva = None;
            let mut suf_rva = None;
            for s in steps {
                if let StepOp::Addr { target, .. } = s.op {
                    if img.read_va(target, 7) == Some(b"Phoenix") {
                        name_rva = Some(img.va_to_rva(target));
                    }
                    if img.read_va(target, 15) == Some(b"DESKTOP_PHOENIX") {
                        suf_rva = Some(img.va_to_rva(target + 8));
                    } else if img.read_va(target, 7) == Some(b"PHOENIX") && suf_rva.is_none() {
                        suf_rva = Some(img.va_to_rva(target));
                    }
                }
            }
            (name_rva, suf_rva)
        }
        None => (None, None),
    };

    let icons = locate_mana_icons(img);

    if dp_funcs.is_empty() && section_va.is_none() && sidebar_va.is_none() {
        return Err("no User Settings anchors found".to_owned());
    }

    Ok(SettingsSigs {
        desktop_phoenix_rvas: dp_funcs.into_iter().map(|v| img.va_to_rva(v)).collect(),
        visibility_guards,
        section_rva: section_va.map(|v| img.va_to_rva(v)),
        page_offset,
        sidebar_rva: sidebar_va.map(|v| img.va_to_rva(v)),
        push_rva: push_va.map(|v| img.va_to_rva(v)),
        entry_size,
        row_rva: row_va.map(|v| img.va_to_rva(v)),
        click_vtable_rva,
        click_offset,
        heading_rva,
        experience_desc_rva,
        experience_kind,
        separator_tag,
        selected_rva,
        selected_call_rva,
        page_changed_rva,
        setter_rva,
        select_rva,
        app_notify_rva,
        overlay_render_rva,
        overlay_vec_push_rva,
        overlay_deferred_into_any_rva,
        overlay_with_layer_priority_rva,
        overlay_mark_modal_rva,
        window_set_dirty_rva,
        window_invalidator_off,
        window_refreshing_off,
        page_name_rva: page_name_va.map(|v| img.va_to_rva(v)),
        translate_rva,
        title_helper_rva,
        title_call_rva,
        icons,
        phoenix_name_rva,
        phoenix_suffix_rva,
    })
}

#[cfg(all(test, any(target_arch = "x86_64", feature = "all-targets")))]
mod tests {
    use super::*;
    use crate::image::{BinaryFormat, PointerMode, Section};

    #[test]
    fn x64_visibility_guards_require_register_match_and_valid_decoding() {
        let base = 0x1000u64;
        // Function 0 (+0x00): valid `lea eax, [rdi - 9]; cmp eax, 0xf; ja +2; ret`
        //   8d 47 f7    lea eax, [rdi - 9]
        //   83 f8 0f    cmp eax, 0xf
        //   77 01       ja +1
        //   c3          ret
        // Function 1 (+0x10): mismatched register `lea eax, [rdi - 9]; cmp ebx, 0xf; ja +1; ret`
        //   8d 47 f7    lea eax, [rdi - 9]
        //   83 fb 0f    cmp ebx, 0xf
        //   77 01       ja +1
        //   c3          ret
        // Function 2 (+0x20): raw bytes inside `mov rax, imm64` (not a real cmp instruction!)
        //   48 b8 8d 47 f7 83 f8 0f 77 01   movabs rax, ...
        //   c3                              ret
        let mut text = vec![0x90u8; 0x40];
        text[0x00..0x09].copy_from_slice(&[0x8d, 0x47, 0xf7, 0x83, 0xf8, 0x0f, 0x77, 0x01, 0xc3]);
        text[0x10..0x19].copy_from_slice(&[0x8d, 0x47, 0xf7, 0x83, 0xfb, 0x0f, 0x77, 0x01, 0xc3]);
        text[0x20..0x2b].copy_from_slice(&[
            0x48, 0xb8, 0x8d, 0x47, 0xf7, 0x83, 0xf8, 0x0f, 0x77, 0x01, 0xc3,
        ]);

        let img = BinaryImage {
            format: BinaryFormat::Elf,
            arch: Arch::X64,
            base_va: base,
            slide: 0,
            text: Section {
                name: ".text".to_owned(),
                va: base,
                bytes: &text,
                executable: true,
            },
            rodata: Vec::new(),
            data: Vec::new(),
            function_starts: vec![base, base + 0x10, base + 0x20],
            pointer_mode: PointerMode::Direct,
            relocs: Vec::new(),
        };

        let guards = locate_visibility_guards(&img);
        assert_eq!(guards.len(), 1);
        assert_eq!(guards[0].cmp_rva, 3);
        assert_eq!(guards[0].len, 3);
    }
}
