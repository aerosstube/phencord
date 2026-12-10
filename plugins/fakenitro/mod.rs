//! Built-in native `FakeNitro` plugin for Discord Phoenix (ported from Vencord's FakeNitro).
//!
//! Features (matching all 11 official Vencord FakeNitro settings + Client Themes):
//! - **Enable Emoji Bypass / Emoji Size**: unlocks animated & external emojis in the Emoji Picker
//!   (including servers without `USE_EXTERNAL_EMOJIS`) and rewrites unusable `<a:name:id>` / `<:name:id>`
//!   into CDN URLs or masked hyperlinks on outgoing messages, scheduled messages, and edits.
//! - **Transform Emojis**: transforms incoming FakeNitro emoji CDN links back into real custom
//!   emojis (`<a:name:id>` / `<:name:id>`) and strips duplicate image embeds.
//! - **Enable Sticker Bypass / Sticker Size**: unlocks Nitro sticker packs and rewrites `sticker_ids`
//!   into `media.discordapp.net/stickers/{id}.png` links on outgoing messages.
//! - **Transform Stickers**: transforms incoming FakeNitro sticker CDN links back into native
//!   `sticker_items` and strips duplicate image embeds.
//! - **Transform Compound Sentence**: controls whether incoming fake emoji/sticker links inside
//!   multi-word sentences are transformed or left as links (default `false`, matching Vencord).
//! - **Enable Stream Quality Bypass**: unlocks 1080p / 1440p / Source / 60 FPS GoLive streaming
//!   without Nitro or server boosts.
//! - **Use Hyper Links / Hyper Link Text**: formats fake links as `[{{NAME}}](url)` or plain URLs.
//! - **Disable Embed Permission Check**: respects the channel's `EMBED_LINKS` (`1 << 14`) permission
//!   when disabled (default `false`), or forces link bypass regardless when enabled.
//! - **Enable Client Themes & App Icons**: unlocks Nitro Client Themes, Custom Themes, and Custom
//!   App Icons locally without spoofing server-enforced upload or character limits.
//!
//! All outgoing and incoming JSON/string rewrites are 100% allocator-safe: we pass borrowed `&[u8]`
//! slices into Discord's own `parse_json_value` / `json_str_to_value` / `from_str_Message` routines
//! so Discord always allocates and frees with its own accounting global allocator.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use phencord_common::config::FakeNitroConfig;
use phencord_hook::InlineHook;
use phencord_sigscan::FakeNitroSigs;

/// Official Vencord `mediaSizes` options for Emoji Size and Sticker Size.
pub const MEDIA_SIZES: &[u32] = &[16, 32, 48, 56, 64, 96, 128, 160, 256, 512, 1024];

const PERM_EMBED_LINKS: u64 = 1 << 14;

// ---------------------------------------------------------------------------
// Live Hot-Reloadable Configuration State
// ---------------------------------------------------------------------------

static BOOT_HOOKED: AtomicBool = AtomicBool::new(false);
static MASTER_ENABLED: AtomicBool = AtomicBool::new(true);
static EMOJI_BYPASS: AtomicBool = AtomicBool::new(true);
static TRANSFORM_EMOJIS: AtomicBool = AtomicBool::new(true);
static STICKER_BYPASS: AtomicBool = AtomicBool::new(true);
static TRANSFORM_STICKERS: AtomicBool = AtomicBool::new(true);
static TRANSFORM_COMPOUND: AtomicBool = AtomicBool::new(false);
static STREAM_BYPASS: AtomicBool = AtomicBool::new(true);
static CLIENT_THEMES: AtomicBool = AtomicBool::new(true);
static USE_HYPERLINKS: AtomicBool = AtomicBool::new(true);
static DISABLE_EMBED_CHECK: AtomicBool = AtomicBool::new(false);
static EMOJI_SIZE: AtomicU32 = AtomicU32::new(48);
static STICKER_SIZE: AtomicU32 = AtomicU32::new(160);
static HYPERLINK_TEXT: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new("{{NAME}}".to_owned()));

// Real (unspoofed) Nitro capabilities observed from Discord before applying FakeNitro overrides.
static REAL_CAN_ANIMATED_EMOJIS: AtomicBool = AtomicBool::new(false);
static REAL_CAN_EXTERNAL_EMOJIS: AtomicBool = AtomicBool::new(false);
static REAL_CAN_CUSTOM_STICKERS: AtomicBool = AtomicBool::new(false);

// Observed `EMBED_LINKS` permission for the current guild chat channel (DMs default to true).
static CURRENT_CHAT_HAS_EMBED_PERM: AtomicBool = AtomicBool::new(true);

// Trampoline function pointers for hooked Discord routines.
static ORIG_HAS_PREMIUM_FEATURE: AtomicUsize = AtomicUsize::new(0);
static ORIG_BUILD_USER_CAPS: AtomicUsize = AtomicUsize::new(0);
static ORIG_CAN_STREAM_CORE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CUSTOM_THEMES_NITRO: AtomicUsize = AtomicUsize::new(0);
static ORIG_EMOJI_DISABLED_REASON: AtomicUsize = AtomicUsize::new(0);
static ORIG_STICKER_PACK_DISABLED: AtomicUsize = AtomicUsize::new(0);
static ORIG_EMOJI_CTX_BUILDER: AtomicUsize = AtomicUsize::new(0);
static ORIG_CHANNEL_PERMS: AtomicUsize = AtomicUsize::new(0);
static ORIG_GOLIVE_PROMO_GUARD: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------------------
// Per-Channel & Per-Emoji Usability Tracker
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct ChatEmojiCtx {
    valid: bool,
    has_channel_guild: bool,
    channel_guild_id: u64,
    is_guild_channel: bool,
    has_ext_perm: bool,
}

#[derive(Clone, Copy, Debug)]
struct EmojiInfo {
    guild_id: u64,
    animated: bool,
}

struct EmojiTracker {
    last_ctx: ChatEmojiCtx,
    known: HashMap<u64, EmojiInfo>,
    bypassed: HashSet<u64>,
}

const MAX_TRACKED_EMOJIS: usize = 16_384;

static EMOJI_TRACKER: LazyLock<Mutex<EmojiTracker>> = LazyLock::new(|| {
    Mutex::new(EmojiTracker {
        last_ctx: ChatEmojiCtx::default(),
        known: HashMap::new(),
        bypassed: HashSet::new(),
    })
});

// Thread-local guard so channel permission checks only observe chat emoji context builds.
thread_local! {
    static IN_CHAT_EMOJI_CTX: Cell<bool> = const { Cell::new(false) };
}

struct ThreadFlagGuard {
    cell: &'static std::thread::LocalKey<Cell<bool>>,
    prev: bool,
}

impl ThreadFlagGuard {
    fn enter(cell: &'static std::thread::LocalKey<Cell<bool>>) -> Self {
        let prev = cell.with(|c| {
            let old = c.get();
            c.set(true);
            old
        });
        Self { cell, prev }
    }
}

impl Drop for ThreadFlagGuard {
    fn drop(&mut self) {
        self.cell.with(|c| c.set(self.prev));
    }
}

/// Returns `true` if `FakeNitro`'s native inline hooks were attached during Discord startup.
pub fn was_hooked_at_boot() -> bool {
    BOOT_HOOKED.load(Ordering::Acquire)
}

/// Applies updated `FakeNitroConfig` settings live (hot-reloadable without restart).
pub fn apply_config(cfg: &FakeNitroConfig) {
    MASTER_ENABLED.store(cfg.enabled, Ordering::Release);
    EMOJI_BYPASS.store(cfg.enable_emoji_bypass, Ordering::Release);
    TRANSFORM_EMOJIS.store(cfg.transform_emojis, Ordering::Release);
    STICKER_BYPASS.store(cfg.enable_sticker_bypass, Ordering::Release);
    TRANSFORM_STICKERS.store(cfg.transform_stickers, Ordering::Release);
    TRANSFORM_COMPOUND.store(cfg.transform_compound_sentence, Ordering::Release);
    STREAM_BYPASS.store(cfg.enable_stream_quality_bypass, Ordering::Release);
    CLIENT_THEMES.store(cfg.enable_client_themes, Ordering::Release);
    USE_HYPERLINKS.store(cfg.use_hyperlinks, Ordering::Release);
    DISABLE_EMBED_CHECK.store(cfg.disable_embed_permission_check, Ordering::Release);
    EMOJI_SIZE.store(cfg.emoji_size.clamp(16, 1024), Ordering::Release);
    STICKER_SIZE.store(cfg.sticker_size.clamp(16, 1024), Ordering::Release);
    let text = if cfg.hyperlink_text.trim().is_empty() {
        "{{NAME}}".to_owned()
    } else {
        cfg.hyperlink_text.clone()
    };
    *HYPERLINK_TEXT
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = text;
}

/// Installs native inline detours for `FakeNitro`.
///
/// # Safety
/// Must be called synchronously during loader bootstrap before Discord spawns UI/network threads.
pub unsafe fn install(base_live: usize, sigs: &FakeNitroSigs) -> Result<String, String> {
    let mut installed = Vec::new();
    let mut failed = Vec::new();

    macro_rules! hook_plain {
        ($field:expr, $name:literal, $detour:ident, $slot:ident) => {
            if let Some(rva) = $field {
                let addr = base_live.wrapping_add(rva as usize);
                match unsafe { InlineHook::attach_into(addr, $detour as *const () as usize, &$slot) } {
                    Ok(h) => {
                        let _ = h.leak();
                        installed.push($name);
                    }
                    Err(e) => {
                        log::warn!("fakenitro: failed to hook {} at {rva:#x}: {e}", $name);
                        failed.push($name);
                    }
                }
            }
        };
    }

    macro_rules! hook_sret {
        ($field:expr, $name:literal, $detour:ident, $slot:ident) => {
            if let Some(rva) = $field {
                let addr = base_live.wrapping_add(rva as usize);
                match unsafe {
                    InlineHook::attach_sret_into(addr, $detour as *const () as usize, &$slot)
                } {
                    Ok(h) => {
                        let _ = h.leak();
                        installed.push($name);
                    }
                    Err(e) => {
                        log::warn!("fakenitro: failed to sret-hook {} at {rva:#x}: {e}", $name);
                        failed.push($name);
                    }
                }
            }
        };
    }

    hook_plain!(
        sigs.has_premium_feature_rva,
        "premium_feature",
        detour_has_premium_feature,
        ORIG_HAS_PREMIUM_FEATURE
    );
    hook_sret!(
        sigs.build_user_caps_rva,
        "user_caps",
        detour_build_user_caps,
        ORIG_BUILD_USER_CAPS
    );
    hook_plain!(
        sigs.can_stream_core_rva,
        "stream_quality",
        detour_can_stream_core,
        ORIG_CAN_STREAM_CORE
    );
    hook_plain!(
        sigs.custom_themes_nitro_rva,
        "custom_themes",
        detour_custom_themes_nitro,
        ORIG_CUSTOM_THEMES_NITRO
    );
    hook_plain!(
        sigs.emoji_disabled_reason_rva,
        "emoji_picker",
        detour_emoji_disabled_reason,
        ORIG_EMOJI_DISABLED_REASON
    );
    hook_plain!(
        sigs.sticker_pack_disabled_rva,
        "sticker_picker",
        detour_sticker_pack_disabled,
        ORIG_STICKER_PACK_DISABLED
    );
    hook_plain!(
        sigs.golive_promo_guard_rva,
        "golive_promo",
        detour_golive_promo_guard,
        ORIG_GOLIVE_PROMO_GUARD
    );

    // `EMBED_LINKS` channel permission observer (`Disable Embed Permission Check`).
    if sigs.emoji_ctx_builder_rva.is_some() && sigs.channel_perms_rva.is_some() {
        hook_plain!(
            sigs.channel_perms_rva,
            "channel_perms",
            detour_channel_perms,
            ORIG_CHANNEL_PERMS
        );
        if ORIG_CHANNEL_PERMS.load(Ordering::Acquire) != 0 {
            hook_sret!(
                sigs.emoji_ctx_builder_rva,
                "emoji_ctx",
                detour_emoji_ctx_builder,
                ORIG_EMOJI_CTX_BUILDER
            );
        }
    }

    if installed.is_empty() {
        return Err("no FakeNitro hooks could be installed".to_owned());
    }

    // Shared message JSON pipeline hooks are owned lazily by `plugin_bus` so FakeNitro composes
    // cleanly with every other native message plugin without double-hook collisions.
    unsafe {
        crate::plugin_bus::ensure_caps(
            crate::plugins::api::HookCaps::OUTGOING_MESSAGE
                .union(crate::plugins::api::HookCaps::EDIT_MESSAGE)
                .union(crate::plugins::api::HookCaps::INCOMING_MESSAGE),
        );
    }

    BOOT_HOOKED.store(true, Ordering::Release);
    let summary = if failed.is_empty() {
        format!(
            "{} nitro hooks + shared message bus active ({})",
            installed.len(),
            installed.join(", ")
        )
    } else {
        format!(
            "{} active, {} failed ({})",
            installed.len(),
            failed.len(),
            failed.join(", ")
        )
    };
    log::info!("fakenitro: {summary}");
    Ok(summary)
}

// ---------------------------------------------------------------------------
// Native Detours
// ---------------------------------------------------------------------------

unsafe extern "C" fn detour_has_premium_feature(store: *const u8, feature_id: u8) -> u8 {
    let tramp = ORIG_HAS_PREMIUM_FEATURE.load(Ordering::Acquire);
    if tramp == 0 {
        return 0;
    }
    let orig: unsafe extern "C" fn(*const u8, u8) -> u8 = unsafe { std::mem::transmute(tramp) };
    let real = unsafe { orig(store, feature_id) };

    let _ = panic::catch_unwind(AssertUnwindSafe(|| match feature_id {
        0 => REAL_CAN_ANIMATED_EMOJIS.store(real != 0, Ordering::Relaxed),
        1 => REAL_CAN_EXTERNAL_EMOJIS.store(real != 0, Ordering::Relaxed),
        2 => REAL_CAN_CUSTOM_STICKERS.store(real != 0, Ordering::Relaxed),
        _ => {}
    }));

    if !MASTER_ENABLED.load(Ordering::Relaxed) {
        return real;
    }

    // Only spoof client-side or FakeNitro-backed features; never spoof server-enforced
    // limits such as max_guilds (19) or 4000-char messages (20).
    match feature_id {
        0 | 1 if EMOJI_BYPASS.load(Ordering::Relaxed) => 1,
        2 | 3 if STICKER_BYPASS.load(Ordering::Relaxed) => 1,
        13 | 14 if STREAM_BYPASS.load(Ordering::Relaxed) => 1,
        8 | 10 | 24 if CLIENT_THEMES.load(Ordering::Relaxed) => 1,
        _ => real,
    }
}

unsafe extern "C" fn detour_build_user_caps(sret: *mut u8, store: *const u8) -> *mut u8 {
    let tramp = ORIG_BUILD_USER_CAPS.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut u8, *const u8) -> *mut u8 =
        unsafe { std::mem::transmute(tramp) };
    unsafe { orig(sret, store) };

    if sret.is_null() {
        return sret;
    }

    let _ = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
        REAL_CAN_ANIMATED_EMOJIS.store(*sret.add(0x42) != 0, Ordering::Relaxed);
        REAL_CAN_EXTERNAL_EMOJIS.store(*sret.add(0x43) != 0, Ordering::Relaxed);
        REAL_CAN_CUSTOM_STICKERS.store(*sret.add(0x44) != 0, Ordering::Relaxed);

        if !MASTER_ENABLED.load(Ordering::Relaxed) {
            return;
        }
        if CLIENT_THEMES.load(Ordering::Relaxed) {
            *sret.add(0x40) = 1; // has_any_nitro (App Icons + Client Themes)
            *sret.add(0x4a) = 1; // feature_24 (Custom Themes)
            *sret.add(0x4b) = 1; // feature_8
            *sret.add(0x4c) = 1; // feature_10 (Client Themes)
            *sret.add(0x4e) = 1; // has_any_nitro mirror
        }
        if EMOJI_BYPASS.load(Ordering::Relaxed) {
            *sret.add(0x42) = 1; // feature_0 (Animated Emojis)
            *sret.add(0x43) = 1; // feature_1 (External Emojis)
        }
        if STICKER_BYPASS.load(Ordering::Relaxed) {
            *sret.add(0x44) = 1; // feature_2 (Custom Stickers Everywhere)
            *sret.add(0x45) = 1; // feature_3 (Sticker Packs)
        }
        if STREAM_BYPASS.load(Ordering::Relaxed) {
            *sret.add(0x4f) = 1; // stream_t1 (1080p / 60fps)
            *sret.add(0x50) = 1; // stream_t2 (1440p / Source)
        }
    }));

    sret
}

unsafe extern "C" fn detour_can_stream_core(
    user_caps: *const u8,
    has_guild: u8,
    guild_tier: u8,
    preset: u8,
    res: u32,
    fps: u32,
) -> u8 {
    let tramp = ORIG_CAN_STREAM_CORE.load(Ordering::Acquire);
    if tramp == 0 {
        return 0;
    }
    let orig: unsafe extern "C" fn(*const u8, u8, u8, u8, u32, u32) -> u8 =
        unsafe { std::mem::transmute(tramp) };

    if MASTER_ENABLED.load(Ordering::Relaxed)
        && STREAM_BYPASS.load(Ordering::Relaxed)
        && !user_caps.is_null()
    {
        #[repr(C, align(16))]
        struct AlignedCaps([u8; 0x58]);

        let mut caps_copy = AlignedCaps([0u8; 0x58]);
        unsafe {
            std::ptr::copy_nonoverlapping(user_caps, caps_copy.0.as_mut_ptr(), caps_copy.0.len());
        }
        caps_copy.0[0x4f] = 1;
        caps_copy.0[0x50] = 1;
        return unsafe { orig(caps_copy.0.as_ptr(), 1, 3, preset, res, fps) };
    }

    unsafe { orig(user_caps, has_guild, guild_tier, preset, res, fps) }
}

unsafe extern "C" fn detour_custom_themes_nitro(a0: usize, a1: usize) -> u8 {
    let tramp = ORIG_CUSTOM_THEMES_NITRO.load(Ordering::Acquire);
    if tramp == 0 {
        return 0;
    }
    let orig: unsafe extern "C" fn(usize, usize) -> u8 = unsafe { std::mem::transmute(tramp) };
    let real = unsafe { orig(a0, a1) };
    if MASTER_ENABLED.load(Ordering::Relaxed) && CLIENT_THEMES.load(Ordering::Relaxed) {
        1
    } else {
        real
    }
}

unsafe extern "C" fn detour_emoji_ctx_builder(
    sret: *mut c_void,
    store: *const u8,
    channel_id: u64,
    intention: u8,
) -> *mut c_void {
    let tramp = ORIG_EMOJI_CTX_BUILDER.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *const u8, u64, u8) -> *mut c_void =
        unsafe { std::mem::transmute(tramp) };
    let _guard = if intention == 0 {
        Some(ThreadFlagGuard::enter(&IN_CHAT_EMOJI_CTX))
    } else {
        None
    };
    unsafe { orig(sret, store, channel_id, intention) };
    sret
}

unsafe extern "C" fn detour_channel_perms(store: *const u8, channel_id: u64) -> u64 {
    let tramp = ORIG_CHANNEL_PERMS.load(Ordering::Acquire);
    if tramp == 0 {
        return 0;
    }
    let orig: unsafe extern "C" fn(*const u8, u64) -> u64 = unsafe { std::mem::transmute(tramp) };
    let perms = unsafe { orig(store, channel_id) };
    if IN_CHAT_EMOJI_CTX.with(Cell::get) {
        CURRENT_CHAT_HAS_EMBED_PERM.store((perms & PERM_EMBED_LINKS) != 0, Ordering::Relaxed);
    }
    perms
}

unsafe extern "C" fn detour_emoji_disabled_reason(
    ctx: *const u8,
    emoji_guild_id: u64,
    arg2: usize,
    arg3: usize,
    emoji: *const u8,
) -> u8 {
    let tramp = ORIG_EMOJI_DISABLED_REASON.load(Ordering::Acquire);
    if tramp == 0 {
        return 0xff;
    }
    let orig: unsafe extern "C" fn(*const u8, u64, usize, usize, *const u8) -> u8 =
        unsafe { std::mem::transmute(tramp) };
    let orig_ret = unsafe { orig(ctx, emoji_guild_id, arg2, arg3, emoji) };

    if ctx.is_null() || emoji.is_null() {
        return orig_ret;
    }

    let override_ret = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
        let has_channel_guild = ctx.cast::<u32>().read_unaligned() != 0;
        let channel_guild_id = ctx.add(0x08).cast::<u64>().read_unaligned();
        let is_guild_channel = *ctx.add(0x18) != 0;
        let has_ext_perm = *ctx.add(0x19) != 0;
        let intention = *ctx.add(0x1c);

        let emoji_id = emoji.add(0x08).cast::<u64>().read_unaligned();
        let animated = *emoji.add(0x48) != 0;
        let available = *emoji.add(0x4a) != 0;

        // `intention == 0` is `EmojiIntention::CHAT`.
        if intention != 0 || !available || emoji_id == 0 {
            return orig_ret;
        }

        // DMs / group DMs always permit embedding links.
        if !is_guild_channel {
            CURRENT_CHAT_HAS_EMBED_PERM.store(true, Ordering::Relaxed);
        }

        let same_guild =
            has_channel_guild && emoji_guild_id != 0 && emoji_guild_id == channel_guild_id;
        let real_anim = REAL_CAN_ANIMATED_EMOJIS.load(Ordering::Relaxed);
        let real_ext = REAL_CAN_EXTERNAL_EMOJIS.load(Ordering::Relaxed);
        let natively_usable = (!animated || real_anim)
            && (same_guild || (real_ext && (!is_guild_channel || has_ext_perm)));

        if let Ok(mut tr) = EMOJI_TRACKER.lock() {
            tr.last_ctx = ChatEmojiCtx {
                valid: true,
                has_channel_guild,
                channel_guild_id,
                is_guild_channel,
                has_ext_perm,
            };
            if tr.known.len() >= MAX_TRACKED_EMOJIS && !tr.known.contains_key(&emoji_id) {
                tr.known.clear();
                tr.bypassed.clear();
            }
            tr.known.insert(
                emoji_id,
                EmojiInfo {
                    guild_id: emoji_guild_id,
                    animated,
                },
            );
            if natively_usable {
                tr.bypassed.remove(&emoji_id);
            } else {
                tr.bypassed.insert(emoji_id);
            }
        }

        // `0` = DISALLOW_EXTERNAL, `2` = PREMIUM_LOCKED -> `0xff` = None (usable in picker).
        if MASTER_ENABLED.load(Ordering::Relaxed)
            && EMOJI_BYPASS.load(Ordering::Relaxed)
            && (orig_ret == 0 || orig_ret == 2)
        {
            0xff
        } else {
            orig_ret
        }
    }));

    override_ret.unwrap_or(orig_ret)
}

unsafe extern "C" fn detour_sticker_pack_disabled(store: *const u8, a1: u8, a2: u8) -> u8 {
    let tramp = ORIG_STICKER_PACK_DISABLED.load(Ordering::Acquire);
    if tramp == 0 {
        return 0xff;
    }
    let orig: unsafe extern "C" fn(*const u8, u8, u8) -> u8 =
        unsafe { std::mem::transmute(tramp) };
    let orig_ret = unsafe { orig(store, a1, a2) };
    if MASTER_ENABLED.load(Ordering::Relaxed)
        && STICKER_BYPASS.load(Ordering::Relaxed)
        && orig_ret == 2
    {
        0xff
    } else {
        orig_ret
    }
}

unsafe extern "C" fn detour_golive_promo_guard(
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> u8 {
    let tramp = ORIG_GOLIVE_PROMO_GUARD.load(Ordering::Acquire);
    if tramp == 0 {
        return 0;
    }
    if MASTER_ENABLED.load(Ordering::Relaxed) && STREAM_BYPASS.load(Ordering::Relaxed) {
        return 0;
    }
    let orig: unsafe extern "C" fn(usize, usize, usize, usize) -> u8 =
        unsafe { std::mem::transmute(tramp) };
    unsafe { orig(a0, a1, a2, a3) }
}

/// Entry point invoked by `plugin_bus` on outgoing `CreateMessage` / `ScheduledMessage` JSON.
pub fn rewrite_outgoing_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    if !BOOT_HOOKED.load(Ordering::Relaxed)
        || !MASTER_ENABLED.load(Ordering::Relaxed)
        || (!EMOJI_BYPASS.load(Ordering::Relaxed) && !STICKER_BYPASS.load(Ordering::Relaxed))
    {
        return None;
    }
    // Fast byte pre-filter so plain text messages never lock `EMOJI_TRACKER`.
    let maybe_emoji = raw.windows(2).any(|w| w == b"<:" || w == b"<a");
    let maybe_sticker = raw.windows(11).any(|w| w == b"sticker_ids");
    if !maybe_emoji && !maybe_sticker {
        return None;
    }
    rewrite_outgoing_message_json(raw)
}

/// Entry point invoked by `plugin_bus` on edited message content text.
pub fn rewrite_edit_text(content: &str) -> Option<String> {
    if !BOOT_HOOKED.load(Ordering::Relaxed)
        || !MASTER_ENABLED.load(Ordering::Relaxed)
        || !EMOJI_BYPASS.load(Ordering::Relaxed)
    {
        return None;
    }
    if !content.contains("<:") && !content.contains("<a:") {
        return None;
    }
    rewrite_current_message_content(content)
}

/// Entry point invoked by `plugin_bus` on incoming `Message` JSON deserialization.
pub fn rewrite_incoming_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    if !BOOT_HOOKED.load(Ordering::Relaxed)
        || !MASTER_ENABLED.load(Ordering::Relaxed)
        || (!TRANSFORM_EMOJIS.load(Ordering::Relaxed) && !TRANSFORM_STICKERS.load(Ordering::Relaxed))
    {
        return None;
    }
    let has_cdn = raw
        .windows(11)
        .any(|w| w == b"discordapp." || w == b"discord.com");
    if !has_cdn {
        return None;
    }
    let cfg = IncomingTransformCfg {
        transform_emojis: TRANSFORM_EMOJIS.load(Ordering::Relaxed),
        transform_stickers: TRANSFORM_STICKERS.load(Ordering::Relaxed),
        transform_compound: TRANSFORM_COMPOUND.load(Ordering::Relaxed),
    };
    transform_incoming_message_json(raw, &cfg)
}

// ---------------------------------------------------------------------------
// Outgoing Message JSON & Content Rewriter (Vencord-compatible format)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct RewriteContext {
    emoji_bypass: bool,
    emoji_size: u32,
    sticker_bypass: bool,
    sticker_size: u32,
    use_hyperlinks: bool,
    hyperlink_text: String,
    disable_embed_check: bool,
    has_embed_perm: bool,
    real_can_animated: bool,
    real_can_external: bool,
    real_can_stickers: bool,
    last_ctx: ChatEmojiCtx,
    known_emojis: HashMap<u64, EmojiInfo>,
    bypassed_emojis: HashSet<u64>,
}

fn collect_referenced_emoji_ids(text: &str) -> Vec<u64> {
    if !text.contains("<:") && !text.contains("<a:") {
        return Vec::new();
    }
    let mut ids = Vec::new();
    let mut rest = text;
    let mut offset = 0usize;
    while let Some(rel) = rest.find('<') {
        let pos = offset + rel;
        if let Some((end, _, _, _, id_u64)) = parse_custom_emoji(text, pos) {
            if !ids.contains(&id_u64) {
                ids.push(id_u64);
            }
            offset = end;
        } else {
            offset = pos + 1;
        }
        rest = &text[offset..];
    }
    ids
}

fn snapshot_rewrite_ctx_for_ids(referenced_ids: &[u64]) -> Option<RewriteContext> {
    if !MASTER_ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    let emoji_bypass = EMOJI_BYPASS.load(Ordering::Relaxed);
    let sticker_bypass = STICKER_BYPASS.load(Ordering::Relaxed);
    if !emoji_bypass && !sticker_bypass {
        return None;
    }
    let hyperlink_text = HYPERLINK_TEXT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let (last_ctx, known_emojis, bypassed_emojis) = {
        let tr = EMOJI_TRACKER
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut known = HashMap::with_capacity(referenced_ids.len());
        let mut bypassed = HashSet::with_capacity(referenced_ids.len());
        for &id in referenced_ids {
            if let Some(&info) = tr.known.get(&id) {
                known.insert(id, info);
            }
            if tr.bypassed.contains(&id) {
                bypassed.insert(id);
            }
        }
        (tr.last_ctx, known, bypassed)
    };
    Some(RewriteContext {
        emoji_bypass,
        emoji_size: EMOJI_SIZE.load(Ordering::Relaxed),
        sticker_bypass,
        sticker_size: STICKER_SIZE.load(Ordering::Relaxed),
        use_hyperlinks: USE_HYPERLINKS.load(Ordering::Relaxed),
        hyperlink_text,
        disable_embed_check: DISABLE_EMBED_CHECK.load(Ordering::Relaxed),
        has_embed_perm: CURRENT_CHAT_HAS_EMBED_PERM.load(Ordering::Relaxed),
        real_can_animated: REAL_CAN_ANIMATED_EMOJIS.load(Ordering::Relaxed),
        real_can_external: REAL_CAN_EXTERNAL_EMOJIS.load(Ordering::Relaxed),
        real_can_stickers: REAL_CAN_CUSTOM_STICKERS.load(Ordering::Relaxed),
        last_ctx,
        known_emojis,
        bypassed_emojis,
    })
}

fn can_embed_links(ctx: &RewriteContext) -> bool {
    ctx.disable_embed_check || !ctx.last_ctx.is_guild_channel || ctx.has_embed_perm
}

fn rewrite_outgoing_message_json(raw: &[u8]) -> Option<Vec<u8>> {
    let raw_str = std::str::from_utf8(raw).ok()?;
    let ids = collect_referenced_emoji_ids(raw_str);
    let maybe_sticker = raw_str.contains("\"sticker_ids\"");
    if ids.is_empty() && !maybe_sticker {
        return None;
    }
    let ctx = snapshot_rewrite_ctx_for_ids(&ids)?;
    rewrite_message_json_with_ctx(raw, &ctx)
}

fn rewrite_current_message_content(content: &str) -> Option<String> {
    let ids = collect_referenced_emoji_ids(content);
    if ids.is_empty() {
        return None;
    }
    let ctx = snapshot_rewrite_ctx_for_ids(&ids)?;
    if !ctx.emoji_bypass || !can_embed_links(&ctx) {
        return None;
    }
    rewrite_emojis_in_text(content, &ctx)
}

fn is_emoji_unusable(id: u64, animated: bool, ctx: &RewriteContext) -> bool {
    if animated && !ctx.real_can_animated {
        return true;
    }
    if let Some(info) = ctx.known_emojis.get(&id) {
        if ctx.last_ctx.valid {
            let same_guild = ctx.last_ctx.has_channel_guild
                && info.guild_id != 0
                && info.guild_id == ctx.last_ctx.channel_guild_id;
            let anim = animated || info.animated;
            let usable = (!anim || ctx.real_can_animated)
                && (same_guild
                    || (ctx.real_can_external
                        && (!ctx.last_ctx.is_guild_channel || ctx.last_ctx.has_ext_perm)));
            return !usable;
        }
    }
    ctx.bypassed_emojis.contains(&id)
}

fn format_fake_link(url: &str, name: &str, use_hyperlinks: bool, template: &str) -> String {
    if !use_hyperlinks {
        return url.to_owned();
    }
    let label = template.replace("{{NAME}}", name);
    if label.is_empty() {
        url.to_owned()
    } else {
        format!("[{label}]({url})")
    }
}

/// Parses an unescaped custom Discord emoji `<(a?):([A-Za-z0-9_]+):([0-9]+)>` at `s[start..]`.
/// Returns `(end_byte_idx, animated, name, id_str, id_u64)`.
fn parse_custom_emoji(s: &str, start: usize) -> Option<(usize, bool, &str, &str, u64)> {
    let rest = s.get(start..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let (animated, after_prefix) = if let Some(r) = rest.strip_prefix("<a:") {
        (true, r)
    } else {
        (false, rest.strip_prefix("<:")?)
    };

    let colon = after_prefix.find(':')?;
    if colon == 0 || colon > 64 {
        return None;
    }
    let name = &after_prefix[..colon];
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }

    let after_colon = &after_prefix[colon + 1..];
    let gt = after_colon.find('>')?;
    if !(15..=22).contains(&gt) {
        return None;
    }
    let id_str = &after_colon[..gt];
    if !id_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id_u64 = id_str.parse::<u64>().ok()?;
    let prefix_len = if animated { 3 } else { 2 };
    let total_len = prefix_len + colon + 1 + gt + 1;
    Some((start + total_len, animated, name, id_str, id_u64))
}

fn is_escaped_at(s: &str, byte_idx: usize) -> bool {
    let bytes = s.as_bytes();
    let mut backslashes = 0usize;
    let mut i = byte_idx;
    while i > 0 && bytes[i - 1] == b'\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes % 2 == 1
}

/// Rewrites unusable custom emojis in `content` using Vencord's exact CDN URL and word-boundary
/// spacing rules. Returns `None` if no changes are needed.
fn rewrite_emojis_in_text(content: &str, ctx: &RewriteContext) -> Option<String> {
    if !content.contains("<:") && !content.contains("<a:") {
        return None;
    }

    let bytes = content.as_bytes();
    let mut out = String::with_capacity(content.len() + 64);
    let mut last_copied = 0usize;
    let mut i = 0usize;
    let mut changed = false;

    let mut in_fenced_code = false;
    let mut in_inline_code = false;

    while i < bytes.len() {
        if !in_inline_code && bytes[i..].starts_with(b"```") && !is_escaped_at(content, i) {
            in_fenced_code = !in_fenced_code;
            i += 3;
            continue;
        }
        if !in_fenced_code && bytes[i] == b'`' && !is_escaped_at(content, i) {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }

        if !in_fenced_code && !in_inline_code && bytes[i] == b'<' && !is_escaped_at(content, i) {
            if let Some((end, animated, name, id_str, id_u64)) = parse_custom_emoji(content, i) {
                if is_emoji_unusable(id_u64, animated, ctx) {
                    out.push_str(&content[last_copied..i]);

                    let need_leading_space = out
                        .chars()
                        .next_back()
                        .is_some_and(|c| !c.is_whitespace());
                    if need_leading_space {
                        out.push(' ');
                    }

                    let ext = if animated { "gif" } else { "webp" };
                    let url = format!(
                        "https://cdn.discordapp.com/emojis/{id_str}.{ext}?size={}&name={name}&lossless=true",
                        ctx.emoji_size
                    );
                    out.push_str(&format_fake_link(
                        &url,
                        name,
                        ctx.use_hyperlinks,
                        &ctx.hyperlink_text,
                    ));

                    let need_trailing_space = content[end..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_whitespace());
                    if need_trailing_space {
                        out.push(' ');
                    }

                    last_copied = end;
                    i = end;
                    changed = true;
                    continue;
                }
                i = end;
                continue;
            }
        }

        let ch_len = content[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    if !changed {
        return None;
    }
    out.push_str(&content[last_copied..]);
    Some(out)
}

fn rewrite_message_json_with_ctx(raw: &[u8], ctx: &RewriteContext) -> Option<Vec<u8>> {
    if !can_embed_links(ctx) {
        return None;
    }
    let raw_str = std::str::from_utf8(raw).ok()?;
    let might_have_emoji =
        ctx.emoji_bypass && (raw_str.contains("<:") || raw_str.contains("<a:"));
    let might_have_sticker =
        ctx.sticker_bypass && !ctx.real_can_stickers && raw_str.contains("\"sticker_ids\"");
    if !might_have_emoji && !might_have_sticker {
        return None;
    }

    let mut val: serde_json::Value = serde_json::from_str(raw_str).ok()?;
    let obj = val.as_object_mut()?;
    let mut modified = false;

    if might_have_emoji {
        if let Some(content_str) = obj.get("content").and_then(|v| v.as_str()) {
            if let Some(rewritten) = rewrite_emojis_in_text(content_str, ctx) {
                obj.insert("content".to_owned(), serde_json::Value::String(rewritten));
                modified = true;
            }
        }
    }

    if might_have_sticker {
        let sticker_id = obj
            .get("sticker_ids")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .or_else(|| item.as_u64().map(|n| n.to_string()))
            })
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));

        if let Some(sid) = sticker_id {
            let url = format!(
                "https://media.discordapp.net/stickers/{sid}.png?size={}&lossless=true",
                ctx.sticker_size
            );
            let link = format_fake_link(&url, "sticker", ctx.use_hyperlinks, &ctx.hyperlink_text);

            let existing = obj
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let next_content = if existing.is_empty() {
                link
            } else if existing.chars().next_back().is_some_and(char::is_whitespace) {
                format!("{existing}{link}")
            } else {
                format!("{existing} {link}")
            };

            obj.insert(
                "content".to_owned(),
                serde_json::Value::String(next_content),
            );
            obj.remove("sticker_ids");
            modified = true;
        }
    }

    if !modified {
        return None;
    }
    serde_json::to_vec(&val).ok()
}

// ---------------------------------------------------------------------------
// Incoming Message Transformer (`Transform Emojis`, `Transform Stickers`,
// `Transform Compound Sentence`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct IncomingTransformCfg {
    transform_emojis: bool,
    transform_stickers: bool,
    transform_compound: bool,
}

#[derive(Clone, Debug)]
enum ParsedFakeMedia {
    Emoji {
        id: String,
        name: String,
        animated: bool,
    },
    Sticker {
        id: String,
        name: String,
        format_type: u64,
    },
}

fn query_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let before_frag = url.split('#').next().unwrap_or(url);
    let (_, q) = before_frag.split_once('?')?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn sanitize_emoji_name(raw: Option<&str>) -> String {
    let Some(s) = raw else {
        return "FakeNitroEmoji".to_owned();
    };
    let cleaned: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "FakeNitroEmoji".to_owned()
    } else {
        cleaned
    }
}

fn sanitize_sticker_name(raw: Option<&str>) -> String {
    let Some(s) = raw else {
        return "FakeNitroSticker".to_owned();
    };
    let cleaned: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "FakeNitroSticker".to_owned()
    } else {
        cleaned
    }
}

fn parse_fake_media_url(url: &str) -> Option<ParsedFakeMedia> {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (host, path_and_query) = after_scheme.split_once('/')?;
    if !(host.eq_ignore_ascii_case("cdn.discordapp.com")
        || host.eq_ignore_ascii_case("media.discordapp.net"))
    {
        return None;
    }
    let path = path_and_query
        .split(['?', '#'])
        .next()
        .unwrap_or(path_and_query);

    // `/emojis/{id}.{png|webp|gif}`
    if let Some(rest) = path.strip_prefix("emojis/") {
        if let Some((id, ext)) = rest.split_once('.') {
            if (15..=22).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_digit())
                && matches!(ext, "png" | "webp" | "gif")
            {
                let animated = ext == "gif" || query_param(url, "animated") == Some("true");
                let name = sanitize_emoji_name(query_param(url, "name"));
                return Some(ParsedFakeMedia::Emoji {
                    id: id.to_owned(),
                    name,
                    animated,
                });
            }
        }
    }

    // `/stickers/{id}.{png|webp|gif}`
    if let Some(rest) = path.strip_prefix("stickers/") {
        if let Some((id, ext)) = rest.split_once('.') {
            if (15..=22).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_digit())
                && matches!(ext, "png" | "webp" | "gif")
            {
                let format_type = if ext == "gif" { 4 } else { 1 };
                let name = sanitize_sticker_name(query_param(url, "name"));
                return Some(ParsedFakeMedia::Sticker {
                    id: id.to_owned(),
                    name,
                    format_type,
                });
            }
        }
    }

    None
}

/// Finds all FakeNitro link spans `(start_byte, end_byte, url, media)` inside `content`,
/// skipping links wrapped in `<https://...>` (suppressed embeds) and Markdown code blocks.
fn find_fake_link_spans(content: &str) -> Vec<(usize, usize, String, ParsedFakeMedia)> {
    let bytes = content.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut in_fenced = false;
    let mut in_inline = false;
    let mut no_more_masked = false;
    let mut cached_mid: Option<usize> = None;
    let mut failed_mid: Option<usize> = None;

    while i < bytes.len() {
        if !in_inline && bytes[i..].starts_with(b"```") && !is_escaped_at(content, i) {
            in_fenced = !in_fenced;
            i += 3;
            continue;
        }
        if !in_fenced && bytes[i] == b'`' && !is_escaped_at(content, i) {
            in_inline = !in_inline;
            i += 1;
            continue;
        }
        if in_fenced || in_inline {
            let ch_len = content[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
            continue;
        }

        // Masked Markdown hyperlink `[label](https://...)`
        if !no_more_masked && bytes[i] == b'[' && !is_escaped_at(content, i) {
            let mid = match cached_mid {
                Some(m) if m > i => Some(m),
                _ => {
                    let found = content[i + 1..].find("](").map(|rel| i + 1 + rel);
                    cached_mid = found;
                    if found.is_none() {
                        no_more_masked = true;
                    }
                    found
                }
            };
            if let Some(mid_pos) = mid {
                if failed_mid != Some(mid_pos) {
                    let url_start = mid_pos + 2;
                    let rest = &content[url_start..];
                    if rest.starts_with("https://") || rest.starts_with("http://") {
                        if let Some(close_rel) = rest.find(')') {
                            let url = &rest[..close_rel];
                            if !url.chars().any(char::is_whitespace) {
                                if let Some(media) = parse_fake_media_url(url) {
                                    let end = url_start + close_rel + 1;
                                    spans.push((i, end, url.to_owned(), media));
                                    i = end;
                                    continue;
                                }
                            }
                            failed_mid = Some(mid_pos);
                        } else {
                            no_more_masked = true;
                        }
                    } else {
                        failed_mid = Some(mid_pos);
                    }
                }
            }
        }

        // Bare URL `https://...` (skip if preceded by `<` which suppresses Discord embeds)
        if (bytes[i..].starts_with(b"https://") || bytes[i..].starts_with(b"http://"))
            && (i == 0 || bytes[i - 1] != b'<')
        {
            let rest = &content[i..];
            let end_rel = rest
                .find(|c: char| c.is_whitespace() || c == '>' || c == ')')
                .unwrap_or(rest.len());
            let url = &rest[..end_rel];
            if let Some(media) = parse_fake_media_url(url) {
                spans.push((i, i + end_rel, url.to_owned(), media));
                i += end_rel;
                continue;
            }
            i += end_rel.max(1);
            continue;
        }

        let ch_len = content[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    spans
}

fn transform_incoming_message_json(raw: &[u8], cfg: &IncomingTransformCfg) -> Option<Vec<u8>> {
    if !cfg.transform_emojis && !cfg.transform_stickers {
        return None;
    }
    let raw_str = std::str::from_utf8(raw).ok()?;
    let maybe_emoji = cfg.transform_emojis && raw_str.contains("/emojis/");
    let maybe_sticker = cfg.transform_stickers && raw_str.contains("/stickers/");
    if !maybe_emoji && !maybe_sticker {
        return None;
    }

    let mut val: serde_json::Value = serde_json::from_str(raw_str).ok()?;
    let obj = val.as_object_mut()?;
    let content = obj.get("content").and_then(|v| v.as_str())?.to_owned();
    if content.is_empty() {
        return None;
    }

    let spans = find_fake_link_spans(&content);
    if spans.is_empty() {
        return None;
    }

    // Check Vencord's `transformCompoundSentence`:
    // If false, only transform when the entire trimmed message is a single fake emoji/sticker link.
    let trimmed = content.trim();
    let is_single_link = spans.len() == 1
        && content[..spans[0].0].trim().is_empty()
        && content[spans[0].1..].trim().is_empty()
        && !trimmed.is_empty();
    if !is_single_link && !cfg.transform_compound {
        return None;
    }

    let mut new_content = String::with_capacity(content.len());
    let mut last = 0usize;
    let mut modified = false;
    let mut stripped_urls: HashSet<String> = HashSet::new();
    let mut stripped_media_ids: HashSet<String> = HashSet::new();
    let mut added_stickers: Vec<(String, String, u64)> = Vec::new();

    for (start, end, url, media) in &spans {
        match media {
            ParsedFakeMedia::Emoji { id, name, animated } if cfg.transform_emojis => {
                new_content.push_str(&content[last..*start]);
                if *animated {
                    new_content.push_str(&format!("<a:{name}:{id}>"));
                } else {
                    new_content.push_str(&format!("<:{name}:{id}>"));
                }
                stripped_urls.insert(url.clone());
                stripped_media_ids.insert(id.clone());
                last = *end;
                modified = true;
            }
            ParsedFakeMedia::Sticker {
                id,
                name,
                format_type,
            } if cfg.transform_stickers => {
                new_content.push_str(&content[last..*start]);
                added_stickers.push((id.clone(), name.clone(), *format_type));
                stripped_urls.insert(url.clone());
                stripped_media_ids.insert(id.clone());
                last = *end;
                modified = true;
            }
            _ => {}
        }
    }

    if !modified {
        return None;
    }
    new_content.push_str(&content[last..]);

    // Clean up whitespace left behind if a sticker link was removed.
    let final_content = if !added_stickers.is_empty() {
        new_content.trim().to_owned()
    } else {
        new_content
    };
    obj.insert(
        "content".to_owned(),
        serde_json::Value::String(final_content),
    );

    // Append transformed fake stickers to `sticker_items`.
    if !added_stickers.is_empty() {
        let arr = obj
            .entry("sticker_items".to_owned())
            .or_insert_with(|| serde_json::Value::Array(Vec::new()));
        if let Some(items) = arr.as_array_mut() {
            for (sid, sname, fmt) in added_stickers {
                let exists = items
                    .iter()
                    .any(|it| it.get("id").and_then(|v| v.as_str()) == Some(sid.as_str()));
                if !exists {
                    items.push(serde_json::json!({
                        "id": sid,
                        "name": sname,
                        "format_type": fmt
                    }));
                }
            }
        }
    }

    // Remove duplicate `type == "image"` embeds for transformed links (matching Vencord `shouldIgnoreEmbed`).
    if let Some(embeds) = obj.get_mut("embeds").and_then(|v| v.as_array_mut()) {
        embeds.retain(|emb| {
            if emb.get("type").and_then(|v| v.as_str()) != Some("image") {
                return true;
            }
            let eurl = emb
                .get("url")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    emb.get("image")
                        .and_then(|img| img.get("url"))
                        .and_then(|v| v.as_str())
                });
            let Some(u) = eurl else {
                return true;
            };
            if stripped_urls.contains(u) {
                return false;
            }
            if let Some(media) = parse_fake_media_url(u) {
                let mid = match media {
                    ParsedFakeMedia::Emoji { id, .. } | ParsedFakeMedia::Sticker { id, .. } => id,
                };
                if stripped_media_ids.contains(&mid) {
                    return false;
                }
            }
            true
        });
    }

    serde_json::to_vec(&val).ok()
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn base_ctx() -> RewriteContext {
        RewriteContext {
            emoji_bypass: true,
            emoji_size: 48,
            sticker_bypass: true,
            sticker_size: 160,
            use_hyperlinks: true,
            hyperlink_text: "{{NAME}}".to_owned(),
            disable_embed_check: false,
            has_embed_perm: true,
            real_can_animated: false,
            real_can_external: false,
            real_can_stickers: false,
            last_ctx: ChatEmojiCtx {
                valid: true,
                has_channel_guild: true,
                channel_guild_id: 111,
                is_guild_channel: true,
                has_ext_perm: true,
            },
            known_emojis: HashMap::new(),
            bypassed_emojis: HashSet::new(),
        }
    }

    #[test]
    fn rewrites_animated_emoji_with_hyperlinks() {
        let ctx = base_ctx();
        let out = rewrite_emojis_in_text("<a:party:123456789012345678>", &ctx).unwrap();
        assert_eq!(
            out,
            "[party](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true)"
        );
    }

    #[test]
    fn rewrites_external_static_emoji_and_preserves_same_guild_static() {
        let mut ctx = base_ctx();
        ctx.known_emojis.insert(
            222222222222222222,
            EmojiInfo {
                guild_id: 999,
                animated: false,
            },
        );
        ctx.known_emojis.insert(
            333333333333333333,
            EmojiInfo {
                guild_id: 111,
                animated: false,
            },
        );
        let input = "local <:local_ok:333333333333333333> ext <:pepe:222222222222222222>";
        let out = rewrite_emojis_in_text(input, &ctx).unwrap();
        assert_eq!(
            out,
            "local <:local_ok:333333333333333333> ext [pepe](https://cdn.discordapp.com/emojis/222222222222222222.webp?size=48&name=pepe&lossless=true)"
        );
    }

    #[test]
    fn preserves_real_nitro_user_emojis_when_permitted() {
        let mut ctx = base_ctx();
        ctx.real_can_animated = true;
        ctx.real_can_external = true;
        ctx.known_emojis.insert(
            222222222222222222,
            EmojiInfo {
                guild_id: 999,
                animated: true,
            },
        );
        assert!(rewrite_emojis_in_text("<a:pepe:222222222222222222>", &ctx).is_none());
    }

    #[test]
    fn rewrites_real_nitro_external_emoji_when_channel_lacks_ext_perm() {
        let mut ctx = base_ctx();
        ctx.real_can_animated = true;
        ctx.real_can_external = true;
        ctx.last_ctx.has_ext_perm = false;
        ctx.known_emojis.insert(
            222222222222222222,
            EmojiInfo {
                guild_id: 999,
                animated: false,
            },
        );
        let out = rewrite_emojis_in_text("<:pepe:222222222222222222>", &ctx).unwrap();
        assert!(out.contains("cdn.discordapp.com/emojis/222222222222222222.webp"));
    }

    #[test]
    fn respects_embed_links_permission_and_disable_check_override() {
        let mut ctx = base_ctx();
        ctx.has_embed_perm = false;
        ctx.disable_embed_check = false;
        let payload = br#"{"content":"<a:party:123456789012345678>"}"#;
        assert!(rewrite_message_json_with_ctx(payload, &ctx).is_none());

        ctx.disable_embed_check = true;
        let out = rewrite_message_json_with_ctx(payload, &ctx).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v["content"].as_str().unwrap().contains("cdn.discordapp.com/emojis/"));
    }

    #[test]
    fn respects_escaped_emojis_and_code_blocks() {
        let ctx = base_ctx();
        assert!(rewrite_emojis_in_text(r"\<a:party:123456789012345678>", &ctx).is_none());
        assert!(rewrite_emojis_in_text("`<a:party:123456789012345678>`", &ctx).is_none());
        assert!(rewrite_emojis_in_text("```\n<a:party:123456789012345678>\n```", &ctx).is_none());
    }

    #[test]
    fn inserts_word_boundary_spaces_like_vencord() {
        let mut ctx = base_ctx();
        ctx.use_hyperlinks = false;
        let out = rewrite_emojis_in_text("hi<a:party:123456789012345678>yo", &ctx).unwrap();
        assert_eq!(
            out,
            "hi https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true yo"
        );
    }

    #[test]
    fn supports_custom_hyperlink_text() {
        let mut ctx = base_ctx();
        ctx.hyperlink_text = "✨ {{NAME}}".to_owned();
        ctx.emoji_size = 64;
        let out = rewrite_emojis_in_text("<a:cat:123456789012345678>", &ctx).unwrap();
        assert_eq!(
            out,
            "[✨ cat](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=64&name=cat&lossless=true)"
        );
    }

    #[test]
    fn rewrites_sticker_ids_in_create_message_json() {
        let ctx = base_ctx();
        let payload = br#"{"content":"","sticker_ids":["749054660769218631"],"nonce":"123"}"#;
        let out = rewrite_message_json_with_ctx(payload, &ctx).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v.get("sticker_ids").is_none());
        assert_eq!(
            v["content"].as_str().unwrap(),
            "[sticker](https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true)"
        );
        assert_eq!(v["nonce"].as_str().unwrap(), "123");
    }

    #[test]
    fn appends_sticker_to_non_empty_content_and_keeps_bypass_disabled_clean() {
        let mut ctx = base_ctx();
        ctx.use_hyperlinks = false;
        let payload = br#"{"content":"hello","sticker_ids":[749054660769218631]}"#;
        let out = rewrite_message_json_with_ctx(payload, &ctx).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v.get("sticker_ids").is_none());
        assert_eq!(
            v["content"].as_str().unwrap(),
            "hello https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true"
        );

        ctx.sticker_bypass = false;
        assert!(rewrite_message_json_with_ctx(payload, &ctx).is_none());
    }

    #[test]
    fn handles_utf8_and_adjacent_emojis_without_double_spaces() {
        let mut ctx = base_ctx();
        ctx.use_hyperlinks = true;
        let out = rewrite_emojis_in_text(
            "привет<a:one:111111111111111111><a:two:222222222222222222>🔥",
            &ctx,
        )
        .unwrap();
        assert_eq!(
            out,
            "привет [one](https://cdn.discordapp.com/emojis/111111111111111111.gif?size=48&name=one&lossless=true) [two](https://cdn.discordapp.com/emojis/222222222222222222.gif?size=48&name=two&lossless=true) 🔥"
        );
    }

    #[test]
    fn transforms_incoming_fake_emoji_and_strips_image_embed() {
        let cfg = IncomingTransformCfg {
            transform_emojis: true,
            transform_stickers: true,
            transform_compound: false,
        };
        let payload = br#"{"id":"1","content":"[party](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true)","embeds":[{"type":"image","url":"https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true"}]}"#;
        let out = transform_incoming_message_json(payload, &cfg).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["content"].as_str().unwrap(), "<a:party:123456789012345678>");
        assert!(v["embeds"].as_array().unwrap().is_empty());
    }

    #[test]
    fn transforms_incoming_fake_sticker_into_sticker_items() {
        let cfg = IncomingTransformCfg {
            transform_emojis: true,
            transform_stickers: true,
            transform_compound: false,
        };
        let payload = br#"{"id":"2","content":"https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true","embeds":[{"type":"image","url":"https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true"}]}"#;
        let out = transform_incoming_message_json(payload, &cfg).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["content"].as_str().unwrap(), "");
        assert!(v["embeds"].as_array().unwrap().is_empty());
        let stickers = v["sticker_items"].as_array().unwrap();
        assert_eq!(stickers.len(), 1);
        assert_eq!(stickers[0]["id"].as_str().unwrap(), "749054660769218631");
        assert_eq!(stickers[0]["format_type"].as_u64().unwrap(), 1);
    }

    #[test]
    fn respects_transform_compound_sentence_setting() {
        let payload = br#"{"id":"3","content":"check this out [party](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party) cool","embeds":[]}"#;

        let off = IncomingTransformCfg {
            transform_emojis: true,
            transform_stickers: true,
            transform_compound: false,
        };
        assert!(transform_incoming_message_json(payload, &off).is_none());

        let on = IncomingTransformCfg {
            transform_emojis: true,
            transform_stickers: true,
            transform_compound: true,
        };
        let out = transform_incoming_message_json(payload, &on).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            v["content"].as_str().unwrap(),
            "check this out <a:party:123456789012345678> cool"
        );
    }

    #[test]
    fn ignores_angle_bracket_suppressed_embed_links() {
        let cfg = IncomingTransformCfg {
            transform_emojis: true,
            transform_stickers: true,
            transform_compound: true,
        };
        let payload = br#"{"id":"4","content":"<https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party>","embeds":[]}"#;
        assert!(transform_incoming_message_json(payload, &cfg).is_none());
    }
}
