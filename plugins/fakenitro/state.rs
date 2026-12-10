use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use phencord_common::config::FakeNitroConfig;

/// Official Vencord `mediaSizes` options for Emoji Size and Sticker Size.
pub const MEDIA_SIZES: &[u32] = &[16, 32, 48, 56, 64, 96, 128, 160, 256, 512, 1024];

pub(super) const PERM_EMBED_LINKS: u64 = 1 << 14;

// ---------------------------------------------------------------------------
// Live Hot-Reloadable Configuration State
// ---------------------------------------------------------------------------

pub(super) static BOOT_HOOKED: AtomicBool = AtomicBool::new(false);
pub(super) static MASTER_ENABLED: AtomicBool = AtomicBool::new(true);
pub(super) static EMOJI_BYPASS: AtomicBool = AtomicBool::new(true);
pub(super) static TRANSFORM_EMOJIS: AtomicBool = AtomicBool::new(true);
pub(super) static STICKER_BYPASS: AtomicBool = AtomicBool::new(true);
pub(super) static TRANSFORM_STICKERS: AtomicBool = AtomicBool::new(true);
pub(super) static TRANSFORM_COMPOUND: AtomicBool = AtomicBool::new(false);
pub(super) static STREAM_BYPASS: AtomicBool = AtomicBool::new(true);
pub(super) static CLIENT_THEMES: AtomicBool = AtomicBool::new(true);
pub(super) static USE_HYPERLINKS: AtomicBool = AtomicBool::new(true);
pub(super) static DISABLE_EMBED_CHECK: AtomicBool = AtomicBool::new(false);
pub(super) static EMOJI_SIZE: AtomicU32 = AtomicU32::new(48);
pub(super) static STICKER_SIZE: AtomicU32 = AtomicU32::new(160);
pub(super) static HYPERLINK_TEXT: LazyLock<Mutex<String>> =
    LazyLock::new(|| Mutex::new("{{NAME}}".to_owned()));

// Real (unspoofed) Nitro capabilities observed from Discord before applying FakeNitro overrides.
pub(super) static REAL_CAN_ANIMATED_EMOJIS: AtomicBool = AtomicBool::new(false);
pub(super) static REAL_CAN_EXTERNAL_EMOJIS: AtomicBool = AtomicBool::new(false);
pub(super) static REAL_CAN_CUSTOM_STICKERS: AtomicBool = AtomicBool::new(false);

// Observed `EMBED_LINKS` permission for the current guild chat channel (DMs default to true).
pub(super) static CURRENT_CHAT_HAS_EMBED_PERM: AtomicBool = AtomicBool::new(true);

// Trampoline function pointers for hooked Discord routines.
pub(super) static ORIG_HAS_PREMIUM_FEATURE: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_BUILD_USER_CAPS: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_CAN_STREAM_CORE: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_CUSTOM_THEMES_NITRO: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_EMOJI_DISABLED_REASON: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_STICKER_PACK_DISABLED: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_EMOJI_CTX_BUILDER: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_CHANNEL_PERMS: AtomicUsize = AtomicUsize::new(0);
pub(super) static ORIG_GOLIVE_PROMO_GUARD: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------------------
// Per-Channel & Per-Emoji Usability Tracker
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ChatEmojiCtx {
    pub(super) valid: bool,
    pub(super) has_channel_guild: bool,
    pub(super) channel_guild_id: u64,
    pub(super) is_guild_channel: bool,
    pub(super) has_ext_perm: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct EmojiInfo {
    pub(super) guild_id: u64,
    pub(super) animated: bool,
}

pub(super) struct EmojiTracker {
    pub(super) last_ctx: ChatEmojiCtx,
    pub(super) known: HashMap<u64, EmojiInfo>,
    pub(super) bypassed: HashSet<u64>,
}

pub(super) const MAX_TRACKED_EMOJIS: usize = 16_384;

pub(super) static EMOJI_TRACKER: LazyLock<Mutex<EmojiTracker>> = LazyLock::new(|| {
    Mutex::new(EmojiTracker {
        last_ctx: ChatEmojiCtx::default(),
        known: HashMap::new(),
        bypassed: HashSet::new(),
    })
});

// Thread-local guard so channel permission checks only observe chat emoji context builds.
thread_local! {
    pub(super) static IN_CHAT_EMOJI_CTX: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct ThreadFlagGuard {
    cell: &'static std::thread::LocalKey<Cell<bool>>,
    prev: bool,
}

impl ThreadFlagGuard {
    pub(super) fn enter(cell: &'static std::thread::LocalKey<Cell<bool>>) -> Self {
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
