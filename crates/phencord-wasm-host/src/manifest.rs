//! Zero-Wasmtime manifest discovery, strict validation, import allowlist, and `GrantSet` bitmask.

#![forbid(unsafe_code)]

use std::ops::{BitOr, BitOrAssign};

use phencord_sdk::types::{Grant, PluginManifest};
use thiserror::Error;
use wasmparser::{ComponentTypeRef, Encoding, Parser, Payload, TypeBounds};

pub use crate::manifest_validate::{cross_check_manifests, is_valid_plugin_id, validate_manifest};

/// Top-level custom section name storing canonical JSON manifest metadata.
pub const MANIFEST_SECTION_NAME: &str = "phencord-manifest-v1";
/// Maximum accepted `.wasm` component size on disk or in memory (8 MiB).
pub const MAX_WASM_BYTES: usize = 8 * 1024 * 1024;
/// Maximum accepted `"phencord-manifest-v1"` custom section size (64 KiB).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Maximum allowed plugin ID length in bytes.
pub const MAX_PLUGIN_ID_LEN: usize = 64;
/// Maximum allowed setting key length in bytes.
pub const MAX_SETTING_KEY_LEN: usize = 128;

const ALLOWED_IMPORTS: &[&str] = &[
    "phencord:plugin/types@0.1.0",
    "phencord:plugin/host-log@0.1.0",
    "phencord:plugin/host-time@0.1.0",
    "phencord:plugin/host-settings@0.1.0",
    "phencord:plugin/host-store@0.1.0",
    "phencord:plugin/host-gateway@0.1.0",
    "phencord:plugin/host-messages@0.1.0",
    "phencord:plugin/host-voice@0.1.0",
    "phencord:plugin/host-ui@0.1.0",
];

/// Errors produced during plugin discovery, manifest validation, instantiation, or activation.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum HostInitError {
    #[error("wasm binary exceeds maximum size of {MAX_WASM_BYTES} bytes")]
    WasmTooLarge,
    #[error("invalid wasm binary: {0}")]
    InvalidWasm(String),
    #[error("missing `{MANIFEST_SECTION_NAME}` custom section")]
    MissingManifest,
    #[error("duplicate `{MANIFEST_SECTION_NAME}` custom section")]
    DuplicateManifest,
    #[error("manifest custom section exceeds {MAX_MANIFEST_BYTES} bytes")]
    ManifestTooLarge,
    #[error("invalid manifest JSON: {0}")]
    InvalidManifestJson(String),
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("runtime manifest does not match embedded section: {0}")]
    ManifestMismatch(String),
    #[error("disallowed component import `{0}`")]
    DisallowedImport(String),
    #[error("plugin `{0}` not found")]
    PluginNotFound(String),
    #[error("duplicate plugin id `{0}`")]
    DuplicatePluginId(String),
    #[error("plugin `{id}` circuit breaker is tripped: {reason}")]
    BreakerTripped { id: String, reason: String },
    #[error("engine initialization failed: {0}")]
    EngineInit(String),
    #[error("component compilation failed: {0}")]
    Compile(String),
    #[error("plugin instantiation failed: {0}")]
    Instantiate(String),
    #[error("plugin enable returned error: {0}")]
    EnableFailed(String),
    #[error("plugin trapped: {0}")]
    Trap(String),
    #[error("io error: {0}")]
    Io(String),
}

/// Extracts and validates the top-level `"phencord-manifest-v1"` custom section using `wasmparser`.
///
/// Requires a WebAssembly Component at root, audits top-level component imports against
/// [`is_allowed_import`], and never constructs a Wasmtime `Engine` or compiles module bytecode.
pub fn extract_manifest_from_wasm(bytes: &[u8]) -> Result<PluginManifest, HostInitError> {
    if bytes.len() > MAX_WASM_BYTES {
        return Err(HostInitError::WasmTooLarge);
    }

    let mut depth: usize = 0;
    let mut checked_root_header = false;
    let mut found: Option<PluginManifest> = None;

    for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload.map_err(|e| HostInitError::InvalidWasm(e.to_string()))?;
        match payload {
            Payload::Version { encoding, .. } if depth == 0 && !checked_root_header => {
                if encoding != Encoding::Component {
                    return Err(HostInitError::InvalidWasm(
                        "expected WebAssembly component, got core module".to_owned(),
                    ));
                }
                checked_root_header = true;
            }
            Payload::ModuleSection { .. } | Payload::ComponentSection { .. } => {
                depth = depth.saturating_add(1);
            }
            Payload::End(_) => {
                depth = depth.saturating_sub(1);
            }
            Payload::ComponentImportSection(reader) if depth == 0 => {
                for import in reader {
                    let import = import.map_err(|e| HostInitError::InvalidWasm(e.to_string()))?;
                    if matches!(import.ty, ComponentTypeRef::Type(TypeBounds::Eq(_))) {
                        continue;
                    }
                    let name = import.name.full_name();
                    if !is_allowed_import(&name) {
                        return Err(HostInitError::DisallowedImport(name.into_owned()));
                    }
                    if let Some(implements) = import.name.full_implements() {
                        if !is_allowed_import(&implements) {
                            return Err(HostInitError::DisallowedImport(implements.into_owned()));
                        }
                    }
                }
            }
            Payload::CustomSection(reader)
                if depth == 0 && reader.name() == MANIFEST_SECTION_NAME =>
            {
                if found.is_some() {
                    return Err(HostInitError::DuplicateManifest);
                }
                let data = reader.data();
                if data.len() > MAX_MANIFEST_BYTES {
                    return Err(HostInitError::ManifestTooLarge);
                }
                let manifest: PluginManifest = serde_json::from_slice(data)
                    .map_err(|e| HostInitError::InvalidManifestJson(e.to_string()))?;
                validate_manifest(&manifest)?;
                found = Some(manifest);
            }
            _ => {}
        }
    }

    if !checked_root_header {
        return Err(HostInitError::InvalidWasm(
            "missing WebAssembly component header".to_owned(),
        ));
    }

    found.ok_or(HostInitError::MissingManifest)
}

/// Returns `true` only for allowed `phencord:plugin/*@0.1.0` component imports.
pub fn is_allowed_import(name: &str) -> bool {
    ALLOWED_IMPORTS.contains(&name)
}

/// Compact `u32` bitmask representing a set of capability [`Grant`] flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GrantSet(u32);

impl GrantSet {
    pub const EMPTY: Self = Self(0);

    /// Returns the single bit corresponding to `grant`.
    pub const fn bit(grant: Grant) -> u32 {
        match grant {
            Grant::Gateway => 1 << 0,
            Grant::OutgoingMessage => 1 << 1,
            Grant::EditMessage => 1 << 2,
            Grant::IncomingMessage => 1 << 3,
            Grant::DynamicTheme => 1 << 4,
            Grant::Notifications => 1 << 5,
            Grant::LocalStore => 1 << 6,
            Grant::Sound => 1 << 7,
            Grant::VoiceVolume => 1 << 8,
            Grant::VoiceCallIdle => 1 << 9,
            Grant::VoiceJoin => 1 << 10,
            Grant::StreamerMode => 1 << 11,
            Grant::Narrator => 1 << 12,
            Grant::UiSurface => 1 << 13,
            Grant::Time => 1 << 14,
        }
    }

    /// Builds a [`GrantSet`] from a slice of grants.
    pub fn from_grants(grants: &[Grant]) -> Self {
        let mut bits = 0u32;
        for &grant in grants {
            bits |= Self::bit(grant);
        }
        Self(bits)
    }

    /// Returns `true` if `grant` is present in this set.
    pub const fn contains(self, grant: Grant) -> bool {
        (self.0 & Self::bit(grant)) != 0
    }

    /// Returns the union of `self` and `other`.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if any grant in `grants` is present in this set.
    pub const fn has_any(self, grants: &[Grant]) -> bool {
        let mut i = 0;
        while i < grants.len() {
            if self.contains(grants[i]) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Returns `true` when zero grants are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the raw bit representation.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Inserts `grant` into this set.
    pub fn insert(&mut self, grant: Grant) {
        self.0 |= Self::bit(grant);
    }

    /// Materializes the active grants in canonical declaration order.
    pub fn to_vec(self) -> Vec<Grant> {
        Grant::ALL
            .iter()
            .copied()
            .filter(|&g| self.contains(g))
            .collect()
    }
}

impl BitOr for GrantSet {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for GrantSet {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
