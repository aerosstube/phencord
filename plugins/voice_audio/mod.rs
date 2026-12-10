//! Native `voice_audio` plugin batch for Phencord (13 Vencord voice, audio & stream plugins).
//!
//! All 13 plugins match Vencord's exact IDs, names, descriptions, authors, tags, restart flags,
//! dependencies, and settings schemas, with `default_enabled: false` and strict lazy activation.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::plugins::api::{
    filter_url_query_params, HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice,
    SettingDef, SettingKind,
};

/// Discord `MessageFlags::IS_VOICE_MESSAGE` bit (`1 << 13` = `8192`).
pub const IS_VOICE_MESSAGE: u64 = 1 << 13;

/// Discord's default maximum per-user / stream volume slider percentage (200%).
pub const DEFAULT_DISCORD_MAX_VOLUME_PCT: f64 = 200.0;

/// Minimum and maximum `VolumeBooster` multiplier bounds (1x = 200% .. 5x = 1000%).
pub const MIN_VOLUME_MULTIPLIER: f64 = 1.0;
pub const MAX_VOLUME_MULTIPLIER: f64 = 5.0;

/// Default DM voice call idle kick timeout in Discord (3 minutes = 180 seconds).
#[allow(dead_code)]
pub const DM_CALL_IDLE_TIMEOUT_SECS: u64 = 180;

/// Default double-click threshold for `VoiceChatDoubleClick`.
#[allow(dead_code)]
pub const DEFAULT_DOUBLE_CLICK_MS: u64 = 400;

/// Maximum Discord voice message waveform samples (Discord enforces up to 256 byte samples).
const MAX_WAVEFORM_SAMPLES: usize = 256;

/// Maximum accepted base64 length for an incoming waveform string before decoding.
const MAX_WAVEFORM_BASE64_LEN: usize = 1024;

/// Maximum Discord voice message duration in seconds (20 minutes).
const MAX_VOICE_MESSAGE_DURATION_SECS: f64 = 1_200.0;

/// Upper bound on cached incoming voice metadata/download entries to keep memory bounded.
const MAX_VOICE_CACHE_ENTRIES: usize = 512;

/// Upper bound on tracked voice participants / streams / presence entries.
const MAX_VOICE_STATE_ENTRIES: usize = 1024;

#[derive(Debug)]
struct BoundedVoiceCache<V> {
    map: HashMap<String, V>,
    order: VecDeque<String>,
    cap: usize,
}

impl<V> BoundedVoiceCache<V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    fn insert(&mut self, key: String, val: V) {
        if !self.map.contains_key(&key) {
            self.order.push_back(key.clone());
            while self.order.len() > self.cap {
                if let Some(oldest) = self.order.pop_front() {
                    self.map.remove(&oldest);
                }
            }
        }
        self.map.insert(key, val);
    }

    #[allow(dead_code)]
    fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key)
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

/// Returns all 13 native plugins in the `voice_audio` batch.
pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(BiggerStreamPreviewPlugin),
        Box::new(CallTimerPlugin),
        Box::new(DisableCallIdlePlugin),
        Box::new(NotificationVolumePlugin),
        Box::new(PictureInPicturePlugin),
        Box::new(SecretRingTonePlugin),
        Box::new(StreamerModeOnStreamPlugin),
        Box::new(UserVoiceShowPlugin),
        Box::new(VcNarratorPlugin),
        Box::new(VcDoubleClickPlugin),
        Box::new(VoiceDownloadPlugin),
        Box::new(VoiceMessagesPlugin),
        Box::new(VolumeBoosterPlugin),
    ]
}

// ===========================================================================
// 1. BiggerStreamPreview (`biggerStreamPreview`)
// ===========================================================================

const BIGGER_STREAM_PREVIEW_SPEC: PluginSpec = PluginSpec {
    id: "biggerStreamPreview",
    name: "BiggerStreamPreview",
    description: "This plugin allows you to enlarge stream previews",
    authors: &["aerosstube"],
    tags: &["Media", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

static BIGGER_STREAM_PREVIEW_ENABLED: AtomicBool = AtomicBool::new(false);

/// Returns whether `BiggerStreamPreview` is currently active.
#[allow(dead_code)]
pub fn is_bigger_stream_preview_enabled() -> bool {
    BIGGER_STREAM_PREVIEW_ENABLED.load(Ordering::Acquire)
}

/// Resolves an enlarged full-resolution stream preview URL by removing thumbnail dimension
/// caps (`width`, `height`, `size`) from a valid HTTP(S) Discord stream preview URL.
#[allow(dead_code)]
pub fn enlarged_stream_preview_url(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return None;
    }
    let stripped = filter_url_query_params(trimmed, |key| {
        matches!(
            key.to_ascii_lowercase().as_str(),
            "width" | "height" | "size"
        )
    });
    Some(stripped.unwrap_or_else(|| trimmed.to_owned()))
}

struct BiggerStreamPreviewPlugin;

impl NativePlugin for BiggerStreamPreviewPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BIGGER_STREAM_PREVIEW_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        BIGGER_STREAM_PREVIEW_ENABLED.store(true, Ordering::Release);
        self.sync_theme(ctx);
        log::debug!("voice_audio: biggerStreamPreview enabled");
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        BIGGER_STREAM_PREVIEW_ENABLED.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
        log::debug!("voice_audio: biggerStreamPreview disabled");
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root {\n\
               --phencord-stream-preview-enlarge: 1;\n\
               --phencord-stream-preview-max-width: 90vw;\n\
               --phencord-stream-preview-max-height: 85vh;\n\
             }\n\
             .vc-bigger-stream-preview-modal img {\n\
               max-width: var(--phencord-stream-preview-max-width);\n\
               max-height: var(--phencord-stream-preview-max-height);\n\
               object-fit: contain;\n\
             }\n"
                .to_owned(),
        )
    }
}

// ===========================================================================
// 2. CallTimer (`callTimer`)
// ===========================================================================

const CALL_TIMER_FORMAT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "30d 23:00:42",
        value: "stopwatch",
    },
    SelectChoice {
        label: "30d 23h 00m 42s",
        value: "human",
    },
];

const CALL_TIMER_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "format",
        label: "Format",
        description: "The timer format. This can be any valid moment.js format",
        kind: SettingKind::Select {
            default: "stopwatch",
            options: CALL_TIMER_FORMAT_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "showInHoverCard",
        label: "Show In Hover Card",
        description: "Show how long a user has been connected when hovering over them in a voice channel",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

const CALL_TIMER_SPEC: PluginSpec = PluginSpec {
    id: "callTimer",
    name: "CallTimer",
    description: "Adds a timer to vcs",
    authors: &["aerosstube"],
    tags: &["Voice", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: CALL_TIMER_SETTINGS,
};

/// Vencord `CallTimer` display formats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallTimerFormat {
    #[default]
    Stopwatch,
    Human,
}

impl CallTimerFormat {
    pub fn from_setting(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("human") {
            Self::Human
        } else {
            Self::Stopwatch
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stopwatch => "stopwatch",
            Self::Human => "human",
        }
    }
}

/// Active runtime settings snapshot for `CallTimer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallTimerConfig {
    pub format: CallTimerFormat,
    pub show_in_hover_card: bool,
    pub track_self: bool,
}

impl Default for CallTimerConfig {
    fn default() -> Self {
        Self {
            format: CallTimerFormat::Stopwatch,
            show_in_hover_card: true,
            track_self: true,
        }
    }
}

impl CallTimerConfig {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        Self {
            format: CallTimerFormat::from_setting(ctx.str("format")),
            show_in_hover_card: ctx.bool("showInHoverCard"),
            // Honor optional `trackSelf` config override while defaulting to `true` when unset.
            track_self: ctx.config.plugin_setting_bool(CALL_TIMER_SPEC.id, "trackSelf", true),
        }
    }
}

/// Formats an elapsed voice call duration in Vencord's `"stopwatch"` (`HH:MM:SS` / `Xd HH:MM:SS`)
/// or `"human"` (`1h 2m 3s` / `30d 23h 0m 42s`) format.
pub fn format_call_duration(elapsed: Duration, format: CallTimerFormat) -> String {
    let total_secs = elapsed.as_secs();
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;

    match format {
        CallTimerFormat::Stopwatch => {
            if days > 0 {
                format!("{days}d {hours:02}:{minutes:02}:{seconds:02}")
            } else {
                format!("{hours:02}:{minutes:02}:{seconds:02}")
            }
        }
        CallTimerFormat::Human => {
            let mut parts = Vec::with_capacity(4);
            if days > 0 {
                parts.push(format!("{days}d"));
            }
            if hours > 0 || days > 0 {
                parts.push(format!("{hours}h"));
            }
            if minutes > 0 || hours > 0 || days > 0 {
                parts.push(format!("{minutes}m"));
            }
            parts.push(format!("{seconds}s"));
            parts.join(" ")
        }
    }
}

/// Stateful tracker for the active voice call start instant and per-user VC hover timers.
#[derive(Debug, Default)]
pub struct CallTimerTracker {
    enabled: bool,
    config: CallTimerConfig,
    active_call_start: Option<Instant>,
    active_channel_id: Option<String>,
    active_is_self: bool,
    user_join_times: BTreeMap<String, Instant>,
    user_join_order: VecDeque<String>,
}

#[allow(dead_code)]
impl CallTimerTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_enabled(&mut self, enabled: bool, config: CallTimerConfig) {
        self.enabled = enabled;
        self.config = config;
        if !enabled {
            self.active_call_start = None;
            self.active_channel_id = None;
            self.active_is_self = false;
            self.user_join_times.clear();
            self.user_join_order.clear();
        } else if self.active_is_self && !config.track_self {
            self.active_call_start = None;
            self.active_channel_id = None;
            self.active_is_self = false;
        }
    }

    pub fn config(&self) -> CallTimerConfig {
        self.config
    }

    /// Starts tracking a voice call at `now`, honoring `trackSelf`.
    /// Returns `true` if the call timer started, or `false` if skipped (`!enabled` or `!trackSelf` for self).
    pub fn start_call_at(
        &mut self,
        channel_id: impl Into<String>,
        is_self: bool,
        now: Instant,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        if is_self && !self.config.track_self {
            return false;
        }
        self.active_call_start = Some(now);
        self.active_channel_id = Some(channel_id.into());
        self.active_is_self = is_self;
        true
    }

    /// Starts tracking a voice call using `Instant::now()`.
    pub fn start_call(&mut self, channel_id: impl Into<String>, is_self: bool) -> bool {
        self.start_call_at(channel_id, is_self, Instant::now())
    }

    /// Stops tracking the active call and returns its total elapsed duration at `now`.
    pub fn end_call_at(&mut self, now: Instant) -> Option<Duration> {
        let start = self.active_call_start.take()?;
        self.active_channel_id = None;
        self.active_is_self = false;
        Some(now.checked_duration_since(start).unwrap_or(Duration::ZERO))
    }

    pub fn end_call(&mut self) -> Option<Duration> {
        self.end_call_at(Instant::now())
    }

    pub fn active_channel_id(&self) -> Option<&str> {
        self.active_channel_id.as_deref()
    }

    pub fn elapsed_at(&self, now: Instant) -> Option<Duration> {
        let start = self.active_call_start?;
        Some(now.checked_duration_since(start).unwrap_or(Duration::ZERO))
    }

    pub fn format_active_at(&self, now: Instant) -> Option<String> {
        let elapsed = self.elapsed_at(now)?;
        Some(format_call_duration(elapsed, self.config.format))
    }

    pub fn record_user_join_at(&mut self, user_id: impl Into<String>, now: Instant) {
        if self.enabled {
            let key = user_id.into();
            if !self.user_join_times.contains_key(&key) {
                while self.user_join_times.len() >= MAX_VOICE_STATE_ENTRIES {
                    let Some(oldest) = self.user_join_order.pop_front() else {
                        break;
                    };
                    self.user_join_times.remove(&oldest);
                }
                self.user_join_order.push_back(key.clone());
            }
            self.user_join_times.insert(key, now);
        }
    }

    pub fn record_user_leave(&mut self, user_id: &str) {
        if self.user_join_times.remove(user_id).is_some() {
            if let Some(pos) = self.user_join_order.iter().position(|id| id == user_id) {
                self.user_join_order.remove(pos);
            }
        }
    }

    pub fn format_user_hover_at(&self, user_id: &str, now: Instant) -> Option<String> {
        if !self.enabled || !self.config.show_in_hover_card {
            return None;
        }
        let start = self.user_join_times.get(user_id).copied()?;
        let elapsed = now.checked_duration_since(start).unwrap_or(Duration::ZERO);
        Some(format_call_duration(elapsed, self.config.format))
    }
}

static CALL_TIMER_STATE: LazyLock<Mutex<CallTimerTracker>> =
    LazyLock::new(|| Mutex::new(CallTimerTracker::new()));

/// Accesses the global `CallTimerTracker` safely.
#[allow(dead_code)]
pub fn with_call_timer<R>(f: impl FnOnce(&mut CallTimerTracker) -> R) -> R {
    let mut guard = CALL_TIMER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    f(&mut guard)
}

struct CallTimerPlugin;

impl NativePlugin for CallTimerPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CALL_TIMER_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let cfg = CallTimerConfig::from_ctx(ctx);
        with_call_timer(|tracker| tracker.set_enabled(true, cfg));
        self.sync_theme(ctx);
        log::debug!(
            "voice_audio: callTimer enabled (format={}, hover={}, trackSelf={})",
            cfg.format.as_str(),
            cfg.show_in_hover_card,
            cfg.track_self
        );
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let cfg = CallTimerConfig::from_ctx(ctx);
        with_call_timer(|tracker| tracker.set_enabled(true, cfg));
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        with_call_timer(|tracker| tracker.set_enabled(false, CallTimerConfig::default()));
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let cfg = CallTimerConfig::from_ctx(ctx);
        let sample = format_call_duration(Duration::ZERO, cfg.format);
        let hover_display = if cfg.show_in_hover_card {
            "inline-flex"
        } else {
            "none !important"
        };
        Some(format!(
            ":root {{\n\
               --phencord-call-timer-format: \"{fmt}\";\n\
               --phencord-call-timer-zero: \"{sample}\";\n\
               --phencord-call-timer-track-self: {track_self};\n\
             }}\n\
             .vc-call-timer {{\n\
               font-variant-numeric: tabular-nums;\n\
               white-space: nowrap;\n\
             }}\n\
             .vc-call-timer-hover {{\n\
               display: {hover_display};\n\
             }}\n",
            fmt = cfg.format.as_str(),
            track_self = u8::from(cfg.track_self),
        ))
    }
}

// ===========================================================================
// 3. DisableCallIdle (`disableCallIdle`)
// ===========================================================================

const DISABLE_CALL_IDLE_SPEC: PluginSpec = PluginSpec {
    id: "disableCallIdle",
    name: "DisableCallIdle",
    description: "Disables automatically getting kicked from a DM voice call after 3 minutes and being moved to an AFK voice channel.",
    authors: &["aerosstube"],
    tags: &["Voice", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

static DISABLE_CALL_IDLE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Policy decision returned by `DisableCallIdle` for Discord's idle timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallIdlePolicy {
    pub suppress_dm_disconnect: bool,
    pub suppress_afk_move: bool,
}

/// Evaluates the active `DisableCallIdle` policy.
#[allow(dead_code)]
pub fn call_idle_policy() -> CallIdlePolicy {
    let active = DISABLE_CALL_IDLE_ACTIVE.load(Ordering::Acquire);
    CallIdlePolicy {
        suppress_dm_disconnect: active,
        suppress_afk_move: active,
    }
}

/// Returns `true` if a DM call idle disconnect after `idle_secs` should proceed.
/// When `DisableCallIdle` is enabled, always returns `false`.
#[allow(dead_code)]
pub fn should_disconnect_idle_dm_call(idle_secs: u64) -> bool {
    if DISABLE_CALL_IDLE_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    idle_secs >= DM_CALL_IDLE_TIMEOUT_SECS
}

/// Returns `true` if automatic AFK voice-channel move should proceed.
#[allow(dead_code)]
pub fn should_move_to_afk_channel() -> bool {
    !DISABLE_CALL_IDLE_ACTIVE.load(Ordering::Acquire)
}

struct DisableCallIdlePlugin;

impl NativePlugin for DisableCallIdlePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &DISABLE_CALL_IDLE_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        DISABLE_CALL_IDLE_ACTIVE.store(true, Ordering::Release);
        log::debug!("voice_audio: disableCallIdle enabled");
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        DISABLE_CALL_IDLE_ACTIVE.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
        log::debug!("voice_audio: disableCallIdle disabled");
    }
}

// ===========================================================================
// 4. NotificationVolume (`notificationVolume`)
// ===========================================================================

const NOTIFICATION_VOLUME_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "notificationVolume",
    label: "Notification Volume",
    description: "Notification volume",
    kind: SettingKind::Number {
        default: 100.0,
        min: 0.0,
        max: 100.0,
        step: 1.0,
        unit: "%",
    },
    requires_restart: false,
}];

const NOTIFICATION_VOLUME_SPEC: PluginSpec = PluginSpec {
    id: "notificationVolume",
    name: "NotificationVolume",
    description: "Save your ears and set a separate volume for notifications and in-app sounds",
    authors: &["aerosstube"],
    tags: &["Notifications", "Voice"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NOTIFICATIONS,
    settings: NOTIFICATION_VOLUME_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotificationVolumeState {
    pub enabled: bool,
    pub volume_percent: f64,
}

impl Default for NotificationVolumeState {
    fn default() -> Self {
        Self {
            enabled: false,
            volume_percent: 100.0,
        }
    }
}

static NOTIFICATION_VOLUME_STATE: LazyLock<RwLock<NotificationVolumeState>> =
    LazyLock::new(|| RwLock::new(NotificationVolumeState::default()));

/// Clamps a raw notification volume percentage to `0.0..=100.0` (default `100.0` if non-finite).
pub fn clamp_notification_volume_percent(raw_percent: f64) -> f64 {
    if !raw_percent.is_finite() {
        return 100.0;
    }
    raw_percent.clamp(0.0, 100.0)
}

/// Scales a base audio playback volume (`0.0..=1.0`) by the configured `notificationVolume`
/// percentage (`0.0..=100.0`), returning a clamped linear scalar in `0.0..=1.0`.
#[allow(dead_code)]
pub fn scale_notification_volume(base_volume: f64, setting_percent: f64) -> f64 {
    let base = if base_volume.is_finite() {
        base_volume.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let factor = clamp_notification_volume_percent(setting_percent) / 100.0;
    (base * factor).clamp(0.0, 1.0)
}

/// Reads the live notification volume scalar (`0.0..=1.0`) from `PluginContext`.
pub fn notification_volume_scalar_from_ctx(ctx: &PluginContext<'_>) -> f64 {
    clamp_notification_volume_percent(ctx.f64("notificationVolume")) / 100.0
}

/// Returns the current global `NotificationVolumeState` snapshot.
#[allow(dead_code)]
pub fn notification_volume_state() -> NotificationVolumeState {
    *NOTIFICATION_VOLUME_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

struct NotificationVolumePlugin;

impl NativePlugin for NotificationVolumePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NOTIFICATION_VOLUME_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let pct = clamp_notification_volume_percent(ctx.f64("notificationVolume"));
        let mut st = NOTIFICATION_VOLUME_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.enabled = true;
        st.volume_percent = pct;
        let _ = notification_volume_scalar_from_ctx(ctx);
        log::debug!("voice_audio: notificationVolume enabled ({pct:.0}%)");
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let pct = clamp_notification_volume_percent(ctx.f64("notificationVolume"));
        let mut st = NOTIFICATION_VOLUME_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.volume_percent = pct;
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = NOTIFICATION_VOLUME_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *st = NotificationVolumeState::default();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }
}

// ===========================================================================
// 5. PictureInPicture (`pictureInPicture`)
// ===========================================================================

const PICTURE_IN_PICTURE_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "loop",
    label: "Loop",
    description: "Whether to make the PiP video loop or not",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

const PICTURE_IN_PICTURE_SPEC: PluginSpec = PluginSpec {
    id: "pictureInPicture",
    name: "PictureInPicture",
    description: "Adds picture in picture to videos (next to the Download button)",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: PICTURE_IN_PICTURE_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipState {
    pub enabled: bool,
    pub loop_video: bool,
    pub active_video_url: Option<String>,
}

impl Default for PipState {
    fn default() -> Self {
        Self {
            enabled: false,
            loop_video: true,
            active_video_url: None,
        }
    }
}

static PIP_STATE: LazyLock<RwLock<PipState>> = LazyLock::new(|| RwLock::new(PipState::default()));

/// Returns `true` if the given URL or MIME type represents a video eligible for Picture-in-Picture.
#[allow(dead_code)]
pub fn is_pip_eligible_video(url: &str, content_type: Option<&str>) -> bool {
    if let Some(ct) = content_type {
        if ct.trim().to_ascii_lowercase().starts_with("video/") {
            return true;
        }
    }
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    path.ends_with(".mp4")
        || path.ends_with(".webm")
        || path.ends_with(".mov")
        || path.ends_with(".m4v")
}

/// Returns the current Picture-in-Picture runtime state.
#[allow(dead_code)]
pub fn pip_state() -> PipState {
    PIP_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Enters or updates the active Picture-in-Picture video URL when enabled.
#[allow(dead_code)]
pub fn set_pip_video(url: Option<&str>) -> bool {
    let mut st = PIP_STATE.write().unwrap_or_else(PoisonError::into_inner);
    if !st.enabled {
        return false;
    }
    match url {
        Some(u) if u.starts_with("https://") || u.starts_with("http://") => {
            st.active_video_url = Some(u.to_owned());
            true
        }
        None => {
            st.active_video_url = None;
            true
        }
        _ => false,
    }
}

struct PictureInPicturePlugin;

impl NativePlugin for PictureInPicturePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PICTURE_IN_PICTURE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let should_loop = ctx.bool("loop");
        {
            let mut st = PIP_STATE.write().unwrap_or_else(PoisonError::into_inner);
            st.enabled = true;
            st.loop_video = should_loop;
        }
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let should_loop = ctx.bool("loop");
        {
            let mut st = PIP_STATE.write().unwrap_or_else(PoisonError::into_inner);
            st.loop_video = should_loop;
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = PIP_STATE.write().unwrap_or_else(PoisonError::into_inner);
            *st = PipState::default();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let should_loop = ctx.bool("loop");
        Some(format!(
            ":root {{\n\
               --phencord-pip-enabled: 1;\n\
               --phencord-pip-loop: {loop_flag};\n\
             }}\n\
             .vc-pip-button {{\n\
               display: inline-flex;\n\
               align-items: center;\n\
               justify-content: center;\n\
               cursor: pointer;\n\
             }}\n",
            loop_flag = u8::from(should_loop),
        ))
    }
}

// ===========================================================================
// 6. SecretRingToneEnabler (`secretRingTone`)
// ===========================================================================

const SECRET_RINGTONE_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "onlySnow",
    label: "Only Snow",
    description: "Only play the Snow Halation Theme",
    kind: SettingKind::Bool { default: false },
    requires_restart: true,
}];

const SECRET_RINGTONE_SPEC: PluginSpec = PluginSpec {
    id: "secretRingTone",
    name: "SecretRingToneEnabler",
    description: "Always play the secret version of the discord ringtone (except during special ringtone events)",
    authors: &["aerosstube"],
    tags: &["Notifications", "Fun"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NOTIFICATIONS,
    settings: SECRET_RINGTONE_SETTINGS,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecretRingtoneState {
    pub enabled: bool,
    pub only_snow: bool,
}

static SECRET_RINGTONE_STATE: LazyLock<RwLock<SecretRingtoneState>> =
    LazyLock::new(|| RwLock::new(SecretRingtoneState::default()));

/// Resolves the effective Discord call ringtone sound key.
///
/// - When `only_snow` is `true`, always selects `"call_ringing_snow_halation"` for any call ringtone.
/// - When `only_snow` is `false`, replaces standard `"call_ringing"` with `"call_ringing_beat"`
///   while preserving special seasonal event ringtones (e.g. `"call_ringing_halloween"`).
#[allow(dead_code)]
pub fn resolve_ringtone_sound(requested: &str, only_snow: bool) -> String {
    let key = requested.trim();
    if !key.starts_with("call_ringing") {
        return key.to_owned();
    }
    if only_snow {
        return "call_ringing_snow_halation".to_owned();
    }
    if key == "call_ringing" {
        "call_ringing_beat".to_owned()
    } else {
        key.to_owned()
    }
}

/// Returns the live `SecretRingtoneState`.
#[allow(dead_code)]
pub fn secret_ringtone_state() -> SecretRingtoneState {
    *SECRET_RINGTONE_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

struct SecretRingTonePlugin;

impl NativePlugin for SecretRingTonePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SECRET_RINGTONE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let only_snow = ctx.bool("onlySnow");
        let mut st = SECRET_RINGTONE_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.enabled = true;
        st.only_snow = only_snow;
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let only_snow = ctx.bool("onlySnow");
        let mut st = SECRET_RINGTONE_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.only_snow = only_snow;
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = SECRET_RINGTONE_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *st = SecretRingtoneState::default();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }
}

// ===========================================================================
// 7. StreamerModeOnStream (`streamerModeOnStream`)
// ===========================================================================

const STREAMER_MODE_ON_STREAM_SPEC: PluginSpec = PluginSpec {
    id: "streamerModeOnStream",
    name: "StreamerModeOnStream",
    description: "Automatically enables streamer mode when you start streaming in Discord",
    authors: &["aerosstube"],
    tags: &["Privacy", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

/// State machine handling Discord `STREAM_CREATE` and `STREAM_DELETE` transitions.
#[derive(Debug, Default)]
pub struct StreamerModeTracker {
    plugin_enabled: bool,
    active_streams: BTreeSet<String>,
    stream_order: VecDeque<String>,
    previous_streamer_mode: Option<bool>,
    streamer_mode_active: bool,
}

#[allow(dead_code)]
impl StreamerModeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_plugin_enabled(&mut self, enabled: bool) {
        self.plugin_enabled = enabled;
        if !enabled {
            self.active_streams.clear();
            self.stream_order.clear();
            self.previous_streamer_mode = None;
            self.streamer_mode_active = false;
        }
    }

    /// Handles a `STREAM_CREATE` event. Returns `Some(true)` when streamer mode should be enabled.
    pub fn on_stream_create(
        &mut self,
        stream_key: &str,
        is_self_stream: bool,
        current_streamer_mode: bool,
    ) -> Option<bool> {
        if !self.plugin_enabled || !is_self_stream || stream_key.trim().is_empty() {
            return None;
        }
        let was_empty = self.active_streams.is_empty();
        if !self.active_streams.contains(stream_key) {
            while self.active_streams.len() >= MAX_VOICE_STATE_ENTRIES {
                let Some(oldest) = self.stream_order.pop_front() else {
                    break;
                };
                self.active_streams.remove(&oldest);
            }
            let key = stream_key.to_owned();
            self.stream_order.push_back(key.clone());
            self.active_streams.insert(key);
        }
        if was_empty {
            self.previous_streamer_mode = Some(current_streamer_mode);
            self.streamer_mode_active = true;
            return Some(true);
        }
        None
    }

    /// Handles a `STREAM_DELETE` event. Returns `Some(desired_enabled)` when the last self stream ends.
    pub fn on_stream_delete(&mut self, stream_key: &str, is_self_stream: bool) -> Option<bool> {
        if !self.plugin_enabled || !is_self_stream {
            return None;
        }
        if !self.active_streams.remove(stream_key) {
            return None;
        }
        if let Some(pos) = self.stream_order.iter().position(|k| k == stream_key) {
            self.stream_order.remove(pos);
        }
        if self.active_streams.is_empty() {
            let restore = self.previous_streamer_mode.take().unwrap_or(false);
            self.streamer_mode_active = restore;
            return Some(restore);
        }
        None
    }

    pub fn is_streamer_mode_active(&self) -> bool {
        self.streamer_mode_active
    }

    pub fn active_stream_count(&self) -> usize {
        self.active_streams.len()
    }
}

static STREAMER_MODE_STATE: LazyLock<Mutex<StreamerModeTracker>> =
    LazyLock::new(|| Mutex::new(StreamerModeTracker::new()));

#[allow(dead_code)]
pub fn with_streamer_mode_tracker<R>(f: impl FnOnce(&mut StreamerModeTracker) -> R) -> R {
    let mut guard = STREAMER_MODE_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    f(&mut guard)
}

struct StreamerModeOnStreamPlugin;

impl NativePlugin for StreamerModeOnStreamPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &STREAMER_MODE_ON_STREAM_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        with_streamer_mode_tracker(|t| t.set_plugin_enabled(true));
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        with_streamer_mode_tracker(|t| t.set_plugin_enabled(false));
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }
}

// ===========================================================================
// 8. UserVoiceShow (`userVoiceShow`)
// ===========================================================================

const USER_VOICE_SHOW_DEPENDENCIES: &[&str] =
    &["_api/memberListDecorators", "_api/messageDecorations"];

const USER_VOICE_SHOW_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "showInUserProfileModal",
        label: "Show In User Profile Modal",
        description: "Show a user's Voice Channel indicator in their profile next to the name",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "showInMemberList",
        label: "Show In Member List",
        description: "Show a user's Voice Channel indicator in the member and DMs list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "showInMessages",
        label: "Show In Messages",
        description: "Show a user's Voice Channel indicator in messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

const USER_VOICE_SHOW_SPEC: PluginSpec = PluginSpec {
    id: "userVoiceShow",
    name: "UserVoiceShow",
    description: "Shows an indicator when a user is in a Voice Channel",
    authors: &["aerosstube"],
    tags: &["Voice", "Appearance", "Friends"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: USER_VOICE_SHOW_DEPENDENCIES,
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: USER_VOICE_SHOW_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum VoiceIndicatorSurface {
    UserProfileModal,
    MemberList,
    Messages,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceChannelPresence {
    pub guild_id: Option<String>,
    pub channel_id: String,
    pub channel_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserVoiceShowConfig {
    pub show_in_user_profile_modal: bool,
    pub show_in_member_list: bool,
    pub show_in_messages: bool,
}

impl Default for UserVoiceShowConfig {
    fn default() -> Self {
        Self {
            show_in_user_profile_modal: true,
            show_in_member_list: true,
            show_in_messages: true,
        }
    }
}

impl UserVoiceShowConfig {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        Self {
            show_in_user_profile_modal: ctx.bool("showInUserProfileModal"),
            show_in_member_list: ctx.bool("showInMemberList"),
            show_in_messages: ctx.bool("showInMessages"),
        }
    }

    #[allow(dead_code)]
    pub const fn shows_on(self, surface: VoiceIndicatorSurface) -> bool {
        match surface {
            VoiceIndicatorSurface::UserProfileModal => self.show_in_user_profile_modal,
            VoiceIndicatorSurface::MemberList => self.show_in_member_list,
            VoiceIndicatorSurface::Messages => self.show_in_messages,
        }
    }
}

#[derive(Debug, Default)]
struct UserVoiceShowState {
    enabled: bool,
    config: UserVoiceShowConfig,
    presence: BTreeMap<String, VoiceChannelPresence>,
    presence_order: VecDeque<String>,
}

static USER_VOICE_SHOW_STATE: LazyLock<RwLock<UserVoiceShowState>> =
    LazyLock::new(|| RwLock::new(UserVoiceShowState::default()));

/// Updates or removes a user's active voice channel presence.
#[allow(dead_code)]
pub fn update_user_voice_presence(user_id: &str, presence: Option<VoiceChannelPresence>) {
    let mut st = USER_VOICE_SHOW_STATE
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if !st.enabled {
        return;
    }
    match presence {
        Some(p) => {
            if !st.presence.contains_key(user_id) {
                while st.presence.len() >= MAX_VOICE_STATE_ENTRIES {
                    let Some(oldest) = st.presence_order.pop_front() else {
                        break;
                    };
                    st.presence.remove(&oldest);
                }
                st.presence_order.push_back(user_id.to_owned());
            }
            st.presence.insert(user_id.to_owned(), p);
        }
        None => {
            if st.presence.remove(user_id).is_some() {
                if let Some(pos) = st.presence_order.iter().position(|id| id == user_id) {
                    st.presence_order.remove(pos);
                }
            }
        }
    }
}

/// Returns the user's voice channel presence if `UserVoiceShow` is enabled for `surface`.
#[allow(dead_code)]
pub fn voice_indicator_for_user(
    user_id: &str,
    surface: VoiceIndicatorSurface,
) -> Option<VoiceChannelPresence> {
    let st = USER_VOICE_SHOW_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    if !st.enabled || !st.config.shows_on(surface) {
        return None;
    }
    st.presence.get(user_id).cloned()
}

struct UserVoiceShowPlugin;

impl NativePlugin for UserVoiceShowPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &USER_VOICE_SHOW_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let cfg = UserVoiceShowConfig::from_ctx(ctx);
        {
            let mut st = USER_VOICE_SHOW_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.enabled = true;
            st.config = cfg;
        }
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let cfg = UserVoiceShowConfig::from_ctx(ctx);
        {
            let mut st = USER_VOICE_SHOW_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.config = cfg;
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = USER_VOICE_SHOW_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.enabled = false;
            st.presence.clear();
            st.presence_order.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let cfg = UserVoiceShowConfig::from_ctx(ctx);
        let vis = |on: bool| if on { "inline-flex" } else { "none !important" };
        Some(format!(
            ":root {{\n\
               --phencord-uvs-profile: {p};\n\
               --phencord-uvs-member-list: {m};\n\
               --phencord-uvs-messages: {msg};\n\
             }}\n\
             .vc-uvs-profile-indicator {{ display: {p_disp}; }}\n\
             .vc-uvs-member-list-indicator {{ display: {m_disp}; }}\n\
             .vc-uvs-message-indicator {{ display: {msg_disp}; }}\n",
            p = u8::from(cfg.show_in_user_profile_modal),
            m = u8::from(cfg.show_in_member_list),
            msg = u8::from(cfg.show_in_messages),
            p_disp = vis(cfg.show_in_user_profile_modal),
            m_disp = vis(cfg.show_in_member_list),
            msg_disp = vis(cfg.show_in_messages),
        ))
    }
}

// ===========================================================================
// 9. VcNarrator (`vcNarrator`)
// ===========================================================================

const VC_NARRATOR_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "voice",
        label: "Voice",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "System default voice",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "volume",
        label: "Volume",
        description: "Narrator Volume",
        kind: SettingKind::Number {
            default: 1.0,
            min: 0.0,
            max: 1.0,
            step: 0.05,
            unit: "",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "rate",
        label: "Rate",
        description: "Narrator Speed",
        kind: SettingKind::Number {
            default: 1.0,
            min: 0.1,
            max: 2.0,
            step: 0.1,
            unit: "x",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "sayOwnName",
        label: "Say Own Name",
        description: "Say own name",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "latinOnly",
        label: "Latin Only",
        description: "Strip non latin characters from names before saying them",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "joinMessage",
        label: "Join Message",
        description: "Join Message",
        kind: SettingKind::String {
            default: "{{USER}} joined",
            placeholder: "{{USER}} joined",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "leaveMessage",
        label: "Leave Message",
        description: "Leave Message",
        kind: SettingKind::String {
            default: "{{USER}} left",
            placeholder: "{{USER}} left",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "moveMessage",
        label: "Move Message",
        description: "Move Message",
        kind: SettingKind::String {
            default: "{{USER}} moved to {{CHANNEL}}",
            placeholder: "{{USER}} moved to {{CHANNEL}}",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "muteMessage",
        label: "Mute Message",
        description: "Mute Message (only self for now)",
        kind: SettingKind::String {
            default: "{{USER}} muted",
            placeholder: "{{USER}} muted",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "unmuteMessage",
        label: "Unmute Message",
        description: "Unmute Message (only self for now)",
        kind: SettingKind::String {
            default: "{{USER}} unmuted",
            placeholder: "{{USER}} unmuted",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "deafenMessage",
        label: "Deafen Message",
        description: "Deafen Message (only self for now)",
        kind: SettingKind::String {
            default: "{{USER}} deafened",
            placeholder: "{{USER}} deafened",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "undeafenMessage",
        label: "Undeafen Message",
        description: "Undeafen Message (only self for now)",
        kind: SettingKind::String {
            default: "{{USER}} undeafened",
            placeholder: "{{USER}} undeafened",
        },
        requires_restart: false,
    },
];

const VC_NARRATOR_SPEC: PluginSpec = PluginSpec {
    id: "vcNarrator",
    name: "VcNarrator",
    description: "Announces when users join, leave, or move voice channels via narrator",
    authors: &["aerosstube"],
    tags: &["Voice", "Accessibility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NOTIFICATIONS,
    settings: VC_NARRATOR_SETTINGS,
};

/// Voice state event kinds announced by `VcNarrator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NarratorEvent {
    Join,
    Leave,
    Move,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
}

/// User and channel identity fields available to `VcNarrator` message templates.
#[derive(Clone, Copy, Debug)]
pub struct NarratorIdentity<'a> {
    pub username: &'a str,
    pub display_name: Option<&'a str>,
    pub nickname: Option<&'a str>,
    pub channel_name: &'a str,
    pub is_self: bool,
}

/// Complete snapshot of all 12 `VcNarrator` settings.
#[derive(Clone, Debug, PartialEq)]
pub struct VcNarratorConfig {
    pub voice: Option<String>,
    pub volume: f64,
    pub rate: f64,
    pub say_own_name: bool,
    pub latin_only: bool,
    pub join_message: String,
    pub leave_message: String,
    pub move_message: String,
    pub mute_message: String,
    pub unmute_message: String,
    pub deafen_message: String,
    pub undeafen_message: String,
}

impl VcNarratorConfig {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        let voice_raw = ctx.str("voice").trim();
        let voice = if voice_raw.is_empty() {
            None
        } else {
            Some(voice_raw.to_owned())
        };
        let vol = ctx.f64("volume");
        let rate = ctx.f64("rate");
        Self {
            voice,
            volume: if vol.is_finite() {
                vol.clamp(0.0, 1.0)
            } else {
                1.0
            },
            rate: if rate.is_finite() {
                rate.clamp(0.1, 2.0)
            } else {
                1.0
            },
            say_own_name: ctx.bool("sayOwnName"),
            latin_only: ctx.bool("latinOnly"),
            join_message: ctx.str("joinMessage").to_owned(),
            leave_message: ctx.str("leaveMessage").to_owned(),
            move_message: ctx.str("moveMessage").to_owned(),
            mute_message: ctx.str("muteMessage").to_owned(),
            unmute_message: ctx.str("unmuteMessage").to_owned(),
            deafen_message: ctx.str("deafenMessage").to_owned(),
            undeafen_message: ctx.str("undeafenMessage").to_owned(),
        }
    }

    #[allow(dead_code)]
    pub fn template_for(&self, event: NarratorEvent) -> &str {
        match event {
            NarratorEvent::Join => &self.join_message,
            NarratorEvent::Leave => &self.leave_message,
            NarratorEvent::Move => &self.move_message,
            NarratorEvent::Mute => &self.mute_message,
            NarratorEvent::Unmute => &self.unmute_message,
            NarratorEvent::Deafen => &self.deafen_message,
            NarratorEvent::Undeafen => &self.undeafen_message,
        }
    }
}

/// Synthesized speech utterance produced by `VcNarrator`.
#[derive(Clone, Debug, PartialEq)]
pub struct NarratorUtterance {
    pub text: String,
    pub voice: Option<String>,
    pub volume: f64,
    pub rate: f64,
}

/// Returns `true` for Latin script letters (Basic Latin, Latin-1 Supplement, Latin Extended A/B/Additional),
/// ASCII digits, common name punctuation, and ASCII whitespace.
#[allow(dead_code)]
fn is_latin_narrator_char(c: char) -> bool {
    if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() {
        return true;
    }
    if matches!(c, '-' | '_' | '\'' | '.' | ',' | '!' | '?' | '(' | ')') {
        return true;
    }
    matches!(
        c as u32,
        0x00C0..=0x00D6
            | 0x00D8..=0x00F6
            | 0x00F8..=0x00FF
            | 0x0100..=0x017F
            | 0x0180..=0x024F
            | 0x1E00..=0x1EFF
    )
}

/// Strips non-Latin characters from a spoken display/channel name and normalizes whitespace.
#[allow(dead_code)]
pub fn strip_non_latin(input: &str) -> String {
    let filtered: String = input
        .chars()
        .filter(|&c| is_latin_narrator_char(c))
        .collect();
    normalize_whitespace(&filtered)
}

#[allow(dead_code)]
fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Expands `VcNarrator` template placeholders (`{{USER}}`, `{{DISPLAY_NAME}}`, `{{NICKNAME}}`,
/// `{{CHANNEL}}`) in a single pass so substituted names cannot trigger recursive expansion.
#[allow(dead_code)]
fn expand_narrator_template(
    template: &str,
    user: &str,
    display_name: &str,
    nickname: &str,
    channel: &str,
) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;

    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        if let Some(close) = after_open.find("}}") {
            let key = &after_open[..close];
            match key {
                "USER" => out.push_str(user),
                "DISPLAY_NAME" => out.push_str(display_name),
                "NICKNAME" => out.push_str(nickname),
                "CHANNEL" => out.push_str(channel),
                _ => {
                    out.push_str("{{");
                    out.push_str(key);
                    out.push_str("}}");
                }
            }
            rest = &after_open[close + 2..];
        } else {
            out.push_str("{{");
            rest = after_open;
            break;
        }
    }
    out.push_str(rest);
    normalize_whitespace(&out)
}

/// Formats a `VcNarrator` announcement utterance honoring all 12 settings (`voice`, `volume`,
/// `rate`, `sayOwnName`, `latinOnly`, and all 7 event message templates).
///
/// Returns `None` when the selected template is blank, the resulting text is empty, or `volume <= 0.0`.
#[allow(dead_code)]
pub fn format_narrator_announcement(
    cfg: &VcNarratorConfig,
    event: NarratorEvent,
    identity: NarratorIdentity<'_>,
) -> Option<NarratorUtterance> {
    if cfg.volume <= 0.0 {
        return None;
    }
    let template = cfg.template_for(event);
    if template.trim().is_empty() {
        return None;
    }

    let clean = |raw: &str| -> String {
        if cfg.latin_only {
            strip_non_latin(raw)
        } else {
            normalize_whitespace(raw)
        }
    };

    let (user, display_name, nickname) = if identity.is_self && !cfg.say_own_name {
        (String::new(), String::new(), String::new())
    } else {
        let base_user = clean(identity.username);
        let raw_display = identity
            .display_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(identity.username);
        let base_display = clean(raw_display);
        let raw_nick = identity
            .nickname
            .filter(|s| !s.trim().is_empty())
            .or_else(|| identity.display_name.filter(|s| !s.trim().is_empty()))
            .unwrap_or(identity.username);
        let base_nick = clean(raw_nick);
        (base_user, base_display, base_nick)
    };
    let channel = clean(identity.channel_name);

    let text = expand_narrator_template(template, &user, &display_name, &nickname, &channel);
    if text.is_empty() {
        return None;
    }

    Some(NarratorUtterance {
        text,
        voice: cfg.voice.clone(),
        volume: cfg.volume,
        rate: cfg.rate,
    })
}

static VC_NARRATOR_STATE: LazyLock<RwLock<Option<VcNarratorConfig>>> =
    LazyLock::new(|| RwLock::new(None));

/// Returns the active `VcNarratorConfig` snapshot when the plugin is enabled.
#[allow(dead_code)]
pub fn active_vc_narrator_config() -> Option<VcNarratorConfig> {
    VC_NARRATOR_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

struct VcNarratorPlugin;

impl NativePlugin for VcNarratorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VC_NARRATOR_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let cfg = VcNarratorConfig::from_ctx(ctx);
        let mut st = VC_NARRATOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *st = Some(cfg);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let cfg = VcNarratorConfig::from_ctx(ctx);
        let mut st = VC_NARRATOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *st = Some(cfg);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = VC_NARRATOR_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *st = None;
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }
}

// ===========================================================================
// 10. VoiceChatDoubleClick (`vcDoubleClick`)
// ===========================================================================

const VC_DOUBLE_CLICK_SPEC: PluginSpec = PluginSpec {
    id: "vcDoubleClick",
    name: "VoiceChatDoubleClick",
    description: "Join voice chats via double click instead of single click",
    authors: &["aerosstube"],
    tags: &["Voice"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

/// Click gate requiring two clicks on the same voice channel within `threshold` before joining.
#[derive(Debug)]
pub struct VoiceDoubleClickGate {
    enabled: bool,
    threshold: Duration,
    last_click: Option<(String, Instant)>,
}

impl Default for VoiceDoubleClickGate {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: Duration::from_millis(DEFAULT_DOUBLE_CLICK_MS),
            last_click: None,
        }
    }
}

#[allow(dead_code)]
impl VoiceDoubleClickGate {
    pub fn new(threshold: Duration) -> Self {
        Self {
            enabled: false,
            threshold,
            last_click: None,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.last_click = None;
        }
    }

    /// Registers a click on `channel_id` at `now`.
    /// Returns `true` if the voice join should proceed, `false` if blocked awaiting a second click.
    pub fn register_click_at(&mut self, channel_id: &str, now: Instant) -> bool {
        if !self.enabled {
            return true;
        }
        if let Some((ref prev_id, prev_time)) = self.last_click {
            if prev_id == channel_id {
                if let Some(delta) = now.checked_duration_since(prev_time) {
                    if delta <= self.threshold {
                        self.last_click = None;
                        return true;
                    }
                }
            }
        }
        self.last_click = Some((channel_id.to_owned(), now));
        false
    }
}

static VC_DOUBLE_CLICK_STATE: LazyLock<Mutex<VoiceDoubleClickGate>> =
    LazyLock::new(|| Mutex::new(VoiceDoubleClickGate::default()));

#[allow(dead_code)]
pub fn with_vc_double_click_gate<R>(f: impl FnOnce(&mut VoiceDoubleClickGate) -> R) -> R {
    let mut guard = VC_DOUBLE_CLICK_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    f(&mut guard)
}

struct VcDoubleClickPlugin;

impl NativePlugin for VcDoubleClickPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VC_DOUBLE_CLICK_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        with_vc_double_click_gate(|gate| gate.set_enabled(true));
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        with_vc_double_click_gate(|gate| gate.set_enabled(false));
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }
}

// ===========================================================================
// 11. VoiceDownload (`voiceDownload`)
// ===========================================================================

const VOICE_DOWNLOAD_SPEC: PluginSpec = PluginSpec {
    id: "voiceDownload",
    name: "VoiceDownload",
    description: "Adds a download to voice messages. (Opens a new browser tab)",
    authors: &["aerosstube"],
    tags: &["Voice", "Media"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

/// Downloadable OGG/Opus voice message attachment extracted from an incoming Discord `Message`.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceDownloadEntry {
    pub url: String,
    pub filename: String,
    pub content_type: Option<String>,
    pub duration_secs: Option<f64>,
}

fn is_voice_audio_attachment(att: &Value) -> bool {
    if let Some(ct) = att.get("content_type").and_then(|v| v.as_str()) {
        let lower = ct.to_ascii_lowercase();
        if lower.starts_with("audio/ogg")
            || lower.starts_with("audio/opus")
            || lower.contains("ogg")
            || lower.contains("opus")
        {
            return true;
        }
    }
    if let Some(name) = att.get("filename").and_then(|v| v.as_str()) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".ogg") || lower.ends_with(".opus") || lower.ends_with(".oga") {
            return true;
        }
    }
    if let Some(url) = att
        .get("url")
        .or_else(|| att.get("proxy_url"))
        .and_then(|v| v.as_str())
    {
        let path = url
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if path.ends_with(".ogg") || path.ends_with(".opus") || path.ends_with(".oga") {
            return true;
        }
    }
    att.get("waveform").and_then(Value::as_str).is_some()
        || att.get("duration_secs").and_then(Value::as_f64).is_some()
}

/// Returns `true` when `msg` carries Discord's `IS_VOICE_MESSAGE` (`1 << 13`) flag.
pub fn is_voice_message_json(msg: &Value) -> bool {
    let flags = msg.get("flags").and_then(|v| v.as_u64()).unwrap_or(0);
    (flags & IS_VOICE_MESSAGE) != 0
}

/// Extracts downloadable OGG/Opus audio URLs from a Discord voice message (`flags & (1 << 13)`).
pub fn extract_voice_download_entries(msg: &Value) -> Vec<VoiceDownloadEntry> {
    if !is_voice_message_json(msg) {
        return Vec::new();
    }
    let Some(attachments) = msg.get("attachments").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for att in attachments {
        if !is_voice_audio_attachment(att) {
            continue;
        }
        let raw_url = att
            .get("url")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                att.get("proxy_url")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        let Some(url) = raw_url.map(str::trim) else {
            continue;
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            continue;
        }
        let filename = att
            .get("filename")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("voice-message.ogg")
            .to_owned();
        let content_type = att
            .get("content_type")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let duration_secs = att
            .get("duration_secs")
            .and_then(|v| v.as_f64())
            .filter(|d| d.is_finite() && *d >= 0.0);

        out.push(VoiceDownloadEntry {
            url: url.to_owned(),
            filename,
            content_type,
            duration_secs,
        });
    }
    out
}

/// Convenience wrapper returning just the downloadable audio URLs for a voice message.
#[allow(dead_code)]
pub fn extract_voice_download_urls(msg: &Value) -> Vec<String> {
    extract_voice_download_entries(msg)
        .into_iter()
        .map(|entry| entry.url)
        .collect()
}

static VOICE_DOWNLOAD_CACHE: LazyLock<RwLock<BoundedVoiceCache<Vec<VoiceDownloadEntry>>>> =
    LazyLock::new(|| RwLock::new(BoundedVoiceCache::new(MAX_VOICE_CACHE_ENTRIES)));

/// Looks up cached downloadable voice attachment entries recorded for an incoming `message_id`.
#[allow(dead_code)]
pub fn cached_voice_downloads(message_id: &str) -> Vec<VoiceDownloadEntry> {
    VOICE_DOWNLOAD_CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(message_id)
        .cloned()
        .unwrap_or_default()
}

struct VoiceDownloadPlugin;

impl NativePlugin for VoiceDownloadPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VOICE_DOWNLOAD_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            VOICE_DOWNLOAD_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ".vc-voice-download-btn {\n\
               display: inline-flex;\n\
               align-items: center;\n\
               margin-left: 8px;\n\
               cursor: pointer;\n\
             }\n"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let entries = extract_voice_download_entries(msg);
        if entries.is_empty() {
            return false;
        }
        if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
            let mut cache = VOICE_DOWNLOAD_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            cache.insert(id.to_owned(), entries);
        }
        // Keep incoming Discord Message JSON schema untouched to avoid serde incompatibilities.
        false
    }
}

// ===========================================================================
// 12. VoiceMessages (`voiceMessages`)
// ===========================================================================

const VOICE_MESSAGES_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "noiseSuppression",
        label: "Noise Suppression",
        description: "Noise Suppression",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "echoCancellation",
        label: "Echo Cancellation",
        description: "Echo Cancellation",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const VOICE_MESSAGES_SPEC: PluginSpec = PluginSpec {
    id: "voiceMessages",
    name: "VoiceMessages",
    description: "Allows you to send voice messages like on mobile. To do so, right click the upload button and click Send Voice Message",
    authors: &["aerosstube"],
    tags: &["Voice"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: VOICE_MESSAGES_SETTINGS,
};

/// Audio capture options derived from `VoiceMessages` settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceCaptureOptions {
    pub noise_suppression: bool,
    pub echo_cancellation: bool,
    pub sample_rate_hz: u32,
    pub channels: u8,
}

impl Default for VoiceCaptureOptions {
    fn default() -> Self {
        Self {
            noise_suppression: true,
            echo_cancellation: true,
            sample_rate_hz: 48_000,
            channels: 1,
        }
    }
}

impl VoiceCaptureOptions {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        Self {
            noise_suppression: ctx.bool("noiseSuppression"),
            echo_cancellation: ctx.bool("echoCancellation"),
            sample_rate_hz: 48_000,
            channels: 1,
        }
    }
}

/// Decoded waveform & duration metadata extracted from a Discord voice message.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceMessageMeta {
    pub message_id: Option<String>,
    pub duration_secs: f64,
    pub waveform_base64: String,
    pub waveform_samples: Vec<u8>,
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes audio amplitude samples (`0..=255`) into Discord's base64 voice message `waveform`
/// format, downsampling cleanly to at most 256 samples if longer.
pub fn encode_waveform(samples: &[u8]) -> String {
    if samples.is_empty() {
        return String::new();
    }
    let compact: Vec<u8> = if samples.len() <= MAX_WAVEFORM_SAMPLES {
        samples.to_vec()
    } else {
        let mut buckets = Vec::with_capacity(MAX_WAVEFORM_SAMPLES);
        for i in 0..MAX_WAVEFORM_SAMPLES {
            let start = i * samples.len() / MAX_WAVEFORM_SAMPLES;
            let end = ((i + 1) * samples.len() / MAX_WAVEFORM_SAMPLES).max(start + 1);
            let slice = &samples[start..end.min(samples.len())];
            let sum: u64 = slice.iter().map(|&b| u64::from(b)).sum();
            let avg = (sum / (slice.len() as u64).max(1)).min(255) as u8;
            buckets.push(avg);
        }
        buckets
    };

    let mut out = String::with_capacity(compact.len().div_ceil(3) * 4);
    for chunk in compact.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(B64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decodes a Discord base64 voice message `waveform` string back into `0..=255` byte samples.
pub fn decode_waveform(encoded: &str) -> Option<Vec<u8>> {
    if encoded.len() > MAX_WAVEFORM_BASE64_LEN {
        return None;
    }
    let cleaned: Vec<u8> = encoded
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() {
        return Some(Vec::new());
    }
    if cleaned.len() % 4 == 1 {
        return None;
    }

    let mut out = Vec::with_capacity((cleaned.len() / 4).saturating_mul(3));
    let mut i = 0usize;
    while i < cleaned.len() {
        let rem = cleaned.len() - i;
        let c0 = cleaned[i];
        let c1 = cleaned[i + 1];
        let v0 = b64_val(c0)?;
        let v1 = b64_val(c1)?;

        if rem == 2 {
            out.push((v0 << 2) | (v1 >> 4));
            break;
        }
        let c2 = cleaned[i + 2];
        if rem == 3 {
            if c2 == b'=' {
                out.push((v0 << 2) | (v1 >> 4));
            } else {
                let v2 = b64_val(c2)?;
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
            }
            break;
        }
        let c3 = cleaned[i + 3];
        if c2 == b'=' {
            if c3 != b'=' || i + 4 != cleaned.len() {
                return None;
            }
            out.push((v0 << 2) | (v1 >> 4));
        } else if c3 == b'=' {
            if i + 4 != cleaned.len() {
                return None;
            }
            let v2 = b64_val(c2)?;
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        } else {
            let v2 = b64_val(c2)?;
            let v3 = b64_val(c3)?;
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
            out.push((v2 << 6) | v3);
        }
        i += 4;
    }
    Some(out)
}

/// Constructs a Discord-compliant outgoing voice message JSON payload (`flags = 1 << 13`).
#[allow(dead_code)]
pub fn build_voice_message_payload(
    filename: &str,
    duration_secs: f64,
    waveform_samples: &[u8],
) -> Value {
    let clamped_duration = if duration_secs.is_finite() {
        duration_secs.clamp(0.0, MAX_VOICE_MESSAGE_DURATION_SECS)
    } else {
        0.0
    };
    let safe_samples = if waveform_samples.is_empty() {
        &[0u8][..]
    } else {
        waveform_samples
    };
    let name = if filename.trim().is_empty() {
        "voice-message.ogg"
    } else {
        filename.trim()
    };
    json!({
        "content": "",
        "flags": IS_VOICE_MESSAGE,
        "attachments": [
            {
                "id": "0",
                "filename": name,
                "content_type": "audio/ogg",
                "duration_secs": clamped_duration,
                "waveform": encode_waveform(safe_samples),
            }
        ]
    })
}

/// Extracts validated voice message waveform & duration metadata from an incoming Discord `Message`.
pub fn extract_voice_message_meta(msg: &Value) -> Option<VoiceMessageMeta> {
    if !is_voice_message_json(msg) {
        return None;
    }
    let attachments = msg.get("attachments")?.as_array()?;
    let att = attachments
        .iter()
        .find(|a| is_voice_audio_attachment(a))?;
    let waveform_base64 = att
        .get("waveform")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_owned();
    let waveform_samples = decode_waveform(&waveform_base64)?;
    let duration_secs = att
        .get("duration_secs")
        .and_then(|v| v.as_f64())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(0.0);
    let message_id = msg.get("id").and_then(|v| v.as_str()).map(ToOwned::to_owned);

    Some(VoiceMessageMeta {
        message_id,
        duration_secs,
        waveform_base64,
        waveform_samples,
    })
}

fn is_outgoing_voice_candidate(msg: &Value) -> bool {
    if is_voice_message_json(msg) {
        return true;
    }
    let Some(attachments) = msg.get("attachments").and_then(|v| v.as_array()) else {
        return false;
    };
    attachments.iter().any(|att| {
        att.get("waveform").and_then(Value::as_str).is_some()
            || att.get("duration_secs").and_then(Value::as_f64).is_some()
            || att
                .get("filename")
                .and_then(|v| v.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("voice-message.ogg"))
    })
}

static VOICE_CAPTURE_STATE: LazyLock<RwLock<VoiceCaptureOptions>> =
    LazyLock::new(|| RwLock::new(VoiceCaptureOptions::default()));

static VOICE_MESSAGE_META_CACHE: LazyLock<RwLock<BoundedVoiceCache<VoiceMessageMeta>>> =
    LazyLock::new(|| RwLock::new(BoundedVoiceCache::new(MAX_VOICE_CACHE_ENTRIES)));

/// Returns the active audio capture options for `VoiceMessages`.
#[allow(dead_code)]
pub fn voice_capture_options() -> VoiceCaptureOptions {
    *VOICE_CAPTURE_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Looks up cached incoming `VoiceMessageMeta` recorded for `message_id`.
#[allow(dead_code)]
pub fn cached_voice_message_meta(message_id: &str) -> Option<VoiceMessageMeta> {
    VOICE_MESSAGE_META_CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(message_id)
        .cloned()
}

struct VoiceMessagesPlugin;

impl NativePlugin for VoiceMessagesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VOICE_MESSAGES_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let opts = VoiceCaptureOptions::from_ctx(ctx);
        *VOICE_CAPTURE_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = opts;
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let opts = VoiceCaptureOptions::from_ctx(ctx);
        *VOICE_CAPTURE_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = opts;
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        *VOICE_CAPTURE_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = VoiceCaptureOptions::default();
        VOICE_MESSAGE_META_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let opts = VoiceCaptureOptions::from_ctx(ctx);
        Some(format!(
            ":root {{\n\
               --phencord-vmsg-noise-suppression: {ns};\n\
               --phencord-vmsg-echo-cancellation: {ec};\n\
             }}\n\
             .vc-vmsg-preview {{\n\
               display: flex;\n\
               align-items: center;\n\
               gap: 8px;\n\
             }}\n",
            ns = u8::from(opts.noise_suppression),
            ec = u8::from(opts.echo_cancellation),
        ))
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        if !is_outgoing_voice_candidate(msg) {
            return false;
        }
        let Some(obj) = msg.as_object_mut() else {
            return false;
        };

        let mut modified = false;
        let current_flags = obj.get("flags").and_then(|v| v.as_u64()).unwrap_or(0);
        let next_flags = current_flags | IS_VOICE_MESSAGE;
        if next_flags != current_flags || !obj.contains_key("flags") {
            obj.insert("flags".to_owned(), json!(next_flags));
            modified = true;
        }

        if let Some(attachments) = obj.get_mut("attachments").and_then(|v| v.as_array_mut()) {
            for att in attachments.iter_mut() {
                if !is_voice_audio_attachment(att) {
                    continue;
                }
                let Some(att_obj) = att.as_object_mut() else {
                    continue;
                };

                // Normalize duration_secs to a valid finite value in 0.0..=1200.0.
                let cur_dur = att_obj.get("duration_secs").and_then(|v| v.as_f64());
                let valid_dur = cur_dur
                    .filter(|d| d.is_finite())
                    .map(|d| d.clamp(0.0, MAX_VOICE_MESSAGE_DURATION_SECS))
                    .unwrap_or(0.0);
                if cur_dur != Some(valid_dur) {
                    att_obj.insert("duration_secs".to_owned(), json!(valid_dur));
                    modified = true;
                }

                // Ensure waveform is valid non-empty base64 (<= 256 decoded bytes).
                let existing_wf = att_obj.get("waveform").and_then(|v| v.as_str());
                let needs_default_wf = match existing_wf {
                    Some(wf) if !wf.trim().is_empty() => match decode_waveform(wf) {
                        Some(samples) if samples.len() <= MAX_WAVEFORM_SAMPLES => false,
                        Some(samples) => {
                            let reencoded = encode_waveform(&samples);
                            att_obj.insert("waveform".to_owned(), Value::String(reencoded));
                            modified = true;
                            false
                        }
                        None => true,
                    },
                    _ => true,
                };
                if needs_default_wf {
                    att_obj.insert(
                        "waveform".to_owned(),
                        Value::String(encode_waveform(&[0u8])),
                    );
                    modified = true;
                }
            }
        }

        modified
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(meta) = extract_voice_message_meta(msg) else {
            return false;
        };
        if let Some(ref id) = meta.message_id {
            let mut cache = VOICE_MESSAGE_META_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            cache.insert(id.clone(), meta);
        }
        false
    }
}

// ===========================================================================
// 13. VolumeBooster (`volumeBooster`)
// ===========================================================================

const VOLUME_BOOSTER_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "multiplier",
    label: "Multiplier",
    description: "Volume Multiplier",
    kind: SettingKind::Number {
        default: 2.0,
        min: MIN_VOLUME_MULTIPLIER,
        max: MAX_VOLUME_MULTIPLIER,
        step: 1.0,
        unit: "x",
    },
    requires_restart: false,
}];

const VOLUME_BOOSTER_SPEC: PluginSpec = PluginSpec {
    id: "volumeBooster",
    name: "VolumeBooster",
    description: "Allows you to set the user and stream volume above the default maximum",
    authors: &["aerosstube"],
    tags: &["Voice", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: VOLUME_BOOSTER_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeBoosterState {
    pub enabled: bool,
    pub multiplier: f64,
    pub max_volume_percent: f64,
    pub max_gain_factor: f64,
}

impl Default for VolumeBoosterState {
    fn default() -> Self {
        Self {
            enabled: false,
            multiplier: MIN_VOLUME_MULTIPLIER,
            max_volume_percent: DEFAULT_DISCORD_MAX_VOLUME_PCT,
            max_gain_factor: DEFAULT_DISCORD_MAX_VOLUME_PCT / 100.0,
        }
    }
}

static VOLUME_BOOSTER_STATE: LazyLock<RwLock<VolumeBoosterState>> =
    LazyLock::new(|| RwLock::new(VolumeBoosterState::default()));

/// Validates and clamps a `VolumeBooster` multiplier into `1.0..=5.0` (default `2.0` if non-finite).
pub fn clamp_volume_multiplier(raw: f64) -> f64 {
    if !raw.is_finite() {
        return 2.0;
    }
    raw.clamp(MIN_VOLUME_MULTIPLIER, MAX_VOLUME_MULTIPLIER)
}

/// Computes the boosted maximum slider percentage (`200%` at 1x up to `1000%` at 5x).
pub fn boosted_max_volume_percent(multiplier: f64) -> f64 {
    DEFAULT_DISCORD_MAX_VOLUME_PCT * clamp_volume_multiplier(multiplier)
}

/// Computes the maximum linear gain factor (`2.0` at 1x up to `10.0` at 5x).
pub fn boosted_max_gain_factor(multiplier: f64) -> f64 {
    boosted_max_volume_percent(multiplier) / 100.0
}

/// Computes the clamped linear audio gain factor for a user/stream volume slider value in percent
/// (`0.0..=boosted_max_volume_percent(multiplier)` -> linear `0.0..=10.0`).
#[allow(dead_code)]
pub fn compute_boosted_gain(slider_percent: f64, multiplier: f64) -> f64 {
    if !slider_percent.is_finite() {
        return 0.0;
    }
    let max_pct = boosted_max_volume_percent(multiplier);
    slider_percent.clamp(0.0, max_pct) / 100.0
}

/// Returns the live `VolumeBoosterState` snapshot.
#[allow(dead_code)]
pub fn volume_booster_state() -> VolumeBoosterState {
    *VOLUME_BOOSTER_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

struct VolumeBoosterPlugin;

impl NativePlugin for VolumeBoosterPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VOLUME_BOOSTER_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let mult = clamp_volume_multiplier(ctx.f64("multiplier"));
        let max_pct = boosted_max_volume_percent(mult);
        let max_gain = boosted_max_gain_factor(mult);
        {
            let mut st = VOLUME_BOOSTER_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *st = VolumeBoosterState {
                enabled: true,
                multiplier: mult,
                max_volume_percent: max_pct,
                max_gain_factor: max_gain,
            };
        }
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = VOLUME_BOOSTER_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *st = VolumeBoosterState::default();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mult = clamp_volume_multiplier(ctx.f64("multiplier"));
        let max_pct = boosted_max_volume_percent(mult);
        let max_gain = boosted_max_gain_factor(mult);
        Some(format!(
            ":root {{\n\
               --phencord-volume-booster-multiplier: {mult:.2};\n\
               --phencord-volume-booster-max-percent: {max_pct:.0};\n\
               --phencord-volume-booster-max-gain: {max_gain:.2};\n\
               --phencord-volume-slider-scale: {mult:.2};\n\
             }}\n\
             .vc-volume-booster-slider {{\n\
               --slider-max-percent: {max_pct:.0}%;\n\
             }}\n"
        ))
    }
}

// ===========================================================================
// Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use phencord_common::PhencordConfig;

    use super::*;
    use crate::plugins::api::ALL_PLUGIN_TAGS;

    fn find_plugin(id: &str) -> Box<dyn NativePlugin> {
        plugins()
            .into_iter()
            .find(|p| p.spec().id == id)
            .unwrap_or_else(|| panic!("missing plugin {id}"))
    }

    #[test]
    fn voice_audio_batch_has_all_13_unique_plugins_and_valid_specs() {
        let all = plugins();
        assert_eq!(all.len(), 13);

        let expected_ids: HashSet<&str> = [
            "biggerStreamPreview",
            "callTimer",
            "disableCallIdle",
            "notificationVolume",
            "pictureInPicture",
            "secretRingTone",
            "streamerModeOnStream",
            "userVoiceShow",
            "vcNarrator",
            "vcDoubleClick",
            "voiceDownload",
            "voiceMessages",
            "volumeBooster",
        ]
        .into_iter()
        .collect();

        let mut seen = HashSet::new();
        for p in &all {
            let spec = p.spec();
            assert!(seen.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(
                !spec.default_enabled,
                "plugin {} must have default_enabled = false",
                spec.id
            );
            assert!(!spec.required);
            assert!(!spec.hidden);
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert!(!spec.authors.is_empty());
            for tag in spec.tags {
                assert!(
                    ALL_PLUGIN_TAGS.contains(tag),
                    "plugin {} has unknown tag {tag}",
                    spec.id
                );
            }
        }
        assert_eq!(seen, expected_ids);

        // Spot-check exact setting counts and dependencies from voice_audio.json.
        assert_eq!(find_plugin("callTimer").spec().settings.len(), 2);
        assert_eq!(find_plugin("vcNarrator").spec().settings.len(), 12);
        assert_eq!(find_plugin("userVoiceShow").spec().settings.len(), 3);
        assert_eq!(
            find_plugin("userVoiceShow").spec().dependencies,
            &["_api/memberListDecorators", "_api/messageDecorations"]
        );
        assert_eq!(find_plugin("voiceMessages").spec().settings.len(), 2);
        assert_eq!(find_plugin("volumeBooster").spec().settings.len(), 1);
        assert_eq!(find_plugin("notificationVolume").spec().settings.len(), 1);
        assert_eq!(find_plugin("pictureInPicture").spec().settings.len(), 1);
        assert_eq!(find_plugin("secretRingTone").spec().settings.len(), 1);
    }

    #[test]
    fn call_timer_formats_stopwatch_and_human_and_respects_track_self() {
        // Stopwatch & human formatting across zero, seconds, minutes, hours, and multi-day spans.
        assert_eq!(
            format_call_duration(Duration::ZERO, CallTimerFormat::Stopwatch),
            "00:00:00"
        );
        assert_eq!(
            format_call_duration(Duration::ZERO, CallTimerFormat::Human),
            "0s"
        );

        let one_two_three = Duration::from_secs(3_600 + 2 * 60 + 3);
        assert_eq!(
            format_call_duration(one_two_three, CallTimerFormat::Stopwatch),
            "01:02:03"
        );
        assert_eq!(
            format_call_duration(one_two_three, CallTimerFormat::Human),
            "1h 2m 3s"
        );

        let multi_day = Duration::from_secs(30 * 86_400 + 23 * 3_600 + 42);
        assert_eq!(
            format_call_duration(multi_day, CallTimerFormat::Stopwatch),
            "30d 23:00:42"
        );
        assert_eq!(
            format_call_duration(multi_day, CallTimerFormat::Human),
            "30d 23h 0m 42s"
        );

        // Tracker with `format = "human"` and `trackSelf = false`.
        let plugin = find_plugin("callTimer");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("callTimer", "format", json!("human"));
        cfg.set_plugin_setting("callTimer", "showInHoverCard", json!(false));
        cfg.set_plugin_setting("callTimer", "trackSelf", json!(false));
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let parsed_cfg = CallTimerConfig::from_ctx(&ctx);
        assert_eq!(parsed_cfg.format, CallTimerFormat::Human);
        assert!(!parsed_cfg.show_in_hover_card);
        assert!(!parsed_cfg.track_self);

        let mut tracker = CallTimerTracker::new();
        tracker.set_enabled(true, parsed_cfg);
        let t0 = Instant::now();
        // Self call ignored when trackSelf == false.
        assert!(!tracker.start_call_at("vc-1", true, t0));
        assert_eq!(tracker.format_active_at(t0 + Duration::from_secs(10)), None);

        // Non-self call still tracked and formatted in human format.
        assert!(tracker.start_call_at("vc-1", false, t0));
        assert_eq!(
            tracker.format_active_at(t0 + one_two_three).as_deref(),
            Some("1h 2m 3s")
        );

        // Hover card suppressed when showInHoverCard == false.
        tracker.record_user_join_at("u-42", t0);
        assert_eq!(
            tracker.format_user_hover_at("u-42", t0 + Duration::from_secs(65)),
            None
        );

        // Re-enable showInHoverCard and stopwatch format.
        tracker.set_enabled(
            true,
            CallTimerConfig {
                format: CallTimerFormat::Stopwatch,
                show_in_hover_card: true,
                track_self: true,
            },
        );
        assert_eq!(
            tracker
                .format_user_hover_at("u-42", t0 + Duration::from_secs(65))
                .as_deref(),
            Some("00:01:05")
        );
        assert!(tracker.start_call_at("vc-2", true, t0));
        assert_eq!(
            tracker.format_active_at(t0 + one_two_three).as_deref(),
            Some("01:02:03")
        );
        assert_eq!(tracker.end_call_at(t0 + one_two_three), Some(one_two_three));
        assert_eq!(tracker.format_active_at(t0 + one_two_three), None);
    }

    #[test]
    fn vc_narrator_expands_all_placeholders_and_honors_latin_only_and_settings() {
        let plugin = find_plugin("vcNarrator");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("vcNarrator", "voice", json!("Samantha"));
        cfg.set_plugin_setting("vcNarrator", "volume", json!(0.75));
        cfg.set_plugin_setting("vcNarrator", "rate", json!(1.5));
        cfg.set_plugin_setting("vcNarrator", "sayOwnName", json!(false));
        cfg.set_plugin_setting("vcNarrator", "latinOnly", json!(true));
        cfg.set_plugin_setting(
            "vcNarrator",
            "moveMessage",
            json!("{{NICKNAME}} ({{DISPLAY_NAME}} / {{USER}}) hopped into {{CHANNEL}}"),
        );

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let ncfg = VcNarratorConfig::from_ctx(&ctx);
        assert_eq!(ncfg.voice.as_deref(), Some("Samantha"));
        assert!((ncfg.volume - 0.75).abs() < 1e-6);
        assert!((ncfg.rate - 1.5).abs() < 1e-6);

        // Non-Latin glyphs (Cyrillic, CJK, emoji, stars) are stripped while accented Latin stays.
        let utt = format_narrator_announcement(
            &ncfg,
            NarratorEvent::Move,
            NarratorIdentity {
                username: "★alice_dev🔥",
                display_name: Some("Привет Café"),
                nickname: Some("日本語 Alice"),
                channel_name: "🎮 General 音声",
                is_self: false,
            },
        );
        let Some(utt) = utt else {
            panic!("expected narrator utterance");
        };
        assert_eq!(utt.text, "Alice (Café / alice_dev) hopped into General");
        assert_eq!(utt.voice.as_deref(), Some("Samantha"));
        assert!((utt.volume - 0.75).abs() < 1e-6);
        assert!((utt.rate - 1.5).abs() < 1e-6);

        // Self mute with sayOwnName=false omits user name cleanly.
        let self_mute = format_narrator_announcement(
            &ncfg,
            NarratorEvent::Mute,
            NarratorIdentity {
                username: "alice",
                display_name: Some("Alice"),
                nickname: None,
                channel_name: "General",
                is_self: true,
            },
        );
        assert_eq!(self_mute.map(|u| u.text).as_deref(), Some("muted"));

        // Self deafen with sayOwnName=true includes own name.
        cfg.set_plugin_setting("vcNarrator", "sayOwnName", json!(true));
        cfg.set_plugin_setting("vcNarrator", "latinOnly", json!(false));
        let ctx2 = PluginContext::new(plugin.spec(), &cfg);
        let ncfg2 = VcNarratorConfig::from_ctx(&ctx2);
        let self_deaf = format_narrator_announcement(
            &ncfg2,
            NarratorEvent::Deafen,
            NarratorIdentity {
                username: "Алиса",
                display_name: None,
                nickname: None,
                channel_name: "General",
                is_self: true,
            },
        );
        assert_eq!(self_deaf.map(|u| u.text).as_deref(), Some("Алиса deafened"));

        // Placeholder injection safety: username containing "{{CHANNEL}}" is NOT expanded again.
        let injected = format_narrator_announcement(
            &ncfg2,
            NarratorEvent::Join,
            NarratorIdentity {
                username: "{{CHANNEL}}",
                display_name: None,
                nickname: None,
                channel_name: "Secret",
                is_self: false,
            },
        );
        assert_eq!(injected.map(|u| u.text).as_deref(), Some("{{CHANNEL}} joined"));
    }

    #[test]
    fn volume_booster_computes_gain_and_css_slider_scale() {
        assert!((boosted_max_volume_percent(1.0) - 200.0).abs() < 1e-6);
        assert!((boosted_max_volume_percent(2.0) - 400.0).abs() < 1e-6);
        assert!((boosted_max_volume_percent(5.0) - 1000.0).abs() < 1e-6);
        // Out-of-range multipliers clamp cleanly into 1..=5.
        assert!((boosted_max_volume_percent(99.0) - 1000.0).abs() < 1e-6);
        assert!((boosted_max_volume_percent(0.0) - 200.0).abs() < 1e-6);
        assert!((boosted_max_gain_factor(5.0) - 10.0).abs() < 1e-6);

        assert!((compute_boosted_gain(750.0, 5.0) - 7.5).abs() < 1e-6);
        assert!((compute_boosted_gain(1500.0, 5.0) - 10.0).abs() < 1e-6);
        assert!((compute_boosted_gain(350.0, 1.0) - 2.0).abs() < 1e-6);
        assert!((compute_boosted_gain(f64::NAN, 3.0) - 0.0).abs() < 1e-6);

        let plugin = find_plugin("volumeBooster");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("volumeBooster", "multiplier", json!(5.0));
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let css = plugin
            .dynamic_css(&ctx)
            .unwrap_or_else(|| panic!("expected volumeBooster CSS"));
        assert!(css.contains("--phencord-volume-booster-max-percent: 1000"));
        assert!(css.contains("--phencord-volume-booster-max-gain: 10.00"));
        assert!(css.contains("--phencord-volume-slider-scale: 5.00"));
    }

    #[test]
    fn voice_download_extracts_ogg_opus_urls_only_for_voice_messages() {
        let voice_msg = json!({
            "id": "999001",
            "flags": IS_VOICE_MESSAGE,
            "attachments": [
                {
                    "id": "1",
                    "filename": "voice-message.ogg",
                    "content_type": "audio/ogg",
                    "url": "https://cdn.discordapp.com/attachments/10/1/voice-message.ogg?ex=abc",
                    "duration_secs": 4.25,
                    "waveform": "AAAA"
                },
                {
                    "id": "2",
                    "filename": "note.opus",
                    "content_type": "audio/opus",
                    "proxy_url": "https://media.discordapp.net/attachments/10/2/note.opus"
                },
                {
                    "id": "3",
                    "filename": "bad.ogg",
                    "content_type": "audio/ogg",
                    "url": "javascript:alert(1)"
                }
            ]
        });

        let urls = extract_voice_download_urls(&voice_msg);
        assert_eq!(
            urls,
            vec![
                "https://cdn.discordapp.com/attachments/10/1/voice-message.ogg?ex=abc",
                "https://media.discordapp.net/attachments/10/2/note.opus",
            ]
        );

        // Regular message without IS_VOICE_MESSAGE flag must NOT match.
        let normal_msg = json!({
            "id": "999002",
            "flags": 0,
            "attachments": [
                {
                    "id": "1",
                    "filename": "song.ogg",
                    "content_type": "audio/ogg",
                    "url": "https://cdn.discordapp.com/attachments/10/1/song.ogg"
                }
            ]
        });
        assert!(extract_voice_download_urls(&normal_msg).is_empty());

        // Hook caches downloads safely without mutating Discord's incoming JSON schema.
        let plugin = find_plugin("voiceDownload");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut incoming = voice_msg;
        assert!(!plugin.on_incoming_message(&mut incoming, &ctx));
        assert_eq!(cached_voice_downloads("999001").len(), 2);
    }

    #[test]
    fn voice_messages_handles_flag_waveform_duration_and_audio_settings() {
        // Waveform encode/decode roundtrip + downsampling > 256 samples.
        let samples = vec![0u8, 64, 128, 192, 255];
        let encoded = encode_waveform(&samples);
        assert_eq!(decode_waveform(&encoded), Some(samples.clone()));

        let long_samples = vec![120u8; 512];
        let compact_encoded = encode_waveform(&long_samples);
        let decoded_long = decode_waveform(&compact_encoded)
            .unwrap_or_else(|| panic!("expected valid downsampled waveform"));
        assert_eq!(decoded_long.len(), MAX_WAVEFORM_SAMPLES);
        assert!(decoded_long.iter().all(|&v| v == 120));
        assert_eq!(decode_waveform("!!!not-base64!!!"), None);

        // Outgoing hook adds IS_VOICE_MESSAGE flag and normalizes missing waveform/duration.
        let plugin = find_plugin("voiceMessages");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("voiceMessages", "noiseSuppression", json!(false));
        cfg.set_plugin_setting("voiceMessages", "echoCancellation", json!(true));
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let opts = VoiceCaptureOptions::from_ctx(&ctx);
        assert!(!opts.noise_suppression);
        assert!(opts.echo_cancellation);

        let mut outgoing = json!({
            "content": "",
            "attachments": [
                {
                    "id": "0",
                    "filename": "voice-message.ogg",
                    "duration_secs": -5.0
                }
            ]
        });
        assert!(plugin.on_outgoing_message(&mut outgoing, &ctx));
        assert_eq!(
            outgoing.get("flags").and_then(|v| v.as_u64()),
            Some(IS_VOICE_MESSAGE)
        );
        assert_eq!(
            outgoing["attachments"][0]["duration_secs"].as_f64(),
            Some(0.0)
        );
        let wf = outgoing["attachments"][0]["waveform"]
            .as_str()
            .unwrap_or_default();
        assert!(!wf.is_empty());
        assert!(decode_waveform(wf).is_some());

        // Incoming voice message metadata extraction.
        let mut incoming = build_voice_message_payload("voice-message.ogg", 9.5, &samples);
        incoming["id"] = json!("555123");
        let meta = extract_voice_message_meta(&incoming)
            .unwrap_or_else(|| panic!("expected voice message metadata"));
        assert!((meta.duration_secs - 9.5).abs() < 1e-6);
        assert_eq!(meta.waveform_samples, samples);
        assert!(!plugin.on_incoming_message(&mut incoming, &ctx));
        assert_eq!(
            cached_voice_message_meta("555123").map(|m| m.waveform_samples),
            Some(samples)
        );
    }

    #[test]
    fn remaining_voice_audio_helpers_honor_settings_and_state() {
        // NotificationVolume scaling.
        assert!((scale_notification_volume(0.8, 50.0) - 0.4).abs() < 1e-6);
        assert!((scale_notification_volume(1.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((scale_notification_volume(1.0, 150.0) - 1.0).abs() < 1e-6);

        // SecretRingToneEnabler selection.
        assert_eq!(
            resolve_ringtone_sound("call_ringing", false),
            "call_ringing_beat"
        );
        assert_eq!(
            resolve_ringtone_sound("call_ringing_halloween", false),
            "call_ringing_halloween"
        );
        assert_eq!(
            resolve_ringtone_sound("call_ringing_halloween", true),
            "call_ringing_snow_halation"
        );

        // StreamerModeOnStream transitions.
        let mut sm = StreamerModeTracker::new();
        sm.set_plugin_enabled(true);
        assert_eq!(sm.on_stream_create("g:c:other", false, false), None);
        assert_eq!(sm.on_stream_create("g:c:me", true, false), Some(true));
        assert!(sm.is_streamer_mode_active());
        assert_eq!(sm.on_stream_delete("g:c:me", true), Some(false));
        assert!(!sm.is_streamer_mode_active());

        // VoiceChatDoubleClick gate.
        let mut gate = VoiceDoubleClickGate::new(Duration::from_millis(400));
        gate.set_enabled(true);
        let t0 = Instant::now();
        assert!(!gate.register_click_at("vc-a", t0));
        assert!(!gate.register_click_at("vc-b", t0 + Duration::from_millis(100)));
        assert!(gate.register_click_at("vc-b", t0 + Duration::from_millis(250)));

        // BiggerStreamPreview URL enlargement.
        assert_eq!(
            enlarged_stream_preview_url(
                "https://media.discordapp.net/stream/preview.jpg?width=320&height=180&format=webp"
            )
            .as_deref(),
            Some("https://media.discordapp.net/stream/preview.jpg?format=webp")
        );
        assert_eq!(enlarged_stream_preview_url("javascript:void(0)"), None);

        // PictureInPicture loop CSS & video detection.
        let pip = find_plugin("pictureInPicture");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("pictureInPicture", "loop", json!(false));
        let pip_ctx = PluginContext::new(pip.spec(), &cfg);
        assert!(pip
            .dynamic_css(&pip_ctx)
            .unwrap_or_default()
            .contains("--phencord-pip-loop: 0"));
        assert!(is_pip_eligible_video(
            "https://cdn.discordapp.com/clip.mp4?ex=1",
            None
        ));

        // UserVoiceShow CSS reflects all 3 toggles.
        let uvs = find_plugin("userVoiceShow");
        cfg.set_plugin_setting("userVoiceShow", "showInMemberList", json!(false));
        let uvs_ctx = PluginContext::new(uvs.spec(), &cfg);
        let uvs_css = uvs.dynamic_css(&uvs_ctx).unwrap_or_default();
        assert!(uvs_css.contains("--phencord-uvs-profile: 1"));
        assert!(uvs_css.contains("--phencord-uvs-member-list: 0"));
        assert!(uvs_css.contains("--phencord-uvs-messages: 1"));
    }

    #[test]
    fn voice_messages_ignores_null_waveform_and_rejects_oversized_base64() {
        let vm = find_plugin("voiceMessages");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(vm.spec(), &cfg);

        // Normal image attachment carrying explicit `"waveform": null` / `"duration_secs": null`
        // must NOT be misclassified or corrupted as a voice message.
        let mut incoming = json!({
            "id": "500001",
            "flags": 0,
            "attachments": [{
                "id": "att_img_1",
                "filename": "photo.png",
                "content_type": "image/png",
                "waveform": null,
                "duration_secs": null,
                "url": "https://cdn.discordapp.com/attachments/1/2/photo.png"
            }]
        });
        assert!(!vm.on_incoming_message(&mut incoming, &ctx));
        assert_eq!(incoming["flags"], json!(0));
        assert_eq!(incoming["attachments"][0]["content_type"], json!("image/png"));

        let mut outgoing = incoming.clone();
        assert!(!vm.on_outgoing_message(&mut outgoing, &ctx));
        assert_eq!(outgoing["flags"], json!(0));

        // Base64 waveforms > 1024 bytes must be rejected at entry to `decode_waveform`.
        let oversized = "AAAA".repeat(300); // 1200 bytes > 1024
        assert!(oversized.len() > 1024);
        assert!(decode_waveform(&oversized).is_none());
    }
}
