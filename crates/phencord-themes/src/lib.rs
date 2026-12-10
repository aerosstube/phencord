//! Cross-platform `.theme.css` parser, Vencord/BetterDiscord variable alias mapper,
//! and Discord Phoenix `ManaTheme` / `SemanticColors` engine.

pub mod aliases;
pub mod color;
pub mod css;
pub mod engine;

pub use color::Color;
pub use css::{ParsedTheme, ThemeBackdropOverride, ThemeMeta, ThemeMode};
pub use engine::{ThemeEngine, ThemeStateSnapshot};
