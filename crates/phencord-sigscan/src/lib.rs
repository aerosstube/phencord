//! Cross-platform binary image parser (Mach-O 64, PE32+, ELF 64) and signature
//! locators for Discord Phoenix on `aarch64` and `x86_64`.

pub mod arch_arm64;
pub mod arch_x64;
pub mod elf;
pub mod func_decode;
pub mod image;
pub mod locate;
pub mod locate_fakenitro;
pub mod locate_gpui;
pub mod locate_plugins;
pub mod locate_settings;
pub mod macho;
pub mod patcher;
pub mod pe;

pub use image::{Arch, BinaryFormat, BinaryImage, CodeRef, Section};
pub use locate::{
    AccessGateSigs, GatewaySigs, ManaThemeSigs, ScanReport, SemanticTokenEntry,
    SCAN_SCHEMA_VERSION, locate_all,
};
pub use locate_fakenitro::FakeNitroSigs;
pub use locate_gpui::{GpuiSigs, StyleOffsets};
pub use locate_plugins::{CodePatch, PluginHookSigs};
pub use locate_settings::{SettingsIcons, SettingsSigs, VisibilityGuardSig};
